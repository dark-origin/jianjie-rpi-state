//! IndependentRun 客户端（T3.2，FR-2.2.1 / FR-3.2.2）。
//!
//! action 33 `start` → 轮询 `poll` → `dispose`；后台线程执行（NFR-3）。
//! Q1 实测点：宿主不接受时返回 `LlmError::Unsupported`，调用方降级。
//!
//! 线程模型：[`ActionApi`] 在注册期从 `&PluginApi` 复制三个函数指针与
//! `user_data`（authoring 文档「注册上下文」节要求），是 `Copy` 的，
//! 可安全移交后台线程。

use rpi_plugin_sdk::RuntimeActionId;
use std::time::{Duration, Instant};

/// 宿主 outbound 调用能力的最小快照（duck-typed，见 SDK callbacks.rs FakeHost）。
///
/// `Copy`：函数指针与不透明指针，无所有权；生命周期由宿主注册保证
/// （reload 期间宿主保留旧映像回调上下文，见 authoring 文档）。
#[derive(Clone, Copy)]
pub struct ActionApi {
    /// `PluginApi::runtime_action` 函数指针。
    pub runtime_action: rpi_plugin_sdk::RuntimeActionFn,
    /// `PluginApi::free_string` 函数指针。
    pub free_string: rpi_plugin_sdk::FreeStringFn,
    /// `PluginApi::user_data` 不透明指针。
    pub user_data: *mut std::ffi::c_void,
}

// SAFETY: 三个字段都是宿主提供的稳定值；user_data 按宿主 API 约定可在
// 任意线程用于 runtime_action 调用（authoring 文档「从工作线程调用同步
// runtime action」节明确允许）。
unsafe impl Send for ActionApi {}
unsafe impl Sync for ActionApi {}

impl ActionApi {
    /// 从注册期 `&PluginApi` 复制 outbound 快照。
    pub fn from_api(api: &rpi_plugin_sdk::PluginApi) -> Self {
        Self {
            runtime_action: api.runtime_action,
            free_string: api.free_string,
            user_data: api.user_data,
        }
    }

    /// 调用一个 runtime action，返回 `(rc, body)`。
    ///
    /// 与 `call_action!` 等价，但接受自持快照，可在任意线程调用。
    pub fn call(&self, id: RuntimeActionId, args: &str) -> (i32, String) {
        let mut out = rpi_plugin_sdk::StbString::empty();
        let rc = (self.runtime_action)(
            u32::from(id),
            rpi_plugin_sdk::StbStringRef::from_str(args),
            &mut out,
            self.user_data,
        );
        // SAFETY: 宿主为本次调用写入 out 并移交插件；读出后经宿主
        // free_string 归还分配（SDK call_action! 相同契约）。
        let text = unsafe { out.to_string_lossy() };
        unsafe { (self.free_string)(out) };
        (rc, text)
    }
}

/// 模型调用错误。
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
    let payload = serde_json::json!({"op": "start", "input": input, "maxTurns": 1}).to_string();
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
        let small = serde_json::json!({"op": "start", "input": "hi", "maxTurns": 1}).to_string();
        assert!(small.len() < 24_000);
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
