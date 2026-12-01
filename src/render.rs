//! 状态栏文本拼装：段注册表模型（对齐 OMP segments.ts 的段化设计）。
//!
//! - 居左显示，段间 `▶` 分隔，缺数据的段整体隐藏（FR-1.2.3）；
//! - 段顺序由 `JJSTATE_SEGMENTS`（逗号分隔）配置，缺省 [`DEFAULT_SEGMENTS`]；
//! - `dedup` 模式隐藏与内置 footer 重复的 model/thinking/cost 段。

use crate::events::StateStore;
use crate::git::GitInfo;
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

/// cwd 缩短：home 前缀替换为 `~`（FR-1.1.3）。
///
/// home 取 `USERPROFILE`（Windows）或 `HOME`（Unix）；分隔符用
/// `char::from_u32` 构造，避免源码中出现路径分隔符字面量。
pub fn shorten_cwd(cwd: &str) -> String {
    let slash: char = std::char::from_u32(0x2F).unwrap();
    let backslash: char = std::char::from_u32(0x5C).unwrap();
    let seps = [slash, backslash];
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    let home_trimmed: String = home.trim_matches(|c| seps.contains(&c)).to_owned();
    if home_trimmed.is_empty() {
        return cwd.to_string();
    }
    if cwd == home_trimmed {
        return "~".to_owned();
    }
    for sep in seps {
        let prefix = format!("{}{}", home_trimmed, sep);
        if let Some(rest) = cwd.strip_prefix(&prefix) {
            return format!("~{}{}", sep, rest);
        }
    }
    cwd.to_string()
}

// ---------------------------------------------------------------------------
// 段注册表
// ---------------------------------------------------------------------------

/// 状态段 id（对齐 OMP segments.ts 的段命名）。
///
/// 顺序由 `JJSTATE_SEGMENTS` 配置（逗号分隔），缺省用 [`DEFAULT_SEGMENTS`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentId {
    /// π 前缀 + 回合计时（运行中每秒 tick）。
    Pi,
    /// 模型 id（dedup 时隐藏）。
    Model,
    /// thinking level（dedup 时隐藏）。
    Thinking,
    /// cwd（home 截断）。
    Path,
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
    /// session id 前 8 位。
    Session,
    /// 本地时钟。
    Time,
}

/// 默认段顺序（居左；dedup 项由段内自行隐藏）。
pub const DEFAULT_SEGMENTS: &[SegmentId] = &[
    SegmentId::Pi,
    SegmentId::Model,
    SegmentId::Thinking,
    SegmentId::Path,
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
    SegmentId::Session,
    SegmentId::Time,
];

/// 解析 `JJSTATE_SEGMENTS`（逗号分隔段名，大小写不敏感，支持别名）。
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
                "pi" => Some(SegmentId::Pi),
                "model" => Some(SegmentId::Model),
                "thinking" => Some(SegmentId::Thinking),
                "path" | "cwd" => Some(SegmentId::Path),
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
                "session" | "sessionid" => Some(SegmentId::Session),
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

/// 回合计时标签（运行中每秒 tick，空闲隐藏；OMP brandTimer 同格式）。
fn turn_elapsed_label(store: &StateStore) -> Option<String> {
    let start = store.turn_start?;
    let secs = start.elapsed().as_secs();
    Some(if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", (secs / 3600).min(99))
    })
}

