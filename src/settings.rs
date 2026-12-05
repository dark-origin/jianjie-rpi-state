//! 从 RPI `settings.json` 的 `jianjieRpiState` 命名空间读取扩展配置。
//!
//! 全局配置来自 `~/.rpi/agent/settings.json`（或 RPI 的
//! `RPI_CODING_AGENT_DIR`）；项目 `.rpi/settings.json` 对应字段覆盖全局值。
//! 缺少的字段回退到代码默认值，发布配置会显式写出完整默认项。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// 默认摘要提示词模板；支持 `{{history}}`、`{{prompt}}` 占位符。
pub const DEFAULT_BRIEF_PROMPT: &str = "<Role>需求摘要助手</Role>\n\n<Profile>\n- 职责：结合历史对话与最新输入，生成需求摘要。\n</Profile>\n\n<Goal>\n输出一段需求摘要。摘要反映用户结合上下文后的真实诉求。\n</Goal>\n\n<Constraints>\n- 以最新输入为核心，结合历史补全背景与指代。\n- 只描述需求，不解答，不给方案或步骤。\n- 纯文本，用户视角陈述句，不分点，不加标题。\n- 不超过150字。\n</Constraints>\n\n<Workflow>\n1. 提取最新输入的核心诉求。\n2. 结合历史补全背景与指代。\n3. 输出摘要。\n</Workflow>\n\n<Input>\n<Histories>\n{{history}}\n</Histories>\n<Prompt>\n{{prompt}}\n</Prompt>\n</Input>";

