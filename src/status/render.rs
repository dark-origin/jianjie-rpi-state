//! 状态栏文本拼装：段注册表模型（对齐 OMP segments.ts 的段化设计）。
//!
//! - 居左显示，段间 `▶` 分隔，缺数据的段整体隐藏（FR-1.2.3）；
//! - 段顺序由 JSON 配置 `status.segments`（逗号分隔）配置，缺省 [`DEFAULT_SEGMENTS`]；
//! - `dedup` 模式隐藏与内置 footer 重复的 model/thinking/cost 段。

use crate::events::StateStore;
use crate::status::git::GitInfo;
use std::time::Instant;

/// omp 风格段间分隔符（FR-1.2.3）。
pub const SEPARATOR: &str = " ▶ ";

/// 模型 context window 表（FR-1.1.7；Q4：内置常用模型，配置覆盖在 T5.1）。
///
/// key 为模型 id 的小写包含匹配片段，value 为窗口 token 数。
const CONTEXT_WINDOWS: &[(&str, u64)] = &[
    ("glm-4.6", 200_000),
    ("glm-4.5", 128_000),
    // glm-5.3 实测窗口 1.0M（宿主 footer 同值）；更宽泛的 glm-5 放在
    // 更短片段之后不会被优先匹配（下面按片段长度降序排序）。
    ("glm-5.3", 1_000_000),
    ("glm-5", 200_000),
    ("claude-sonnet-4", 200_000),
    ("claude-opus-4", 200_000),
    ("claude-3-7", 200_000),
    ("claude-3-5", 200_000),
    ("gpt-5", 400_000),
    ("gpt-4.1", 1_000_000),
    ("gpt-4o", 128_000),
    ("o3", 200_000),
    ("gemini-2.5-pro", 1_000_000),
    ("gemini-2.0", 1_000_000),
    ("deepseek-chat", 128_000),
    ("kimi-k2", 256_000),
    ("qwen3", 262_144),
    ("qwen-max", 32_768),
];

/// 按模型 id 查询 context window（小写包含匹配；多个命中取最长片段——
/// 避免 "glm-5.3-flash" 被宽泛的 "glm-5" 抢先匹配到错误窗口）。
pub fn context_window(model_id: &str) -> Option<u64> {
    let lower = model_id.to_lowercase();
    let mut best: Option<(usize, u64)> = None;
    for (frag, window) in CONTEXT_WINDOWS {
        if lower.contains(frag) {
            let len = frag.chars().count();
            if best.is_none_or(|(bl, _)| len > bl) {
                best = Some((len, *window));
            }
        }
    }
    best.map(|(_, w)| w)
}

/// 格式化 token 数：六级单位，四列预算（对齐 OMP formatNumber）。
///
/// `999` 以内原样；`999.5` 起进位；`9.95` 以下保留一位小数。
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        return format!("{}", n);
    }
    let mut value = n as f64;
    let mut count = 0usize;
    let units = ["K", "M", "G", "T", "P", "E"];
    while value >= 1_000.0 && count + 1 < units.len() {
        value /= 1_000.0;
        count += 1;
    }
    let unit = count.saturating_sub(1);
    if value < 9.95 {
        format!("{:.1}{}", value, units[unit])
    } else {
        format!("{:.0}{}", value, units[unit])
    }
}

/// 会话时长 `1h11m` / `23m` / `47s`（FR-1.1.8，对齐 OMP formatDuration 分级）。
pub fn format_elapsed(start: Instant) -> String {
    let secs = start.elapsed().as_secs();
    if secs < 60 {
        return format!("{}s", secs);
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m")
    }
}

/// 本地时钟 `HH:MM:SS`（秒级，配合 1s 定时刷新；UTC+8，T5.1 提供时区配置）。
pub fn format_clock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs_of_day = (now + 8 * 3600) % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

/// cwd 缩短已随 Path 段删除（1–4/19 段清理）。

// ---------------------------------------------------------------------------
// 段注册表
// ---------------------------------------------------------------------------

