//! 事件订阅与数据采集（T2.1 + FFI 接线）。
//!
//! 订阅宿主事件，维护会话级累计数据；`user_data` 携带
//! [`EventContext`]（store/history/ActionApi/面板标志），回调内零全局态。

use crate::history::History;
use crate::llm::ActionApi;
use crate::settings::ExtensionContext;
use rpi_plugin_sdk::{EventHandlerFn, EventTag};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// 会话状态快照（FR-1.1 数据采集结果）。
#[derive(Debug, Default, Clone)]
pub struct StateStore {
    /// 最近一次模型 id（FR-1.1.1）。
    pub model_id: String,
    /// thinking level（FR-1.1.2）。
    pub thinking_level: String,
    /// cwd（FR-1.1.3）。
    pub cwd: String,
    /// 累计 input tokens，含 cache_write（FR-1.1.5 ⤵）。
    pub input_tokens: u64,
    /// 累计 output tokens（FR-1.1.5 ⤴）。
    pub output_tokens: u64,
    /// 累计 cache_read tokens（FR-1.1.5 💾）。
    pub cache_read_tokens: u64,
    /// 累计成本（FR-1.1.6）。
    pub cost_total: f64,
    /// 最近一次请求的上下文占用（FR-1.1.7）。
    pub last_context_tokens: u64,
    /// 会话计时起点（FR-1.1.8，AgentStart 重置）。
    pub session_start: Option<Instant>,
    /// 代理回合数（AgentStart 计数，对齐官方 ↻）。
    pub rounds: u64,
    /// Provider 请求次数（BeforeProviderRequest 计数，官方 ◇）。
    pub requests: u64,
    /// 工具执行次数（ToolExecutionStart 计数，官方 ⌘）。
    pub tools: u64,
    /// 当前请求计时起点（BeforeProviderRequest 设置，MessageEnd 清除）。
    pub request_start: Option<Instant>,
    /// 首个非空 delta 到达时刻（TTFT 测量）。
    pub first_token_at: Option<Instant>,
    /// 最近一次请求端到端延迟（秒，含 TTFT）。
    pub last_latency: Option<f64>,
    /// 最近一次请求的输出速度（tok/s，output/latency）。
    pub last_speed: Option<f64>,
    /// 最近一次请求的总 token 数（单次 token）。
    pub last_turn_tokens: u64,
    /// 60 秒滑动窗口：(完成时刻, 该请求总 token)。
    pub recent: std::collections::VecDeque<(Instant, u64)>,
    /// 首次消息文本更新前是否等待中（用于等待提示，FR-1.1.9 可选）。
    /// 代理是否在运行（AgentStart/AgentEnd 维护）。
    pub running: bool,
    /// 流式进行中已收到的可见字符数（delta 累积；用于实时 tok/s 估算）。
    pub inflight_chars: u64,
    /// 当前回合已估算 token 数（chars/4 近似，MessageEnd 由 usage 替换）。
    pub inflight_tokens_est: u64,
    /// 当前回合开始时刻（MessageStart assistant，运行中每秒 tick）。
    pub turn_start: Option<Instant>,
    /// 会话 id 前 8 位（session 段）。
    pub session_id_short: String,
    /// git staged 计数（+N）。
    pub git_staged: u64,
}

/// 回调共享上下文：`user_data` 裸指针指向的内容。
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
static EVENT_CONTEXT: std::sync::OnceLock<Mutex<Option<Arc<EventContext>>>> =
    std::sync::OnceLock::new();

/// 定时刷新线程的停止标志（SessionShutdown 置位）。
static SHUTDOWN_FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 定时线程的 JoinHandle（finish_shutdown 时 join，防 reload 后旧线程写 stale bridge）。
static TIMER_JOIN: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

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
/// 字段缺失按 0 处理。
pub fn apply_usage(store: &mut StateStore, usage: &serde_json::Value) {
    let val = |key: &str| {
        usage
            .get(key)
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
    };
    store.input_tokens += (val("input") + val("cacheWrite")).max(0) as u64;
    store.output_tokens += val("output").max(0) as u64;
    store.cache_read_tokens += val("cacheRead").max(0) as u64;
    store.last_context_tokens = (val("input") + val("cacheRead") + val("cacheWrite")).max(0) as u64;
    if let Some(total) = usage
        .get("cost")
        .and_then(|c| c.get("total"))
        .and_then(serde_json::Value::as_f64)
    {
        store.cost_total += total;
    }
}

