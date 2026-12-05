//! 模型调用的成对 JSONL 审计日志工具（供 brief/enhance 共用）。
//!
//! 日志包含完整 prompt（含历史与当前输入）及最终结果/错误，可能含用户敏感内容；
//! 写入本机 RPI agent logs 目录。API key、请求头和原始 HTTP 响应不记录。
//! 开关与保留条数来自扩展配置：`brief.log.*`、`enhance.log.*`。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_LOCK: Mutex<()> = Mutex::new(());

/// 单次模型调用的日志输入。
pub struct LogInput<'a> {
    pub request_id: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
    pub history_rounds_requested: usize,
    pub history_rounds_included: usize,
    pub history: &'a str,
    pub current_prompt: &'a str,
    pub full_prompt: &'a str,
    pub timeout_secs: u64,
    pub max_tokens: u64,
}

/// 日志种类：决定写入的 JSONL 文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Brief,
    Enhance,
}

/// 日志配置。
#[derive(Debug, Clone, Copy)]
pub struct LogConfig {
    pub enabled: bool,
    /// 保留的成对记录数（1 对 = request + response 两行）。
    pub keep_pairs: usize,
}

/// 写入一对 request/response 记录，并按 `config.keep_pairs` 截断历史对数。
pub fn write_pair(
    kind: LogKind,
    input: &LogInput,
    config: LogConfig,
    result: Result<&str, &str>,
) -> Result<(), String> {
    let path = log_path(kind)?;
    let parent = path
        .parent()
        .ok_or_else(|| "日志路径没有父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建摘要日志目录失败：{error}"))?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("读取摘要日志时间失败：{error}"))?
        .as_millis();
    let pair_id = format!("{timestamp}-{}", input.request_id);
    let (outcome, response, error) = match result {
        Ok(text) => ("success", Some(text), None),
        Err(message) => ("error", None, Some(message)),
    };
    let request = serde_json::json!({
        "timestampMs": timestamp,
        "requestId": pair_id,
        "phase": "request",
        "provider": input.provider,
        "model": input.model,
        "historyRoundsRequested": input.history_rounds_requested,
        "historyRoundsIncluded": input.history_rounds_included,
        "history": input.history,
        "currentPrompt": input.current_prompt,
        "promptChars": input.full_prompt.chars().count(),
        "prompt": input.full_prompt,
        "requestBody": {
            "model": input.model,
            "messages": [{"role":"user","content":input.full_prompt}],
            "stream": false,
            "temperature": 0.2,
            "max_tokens": input.max_tokens.clamp(256, 32_768)
        },
        "timeoutSecs": input.timeout_secs.clamp(5, 180),
    });
    let response = serde_json::json!({
        "timestampMs": timestamp,
        "requestId": pair_id,
        "phase": "response",
        "provider": input.provider,
        "model": input.model,
        "outcome": outcome,
        "summary": response,
        "error": error,
    });
    let pair = serialize_pair(&request, &response)?;

    let _guard = LOG_LOCK.lock().map_err(|_| "日志锁不可用".to_string())?;
    let existing = fs::read(&path).unwrap_or_default();
    let payload = apply_pair_and_truncate(&existing, &pair, config.keep_pairs)?;
    write_file_atomic(&path, &payload)
}

/// 把新 pair 追加到现有内容后，并只保留最近 `keep_pairs` 对完整记录。
fn apply_pair_and_truncate(
    existing: &[u8],
    pair: &[u8],
    keep_pairs: usize,
) -> Result<Vec<u8>, String> {
    let mut text = String::from_utf8_lossy(existing).into_owned();
    text.push_str(&String::from_utf8_lossy(pair));
    let mut kept_lines: Vec<&str> = Vec::new();
    let mut request_line: Option<&str> = None;
    let mut complete_pairs = 0usize;
    for line in text.lines() {
        match line_kind(line) {
            LineKind::Request => {
                if let Some(unmatched) = request_line.replace(line) {
                    kept_lines.push(unmatched);
                }
            }
            LineKind::Response => {
                if let Some(request) = request_line.take() {
                    kept_lines.push(request);
                    kept_lines.push(line);
                    complete_pairs += 1;
                }
            }
            LineKind::Other => kept_lines.push(line),
        }
    }
    if complete_pairs > keep_pairs {
        let skip = (complete_pairs - keep_pairs) * 2;
        kept_lines = kept_lines.into_iter().skip(skip).collect();
    }
    let mut payload = kept_lines.join("\n").into_bytes();
    if !payload.ends_with(b"\n") {
        payload.push(b'\n');
    }
    Ok(payload)
}

