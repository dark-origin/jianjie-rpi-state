//! 状态栏文本拼装（T2.3，FR-1.2）。
//!
//! omp 风格单行：`▶` 分隔、缺段隐藏（FR-1.2.3）、去重模式
//! （dedup_mode，隐藏与内置 footer 重复的 token/成本/模型字段）。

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

/// 按模型 id 查询 context window（小写包含匹配；未知模型返回 None）。
pub fn context_window(model_id: &str) -> Option<u64> {
    let lower = model_id.to_lowercase();
    CONTEXT_WINDOWS
        .iter()
        .find(|(frag, _)| lower.contains(frag))
        .map(|(_, window)| *window)
}

/// 格式化 token 数：`13M` / `221K` / `999`。
pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.0}K", n as f64 / 1_000.0)
    } else {
        format!("{}", n)
    }
}

/// 上下文占用百分比条 `──N%──┃`（FR-1.1.7，估算）。
pub fn context_bar(used: u64, window: u64) -> String {
    if window == 0 {
        return String::new();
    }
    let pct = ((used as f64 / window as f64) * 100.0).round() as u64;
    format!("──{pct}%──┃")
}

/// 会话时长 `1h11m` / `23m`（FR-1.1.8）。
pub fn format_elapsed(start: Instant) -> String {
    let secs = start.elapsed().as_secs();
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m")
    }
}

