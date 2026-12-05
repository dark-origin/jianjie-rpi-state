//! 从 RPI `settings.json` 的 `jianjieRpiState` 命名空间读取扩展配置。
//!
//! 全局配置来自 `~/.rpi/agent/settings.json`（或 RPI 的
//! `RPI_CODING_AGENT_DIR`）；项目 `.rpi/settings.json` 对应字段覆盖全局值。
//! 缺少的字段回退到代码默认值，发布配置会显式写出完整默认项。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// 默认摘要提示词模板；支持 `{{history}}`、`{{prompt}}` 占位符。
pub const DEFAULT_BRIEF_PROMPT: &str = "Role: 需求澄清助手\n\n输入：<历史>（此前数轮对话）与 <本次输入>（用户最新一次输入）。\n任务：把最新输入改写成一段清晰、完整的需求描述，用于提醒用户刚才提出的是什么需求。\n\nConstraints:\n- 以最新输入为核心，补充历史中的相关背景与既有约束。\n- 补全模糊指代，明确目标与范围。\n- 不解答需求，不给出方案或步骤。\n- 不寒暄，不复述提示词，不使用标题、列表或代码块。\n- 信息缺失时写【待补充】，不编造。\n- 只输出一段纯文本，使用用户视角的陈述句。\n\n<历史>\n{{history}}\n</历史>\n\n<本次输入>\n{{prompt}}\n</本次输入>";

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
    /// reload/重启后是否从缓存文件恢复摘要历史（默认 true）。
    pub persist_history: bool,
    /// 摘要 HTTP provider id（models.json，默认 magpie）。
    pub brief_provider: String,
    /// 摘要 HTTP model id（models.json，默认 group/free）。
    pub brief_model: String,
    /// 摘要 HTTP 请求超时秒数（默认 30）。
    pub brief_timeout_secs: u64,
    /// 摘要输出 token 上限（默认 8192，允许在 JSON 中调整）。
    pub brief_max_tokens: u64,
    /// 摘要最终显示字符数上限（默认 150）。
    pub brief_max_chars: usize,
    /// 可配置摘要提示词模板；占位符见 [`DEFAULT_BRIEF_PROMPT`]。
    pub brief_prompt: String,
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
            persist_history: true,
            brief_provider: "magpie".into(),
            brief_model: "group/free".into(),
            brief_timeout_secs: 30,
            brief_max_tokens: 8192,
            brief_max_chars: 150,
            brief_prompt: DEFAULT_BRIEF_PROMPT.to_owned(),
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
            s.persist_history = bool_of(b, "persistHistory", s.persist_history);
            s.brief_provider = str_of(b, "provider", &s.brief_provider);
            s.brief_model = str_of(b, "model", &s.brief_model);
            s.brief_timeout_secs = num_of(b, "timeoutSecs", s.brief_timeout_secs).clamp(5, 180);
            s.brief_max_tokens = num_of(b, "maxTokens", s.brief_max_tokens).clamp(256, 32_768);
            s.brief_max_chars =
                num_of(b, "maxChars", s.brief_max_chars as u64).clamp(1, 2_000) as usize;
            s.brief_prompt = str_of(b, "prompt", &s.brief_prompt);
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

const EXTENSION_SETTINGS_KEY: &str = "jianjieRpiState";

/// 读取 RPI agent 目录；环境覆盖沿用 RPI 自己的标准变量。
fn agent_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Some(path);
        }
        return None;
    }
    home_dir().map(|home| home.join(".rpi").join("agent"))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn extension_section(path: &PathBuf) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&strip_line_comments(&text)).ok()?;
    value.get(EXTENSION_SETTINGS_KEY)?.as_object()?;
    value.get(EXTENSION_SETTINGS_KEY).cloned()
}

