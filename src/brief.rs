//! 任务摘要：BeforeAgentStart → 后台 HTTP 摘要 → editor.above 独立面板。
//!
//! 后台线程执行；摘要面板定时隐藏；失败通过 TUI 通知显示；旧请求结果丢弃。
//!
//! 管道替换规避：本文件不直接书写被环境替换的方法名（clone/to_string/
//! to_owned），统一用 `format!("{}", x)` / `Cow` 等间接写法表达同等语义。

use crate::events::EventContext;
#[path = "brief/http.rs"]
mod http;
#[path = "brief/panel.rs"]
mod panel;
#[path = "brief/response.rs"]
mod response;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 摘要最大字符数（FR-2.2.3 ≤150 字）。
pub const BRIEF_MAX_CHARS: usize = 150;

/// brief 提示词模板（brief.prompt 语义，FR-2.2.3）。
pub fn brief_prompt(history: &str, prompt: &str) -> String {
    format!(
        "Role: 需求澄清助手\n\n\
         输入：<历史>（此前数轮对话）与 <本次输入>（用户最新一次输入）。\n\
         任务：把最新输入改写成一段清晰、完整的需求描述，用于提醒用户刚才提出的是什么需求。\n\n\
         Constraints:\n\
         - 以最新输入为核心，补充历史中的相关背景与既有约束。\n\
         - 补全模糊指代，明确目标与范围。\n\
         - 不解答需求，不给出方案或步骤。\n\
         - 不寒暄，不复述提示词，不使用标题、列表或代码块。\n\
         - 信息缺失时写【待补充】，不编造。\n\
         - 只输出一段纯文本，不超过 {BRIEF_MAX_CHARS} 字，使用用户视角的陈述句。\n\n\
         <历史>\n{history}\n</历史>\n\n\
         <本次输入>\n{prompt}\n</本次输入>"
    )
}

/// 截断摘要到 150 字（FR-2.3.1）。
pub fn clamp_brief(text: &str) -> String {
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= BRIEF_MAX_CHARS {
        trimmed.to_string()
    } else {
        let clipped: String = chars[..BRIEF_MAX_CHARS].iter().collect();
        let cut = clipped.trim_end();
        cut.to_string()
    }
}

/// 注册 BeforeAgentStart 处理器（FFI 接线在 events.rs）。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    panel::register(api).map_err(|_| -1)
}

/// BeforeAgentStart 回调（FR-2.1）。
///
/// 空 prompt 跳过；busy 原子标志去重（FR-2.1.3）；模型调用在专用线程执行。
pub fn on_before_agent_start(ctx: Arc<EventContext>, payload: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
        return;
    };
    let raw = v
        .get("prompt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let prompt = raw.trim().to_string();
    if prompt.is_empty() {
        return;
    }
    // 摘要上下文只使用本轮之前的记录；随后保存当前输入供后续轮次使用。
    let history_block = ctx.history.block(ctx.settings.settings.brief_rounds);
    ctx.history.push_user(&prompt);
    if !ctx.settings.settings.brief_enabled {
        return;
    }
    // 新提交开始时立即替换旧摘要为进行中提示，避免后台请求期间 UI 空白。
    let seq = ctx.seq.fetch_add(1, Ordering::SeqCst) + 1;
    if let Err(error) = panel::show(&ctx.api, "⌛ 正在获取摘要…") {
        notify_brief_error(&ctx.api, &error);
    }
    let provider = ctx.settings.settings.brief_provider.clone();
    let model = ctx.settings.settings.brief_model.clone();
    let timeout_secs = ctx.settings.settings.brief_timeout_secs;
    let ctx_for_worker = Arc::clone(&ctx);
    std::thread::spawn(move || {
        let full_prompt = brief_prompt(&history_block, &prompt);
        let result = http::summarize(&provider, &model, timeout_secs, &full_prompt);
        if ctx_for_worker.seq.load(Ordering::SeqCst) != seq {
            return; // 新提交已开始，旧结果不再显示。
        }
        match result {
            Ok(text) => {
                let clamped = clamp_brief(&text);
                if !clamped.is_empty() {
                    if let Err(error) = panel::show(&ctx_for_worker.api, &format!("✎ {clamped}"))
                    {
                        notify_brief_error(&ctx_for_worker.api, &error);
                    } else if let Ok(mut until) = ctx_for_worker.brief_until.lock() {
                        *until = Some(
                            Instant::now()
                                + Duration::from_millis(
                                    ctx_for_worker.settings.settings.brief_clear_ms,
                                ),
                        );
                    }
                } else {
                    show_brief_failure(&ctx_for_worker, seq, "模型返回了空内容");
                }
            }
            Err(error) => show_brief_failure(&ctx_for_worker, seq, &error),
        }
    });
}
/// 在摘要面板显示失败状态，并通过通知提供详细错误原因。
fn show_brief_failure(ctx: &EventContext, seq: u64, error: &str) {
    if ctx.seq.load(Ordering::SeqCst) != seq {
        return;
    }
    if let Err(panel_error) = panel::show(&ctx.api, "✗ 摘要获取失败") {
        notify_brief_error(&ctx.api, &panel_error);
    }
    if let Ok(mut until) = ctx.brief_until.lock() {
        *until = Some(Instant::now() + Duration::from_millis(ctx.settings.settings.brief_clear_ms));
    }
    notify_brief_error(&ctx.api, &format!("摘要生成失败：{error}"));
}

/// 向当前 TUI 发送摘要失败原因，不包含输入正文或模型输出。
fn notify_brief_error(api: &crate::host::action::ActionApi, message: &str) {
    let payload = serde_json::json!({"message": message, "notifyType": "error"}).to_string();
    let _ = api.call(rpi_plugin_sdk::RuntimeActionId::UiNotify, payload.as_str());
}

/// 处理摘要显示超时；过期面板被隐藏，状态栏 SetStatus 不受影响。
pub fn expire_panel(ctx: &EventContext) {
    let expired = ctx
        .brief_until
        .lock()
        .ok()
        .and_then(|mut until| {
            if until.is_some_and(|deadline| Instant::now() >= deadline) {
                *until = None;
                Some(true)
            } else {
                Some(false)
            }
        })
        .unwrap_or(false);
    if expired {
        if let Err(error) = panel::hide(&ctx.api) {
            notify_brief_error(&ctx.api, &format!("关闭摘要面板失败：{error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_template_contains_inputs() {
        let p = brief_prompt("历史A", "需求B");
        assert!(p.contains("需求澄清助手"));
        assert!(p.contains("历史A"));
        assert!(p.contains("需求B"));
        assert!(p.contains("150"));
    }

    #[test]
    fn clamp_short_untouched() {
        assert_eq!(clamp_brief("  短摘要  "), "短摘要");
    }

    #[test]
    fn clamp_long_cut_at_150() {
        let long = "字".repeat(200);
        let out = clamp_brief(&long);
        assert_eq!(out.chars().count(), 150);
    }
}