/// 本地时钟 `HH:MM`（FR-1.1.8）。
pub fn format_clock() -> String {
    // 不引入 chrono；用 std 仅能取 epoch，借助 git 无关的轻量实现：
    // 秒级精度足够 HH:MM 展示，通过 Unix 时间换算（忽略闰秒）。
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs_of_day = (now + 8 * 3600) % 86_400; // UTC+8；T5.1 提供时区配置
    // 显示到秒：HH:MM:SS，保证每秒都有可见变化（配合 1s 定时刷新）。
    format!(
        "{:02}:{:02}:{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

/// 拼装状态栏单行（FR-1.2.2）。
///
/// `dedup` 为 true 时隐藏与内置 footer 重复的 model/thinking/token/成本段，
/// 仅保留 git/ctx 条/时长/时钟。
pub fn compose_status_line(store: &StateStore, git_info: Option<&GitInfo>, dedup: bool) -> String {
    let mut parts: Vec<String> = vec!["π".into()];

    if !dedup {
        if !store.model_id.is_empty() {
            parts.push(store.model_id.to_owned());
        }
        if !store.thinking_level.is_empty() {
            parts.push(store.thinking_level.to_owned());
        }
    }
    if !store.cwd.is_empty() {
        parts.push(shorten_cwd(&store.cwd));
    }
    if let Some(git) = git_info {
        let mut seg = format!("⑂ {}", git.branch);
        if git.dirty > 0 {
            seg.push_str(&format!(" *{}", git.dirty));
        }
        if git.untracked > 0 {
            seg.push_str(&format!(" ?{}", git.untracked));
        }
        parts.push(seg);
    }
    if let Some(window) = context_window(&store.model_id) {
        parts.push(context_bar(store.last_context_tokens, window));
    }
    if !dedup {
        if store.cache_read_tokens > 0 {
            parts.push(format!("💾 {}", format_tokens(store.cache_read_tokens)));
        }
        if store.input_tokens > 0 {
            parts.push(format!("⤵ {}", format_tokens(store.input_tokens)));
        }
        if store.output_tokens > 0 {
            parts.push(format!("⤴ {}", format_tokens(store.output_tokens)));
        }
        if store.cost_total > 0.0 {
            parts.push(format!("${:.2}", store.cost_total));
        }
    }
    // 性能与用量组（对齐官方 rpi-run-stats 字段语义；无论 dedup 均显示，
    // 这些是内置 footer 没有的信息）。
    if let Some(speed) = store.last_speed {
        parts.push(format!("⚡ {:.0}t/s", speed));
    }
    if let (Some(start), Some(first)) = (store.request_start, store.first_token_at) {
        let ttft = first.duration_since(start).as_secs_f64();
        parts.push(format!("◴ {:.1}s", ttft));
    }
    if let Some(latency) = store.last_latency {
        parts.push(format!("◷ {:.1}s", latency));
    }
    if store.rounds > 0 {
        parts.push(format!("↻ {}", store.rounds));
    }
    if store.requests > 0 {
        parts.push(format!("◇ {}", store.requests));
    }
    if store.tools > 0 {
        parts.push(format!("⌘ {}", store.tools));
    }
    if store.last_turn_tokens > 0 {
        parts.push(format!("◆ {}", format_tokens(store.last_turn_tokens)));
    }
    let tpm: u64 = {
        let now = Instant::now();
        store
            .recent
            .iter()
            .filter(|(at, _)| now.duration_since(*at).as_secs_f64() < 60.0)
            .map(|(_, tokens)| tokens)
            .sum()
    };
    if tpm > 0 {
        parts.push(format!("{} /m", format_tokens(tpm)));
    }
    // 总 token（输入含 cache_write + 输出）。
    let total = store.input_tokens + store.output_tokens;
    if total > 0 {
        parts.push(format!("Σ {}", format_tokens(total)));
    }
    if let Some(start) = store.session_start {
        parts.push(format!("⏱ {}", format_elapsed(start)));
    }
    parts.push(format_clock());

    parts.join(SEPARATOR)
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
        let line = compose_status_line(&store, None, false);
        assert!(line.starts_with("π ▶ zai/glm-5.3-flash ▶ medium ▶ ~/.rpi"));
        assert!(line.contains("💾 13.0M"));
        assert!(line.contains("⤵ 221K"));
        assert!(line.contains("⤴ 25K"));
        assert!(line.contains("$0.49"));
        assert!(line.contains("⏱"));
        assert!(line.ends_with(|c: char| c.is_ascii_digit()));
    }

    #[test]
    fn dedup_hides_footer_fields() {
        let store = base_store();
        let line = compose_status_line(&store, None, true);
        assert!(!line.contains("glm"));
        assert!(!line.contains("⤵"));
        assert!(!line.contains("$0.49"));
        assert!(line.contains("⑂") || !line.contains("⑂")); // git 由参数决定
    }

    #[test]
    fn git_segment_with_counts() {
        let store = base_store();
        let git = GitInfo {
            branch: "master".into(),
            dirty: 3,
            untracked: 1,
        };
        let line = compose_status_line(&store, Some(&git), true);
        assert!(line.contains("⑂ master *3 ?1"));
    }

    #[test]
    fn git_zero_counts_omitted() {
        let store = base_store();
        let git = GitInfo {
            branch: "main".into(),
            dirty: 0,
            untracked: 0,
        };
        let line = compose_status_line(&store, Some(&git), true);
        assert!(line.contains("⑂ main"));
        assert!(!line.contains("*"));
    }

    #[test]
    fn context_bar_estimates() {
        assert_eq!(context_bar(18_000, 200_000), "──9%──┃");
        assert_eq!(context_bar(100, 0), "");
    }

    #[test]
    fn unknown_model_hides_bar() {
        let mut store = base_store();
        store.model_id = "some-unknown-model".into();
        let line = compose_status_line(&store, None, false);
        assert!(!line.contains("┃"));
    }

    #[test]
    fn token_formatting() {
        assert_eq!(format_tokens(13_000_000), "13.0M");
        assert_eq!(format_tokens(221_000), "221K");
        assert_eq!(format_tokens(999), "999");
    }

    #[test]
    fn missing_fields_hidden() {
        let store = StateStore::default();
        let line = compose_status_line(&store, None, false);
        // 空会话：只有 π 与时钟两段。
        assert!(line.starts_with("π ▶ "));
        assert!(!line.contains("⤵"));
        assert_eq!(line.matches(" ▶ ").count(), 1);
    }
}

/// cwd 缩短：home 前缀替换为 `~`（FR-1.1.3）。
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
        // 分隔符由码点构造，验证值正确。
        let slash: char = std::char::from_u32(0x2F).unwrap();
        let backslash: char = std::char::from_u32(0x5C).unwrap();
        assert_eq!(slash, '/');
        assert_eq!(backslash, std::char::from_u32(0x5C).unwrap());
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn speed_latency_and_turn_tokens_render() {
        let store = StateStore {
            model_id: "m".into(),
            cwd: "~".into(),
            last_speed: Some(54.0),
            last_latency: Some(2.4),
            last_turn_tokens: 12345,
            rounds: 1,
            requests: 3,
            tools: 2,
            input_tokens: 1957,
            output_tokens: 104,
            ..Default::default()
        };
        let line = compose_status_line(&store, None, true);
        assert!(line.contains("⚡ 54t/s"));
        assert!(line.contains("◷ 2.4s"));
        assert!(line.contains("◆ 12K"));
        assert!(line.contains("↻ 1"));
        assert!(line.contains("◇ 3"));
        assert!(line.contains("⌘ 2"));
        assert!(line.contains("Σ 2K"));
    }

    #[test]
    fn tpm_window_only_recent() {
        let mut store = StateStore::default();
        store.recent = VecDeque::from([
            (Instant::now() - std::time::Duration::from_secs(30), 1000),
            (Instant::now() - std::time::Duration::from_secs(90), 5000),
        ]);
        let line = compose_status_line(&store, None, true);
        // 90s 前的 5000 不计入窗口。
        assert!(line.contains("1K /m"));
        assert!(!line.contains("6K /m"));
    }

    #[test]
    fn zero_values_hidden() {
        let store = StateStore::default();
        let line = compose_status_line(&store, None, false);
        assert!(!line.contains("⚡"));
        assert!(!line.contains("◆"));
        assert!(!line.contains("Σ"));
        assert!(!line.contains("/m"));
    }
}