/// 状态段 id（对齐 OMP segments.ts 的段命名）。
///
/// 顺序由 JSON 配置 `status.segments` 配置（逗号分隔），缺省用 [`DEFAULT_SEGMENTS`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentId {
    /// git 分支与三态计数 `+N *N ?M`。
    Git,
    /// 上下文占用条 + 窗口绝对值 `──18%──┃ 177K/1.0M`。
    Context,
    /// cache 命中率 `CH 95.50%`。
    CacheHit,
    /// ⚡ 输出速度 tok/s（一位小数）。
    TokenRate,
    /// ◴ 首字延迟。
    Ttft,
    /// ◷ 请求延迟。
    Latency,
    /// ↻ 回合数。
    Rounds,
    /// ◇ 请求次数。
    Requests,
    /// ⌘ 工具执行数。
    Tools,
    /// ◆ 最近单次 token。
    TurnTokens,
    /// TPM 滑动窗口。
    Tpm,
    /// Σ 总 token。
    TotalTokens,
    /// $ 成本（dedup 时隐藏）。
    Cost,
    /// ⏱ 会话时长。
    TimeSpent,
    /// 本地时钟。
    Time,
}

/// 默认段顺序（居左；dedup 项由段内自行隐藏）。
pub const DEFAULT_SEGMENTS: &[SegmentId] = &[
    SegmentId::Git,
    SegmentId::Context,
    SegmentId::CacheHit,
    SegmentId::TokenRate,
    SegmentId::Ttft,
    SegmentId::Latency,
    SegmentId::Rounds,
    SegmentId::Requests,
    SegmentId::Tools,
    SegmentId::TurnTokens,
    SegmentId::Tpm,
    SegmentId::TotalTokens,
    SegmentId::Cost,
    SegmentId::TimeSpent,
    SegmentId::Time,
];

/// 解析 JSON 配置 `status.segments`（逗号分隔段名，大小写不敏感，支持别名）。
///
/// 非法段名忽略；空值返回默认序列。
pub fn parse_segments(spec: &str) -> Vec<SegmentId> {
    if spec.trim().is_empty() {
        return DEFAULT_SEGMENTS.to_vec();
    }
    spec.split(',')
        .filter_map(|raw| {
            let name = raw.trim().to_lowercase();
            match name.as_str() {
                "git" | "branch" => Some(SegmentId::Git),
                "context" | "ctx" => Some(SegmentId::Context),
                "cachehit" | "cache" => Some(SegmentId::CacheHit),
                "tokenrate" | "speed" => Some(SegmentId::TokenRate),
                "ttft" => Some(SegmentId::Ttft),
                "latency" => Some(SegmentId::Latency),
                "rounds" => Some(SegmentId::Rounds),
                "requests" => Some(SegmentId::Requests),
                "tools" => Some(SegmentId::Tools),
                "turntokens" | "turn" => Some(SegmentId::TurnTokens),
                "tpm" => Some(SegmentId::Tpm),
                "totaltokens" | "total" => Some(SegmentId::TotalTokens),
                "cost" => Some(SegmentId::Cost),
                "timespent" | "elapsed" => Some(SegmentId::TimeSpent),
                "time" | "clock" => Some(SegmentId::Time),
                _ => None,
            }
        })
        .collect()
}

/// cache 命中率（OMP cacheHitSegment 同式：cacheRead ÷ 全部 prompt token）。
///
/// 分母含未缓存 input，对 DeepSeek 等"未命中记 input"的提供方同样成立。
pub fn cache_hit_rate(store: &StateStore) -> Option<f64> {
    if store.cache_read_tokens == 0 {
        return None;
    }
    // StateStore.input_tokens 已含 cacheWrite（apply_usage 并入），
    // 所以分母 = cacheRead + input 覆盖 hit+miss+write 全部 prompt token。
    let total = store.cache_read_tokens + store.input_tokens;
    if total == 0 {
        return None;
    }
    Some(store.cache_read_tokens as f64 / total as f64 * 100.0)
}

