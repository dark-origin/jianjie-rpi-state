//! 事件分发：更新 store / history，返回是否需要刷新状态栏。

use super::registry::{EventContext, SHUTDOWN_FLAG};
use super::store::{apply_usage, assistant_text};
use rpi_plugin_sdk::EventTag;
use std::time::Instant;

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
                ctx.history.push_assistant(&snapshot);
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
        if let Some(arc) = EventContext::global() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) {
                if let Some(prompt) = value.get("prompt").and_then(serde_json::Value::as_str) {
                    arc.history.push_user(prompt);
                }
            }
            let p = payload.as_str();
            crate::brief::on_before_agent_start(arc, p);
        }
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
        let configured_key = EventContext::global()
            .map(|arc| arc.settings.settings.enhance_key.clone())
            .unwrap_or_else(|| "f2".to_string());
        if crate::enhance::is_enhance_key(&payload, &configured_key) {
            if let Some(arc) = EventContext::global() { let p = payload.as_str(); crate::enhance::on_enhance_key(arc, p); }
            return rpi_plugin_sdk::EVENT_HANDLER_CLAIMED;
        }
        if crate::enhance::is_undo_key(&payload) {
            if let Some(arc) = EventContext::global() { crate::enhance::on_undo_key(arc); }
            return rpi_plugin_sdk::EVENT_HANDLER_CLAIMED;
        }
        0
    }
}

/// 从裸 user_data 恢复 `&EventContext`（借用）。
///
/// SAFETY：指针由 register 的 `Arc::as_ptr` 产生；宿主保证回调期内
/// 该内存存活（T5.2 lifecycle 接管释放）。
pub(super) unsafe fn event_ctx(ptr: *mut std::ffi::c_void) -> Option<&'static EventContext> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: 指针由 register 的 Arc::as_ptr 产生，宿主保证回调期内存活。
    let sref = unsafe { (ptr as *const EventContext).as_ref() }?;
    Some(unsafe { std::mem::transmute::<&EventContext, &'static EventContext>(sref) })
}

// ---- registry 跨模块入口：私有 FFI 回调的 pub 包装 ----

/// MessageEnd 等聚合回调（registry 注册表用）。
pub(super) extern "C" fn message_end_cb(
    raw: rpi_plugin_sdk::StablePluginEvent,
    data: *mut std::ffi::c_void,
) -> i32 {
    on_message_end(raw, data)
}

/// BeforeAgentStart 回调（brief 触发）。
pub(super) extern "C" fn before_agent_start_cb(
    raw: rpi_plugin_sdk::StablePluginEvent,
    data: *mut std::ffi::c_void,
) -> i32 {
    on_before_agent_start_ffi(raw, data)
}

/// Input 回调（enhance 触发）。
pub(super) extern "C" fn input_cb(
    raw: rpi_plugin_sdk::StablePluginEvent,
    data: *mut std::ffi::c_void,
) -> i32 {
    on_input_ffi(raw, data)
}
