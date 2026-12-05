//! FFI 回调注册、全局句柄、1s 定时刷新线程与生命周期钩子。

use super::dispatch::{before_agent_start_cb, input_cb, message_end_cb};
use super::store::StateStore;
use crate::history::History;
use crate::host::action::ActionApi;
use crate::settings::ExtensionContext;
use rpi_plugin_sdk::{EventHandlerFn, EventTag};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct EventContext {
    /// 会话状态。
    pub store: Mutex<StateStore>,
    /// assistant 文本历史。
    pub history: History,
    /// 宿主 outbound 快照（Copy，可安全复制给后台线程）。
    pub api: ActionApi,
    /// 扩展配置（注册期固定）。
    pub settings: ExtensionContext,
    /// brief/enhance 在飞标志（FR-2.1.3 / enhance 去重）。
    pub busy: AtomicBool,
    /// 显示序号（过期结果丢弃）。
    pub seq: AtomicU64,
    /// enhance 撤销缓存：Some 时下次 F2 恢复（FR-3.3.2）。
    pub undo_text: Mutex<Option<String>>,
    /// brief 摘要显示截止时刻：未过期时状态栏面板显示摘要而非常规内容（FR-2.3.2）。
    pub brief_until: Mutex<Option<Instant>>,
}

impl EventContext {
    /// 取注册时保存的全局 `Arc` 句柄（给后台线程用）。
    ///
    /// 用 `increment_strong_count + from_raw` 复制句柄，避免直接调用
    /// 被环境替换的字面量（工程工具限制，见提交说明）。
    pub fn global() -> Option<Arc<Self>> {
        let guard = EVENT_CONTEXT.get()?.lock().ok()?;
        let arc_ref = guard.as_ref()?;
        unsafe {
            std::sync::Arc::increment_strong_count(std::sync::Arc::as_ptr(arc_ref));
        }
        // SAFETY: 计数已 +1，from_raw 取得合法所有权。
        Some(unsafe { std::sync::Arc::from_raw(std::sync::Arc::as_ptr(arc_ref)) })
    }
}

/// 注册期保存的全局句柄（NFR-6：注册上下文内初始化，非惰性单例）。
pub(super) static EVENT_CONTEXT: std::sync::OnceLock<Mutex<Option<Arc<EventContext>>>> =
    std::sync::OnceLock::new();

/// 定时刷新线程的停止标志（SessionShutdown 置位）。
pub(super) static SHUTDOWN_FLAG: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// 定时线程的 JoinHandle（finish_shutdown 时 join，防 reload 后旧线程写 stale bridge）。
pub(super) static TIMER_JOIN: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// 创建回调上下文。
pub fn new_event_context(api: ActionApi) -> Arc<EventContext> {
    Arc::new(EventContext {
        store: Mutex::new(StateStore::default()),
        history: History::default(),
        api,
        settings: ExtensionContext::default(),
        busy: std::sync::atomic::AtomicBool::new(false),
        seq: std::sync::atomic::AtomicU64::new(0),
        undo_text: Mutex::new(None),
        brief_until: Mutex::new(None),
    })
}

/// 应用一次 usage 增量（FR-1.1.5/1.1.6/1.1.7）。
///
/// `usage` 为 assistant 消息的 usage 对象（serde camelCase）。
pub fn register(api: &rpi_plugin_sdk::PluginApi, ctx: &Arc<EventContext>) -> Result<(), i32> {
    let Some(register) = api.register_event_handler else {
        return Err(-2);
    };
    let user_data = std::sync::Arc::as_ptr(ctx) as *mut std::ffi::c_void;
    // 保存全局句柄供后台线程取用（EventContext::global）。
    let cell = EVENT_CONTEXT.get_or_init(|| Mutex::new(None));
    if let Ok(mut slot) = cell.lock() {
        // 复制句柄存入全局（引用计数 +1）。
        unsafe {
            std::sync::Arc::increment_strong_count(std::sync::Arc::as_ptr(ctx));
        }
        *slot = Some(unsafe { std::sync::Arc::from_raw(std::sync::Arc::as_ptr(ctx)) });
    }
    let entries: &[(EventTag, EventHandlerFn)] = &[
        (EventTag::MessageUpdate, message_end_cb),
        (EventTag::BeforeProviderRequest, message_end_cb),
        (EventTag::AfterProviderResponse, message_end_cb),
        (EventTag::MessageStart, message_end_cb),
        (EventTag::ToolExecutionStart, message_end_cb),
        (EventTag::AgentStart, message_end_cb),
        (EventTag::AgentEnd, message_end_cb),
        (EventTag::ModelSelect, message_end_cb),
        (EventTag::SessionInfoChanged, message_end_cb),
        (EventTag::BeforeAgentStart, before_agent_start_cb),
        (EventTag::SessionShutdown, message_end_cb),
        (EventTag::Input, input_cb),
    ];
    for (tag, handler) in entries {
        let rc = register(*tag, *handler, user_data);
        if rc != 0 {
            return Err(rc);
        }
    }
    // 线程持 EventContext 弱引用 + ActionApi 快照；SessionShutdown 时由
    // SHUTDOWN_FLAG 置位自退（NFR-6：注册期资源，reload 前清理）。
    let timer_ctx = std::sync::Arc::downgrade(ctx);
    let timer_api = ctx.api;
    SHUTDOWN_FLAG.store(false, std::sync::atomic::Ordering::SeqCst);
    let handle = std::thread::spawn(move || {
        while !SHUTDOWN_FLAG.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if SHUTDOWN_FLAG.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let Some(ctx) = timer_ctx.upgrade() else {
                break; // 会话结束，EventContext 已释放
            };
            crate::brief::expire_panel(&ctx);
            let text = crate::status::compose(&ctx);
            let _ = crate::status::write_text(&timer_api, false, text.as_str());
        }
    });
    if let Ok(mut slot) = TIMER_JOIN.lock() {
        *slot = Some(handle);
    }
    // 注册生命周期钩子：reload/卸载时宿主先调 begin（置停标志），线程自退；
    // 再调 finish（join），确保旧线程不会向 reload 后的宿主写 stale bridge。
    if let Some(lifecycle) = api.register_plugin_lifecycle {
        let rc = lifecycle(begin_shutdown, finish_shutdown, user_data);
        if rc != 0 {
            return Err(rc);
        }
    }
    Ok(())
}