/// 默认 enhance 提示词模板；支持 `{{history}}`、`{{draft}}` 占位符。
pub const DEFAULT_ENHANCE_PROMPT: &str = "<Role>提示词优化助手</Role>\n\n<Task>把用户的简单需求增强为结构化提示词。保留原始意图，补全模糊信息。不给出解决方案，不执行任务。</Task>\n\n<Workflow>\n从历史对话提取仍然生效的约束、术语与既有结论；\n补全缺失的任务目标、输出要求与任务约束；\n删除冗余、矛盾与无关内容；\n不确定或缺失的信息写【待补充】，不编造。\n</Workflow>\n\n<OutputFormat>\n用 Markdown 输出，包含四个二级标题，顺序固定，不输出其他章节：\n## 任务目标\n## 输出要求\n## 任务约束\n## 注意事项\n</OutputFormat>\n\n<Histories>\n{{history}}\n</Histories>\n\n<Draft>\n{{draft}}\n</Draft>\n\n只输出 Markdown 正文，四个标题必须齐全且顺序不变。";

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
    /// 摘要审计日志开关（默认 true）。
    pub brief_log_enabled: bool,
    /// 摘要审计日志保留的对数（默认 5）。
    pub brief_log_keep_pairs: usize,
    /// 提示词增强（FR-3）启用。
    pub enhance_enabled: bool,
    /// enhance 结合的历史轮数（默认 5）。
    pub enhance_rounds: usize,
    /// enhance 触发键（默认 f2）。
    pub enhance_key: String,
    /// enhance HTTP provider id（models.json，默认 magpie）。
    pub enhance_provider: String,
    /// enhance HTTP model id（models.json，默认 group/free）。
    pub enhance_model: String,
    /// enhance 输出 token 上限（默认 8192）。
    pub enhance_max_tokens: u64,
    /// 可配置 enhance 提示词模板；占位符见 [`DEFAULT_ENHANCE_PROMPT`]。
    pub enhance_prompt: String,
    /// enhance 审计日志开关（默认 true）。
    pub enhance_log_enabled: bool,
    /// enhance 审计日志保留的对数（默认 5）。
    pub enhance_log_keep_pairs: usize,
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
            persist_history: true,
            brief_provider: "magpie".into(),
            brief_model: "group/free".into(),
            brief_timeout_secs: 30,
            brief_max_tokens: 8192,
            brief_max_chars: 150,
            brief_prompt: DEFAULT_BRIEF_PROMPT.to_owned(),
            brief_log_enabled: true,
            brief_log_keep_pairs: 5,
            enhance_enabled: true,
            enhance_rounds: 5,
            enhance_key: "f2".into(),
            enhance_provider: "magpie".into(),
            enhance_model: "group/free".into(),
            enhance_max_tokens: 8192,
            enhance_prompt: DEFAULT_ENHANCE_PROMPT.to_owned(),
            enhance_log_enabled: true,
            enhance_log_keep_pairs: 5,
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
            s.persist_history = bool_of(b, "persistHistory", s.persist_history);
            s.brief_provider = str_of(b, "provider", &s.brief_provider);
            s.brief_model = str_of(b, "model", &s.brief_model);
            s.brief_timeout_secs = num_of(b, "timeoutSecs", s.brief_timeout_secs).clamp(5, 180);
            s.brief_max_tokens = num_of(b, "maxTokens", s.brief_max_tokens).clamp(256, 32_768);
            s.brief_max_chars =
                num_of(b, "maxChars", s.brief_max_chars as u64).clamp(1, 2_000) as usize;
            s.brief_prompt = str_of(b, "prompt", &s.brief_prompt);
            if let Some(log) = b.get("log").and_then(|x| x.as_object()) {
                s.brief_log_enabled = bool_of(log, "enabled", s.brief_log_enabled);
                s.brief_log_keep_pairs =
                    num_of(log, "keepPairs", s.brief_log_keep_pairs as u64).clamp(1, 1000) as usize;
            }
        }
        if let Some(e) = v.get("enhance").and_then(|x| x.as_object()) {
            s.enhance_enabled = bool_of(e, "enabled", s.enhance_enabled);
            s.enhance_rounds = num_of(e, "rounds", s.enhance_rounds as u64) as usize;
            s.enhance_key = str_of(e, "key", &s.enhance_key);
            s.enhance_provider = str_of(e, "provider", &s.enhance_provider);
            s.enhance_model = str_of(e, "model", &s.enhance_model);
            s.enhance_max_tokens = num_of(e, "maxTokens", s.enhance_max_tokens).clamp(256, 32_768);
            s.enhance_prompt = str_of(e, "prompt", &s.enhance_prompt);
            if let Some(log) = e.get("log").and_then(|x| x.as_object()) {
                s.enhance_log_enabled = bool_of(log, "enabled", s.enhance_log_enabled);
                s.enhance_log_keep_pairs = num_of(log, "keepPairs", s.enhance_log_keep_pairs as u64)
                    .clamp(1, 1000) as usize;
            }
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
        assert!(s.persist_history == d.persist_history);
        assert_eq!(s.brief_provider, d.brief_provider);
        assert_eq!(s.brief_model, d.brief_model);
        assert_eq!(s.brief_timeout_secs, d.brief_timeout_secs);
        assert_eq!(s.brief_max_tokens, d.brief_max_tokens);
        assert_eq!(s.brief_max_chars, d.brief_max_chars);
        assert_eq!(s.brief_prompt, d.brief_prompt);
        assert!(s.brief_log_enabled == d.brief_log_enabled);
        assert_eq!(s.brief_log_keep_pairs, d.brief_log_keep_pairs);
        assert!(s.enhance_enabled == d.enhance_enabled);
        assert_eq!(s.enhance_rounds, d.enhance_rounds);
        assert_eq!(s.enhance_key, d.enhance_key);
        assert_eq!(s.enhance_provider, d.enhance_provider);
        assert_eq!(s.enhance_model, d.enhance_model);
        assert_eq!(s.enhance_max_tokens, d.enhance_max_tokens);
        assert_eq!(s.enhance_prompt, d.enhance_prompt);
        assert!(s.enhance_log_enabled == d.enhance_log_enabled);
        assert_eq!(s.enhance_log_keep_pairs, d.enhance_log_keep_pairs);
        assert_eq!(s.llm_timeout_secs, d.llm_timeout_secs);
    }

    #[test]
    fn log_config_is_parseable_and_bounded() {
        let v = serde_json::json!({
            "brief": {"log": {"enabled": false, "keepPairs": 900}},
            "enhance": {"log": {"enabled": false, "keepPairs": 0}}
        });
        let s = Settings::from_json(&v);
        assert!(!s.brief_log_enabled);
        assert_eq!(s.brief_log_keep_pairs, 900);
        assert!(!s.enhance_log_enabled);
        assert_eq!(s.enhance_log_keep_pairs, 1);
    }

    #[test]
    fn enhance_prompt_is_configurable() {
        let s = Settings::from_json(&serde_json::json!({
            "enhance": {"prompt": "自定义 {{history}} / {{draft}}"}
        }));
        assert_eq!(s.enhance_prompt, "自定义 {{history}} / {{draft}}");
    }
}

/// 注册上下文：设置（JSON 配置）+ 运行标志 + 共享状态文本。
pub struct ExtensionContext {
    /// 不可变配置。
    pub settings: Settings,
    /// 状态栏当前文本。
    pub status_text: Mutex<String>,
    /// 摘要当前文本（brief.rs 写出；摘要常驻，仅被新摘要覆盖）。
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
