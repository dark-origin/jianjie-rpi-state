//! 扩展 JSON 配置文件读取。
//!
//! 配置文件路径（注册期确定，不存在时用内置默认值）：
//! 1. 扩展 DLL 同目录的 `jianjie-rpi-state.json`；
//! 2. `~/.rpi/agent/jianjie-rpi-state.json`。
//!
//! 文件示例：
//! ```json
//! {
//!   "status": { "enabled": true, "segments": "git,context,tokenrate,time" },
//!   "brief": { "enabled": true, "rounds": 3, "clearMs": 60000 },
//!   "enhance": { "enabled": true, "rounds": 4, "key": "f2" },
//!   "llm": { "timeoutSecs": 120 }
//! }
//! ```

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// 各功能独立开关与参数（原 Settings，全部来自 JSON 配置）。
#[derive(Debug, Clone)]
pub struct Settings {
    /// 状态栏（FR-1）启用。
    pub status_enabled: bool,
    /// 状态栏段顺序（逗号分隔段名；空 = 默认序列）。
    pub segments: String,
    /// 任务摘要（FR-2）启用。
    pub brief_enabled: bool,
    /// brief 结合的历史轮数（FR-2.2.1，默认 3）。
    pub brief_rounds: usize,
    /// 摘要自动清除毫秒数（FR-2.3.2，默认 60_000）。
    pub brief_clear_ms: u64,
    /// 摘要 HTTP provider id（models.json，默认 magpie）。
    pub brief_provider: String,
    /// 摘要 HTTP model id（models.json，默认 group/free）。
    pub brief_model: String,
    /// 摘要 HTTP 请求超时秒数（默认 30）。
    pub brief_timeout_secs: u64,
    /// 提示词增强（FR-3）启用。
    pub enhance_enabled: bool,
    /// enhance 结合的历史轮数（FR-3.2.2，默认 4）。
    pub enhance_rounds: usize,
    /// enhance 触发键（默认 f2）。
    pub enhance_key: String,
    /// 模型调用超时秒数（FR-2.2.1，默认 120）。
    pub llm_timeout_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            status_enabled: true,
            segments: String::new(),
            brief_enabled: true,
            brief_rounds: 3,
            brief_clear_ms: 60_000,
            brief_provider: "magpie".into(),
            brief_model: "group/free".into(),
            brief_timeout_secs: 30,
            enhance_enabled: true,
            enhance_rounds: 4,
            enhance_key: "f2".into(),
            llm_timeout_secs: 120,
        }
    }
}

impl Settings {
    /// 从 JSON 值合并（缺字段保持默认）。
    fn from_json(v: &serde_json::Value) -> Self {
        let mut s = Self::default();
        let bool_of = |obj: &serde_json::Map<String, serde_json::Value>, key: &str, d: bool| {
            obj.get(key).and_then(|x| x.as_bool()).unwrap_or(d)
        };
        let num_of = |obj: &serde_json::Map<String, serde_json::Value>, key: &str, d: u64| {
            obj.get(key).and_then(|x| x.as_u64()).unwrap_or(d)
        };
        let str_of = |obj: &serde_json::Map<String, serde_json::Value>, key: &str, d: &str| {
            obj.get(key)
                .and_then(|x| x.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| d.to_owned())
        };
        if let Some(st) = v.get("status").and_then(|x| x.as_object()) {
            s.status_enabled = bool_of(st, "enabled", s.status_enabled);
            s.segments = str_of(st, "segments", &s.segments);
        }
        if let Some(b) = v.get("brief").and_then(|x| x.as_object()) {
            s.brief_enabled = bool_of(b, "enabled", s.brief_enabled);
            s.brief_rounds = num_of(b, "rounds", s.brief_rounds as u64) as usize;
            s.brief_clear_ms = num_of(b, "clearMs", s.brief_clear_ms);
            s.brief_provider = str_of(b, "provider", &s.brief_provider);
            s.brief_model = str_of(b, "model", &s.brief_model);
            s.brief_timeout_secs = num_of(b, "timeoutSecs", s.brief_timeout_secs).clamp(5, 180);
        }
        if let Some(e) = v.get("enhance").and_then(|x| x.as_object()) {
            s.enhance_enabled = bool_of(e, "enabled", s.enhance_enabled);
            s.enhance_rounds = num_of(e, "rounds", s.enhance_rounds as u64) as usize;
            s.enhance_key = str_of(e, "key", &s.enhance_key);
        }
        if let Some(l) = v.get("llm").and_then(|x| x.as_object()) {
            s.llm_timeout_secs = num_of(l, "timeoutSecs", s.llm_timeout_secs);
        }
        s
    }
}

