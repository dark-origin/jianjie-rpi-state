//! 摘要历史的跨实例缓存文件（reload/进程重启后恢复）。
//!
//! 文件位置：`<agent_dir>/cache/jianjie-rpi-state/history.jsonl`（遵循
//! `RPI_CODING_AGENT_DIR`）。每行一条轮次记录；仅在 `persistHistory` 开启时
//! 读写。文件含用户原文，按敏感数据处理；Unix 下权限限制为当前用户。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::history::RoundSnapshot;

const HISTORY_FILE: &str = "history.jsonl";

static FILE_LOCK: Mutex<()> = Mutex::new(());

/// 缓存文件完整路径；agent dir 遵循 RPI 环境变量。
pub fn cache_path() -> Result<PathBuf, String> {
    let agent_dir = agent_dir()?;
    Ok(agent_dir
        .join("cache")
        .join("jianjie-rpi-state")
        .join(HISTORY_FILE))
}

fn agent_dir() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("RPI_CODING_AGENT_DIR 必须是绝对路径".into());
        }
        return Ok(path);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or("无法确定 RPI agent home 目录")?;
    Ok(PathBuf::from(home).join(".rpi").join("agent"))
}

/// 原子写入轮次快照（临时文件 + rename），保留最近 `max_rounds` 条。
pub fn save_rounds(rounds: &[RoundSnapshot], max_rounds: usize) -> Result<(), String> {
    let path = cache_path()?;
    let parent = path
        .parent()
        .ok_or_else(|| "摘要历史缓存路径没有父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建摘要缓存目录失败：{error}"))?;

    let start = rounds.len().saturating_sub(max_rounds);
    let mut payload = Vec::new();
    for round in &rounds[start..] {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let record = serde_json::json!({
            "user": round.user,
            "assistant": round.assistant,
            "ts": timestamp,
        });
        serde_json::to_writer(&mut payload, &record).map_err(|error| error.to_string())?;
        payload.push(b'\n');
    }

    let _guard = file_lock()?;
    let temp = parent.join(format!("{HISTORY_FILE}.tmp"));
    {
        let mut options = OpenOptions::new();
        options.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| format!("打开摘要缓存临时文件失败：{error}"))?;
        file.write_all(&payload)
            .map_err(|error| format!("写入摘要缓存失败：{error}"))?;
    }
    fs::rename(&temp, &path).map_err(|error| format!("替换摘要缓存失败：{error}"))?;
    #[cfg(unix)]
    {
        let file = fs::File::open(&path).map_err(|error| format!("打开摘要缓存失败：{error}"))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("设置摘要缓存权限失败：{error}"))?;
    }
    Ok(())
}

/// 读取缓存轮次；文件缺失返回空，损坏行跳过。
pub fn load_rounds() -> Result<Vec<RoundSnapshot>, String> {
    let path = cache_path()?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("读取摘要缓存失败：{error}")),
    };
    let mut rounds = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let (Some(user), Some(assistant)) = (
            record.get("user").and_then(serde_json::Value::as_str),
            record.get("assistant").and_then(serde_json::Value::as_str),
        ) else {
            continue;
        };
        if user.trim().is_empty() || assistant.trim().is_empty() {
            continue;
        }
        rounds.push(RoundSnapshot {
            user: user.to_owned(),
            assistant: assistant.to_owned(),
        });
    }
    Ok(rounds)
}

/// 消费缓存：回填后删除文件；文件不存在视为成功。
pub fn consume() -> Result<(), String> {
    let path = cache_path()?;
    let _guard = file_lock()?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("删除摘要缓存失败：{error}")),
    }
}

/// 序列化文件锁；同一进程内串行化缓存读写。
fn file_lock() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    FILE_LOCK.lock().map_err(|_| "摘要缓存锁不可用".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::RoundSnapshot;

    fn scratch_rounds() -> Vec<RoundSnapshot> {
        (0..3)
            .map(|index| RoundSnapshot {
                user: format!("u{index}"),
                assistant: format!("a{index}"),
            })
            .collect()
    }

    #[test]
    fn cache_path_uses_cache_directory_and_file_name() {
        let path = cache_path().unwrap();
        assert_eq!(path.file_name().unwrap(), HISTORY_FILE);
        assert!(path.parent().unwrap().ends_with("jianjie-rpi-state"));
    }

    #[test]
    fn roundtrip_preserves_round_order_and_rolls_window() {
        let rounds = scratch_rounds();
        save_rounds(&rounds, 2).unwrap();
        let loaded = load_rounds().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].user, "u1");
        assert_eq!(loaded[1].assistant, "a2");
        consume().unwrap();
        assert!(load_rounds().unwrap().is_empty());
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let path = cache_path().unwrap();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(
            &path,
            "{\"user\":\"u\",\"assistant\":\"a\"}\nnot-json\n{\"user\":\"\"}\n",
        )
        .unwrap();
        let loaded = load_rounds().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].user, "u");
        consume().unwrap();
    }

    #[test]
    fn consume_when_missing_is_success() {
        // 前置测试可能已删除文件；重复删除应仍返回成功。
        consume().unwrap();
    }
}