/// 合并扩展设置命名空间：项目 section 中出现的字段覆盖全局同名字段。
fn merge_sections(base: &mut serde_json::Value, overlay: serde_json::Value) {
    let (Some(base), Some(overlay)) = (base.as_object_mut(), overlay.as_object()) else {
        *base = overlay;
        return;
    };
    for (section_name, overlay_section) in overlay {
        let Some(overlay_fields) = overlay_section.as_object() else {
            base.insert(section_name.clone(), overlay_section.clone());
            continue;
        };
        let section = base
            .entry(section_name.clone())
            .or_insert_with(|| serde_json::json!({}));
        if let Some(fields) = section.as_object_mut() {
            for (key, value) in overlay_fields {
                fields.insert(key.clone(), value.clone());
            }
        } else {
            *section = overlay_section.clone();
        }
    }
}

/// 支持 RPI settings.json 的 `//` 行注释，并避开字符串中的 URL 斜线。
fn strip_line_comments(text: &str) -> String {
    text.lines()
        .map(|line| {
            let mut in_string = false;
            let mut escaped = false;
            let chars: Vec<char> = line.chars().collect();
            for index in 0..chars.len() {
                let ch = chars[index];
                if escaped {
                    escaped = false;
                } else if ch == '\\' && in_string {
                    escaped = true;
                } else if ch == '"' {
                    in_string = !in_string;
                } else if ch == '/' && !in_string && chars.get(index + 1) == Some(&'/') {
                    return chars[..index].iter().collect::<String>();
                }
            }
            line.to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 加载全局 settings.json，再让项目 `.rpi/settings.json` 同名字段覆盖。
pub fn load() -> Settings {
    let Some(agent_dir) = agent_dir() else {
        return Settings::default();
    };
    let mut extension_settings = serde_json::json!({});
    if let Some(global) = extension_section(&agent_dir.join("settings.json")) {
        merge_sections(&mut extension_settings, global);
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(project) = extension_section(&cwd.join(".rpi").join("settings.json")) {
            merge_sections(&mut extension_settings, project);
        }
    }
    Settings::from_json(&extension_settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_merge_fills_defaults() {
        let v = serde_json::json!({
            "brief": {"enabled": false, "rounds": 5, "prompt": "自定义 {{history}} / {{prompt}}"},
            "enhance": {"key": "f3"}
        });
        let s = Settings::from_json(&v);
        assert!(!s.brief_enabled);
        assert_eq!(s.brief_rounds, 5);
        assert_eq!(s.brief_prompt, "自定义 {{history}} / {{prompt}}");
        assert_eq!(s.enhance_key, "f3");
        // 未提及字段保持默认。
        assert!(s.status_enabled);
        assert_eq!(s.llm_timeout_secs, 120);
    }

    #[test]
    fn brief_max_chars_is_configurable_and_bounded() {
        let normal = Settings::from_json(&serde_json::json!({
            "brief": {"maxChars": 240}
        }));
        assert_eq!(normal.brief_max_chars, 240);
        let too_large = Settings::from_json(&serde_json::json!({
            "brief": {"maxChars": 5000}
        }));
        assert_eq!(too_large.brief_max_chars, 2000);
        let zero = Settings::from_json(&serde_json::json!({
            "brief": {"maxChars": 0}
        }));
        assert_eq!(zero.brief_max_chars, 1);
    }

    #[test]
    fn project_extension_settings_override_only_matching_global_fields() {
        let mut global = serde_json::json!({
            "status": {"enabled": true, "segments": "git,time"},
            "brief": {"enabled": true, "rounds": 3, "model": "group/free"}
        });
        let project = serde_json::json!({
            "brief": {"rounds": 5}
        });
        merge_sections(&mut global, project);
        let settings = Settings::from_json(&global);
        assert_eq!(settings.brief_rounds, 5);
        assert_eq!(settings.brief_model, "group/free");
        assert!(settings.brief_enabled);
        assert_eq!(settings.segments, "git,time");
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
        assert!(s.persist_history == d.persist_history);
        assert_eq!(s.brief_provider, d.brief_provider);
        assert_eq!(s.brief_model, d.brief_model);
        assert_eq!(s.brief_timeout_secs, d.brief_timeout_secs);
        assert_eq!(s.brief_max_tokens, d.brief_max_tokens);
        assert_eq!(s.brief_max_chars, d.brief_max_chars);
        assert_eq!(s.brief_prompt, d.brief_prompt);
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