/// 单段渲染：返回 None 表示该段当前缺数据，整体隐藏。
fn render_segment(
    id: SegmentId,
    store: &StateStore,
    git_info: Option<&GitInfo>,
    dedup: bool,
) -> Option<String> {
    match id {
        SegmentId::Git => {
            let git = git_info?;
            Some(format!("{} ✱ {}", git.name, git.branch))
        }
        SegmentId::Context => {
            let window = context_window(&store.model_id)?;
            let pct = if window > 0 {
                (store.last_context_tokens as f64 / window as f64 * 100.0).round() as u64
            } else {
                0
            };
            Some(format!(
                "──{}%──┃ {}/{}",
                pct,
                format_tokens(store.last_context_tokens),
                format_tokens(window)
            ))
        }
        SegmentId::CacheHit => {
            let rate = cache_hit_rate(store)?;
            Some(format!("CH {:.2}%", rate))
        }
        SegmentId::TokenRate => {
            let speed = store.last_speed?;
            Some(format!("⚡ {:.1} tok/s", speed))
        }
        SegmentId::Ttft => {
            let (start, first) = (store.request_start?, store.first_token_at?);
            let ttft = first.duration_since(start).as_secs_f64();
            Some(format!("◴ {:.1}s", ttft))
        }
        SegmentId::Latency => {
            let latency = store.last_latency?;
            Some(format!("◷ {:.1}s", latency))
        }
        SegmentId::Rounds => {
            if store.rounds == 0 {
                None
            } else {
                Some(format!("↻ {}", store.rounds))
            }
        }
        SegmentId::Requests => {
            if store.requests == 0 {
                None
            } else {
                Some(format!("◇ {}", store.requests))
            }
        }
        SegmentId::Tools => {
            if store.tools == 0 {
                None
            } else {
                Some(format!("⌘ {}", store.tools))
            }
        }
        SegmentId::TurnTokens => {
            if store.last_turn_tokens == 0 {
                None
            } else {
                Some(format!("◆ {}", format_tokens(store.last_turn_tokens)))
            }
        }
        SegmentId::Tpm => {
            let now = Instant::now();
            let tpm: u64 = store
                .recent
                .iter()
                .filter(|(at, _)| now.duration_since(*at).as_secs_f64() < 60.0)
                .map(|(_, tokens)| tokens)
                .sum();
            if tpm == 0 {
                None
            } else {
                Some(format!("{} /m", format_tokens(tpm)))
            }
        }
        SegmentId::TotalTokens => {
            let total = store.input_tokens + store.output_tokens;
            if total == 0 {
                None
            } else {
                Some(format!("Σ {}", format_tokens(total)))
            }
        }
        SegmentId::Cost => {
            if dedup || store.cost_total <= 0.0 {
                None
            } else {
                Some(format!("${:.2}", store.cost_total))
            }
        }
        SegmentId::TimeSpent => {
            let start = store.session_start?;
            Some(format!("⏱ {}", format_elapsed(start)))
        }
        SegmentId::Time => Some(format_clock()),
    }
}

