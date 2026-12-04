//! `#` 自动补全：RPI skills 与当前活动工具候选。
//!
//! 候选只插入引用 token。skill 内容展开/MCP 工具执行仍由宿主正常处理流程负责；
//! 本模块不会自行执行工具，也不会声称 `#tool:` 是强制工具调用指令。

use rpi_plugin_sdk::RuntimeActionId;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TOOL_CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_SKILL_DEPTH: usize = 5;
const MAX_ITEMS: usize = 50;

#[derive(Clone, Debug)]
struct Candidate {
    token: String,
    label: String,
    description: String,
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
        let mut candidates = discover_skills();
        candidates.extend(active_tools(data));
        let items: Vec<Value> = candidates
            .into_iter()
            .filter(|item| item.token.to_lowercase().starts_with(&prefix.to_lowercase()))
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

/// 从 project/global skills 目录读取 skill 名称与 frontmatter description。
fn discover_skills() -> Vec<Candidate> {
    if let Ok(cache) = SKILL_CACHE.lock() {
        if let Some((at, skills)) = cache.as_ref() {
            if at.elapsed() < TOOL_CACHE_TTL {
                return skills.clone();
            }
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let roots = skill_roots(&cwd);
    let mut skills = BTreeMap::<String, String>::new();
    for root in roots {
        scan_skill_root(&root, 0, &mut skills);
    }
    let candidates: Vec<Candidate> = skills
        .into_iter()
        .map(|(name, description)| Candidate {
            token: format!("#skill:{name}"),
            label: format!("#skill:{name}"),
            description: if description.is_empty() {
                "RPI skill（选择后插入引用 token）".into()
            } else {
                format!("Skill · {description}")
            },
        })
        .collect();
    if let Ok(mut cache) = SKILL_CACHE.lock() {
        *cache = Some((Instant::now(), candidates.clone()));
    }
    candidates
}

/// RPI skill 根目录：项目 `.rpi/skills`、配置 skillDirs、全局 skills 与全局配置目录。
fn skill_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut roots = vec![cwd.join(".rpi").join("skills")];
    let project_settings = cwd.join(".rpi").join("settings.json");
    if let Ok(text) = std::fs::read_to_string(project_settings) {
        add_configured_skill_dirs(&text, cwd, &mut roots);
    }
    let agent_dir = agent_dir();
    roots.push(agent_dir.join("skills"));
    let global_settings = agent_dir.join("settings.json");
    if let Ok(text) = std::fs::read_to_string(global_settings) {
        add_configured_skill_dirs(&text, &agent_dir, &mut roots);
    }
    roots.sort();
    roots.dedup();
    roots
}

fn agent_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return path;
        }
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rpi")
        .join("agent")
}

fn add_configured_skill_dirs(text: &str, base: &Path, roots: &mut Vec<PathBuf>) {
    let Ok(settings) = serde_json::from_str::<Value>(&strip_json_comments(text)) else {
        return;
    };
    if let Some(paths) = settings.get("skillDirs").and_then(Value::as_array) {
        for path in paths.iter().filter_map(Value::as_str) {
            let path = PathBuf::from(path);
            roots.push(if path.is_absolute() {
                path
            } else {
                base.join(path)
            });
        }
    }
}

fn scan_skill_root(root: &Path, depth: usize, skills: &mut BTreeMap<String, String>) {
    if depth > MAX_SKILL_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let skill_file = path.join("SKILL.md");
            if skill_file.is_file() {
                let (name, description) = skill_metadata(&skill_file, &path);
                skills.entry(name).or_insert(description);
            } else {
                scan_skill_root(&path, depth + 1, skills);
            }
        } else if path.file_name().and_then(|n| n.to_str()) == Some("SKILL.md") {
            let parent = path.parent().unwrap_or(root);
            let (name, description) = skill_metadata(&path, parent);
            skills.entry(name).or_insert(description);
        }
    }
}

fn skill_metadata(path: &Path, parent: &Path) -> (String, String) {
    let fallback = parent
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skill");
    let Ok(content) = std::fs::read_to_string(path) else {
        return (fallback.to_owned(), String::new());
    };
    let mut in_frontmatter = false;
    let mut name = None;
    let mut description = None;
    for line in content.lines().take(80) {
        let line = line.trim();
        if line == "---" {
            if in_frontmatter {
                break;
            }
            in_frontmatter = true;
            continue;
        }
        if !in_frontmatter {
            continue;
        }
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(unquote(value.trim()).to_owned());
        } else if let Some(value) = line.strip_prefix("description:") {
            description = Some(unquote(value.trim()).to_owned());
        }
    }
    (
        name.filter(|value| !value.is_empty())
            .unwrap_or_else(|| fallback.to_owned()),
        description.unwrap_or_default(),
    )
}

/// 读取当前会话活动工具作为工具/MCP 名称候选；短 TTL 防止逐键同步查询宿主。
fn active_tools(user_data: *mut std::ffi::c_void) -> Vec<Candidate> {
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
        .map(|(name, description)| Candidate {
            token: format!("#tool:{name}"),
            label: format!("#tool:{name}"),
            description: if description.is_empty() {
                "当前会话活动工具（含可用 MCP 工具）".into()
            } else {
                format!("工具 · {description}")
            },
        })
        .collect()
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value)
}

fn strip_json_comments(text: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn builds_distinct_skill_and_tool_tokens() {
        let skills = vec![Candidate {
            token: "#skill:brief".into(),
            label: "#skill:brief".into(),
            description: "Skill · brief".into(),
        }];
        let tools = tool_candidates(&[("mcp__server__search".into(), "Search MCP".into())]);
        assert_eq!(skills[0].token, "#skill:brief");
        assert_eq!(tools[0].token, "#tool:mcp__server__search");
        assert!(tools[0].description.contains("Search MCP"));
    }
}
