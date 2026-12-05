//! `#` 自动补全：RPI skills 与已启用 MCP 工具的候选 provider。
//!
//! 分层：
//! - 本文件：注册、宿主 FFI 回调、`#` token 解析、MCP 候选源；
//! - [`sources`]：skill 目录扫描候选源；
//! - [`fuzzy`]：乱序匹配与候选排序。

mod fuzzy;
mod sources;

use rpi_plugin_sdk::RuntimeActionId;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TOOL_CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_ITEMS: usize = 80;

/// 单条补全候选：插入草稿的 token、展示名与说明。
#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub(crate) token: String,
    pub(crate) label: String,
    pub(crate) description: String,
}

static TOOL_CACHE: Mutex<Option<(Instant, Vec<(String, String)>)>> = Mutex::new(None);
static SKILL_CACHE: Mutex<Option<(Instant, Vec<Candidate>)>> = Mutex::new(None);

/// 注册 `#` 补全 provider。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    crate::host::command::snapshot(api);
    // autocomplete 是可选扩展能力；老宿主没有 registrar 时跳过，不阻断插件其余功能。
    let _ = rpi_plugin_sdk::register_autocomplete_provider(api, autocomplete, api.user_data);
    Ok(())
}

rpi_plugin_sdk::string_handler! {
    fn autocomplete(query, out, data) {
        let Ok(value) = serde_json::from_str::<Value>(query) else {
            return 1;
        };
        let (Some(text), Some(cursor)) = (
            value.get("text").and_then(Value::as_str),
            value.get("cursor").and_then(Value::as_u64).map(|n| n as usize),
        ) else {
            return 1;
        };
        let Some(prefix) = hash_prefix(text, cursor) else {
            return 1;
        };
        let mut candidates = sources::discover_skills();
        candidates.extend(mcp_tools(data));
        let items: Vec<Value> = fuzzy::fuzzy_filter(&candidates, &prefix)
            .into_iter()
            .take(MAX_ITEMS)
            .map(|item| json!({
                "text": item.token,
                "label": item.label,
                "description": item.description,
                "insertSpace": false
            }))
            .collect();
        if items.is_empty() {
            return 1;
        }
        let _ = out.write(json!({"items": items}).to_string());
        0
    }
}

/// 返回光标当前 `#` token 的前缀；只在同一 token 内且未跨空白时触发。
fn hash_prefix(text: &str, cursor: usize) -> Option<String> {
    let before = text.get(..cursor)?;
    let line = before.rsplit('\n').next().unwrap_or(before);
    let start = line.rfind('#')?;
    let prefix = &line[start..];
    if prefix.chars().any(char::is_whitespace) {
        return None;
    }
    Some(prefix.to_owned())
}

/// 读取当前会话活动工具，仅保留 MCP 工具（`mcp__` 前缀）；短 TTL 防止逐键同步查询宿主。
fn mcp_tools(user_data: *mut std::ffi::c_void) -> Vec<Candidate> {
    if let Ok(cache) = TOOL_CACHE.lock() {
        if let Some((at, tools)) = cache.as_ref() {
            if at.elapsed() < TOOL_CACHE_TTL {
                return tool_candidates(tools);
            }
        }
    }
    let tools = crate::host::command::restore(user_data)
        .and_then(|api| {
            let (rc, body) = api.call(RuntimeActionId::GetActiveTools, "{}");
            if rc != 0 {
                return None;
            }
            let parsed: Value = serde_json::from_str(&body).ok()?;
            let values = parsed.get("tools")?.as_array()?;
            Some(
                values
                    .iter()
                    .filter_map(|value| {
                        if let Some(name) = value.as_str() {
                            Some((name.to_owned(), String::new()))
                        } else {
                            let name = value.get("name")?.as_str()?.to_owned();
                            let description = value
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            Some((name, description))
                        }
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();
    if let Ok(mut cache) = TOOL_CACHE.lock() {
        *cache = Some((Instant::now(), tools.clone()));
    }
    tool_candidates(&tools)
}

fn tool_candidates(tools: &[(String, String)]) -> Vec<Candidate> {
    tools
        .iter()
        .filter(|(name, _)| name.starts_with("mcp__"))
        .map(|(name, description)| {
            let short_name = name.trim_start_matches("mcp__");
            Candidate {
                token: format!("#mcp:{short_name}"),
                label: format!("#mcp:{short_name}"),
                description: if description.is_empty() {
                    "当前会话已启用的 MCP 工具".into()
                } else {
                    format!("MCP · {description}")
                },
            }
        })
        .collect()
}

mod tests {
    use super::{hash_prefix, tool_candidates, Candidate};

    #[test]
    fn detects_hash_token_only_at_cursor() {
        assert_eq!(
            hash_prefix("please #skill:co", 16).as_deref(),
            Some("#skill:co")
        );
        assert_eq!(
            hash_prefix("please #skill:co later", 16).as_deref(),
            Some("#skill:co")
        );
        assert_eq!(hash_prefix("plain text", 10), None);
    }

    #[test]
    fn builds_distinct_skill_and_mcp_tokens() {
        let skills = vec![Candidate {
            token: "#skill:brief".into(),
            label: "#skill:brief".into(),
            description: "Skill · brief".into(),
        }];
        let tools = tool_candidates(&[
            ("mcp__server__search".into(), "Search MCP".into()),
            ("read".into(), "builtin tool".into()),
        ]);
        assert_eq!(skills[0].token, "#skill:brief");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].token, "#mcp:server__search");
        assert!(tools[0].description.contains("Search MCP"));
    }
}