/// 拼装状态栏单行（居左段序列，FR-1.2.2）。
///
/// 段顺序来自 `segments` 参数（调用方从 JSON 配置 `status.segments` 解析，
/// 缺省 [`DEFAULT_SEGMENTS`]）；`dedup` 为 true 时 model/thinking/cost 隐藏。
pub fn compose_status_line(
    store: &StateStore,
    git_info: Option<&GitInfo>,
    dedup: bool,
    segments: &[SegmentId],
) -> String {
    segments
        .iter()
        .filter_map(|id| render_segment(*id, store, git_info, dedup))
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::git::GitInfo;

    fn base_store() -> StateStore {
        StateStore {
            model_id: "zai/glm-5.3-flash".into(),
            thinking_level: "medium".into(),
            cwd: "~/.rpi".into(),
            input_tokens: 221_000,
            output_tokens: 25_000,
            cache_read_tokens: 13_000_000,
            cost_total: 0.49,
            last_context_tokens: 18_000,
            session_start: Some(Instant::now()),
            ..Default::default()
        }
    }

    #[test]
    fn full_line_matches_spec() {
        let store = base_store();
        let line = compose_status_line(&store, None, false, DEFAULT_SEGMENTS);
        // 已删段（π/模型/thinking/path/session）不再出现。
        assert!(!line.contains("π") && !line.contains("glm"));
        assert!(!line.contains("medium"));
        assert!(line.contains("$0.49"));
        assert!(line.contains("⏱"));
    }

    #[test]
    fn dedup_hides_cost() {
        let store = base_store();
        let line = compose_status_line(&store, None, true, DEFAULT_SEGMENTS);
        assert!(!line.contains("$0.49"));
    }

    #[test]
    fn git_segment_name_and_branch() {
        let store = base_store();
        let git = GitInfo {
            name: "jianjie-rpi-state".into(),
            branch: "master".into(),
        };
        let line = compose_status_line(&store, Some(&git), true, DEFAULT_SEGMENTS);
        assert!(line.contains("jianjie-rpi-state ✱ master"));
    }

    #[test]
    fn git_zero_counts_omitted() {
        let store = base_store();
        let git = GitInfo {
            name: "demo".into(),
            branch: "main".into(),
        };
        let line = compose_status_line(&store, Some(&git), true, DEFAULT_SEGMENTS);
        assert!(line.contains("demo ✱ main"));
        assert!(!line.contains("*"));
    }

    #[test]
    fn context_bar_with_window() {
        let mut store = base_store();
        store.model_id = "glm-5".into(); // 命中 200K 表项
        let line = compose_status_line(&store, None, true, DEFAULT_SEGMENTS);
        assert!(line.contains("──9%──┃ 18K/200K"));
    }

    #[test]
    fn context_longest_fragment_wins() {
        // glm-5.3-flash 应命中更长的 "glm-5.3"（1M）而非 "glm-5"（200K）。
        let mut store = base_store();
        store.model_id = "zai/glm-5.3-flash".into();
        store.last_context_tokens = 18_000;
        let line = compose_status_line(&store, None, true, DEFAULT_SEGMENTS);
        assert!(line.contains("──2%──┃ 18K/1.0M"));
    }

    #[test]
    fn unknown_model_hides_bar() {
        let mut store = base_store();
        store.model_id = "some-unknown-model".into();
        let line = compose_status_line(&store, None, false, DEFAULT_SEGMENTS);
        assert!(!line.contains("┃"));
    }

    #[test]
    fn token_formatting_six_levels() {
        assert_eq!(format_tokens(13_000_000), "13M");
        assert_eq!(format_tokens(221_000), "221K");
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1_000), "1.0K");
        assert_eq!(format_tokens(1_500_000_000), "1.5G");
    }

    #[test]
    fn missing_fields_hidden() {
        let store = StateStore::default();
        let line = compose_status_line(&store, None, false, DEFAULT_SEGMENTS);
        // 已删段不再出现；无数据段（⚡/Σ 等）隐藏。
        assert!(!line.contains("π"));
        assert!(!line.contains("⚡"));
        assert!(!line.contains("Σ"));
    }

    #[test]
    fn segments_order_configurable() {
        let store = base_store();
        // 只显示 git + time，按指定顺序。
        let line = compose_status_line(&store, None, true, &[SegmentId::Time, SegmentId::Git]);
        // git 段无 git 信息时隐藏，只剩 time。
        assert!(line.contains(':'));
    }

    #[test]
    fn parse_segments_aliases() {
        assert_eq!(
            parse_segments("git,speed,time"),
            vec![
                SegmentId::Git,
                SegmentId::TokenRate,
                SegmentId::Time
            ]
        );
        // 非法段名忽略。
        assert_eq!(
            parse_segments("bogus,time"),
            vec![SegmentId::Time]
        );
        // 空串给默认。
        assert_eq!(parse_segments(""), DEFAULT_SEGMENTS.to_vec());
    }

    #[test]
    fn cache_hit_rate_formula() {
        let mut store = base_store();
        // input 已含 cacheWrite；hit = 13M / (13M + 221K)。
        let rate = cache_hit_rate(&store).unwrap();
        assert!((rate - 98.3).abs() < 0.5);
        store.cache_read_tokens = 0;
        assert!(cache_hit_rate(&store).is_none());
    }

    #[test]
    fn time_segment_clock() {
        let store = base_store();
        let line = compose_status_line(&store, None, true, &[SegmentId::Time]);
        // 时钟段含冒号（HH:MM）。
        assert!(line.contains(':'));
    }
}

#[cfg(test)]
mod debug_checks {
    use super::*;

    #[test]
    fn fmt_values_fixed() {
        assert_eq!(format_tokens(18_000), "18K");
        assert_eq!(format_tokens(13_000_000), "13M");
        assert_eq!(format_tokens(1_000), "1.0K");
        assert_eq!(format_tokens(999), "999");
    }

    #[test]
    fn context_seg_renders() {
        let store = StateStore {
            model_id: "zai/glm-5.3-flash".into(),
            last_context_tokens: 18_000,
            ..Default::default()
        };
        let seg = render_segment(SegmentId::Context, &store, None, true).unwrap();
        assert_eq!(seg, "──2%──┃ 18K/1.0M");
    }
}
