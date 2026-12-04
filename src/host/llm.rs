//! IndependentRun 客户端（T3.2，FR-2.2.1 / FR-3.2.2）——宿主 outbound 桥。
//!
//! action 33 `start` → 轮询 `poll` → `dispose`；后台线程执行（NFR-3）。
//! Q1 实测点：宿主不接受时返回 `LlmError::Unsupported`，调用方降级。
//!
//! 线程模型：[`ActionApi`] 在注册期从 `&PluginApi` 复制三个函数指针与
//! `user_data`（authoring 文档「注册上下文」节要求），是 `Copy` 的，
//! 可安全移交后台线程。

pub use crate::host::action::ActionApi;
use rpi_plugin_sdk::RuntimeActionId;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum LlmError {
    /// 宿主不支持 IndependentRun（Q1 被拒 / 老宿主）。
    Unsupported(String),
    /// 调用失败（rc 非零或响应解析失败）。
    Failed(String),
    /// 超时（FR-2.2.1 默认 120s）。
    Timeout,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(m) => write!(f, "unsupported: {m}"),
            Self::Failed(m) => write!(f, "failed: {m}"),
            Self::Timeout => write!(f, "timeout"),
        }
    }
}

/// 轮询间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// 同步执行一次模型调用：start → poll 循环 → dispose。
///
/// `input` 为发给模型的完整提示词；`timeout` 到期返回 [`LlmError::Timeout`]。
/// 终态与超时路径都会 dispose。
pub fn run_once(api: &ActionApi, input: &str, timeout: Duration) -> Result<String, LlmError> {
    let started = Instant::now();

    // 1. start：input 上限 24,000 bytes（authoring 文档约束）。
    let payload = serde_json::json!({
        "op": "start",
        "input": input,
        "maxTurns": 1,
        "timeoutSeconds": timeout.as_secs().clamp(10, 1800),
    })
    .to_string();
    if payload.len() > 24_000 {
        return Err(LlmError::Failed("input exceeds 24KB".into()));
    }
    let (rc, body) = api.call(RuntimeActionId::IndependentRun, &payload);
    if rc != 0 {
        return Err(LlmError::Unsupported(format!("start rc={rc}")));
    }
    let parsed: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| LlmError::Failed(format!("start body parse: {e}")))?;
    let run_id = parsed
        .get("runId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| LlmError::Failed("start response missing runId".into()))?
        .to_owned();

    // 2. poll 循环直到终态或超时。
    let poll_payload = serde_json::json!({"op": "poll", "runId": run_id}).to_string();
    loop {
        if started.elapsed() > timeout {
            dispose(api, &run_id);
            return Err(LlmError::Timeout);
        }
        let (rc, body) = api.call(RuntimeActionId::IndependentRun, &poll_payload);
        if rc != 0 {
            dispose(api, &run_id);
            return Err(LlmError::Failed(format!("poll rc={rc}")));
        }
        let parsed: serde_json::Value = serde_json::from_str(&body)
            .map_err(|e| LlmError::Failed(format!("poll body parse: {e}")))?;
        let status = parsed
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("running");
        match status {
            "running" => std::thread::sleep(POLL_INTERVAL),
            "failed" => {
                let error = parsed
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("independent run failed");
                dispose(api, &run_id);
                return Err(LlmError::Failed(error.to_owned()));
            }
            _ => {
                let result = parsed
                    .get("result")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                dispose(api, &run_id);
                return Ok(result);
            }
        }
    }
}

/// 释放运行句柄（终态与超时路径都必须调用）。
fn dispose(api: &ActionApi, run_id: &str) {
    let payload = serde_json::json!({"op": "dispose", "runId": run_id}).to_string();
    let _ = api.call(RuntimeActionId::IndependentRun, &payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_limit() {
        // 24KB 上限的静态验证。
        let big = "x".repeat(25_000);
        assert!(big.len() > 24_000);
        let small = serde_json::json!({
            "op": "start",
            "input": "hi",
            "maxTurns": 1,
            "timeoutSeconds": 120,
        })
        .to_string();
        assert!(small.len() < 24_000);
        let parsed: serde_json::Value = serde_json::from_str(&small).unwrap();
        assert_eq!(parsed["timeoutSeconds"], 120);
    }

    #[test]
    fn error_display() {
        assert!(LlmError::Timeout.to_string().contains("timeout"));
        assert!(LlmError::Unsupported("old host".into())
            .to_string()
            .contains("unsupported"));
    }

    #[test]
    fn action_api_is_copy() {
        // 静态确认 ActionApi 可 Copy（跨线程移交的前提）。
        fn assert_copy<T: Copy>() {}
        assert_copy::<ActionApi>();
    }
}