/// 原子写文件：临时文件 + rename；Unix 下权限 0600。
fn write_file_atomic(path: &Path, payload: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "日志路径没有父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建日志目录失败：{error}"))?;
    let temp = parent.join(format!(
        "{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("log"),
        std::process::id()
    ));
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
            .map_err(|error| format!("打开日志临时文件失败：{error}"))?;
        file.write_all(payload)
            .map_err(|error| format!("写入日志失败：{error}"))?;
    }
    fs::rename(&temp, path).map_err(|error| format!("替换日志文件失败：{error}"))?;
    #[cfg(unix)]
    {
        let file = fs::File::open(path).map_err(|error| format!("打开日志失败：{error}"))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("设置日志权限失败：{error}"))?;
    }
    Ok(())
}

enum LineKind {
    Request,
    Response,
    Other,
}

fn line_kind(line: &str) -> LineKind {
    match serde_json::from_str::<serde_json::Value>(line) {
        Ok(value) => match value.get("phase").and_then(serde_json::Value::as_str) {
            Some("request") => LineKind::Request,
            Some("response") => LineKind::Response,
            _ => LineKind::Other,
        },
        Err(_) => LineKind::Other,
    }
}

fn serialize_pair(
    request: &serde_json::Value,
    response: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let mut pair = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    pair.push(b'\n');
    serde_json::to_writer(&mut pair, response).map_err(|error| error.to_string())?;
    pair.push(b'\n');
    Ok(pair)
}

/// 使用 RPI agent dir 规则定位日志文件，不读取或写入凭据。
pub fn log_path(kind: LogKind) -> Result<PathBuf, String> {
    let agent_dir = if let Some(path) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("RPI_CODING_AGENT_DIR 必须是绝对路径".into());
        }
        path
    } else {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .ok_or("无法确定 RPI agent home 目录")?;
        PathBuf::from(home).join(".rpi").join("agent")
    };
    let file_name = match kind {
        LogKind::Brief => "jianjie-rpi-state-brief.jsonl",
        LogKind::Enhance => "jianjie-rpi-state-enhance.jsonl",
    };
    Ok(agent_dir.join("logs").join(file_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn log_path_is_under_agent_logs_directory() {
        let path = log_path(LogKind::Brief).unwrap();
        assert_eq!(path.file_name().unwrap(), "jianjie-rpi-state-brief.jsonl");
        assert!(path.parent().unwrap().ends_with("logs"));
        let enhance = log_path(LogKind::Enhance).unwrap();
        assert_eq!(
            enhance.file_name().unwrap(),
            "jianjie-rpi-state-enhance.jsonl"
        );
    }

    #[test]
    fn request_response_pair_uses_jsonl_shape_without_secrets() {
        let request_id = "test-request-id";
        let prompt = "完整测试提示词";
        let request = serde_json::json!({
            "requestId": request_id,
            "phase": "request",
            "history": "历史文本",
            "currentPrompt": "当前消息",
            "prompt": prompt,
        });
        let response = serde_json::json!({
            "requestId": request_id,
            "phase": "response",
            "summary": "测试摘要",
        });
        let pair = serialize_pair(&request, &response).unwrap();
        let lines: Vec<_> = std::str::from_utf8(&pair).unwrap().lines().collect();
        assert_eq!(lines.len(), 2);
        let request: Value = serde_json::from_str(lines[0]).unwrap();
        let response: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(request["requestId"], response["requestId"]);
        assert_eq!(request["history"], "历史文本");
        assert_eq!(request["currentPrompt"], "当前消息");
        assert_eq!(request["prompt"], prompt);
        assert_eq!(response["summary"], "测试摘要");
        assert!(request.get("apiKey").is_none());
    }
}