/// 候选配置文件路径（按优先级）。
fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // 1. 扩展 DLL 同目录（注册期 cwd 不可靠，用 exe/宿主目录兜底不现实；
    //    改用显式环境感知：宿主进程目录通常即扩展加载来源）。
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("jianjie-rpi-state.json"));
        }
    }
    // 2. 用户 agent 目录。
    if let Some(home) = home_dir() {
        paths.push(
            home.join(".rpi")
                .join("agent")
                .join("jianjie-rpi-state.json"),
        );
    }
    paths
}

/// home 目录（Windows USERPROFILE / Unix HOME）。
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 加载配置：首个存在的候选文件；不存在/解析失败用默认值。
pub fn load() -> Settings {
    for path in candidate_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(v) => return Settings::from_json(&v),
                Err(_) => continue, // 坏文件跳过，尝试下一个候选。
            }
        }
    }
    Settings::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_merge_fills_defaults() {
        let v = serde_json::json!({
            "brief": {"enabled": false, "rounds": 5},
            "enhance": {"key": "f3"}
        });
        let s = Settings::from_json(&v);
        assert!(!s.brief_enabled);
        assert_eq!(s.brief_rounds, 5);
        assert_eq!(s.enhance_key, "f3");
        // 未提及字段保持默认。
        assert!(s.status_enabled);
        assert_eq!(s.llm_timeout_secs, 120);
    }

    #[test]
    fn empty_object_is_all_defaults() {
        let s = Settings::from_json(&serde_json::json!({}));
        let d = Settings::default();
        assert!(s.status_enabled == d.status_enabled);
        assert_eq!(s.segments, d.segments);
        assert!(s.brief_enabled == d.brief_enabled);
        assert_eq!(s.brief_rounds, d.brief_rounds);
        assert_eq!(s.brief_clear_ms, d.brief_clear_ms);
        assert_eq!(s.brief_provider, d.brief_provider);
        assert_eq!(s.brief_model, d.brief_model);
        assert_eq!(s.brief_timeout_secs, d.brief_timeout_secs);
        assert!(s.enhance_enabled == d.enhance_enabled);
        assert_eq!(s.enhance_rounds, d.enhance_rounds);
        assert_eq!(s.enhance_key, d.enhance_key);
        assert_eq!(s.llm_timeout_secs, d.llm_timeout_secs);
    }
}

/// 注册上下文：设置（JSON 配置）+ 运行标志 + 共享状态文本。
pub struct ExtensionContext {
    /// 不可变配置。
    pub settings: Settings,
    /// 状态栏当前文本。
    pub status_text: Mutex<String>,
    /// 摘要当前文本（brief.rs 写出，brief_until 过期后定时线程恢复）。
    pub brief_text: Mutex<String>,
    /// 面板能力可用（遗留标志，恒 false：SetStatus 通道）。
    pub panel_available: AtomicBool,
}

impl Default for ExtensionContext {
    fn default() -> Self {
        Self {
            settings: load(),
            status_text: Mutex::new(String::new()),
            brief_text: Mutex::new(String::new()),
            panel_available: AtomicBool::new(false),
        }
    }
}
