//! Skill 候选源：从 RPI 项目/全局 skills 目录扫描 skill 名称与描述。

use super::Candidate;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_SKILL_DEPTH: usize = 5;

/// 从 project/global skills 目录读取 skill 名称与 frontmatter description。
pub fn discover_skills() -> Vec<Candidate> {
    if let Ok(cache) = super::SKILL_CACHE.lock() {
        if let Some((at, skills)) = cache.as_ref() {
            if at.elapsed() < super::TOOL_CACHE_TTL {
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
    if let Ok(mut cache) = super::SKILL_CACHE.lock() {
        *cache = Some((std::time::Instant::now(), candidates.clone()));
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

/// RPI agent 目录；环境覆盖沿用 RPI 自己的标准变量。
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