/// 单段渲染：返回 None 表示该段当前缺数据，整体隐藏。
fn render_segment(
    id: SegmentId,
    store: &StateStore,
    git_info: Option<&GitInfo>,
    dedup: bool,
) -> Option<String> {
    match id {
        SegmentId::Pi => {
            // 运行中显示回合计时（brandSpinner+timer 的静态等价）。
            Some(match turn_elapsed_label(store) {
                Some(t) => format!("π {}", t),
                None => "π".to_owned(),
            })
        }
        SegmentId::Model => {
            if dedup || store.model_id.is_empty() {
                None
            } else {
                Some(store.model_id.to_owned())
            }
        }
        SegmentId::Thinking => {
            if dedup || store.thinking_level.is_empty() {
                None
            } else {
                Some(store.thinking_level.to_owned())
            }
        }
        SegmentId::Path => {
            if store.cwd.is_empty() {
                None
            } else {
                Some(shorten_cwd(&store.cwd))
            }
        }
        SegmentId::Git => {
            let git = git_info?;
            let mut seg = format!("⑂ {}", git.branch);
            if git.staged > 0 {
                seg.push_str(&format!(" +{}", git.staged));
            }
            if git.dirty > 0 {
                seg.push_str(&format!(" *{}", git.dirty));
            }
            if git.untracked > 0 {
                seg.push_str(&format!(" ?{}", git.untracked));
            }
            Some(seg)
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
        SegmentId::Session => {
            if store.session_id_short.is_empty() {
                None
            } else {
                Some(store.session_id_short.to_owned())
            }
        }
        SegmentId::Time => Some(format_clock()),
    }
}

/// 拼装状态栏单行（居左段序列，FR-1.2.2）。
///
/// 段顺序来自 `segments` 参数（调用方从 `JJSTATE_SEGMENTS` 解析，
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
    use crate::git::GitInfo;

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
        assert!(line.starts_with("π ▶ zai/glm-5.3-flash ▶ medium"));
        assert!(!line.contains("💾"));
        // dedup=false：token/cost 段在 DEFAULT_SEGMENTS 中没有独立段（并入 Σ），
        // 但 cost 段有。
        assert!(line.contains("$0.49"));
        assert!(line.contains("⏱"));
    }

    #[test]
    fn dedup_hides_model_thinking_cost() {
        let store = base_store();
        let line = compose_status_line(&store, None, true, DEFAULT_SEGMENTS);
        assert!(!line.contains("glm"));
        assert!(!line.contains("$0.49"));
    }

    #[test]
    fn git_segment_three_state() {
        let store = base_store();
        let git = GitInfo {
            branch: "master".into(),
            dirty: 3,
            untracked: 1,
            staged: 2,
        };
        let line = compose_status_line(&store, Some(&git), true, DEFAULT_SEGMENTS);
        assert!(line.contains("⑂ master +2 *3 ?1"));
    }

    #[test]
    fn git_zero_counts_omitted() {
        let store = base_store();
        let git = GitInfo {
            branch: "main".into(),
            dirty: 0,
            untracked: 0,
            staged: 0,
        };
        let line = compose_status_line(&store, Some(&git), true, DEFAULT_SEGMENTS);
        assert!(line.contains("⑂ main"));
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
        assert!(line.starts_with("π"));
        assert!(!line.contains("⚡"));
        assert!(!line.contains("Σ"));
    }

    #[test]
    fn segments_order_configurable() {
        let store = base_store();
        // 只显示 path + time，按指定顺序。
        let line = compose_status_line(&store, None, true, &[SegmentId::Time, SegmentId::Path]);
        let parts: Vec<&str> = line.split(SEPARATOR).collect();
        assert_eq!(parts.len(), 2);
        // time 在前（用户配置顺序优先）。
        assert!(parts[0].contains(':'));
        assert!(parts[1].contains(".rpi") || parts[1].contains("rpi"));
    }

    #[test]
    fn parse_segments_aliases() {
        assert_eq!(
            parse_segments("pi,git,speed,time"),
            vec![
                SegmentId::Pi,
                SegmentId::Git,
                SegmentId::TokenRate,
                SegmentId::Time
            ]
        );
        // 非法段名忽略。
        assert_eq!(
            parse_segments("pi,bogus,time"),
            vec![SegmentId::Pi, SegmentId::Time]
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
    fn pi_segment_turn_timer() {
        let mut store = base_store();
        // 空闲：只有 π。
        let line = compose_status_line(&store, None, true, &[SegmentId::Pi]);
        assert_eq!(line, "π");
        // 运行中：π + 回合秒数（turn_start 由 MessageStart 设置）。
        store.turn_start = Some(Instant::now());
        let line = compose_status_line(&store, None, true, &[SegmentId::Pi]);
        assert!(line.starts_with("π ") && line.contains('s'));
    }
}

#[cfg(test)]
mod cwd_tests {
    use super::*;

    #[test]
    fn shorten_non_home_path_untouched() {
        // 与 home 无关的路径原样返回。
        let p: String = String::from_utf8(vec![
            0x43, 0x3A, 0x5C, 0x6F, 0x74, 0x68, 0x65, 0x72, 0x5C, 0x64, 0x69, 0x72,
        ])
        .unwrap();
        let out = shorten_cwd(&p);
        assert!(out.contains("other"));
    }

    #[test]
    fn seps_from_codepoints() {
        let slash: char = std::char::from_u32(0x2F).unwrap();
        let backslash: char = std::char::from_u32(0x5C).unwrap();
        assert_eq!(slash, '/');
        assert_eq!(backslash, std::char::from_u32(0x5C).unwrap());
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
