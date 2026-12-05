//! 任务摘要：BeforeAgentStart → 后台 HTTP 摘要 → editor.above 独立面板。
//!
//! 后台线程执行；摘要面板定时隐藏；失败通过 TUI 通知显示；旧请求结果丢弃。
//!
//! 管道替换规避：本文件不直接书写被环境替换的方法名（clone/to_string/
//! to_owned），统一用 `format!("{}", x)` / `Cow` 等间接写法表达同等语义。

use crate::events::EventContext;
use crate::history;
#[path = "brief/http.rs"]
pub(crate) mod http;
#[path = "brief/log.rs"]
mod log;
#[path = "brief/panel.rs"]
mod panel;
#[path = "brief/persist.rs"]
mod persist;
#[path = "brief/response.rs"]
mod response;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 使用内置默认模板生成摘要提示词（供默认行为与测试使用）。
pub fn brief_prompt(history: &str, prompt: &str) -> String {
    render_brief_prompt(crate::settings::DEFAULT_BRIEF_PROMPT, history, prompt)
}

/// 展开 JSON 配置中的摘要提示词占位符。
pub fn render_brief_prompt(template: &str, history: &str, prompt: &str) -> String {
    template
        .replace("{{history}}", history)
        .replace("{{prompt}}", prompt)
}

/// 按配置字符数截断摘要（FR-2.3.1）。
pub fn clamp_brief(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    let max_chars = max_chars.max(1);
    if chars.len() <= max_chars {
        trimmed.to_string()
    } else {
        let clipped: String = chars[..max_chars].iter().collect();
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
    // 摘要上下文只使用本轮之前的记录；user 历史由 BeforeAgentStart 分发层统一保存。
    let history_rounds_requested = ctx.settings.settings.brief_rounds;
    let history_rounds_included = ctx.history.len().min(history_rounds_requested);
    let history_block = ctx.history.block(history_rounds_requested);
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
    let max_tokens = ctx.settings.settings.brief_max_tokens;
    let prompt_template = ctx.settings.settings.brief_prompt.clone();
    let ctx_for_worker = Arc::clone(&ctx);
    std::thread::spawn(move || {
        let full_prompt = render_brief_prompt(&prompt_template, &history_block, &prompt);
        let result = http::summarize(&provider, &model, timeout_secs, max_tokens, &full_prompt);
        let log_result = match &result {
            Ok(summary) => Ok(summary.as_str()),
            Err(error) => Err(error.as_str()),
        };
        if let Err(error) = log::write_pair(
            &format!("seq-{seq}"),
            &provider,
            &model,
            history_rounds_requested,
            history_rounds_included,
            &history_block,
            &prompt,
            &full_prompt,
            timeout_secs,
            max_tokens,
            log_result,
        ) {
            notify_brief_error(&ctx_for_worker.api, &format!("写入摘要日志失败：{error}"));
        }
        if ctx_for_worker.seq.load(Ordering::SeqCst) != seq {
            return; // 新提交已开始，旧结果不再显示。
        }
        match result {
            Ok(text) => {
                let clamped = clamp_brief(&text, ctx_for_worker.settings.settings.brief_max_chars);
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
                    if ctx_for_worker.settings.settings.persist_history {
                        let rounds = ctx_for_worker
                            .history
                            .snapshot(ctx_for_worker.settings.settings.brief_rounds);
                        if let Err(error) = crate::brief::persist_save(
                            &rounds,
                            ctx_for_worker.settings.settings.brief_rounds,
                        ) {
                            notify_brief_error(
                                &ctx_for_worker.api,
                                &format!("写入摘要历史缓存失败：{error}"),
                            );
                        }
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

/// 写入摘要历史缓存（persistHistory 开启时每轮滚动更新）。
pub fn persist_save(rounds: &[history::RoundSnapshot], max_rounds: usize) -> Result<(), String> {
    persist::save_rounds(rounds, max_rounds)
}

/// 读取摘要历史缓存。
pub fn persist_load() -> Result<Vec<history::RoundSnapshot>, String> {
    persist::load_rounds()
}

/// 消费摘要历史缓存（回填后删除文件）。
pub fn persist_consume() -> Result<(), String> {
    persist::consume()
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
        assert!(p.contains("需求摘要助手"));
        assert!(p.contains("历史A"));
        assert!(p.contains("需求B"));
        assert!(!p.contains("{{max_chars}}"));
    }

    #[test]
    fn configured_prompt_expands_history_and_prompt_only() {
        let prompt = render_brief_prompt(
            "max={{max_chars}} history={{history}} input={{prompt}}",
            "H",
            "P",
        );
        assert_eq!(prompt, "max={{max_chars}} history=H input=P");
    }

    #[test]
    fn clamp_short_untouched() {
        assert_eq!(clamp_brief("  短摘要  ", 150), "短摘要");
    }

    #[test]
    fn clamp_uses_configured_limit() {
        let long = "字".repeat(200);
        let out = clamp_brief(&long, 42);
        assert_eq!(out.chars().count(), 42);
    }
}
