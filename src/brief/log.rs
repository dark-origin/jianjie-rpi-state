//! 摘要提示词与结果的成对 JSONL 审计日志。
//!
//! 日志包含完整摘要 prompt（含历史与当前输入）及最终摘要/错误，可能含用户敏感内容；
//! 按用户要求写入本机 RPI agent logs 目录。API key、请求头和原始 HTTP 响应不记录。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_LOCK: Mutex<()> = Mutex::new(());

/// 日志一对记录共享 ID；request 记录完整 prompt，response 记录摘要或错误。
pub fn write_pair(
    request_id: &str,
    provider: &str,
    model: &str,
    history_rounds_requested: usize,
    history_rounds_included: usize,
    history: &str,
    current_prompt: &str,
    prompt: &str,
    timeout_secs: u64,
    max_tokens: u64,
    result: Result<&str, &str>,
) -> Result<(), String> {
    let path = log_path()?;
    let parent = path
        .parent()
        .ok_or_else(|| "摘要日志路径没有父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建摘要日志目录失败：{error}"))?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("读取摘要日志时间失败：{error}"))?
        .as_millis();
    let pair_id = format!("{timestamp}-{request_id}");
    let (outcome, response, error) = match result {
        Ok(text) => ("success", Some(text), None),
        Err(message) => ("error", None, Some(message)),
    };
    let request = serde_json::json!({
        "timestampMs": timestamp,
        "requestId": pair_id,
        "phase": "request",
        "provider": provider,
        "model": model,
        "historyRoundsRequested": history_rounds_requested,
        "historyRoundsIncluded": history_rounds_included,
        "history": history,
        "currentPrompt": current_prompt,
        "promptChars": prompt.chars().count(),
        "prompt": prompt,
        "requestBody": {
            "model": model,
            "messages": [{"role":"user","content":prompt}],
            "stream": false,
            "temperature": 0.2,
            "max_tokens": max_tokens.clamp(256, 32_768)
        },
        "timeoutSecs": timeout_secs.clamp(5, 180),
    });
    let response = serde_json::json!({
        "timestampMs": timestamp,
        "requestId": pair_id,
        "phase": "response",
        "provider": provider,
        "model": model,
        "outcome": outcome,
        "summary": response,
        "error": error,
    });
    let pair = serialize_pair(&request, &response)?;

    let _guard = LOG_LOCK
        .lock()
        .map_err(|_| "摘要日志锁不可用".to_string())?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|error| format!("打开摘要日志失败（{}）：{error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("设置摘要日志权限失败：{error}"))?;
    }
    file.write_all(&pair)
        .map_err(|error| format!("写入摘要日志失败（{}）：{error}", path.display()))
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

/// 使用 RPI agent dir 规则定位摘要日志，不读取或写入凭据。
pub fn log_path() -> Result<PathBuf, String> {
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
    Ok(agent_dir.join("logs").join("jianjie-rpi-state-brief.jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn log_path_is_under_agent_logs_directory() {
        let path = log_path().unwrap();
        assert_eq!(path.file_name().unwrap(), "jianjie-rpi-state-brief.jsonl");
        assert!(path.parent().unwrap().ends_with("logs"));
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