/// 从 assistant 消息 JSON 提取纯文本内容块。
pub fn assistant_text(message: &serde_json::Value) -> String {
    message
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| {
                    if b.get("type").and_then(serde_json::Value::as_str) == Some("text") {
                        b.get("text").and_then(serde_json::Value::as_str)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// 事件分发：更新 store / history，返回是否需要刷新状态栏。
pub fn on_event(ctx: &EventContext, tag: EventTag, data: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    match tag {
        // usage 数据源：headless 下宿主不分发 MessageEnd payload，
        // AfterProviderResponse(14) 带 data payload 且含完整 usage（实测）。
        // 条件兼容两者：kind=assistant（MessageEnd）或 role=assistant（After）。
        EventTag::MessageStart => {
            // assistant 消息开始：回合计时起点 + tok/s 分母起点（OMP message_start 分支）。
            if v.get("kind").and_then(serde_json::Value::as_str) == Some("assistant") {
                if let Ok(mut s) = ctx.store.lock() {
                    s.turn_start = Some(Instant::now());
                }
            }
            true
        }
        EventTag::AfterProviderResponse | EventTag::MessageEnd => {
            let is_assistant = v.get("kind").and_then(serde_json::Value::as_str)
                == Some("assistant")
                || v.get("role").and_then(serde_json::Value::as_str) == Some("assistant");
            if is_assistant {
                let text = assistant_text(&v);
                let Ok(mut s) = ctx.store.lock() else {
                    return false;
                };
                if let Some(usage) = v.get("usage") {
                    apply_usage(&mut s, usage);
                    // 单次 token 与速度指标（对齐官方 lib.rs:223-267）。
                    let output = usage
                        .get("output")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    s.last_turn_tokens = usage
                        .get("totalTokens")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or_else(|| s.last_context_tokens + output);
                    if let Some(start) = s.request_start.take() {
                        let secs = start.elapsed().as_secs_f64();
                        s.last_latency = Some(secs);
                    }
                    // tok/s 分母 = 消息自身流式跨度（OMP calculateTokensPerSecond：
                    // assistant.timestamp → end，不含请求排队与工具间隙），加 100ms
                    // 门槛防抖（OMP MIN_DURATION_MS）。不足门槛保留上一次读数。
                    let span = s
                        .turn_start
                        .map(|t| t.elapsed().as_secs_f64())
                        .unwrap_or(0.0);
                    if span >= 0.1 && output > 0 {
                        s.last_speed = Some(output as f64 / span);
                    }
                    s.turn_start = None;
                    // 60s 滑动窗口（TPM）。
                    let turn = s.last_turn_tokens;
                    s.recent.push_back((Instant::now(), turn));
                    s.first_token_at = None;
                }
                let snapshot = text.to_string();
                drop(s);
                ctx.history.push(&snapshot);
                true
            } else {
                false
            }
        }
        EventTag::ModelSelect => {
            let model = v
                .get("model")
                .or_else(|| v.get("id"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let model = model.to_string();
            if let Ok(mut s) = ctx.store.lock() {
                s.model_id = model;
            }
            true
        }
        EventTag::AgentStart => {
            if let Ok(mut s) = ctx.store.lock() {
                s.session_start = Some(Instant::now());
                s.rounds += 1;
                s.running = true;
            }
            true
        }
        EventTag::AgentEnd => {
            if let Ok(mut s) = ctx.store.lock() {
                s.running = false;
            }
            true
        }
        EventTag::BeforeProviderRequest => {
            // 请求计时起点（官方 lib.rs:201 同源）。
            if let Ok(mut s) = ctx.store.lock() {
                s.requests += 1;
                s.request_start = Some(Instant::now());
                s.first_token_at = None;
            }
            true
        }
        EventTag::MessageUpdate => {
            // 捕获首个非空 delta 作为 TTFT 终点（官方 lib.rs:207 同源）；
            // 同时累积字符数做实时 tok/s 估算（OMP meter.push 的轻量等价：
            // 无本地分词器，用 chars/4 近似 token，流式过程中持续更新）。
            let ev = v.get("assistantMessageEvent").unwrap_or(&v);
            let ty = ev
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let delta = ev
                .get("delta")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if matches!(ty, "text_delta" | "thinking_delta" | "toolcall_delta") && !delta.is_empty()
            {
                if let Ok(mut s) = ctx.store.lock() {
                    if s.first_token_at.is_none() {
                        s.first_token_at = Some(Instant::now());
                    }
                    s.inflight_chars += delta.chars().count() as u64;
                    // 实时速度：估算 token ÷ 消息流式跨度（OMP isStreaming 分支）。
                    if let Some(t0) = s.turn_start {
                        let secs = t0.elapsed().as_secs_f64();
                        if secs >= 0.1 {
                            let est = s.inflight_chars / 4;
                            if est > 0 {
                                s.last_speed = Some(est as f64 / secs);
                            }
                        }
                    }
                }
                // delta 显著变化时触发刷新（限流：每 200 字符一次），
                // 其余由 1s 定时线程兜底。
                let repaint = ctx
                    .store
                    .lock()
                    .map(|s| s.inflight_chars % 200 == 0)
                    .unwrap_or(false);
                return repaint;
            }
            false
        }
        EventTag::ToolExecutionStart => {
            if let Ok(mut s) = ctx.store.lock() {
                s.tools += 1;
            }
            true
        }
        EventTag::SessionInfoChanged => {
            // cwd / thinkingLevel / model 等会话元数据变化。
            let cwd = v
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let cwd = cwd.to_string();
            let thinking = v
                .get("thinkingLevel")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let thinking = thinking.to_string();
            let model_id = v
                .get("model")
                .and_then(|m| m.get("id"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let model_id = model_id.to_string();
            if let Ok(mut s) = ctx.store.lock() {
                if !cwd.is_empty() {
                    s.cwd = cwd;
                }
                if !thinking.is_empty() {
                    s.thinking_level = thinking;
                }
                if !model_id.is_empty() {
                    s.model_id = model_id;
                }
                // session 段：sessionId 前 8 位（OMP sessionSegment 同型）。
                let sid = v
                    .get("sessionId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if !sid.is_empty() {
                    s.session_id_short = sid.chars().take(8).collect();
                }
            }
            true
        }
        EventTag::SessionShutdown => {
            SHUTDOWN_FLAG.store(true, std::sync::atomic::Ordering::SeqCst);
            false
        }
        _ => false,
    }
}

/// FFI 事件回调：MessageEnd / ModelSelect / AgentStart / SessionInfoChanged。
///
/// 经 `event_handler!` 生成 trampoline；`user_data` 为 `Arc<EventContext>` 裸指针。
macro_rules! store_event_handler {
    ($name:ident) => {
        rpi_plugin_sdk::event_handler! {
            fn $name(event, _data) {
                let ctx_opt = unsafe { event_ctx(_data) };
                let Some(ctx) = ctx_opt else {
                    return 0;
                };
                let tag = event.tag();
                // 数据负载提取（对齐 rpi-run-stats）：message 类事件用
                // message_text（宿主只填 message 联合臂），其余用 data_text。
                let payload = match tag {
                    EventTag::MessageStart | EventTag::MessageUpdate | EventTag::MessageEnd => {
                        event.message_text().unwrap_or_default()
                    }
                    _ => event.data_text().unwrap_or_default(),
                };
                if on_event(&ctx, tag, &payload)
                    && ctx.settings.settings.status_enabled
                {
                    let need_ctx = {
                        let s = ctx.store.lock();
                        s.as_ref().map(|st| st.cwd.is_empty()).unwrap_or(false)
                    };
                    if need_ctx {
                        let (rc, body) = ctx.api.call(rpi_plugin_sdk::RuntimeActionId::GetExecutionContext, "{}");
                        if rc == 0 {
                            let _ = on_event(&ctx, EventTag::SessionInfoChanged, body.as_str());
                        }
                    }
                    // FR-1.2：数据变化后刷新状态栏（面板或降级 SetStatus）。
                    let text = crate::status::compose(&ctx);
                    let _ = crate::status::write_text(
                        &ctx.api,
                        ctx.settings.panel_available.load(std::sync::atomic::Ordering::SeqCst),
                        text.as_str(),
                    );
                }
                0
            }
        }
    };
}

store_event_handler!(on_message_end);
store_event_handler!(on_model_select);
store_event_handler!(on_agent_start);
/* BeforeAgentStart 回调：触发 brief（FR-2.1）。 */

rpi_plugin_sdk::event_handler! {
    fn on_before_agent_start_ffi(event, _data) {
        let ctx_opt = unsafe { event_ctx(_data) };
        let Some(_ctx) = ctx_opt else {
            return 0;
        };
        let Some(payload) = event.data_text() else {
            return 0;
        };
        if let Some(arc) = EventContext::global() { let p = payload.as_str(); crate::brief::on_before_agent_start(arc, p); }
        0
    }
}

rpi_plugin_sdk::event_handler! {
    fn on_input_ffi(event, _data) {
        let ctx_opt = unsafe { event_ctx(_data) };
        let Some(_ctx) = ctx_opt else {
            return 0;
        };
        let Some(payload) = event.data_text() else {
            return 0;
        };
        if crate::enhance::is_enhance_key(&payload, "f2") {
            if let Some(arc) = EventContext::global() { let p = payload.as_str(); crate::enhance::on_enhance_key(arc, p); }
            return rpi_plugin_sdk::EVENT_HANDLER_CLAIMED;
        }
        0
    }
}

/// 从裸 user_data 恢复 `&EventContext`（借用）。
///
/// SAFETY：指针由 register 的 `Arc::as_ptr` 产生；宿主保证回调期内
/// 该内存存活（T5.2 lifecycle 接管释放）。
unsafe fn event_ctx(ptr: *mut std::ffi::c_void) -> Option<&'static EventContext> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: 指针由 register 的 Arc::as_ptr 产生，宿主保证回调期内存活。
    let sref = unsafe { (ptr as *const EventContext).as_ref() }?;
    Some(unsafe { std::mem::transmute::<&EventContext, &'static EventContext>(sref) })
}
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
        (EventTag::MessageUpdate, on_message_end),
        (EventTag::BeforeProviderRequest, on_message_end),
        (EventTag::AfterProviderResponse, on_message_end),
        (EventTag::MessageStart, on_message_end),
        (EventTag::ToolExecutionStart, on_message_end),
        (EventTag::AgentStart, on_message_end),
        (EventTag::AgentEnd, on_message_end),
        (EventTag::ModelSelect, on_message_end),
        (EventTag::SessionInfoChanged, on_message_end),
        (EventTag::BeforeAgentStart, on_before_agent_start_ffi),
        (EventTag::SessionShutdown, on_message_end),
        (EventTag::Input, on_input_ffi),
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
            let text = crate::status::compose(&ctx);
            let _ = crate::status::write_text(
                &timer_api,
                ctx.settings
                    .panel_available
                    .load(std::sync::atomic::Ordering::SeqCst),
                text.as_str(),
            );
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

/// 宿主 begin_shutdown（reload/卸载前）：置停定时线程。
extern "C" fn begin_shutdown(_owner: *mut std::ffi::c_void) {
    SHUTDOWN_FLAG.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// 宿主 finish_shutdown：join 定时线程（skill：返回 0 才允许卸载库）。
extern "C" fn finish_shutdown(_owner: *mut std::ffi::c_void) -> i32 {
    SHUTDOWN_FLAG.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut slot) = TIMER_JOIN.lock() {
        if let Some(handle) = slot.take() {
            let _ = handle.join();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_api_dummy_smoke() {
        // dummy 构造器：不触宿主的合法 ActionApi（events 侧）。
        let api = dummy_action_api();
        assert!(api.user_data.is_null());
    }

    /// 测试占位：永不调用的空函数指针（合法构造，避免 mem::zeroed UB）。
    fn dummy_action_api() -> crate::llm::ActionApi {
        extern "C" fn noop_action(
            _id: u32,
            _args: rpi_plugin_sdk::StbStringRef,
            _out: *mut rpi_plugin_sdk::StbString,
            _ud: *mut std::ffi::c_void,
        ) -> i32 {
            -1
        }
        extern "C" fn noop_free(_s: rpi_plugin_sdk::StbString) {}
        crate::llm::ActionApi {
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
        assert_eq!(c.history.block(3), "hi");
    }

    #[test]
    fn after_provider_response_carries_usage() {
        // 数据源实测：AfterProviderResponse payload 用 role 而非 kind。
        let c = ctx();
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
        assert_eq!(c.history.block(3), "ok");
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