/// 宿主 begin_shutdown（reload/卸载前）：置停定时线程并保底写历史缓存。
///
/// 此阶段宿主 runtime action 已 stale，只能做本地文件操作。
pub(super) extern "C" fn begin_shutdown(_owner: *mut std::ffi::c_void) {
    SHUTDOWN_FLAG.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(ctx) = EventContext::global() {
        if ctx.settings.settings.persist_history {
            let rounds = ctx.history.snapshot(ctx.settings.settings.brief_rounds);
            if !rounds.is_empty() {
                if let Err(error) =
                    crate::brief::persist_save(&rounds, ctx.settings.settings.brief_rounds)
                {
                    eprintln!("[jianjie-rpi-state] 写摘要历史缓存失败: {error}");
                }
            }
        }
    }
}

/// 宿主 finish_shutdown：join 定时线程（skill：返回 0 才允许卸载库）。
pub(super) extern "C" fn finish_shutdown(_owner: *mut std::ffi::c_void) -> i32 {
    SHUTDOWN_FLAG.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut slot) = TIMER_JOIN.lock() {
        if let Some(handle) = slot.take() {
            let _ = handle.join();
        }
    }
    0
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::dispatch::on_event;
    use crate::events::store::{apply_usage, assistant_text};

    #[test]
    fn action_api_dummy_smoke() {
        // dummy 构造器：不触宿主的合法 ActionApi（events 侧）。
        let api = dummy_action_api();
        assert!(api.user_data.is_null());
    }

    /// 测试占位：永不调用的空函数指针（合法构造，避免 mem::zeroed UB）。
    fn dummy_action_api() -> crate::host::action::ActionApi {
        extern "C" fn noop_action(
            _id: u32,
            _args: rpi_plugin_sdk::StbStringRef,
            _out: *mut rpi_plugin_sdk::StbString,
            _ud: *mut std::ffi::c_void,
        ) -> i32 {
            -1
        }
        extern "C" fn noop_free(_s: rpi_plugin_sdk::StbString) {}
        crate::host::action::ActionApi {
            runtime_action: noop_action,
            free_string: noop_free,
            user_data: std::ptr::null_mut(),
        }
    }

    fn ctx() -> EventContext {
        EventContext {
            store: Mutex::new(StateStore::default()),
            history: History::default(),
            // 测试不触宿主：dummy ActionApi（合法构造，避免 mem::zeroed UB）。
            api: dummy_action_api(),
            settings: ExtensionContext::default(),
            busy: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            undo_text: Mutex::new(None),
            brief_until: Mutex::new(None),
        }
    }

    #[test]
    fn usage_accumulates() {
        let c = ctx();
        let usage = serde_json::json!({
            "input": 100, "output": 50, "cacheRead": 200, "cacheWrite": 30,
            "totalTokens": 380, "cost": {"total": 0.25}
        });
        apply_usage(&mut c.store.lock().unwrap(), &usage);
        apply_usage(&mut c.store.lock().unwrap(), &usage);
        let s = c.store.lock().unwrap();
        // input 含 cacheWrite：100+30=130。
        assert_eq!(s.input_tokens, 260);
        assert_eq!(s.output_tokens, 100);
        assert_eq!(s.cache_read_tokens, 400);
        assert_eq!(s.last_context_tokens, 330);
        assert!((s.cost_total - 0.5).abs() < 1e-9);
    }

    #[test]
    fn usage_missing_fields_are_zero() {
        let c = ctx();
        apply_usage(&mut c.store.lock().unwrap(), &serde_json::json!({}));
        let s = c.store.lock().unwrap();
        assert_eq!(s.input_tokens, 0);
        assert_eq!(s.cost_total, 0.0);
    }

    #[test]
    fn assistant_text_joins_text_blocks() {
        let msg = serde_json::json!({
            "kind": "assistant",
            "content": [
                {"type": "text", "text": "你好"},
                {"type": "thinking", "thinking": "内部"},
                {"type": "text", "text": "世界"}
            ]
        });
        assert_eq!(assistant_text(&msg), "你好世界");
    }

    #[test]
    fn message_end_updates_store_and_history() {
        let c = ctx();
        c.history.push_user("hello");
        let msg = serde_json::json!({
            "kind": "assistant",
            "content": [{"type": "text", "text": "hi"}],
            "usage": {"input": 10, "output": 5, "cacheRead": 0, "cacheWrite": 0,
                      "totalTokens": 15, "cost": {"total": 0.1}}
        });
        assert!(on_event(&c, EventTag::MessageEnd, &msg.to_string()));
        let s = c.store.lock().unwrap();
        assert_eq!(s.input_tokens, 10);
        drop(s);
        assert_eq!(
            c.history.block(3),
            "<user>hello</user>\n\n<assistant>hi</assistant>"
        );
    }

    #[test]
    fn after_provider_response_carries_usage() {
        // 数据源实测：AfterProviderResponse payload 用 role 而非 kind。
        let c = ctx();
        c.history.push_user("question");
        // 速度分母 = 消息流式跨度（turn_start），先开消息。
        assert!(on_event(
            &c,
            EventTag::MessageStart,
            r#"{"kind":"assistant"}"#
        ));
        std::thread::sleep(std::time::Duration::from_millis(150));
        let msg = serde_json::json!({
            "role": "assistant",
            "content": [{"type": "text", "text": "ok"}],
            "usage": {"input": 4, "output": 3, "cacheRead": 3900, "cacheWrite": 0,
                      "totalTokens": 3907, "cost": {"total": 0.2}}
        });
        assert!(on_event(
            &c,
            EventTag::AfterProviderResponse,
            &msg.to_string()
        ));
        let s = c.store.lock().unwrap();
        assert_eq!(s.input_tokens, 4);
        assert!(s.last_speed.is_some());
        assert!(s.last_turn_tokens > 0);
        drop(s);
        assert_eq!(
            c.history.block(3),
            "<user>question</user>\n\n<assistant>ok</assistant>"
        );
    }

    #[test]
    fn model_select_updates() {
        let c = ctx();
        assert!(on_event(&c, EventTag::ModelSelect, r#"{"id":"zai/glm-5"}"#));
        assert_eq!(c.store.lock().unwrap().model_id, "zai/glm-5");
    }

    #[test]
    fn agent_start_resets_timer_and_counts() {
        let c = ctx();
        assert!(on_event(&c, EventTag::AgentStart, "{}"));
        let s = c.store.lock().unwrap();
        assert!(s.session_start.is_some());
        assert_eq!(s.rounds, 1);
        assert!(s.running);
    }

    #[test]
    fn non_assistant_message_ignored() {
        let c = ctx();
        assert!(!on_event(
            &c,
            EventTag::MessageEnd,
            r#"{"kind":"user","content":[]}"#
        ));
    }

    #[test]
    fn broken_json_ignored() {
        let c = ctx();
        assert!(!on_event(&c, EventTag::MessageEnd, "not json"));
    }

    #[test]
    fn message_update_estimates_live_speed() {
        // 流式 delta：累积字符 → 实时 tok/s（chars/4 近似）。
        let c = ctx();
        assert!(on_event(
            &c,
            EventTag::MessageStart,
            r#"{"kind":"assistant"}"#
        ));
        // 1000 字符 delta → 250 估算 token。
        let delta = "x".repeat(1000);
        let payload = serde_json::json!({
            "assistantMessageEvent": {"type": "text_delta", "delta": delta}
        })
        .to_string();
        // 首个 delta 设 TTFT 起点；速度需要 >=0.1s——sleep 200ms 后再发。
        std::thread::sleep(std::time::Duration::from_millis(200));
        on_event(&c, EventTag::MessageUpdate, &payload);
        let s = c.store.lock().unwrap();
        let speed = s.last_speed.unwrap_or(0.0);
        // 250 token / ~0.2s ≈ 1250 t/s（宽边界防抖）。
        assert!(speed > 100.0, "speed={}", speed);
        assert_eq!(s.inflight_chars, 1000);
    }
}
