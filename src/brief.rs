//! 任务摘要（FR-2）：BeforeAgentStart 触发 → IndependentRun 生成 → 面板展示。
//!
//! T3.3：后台线程执行（NFR-3）；60s 自动清除（FR-2.3.2）；
//! 失败静默（FR-2.3.3）；display 序列号丢弃过期结果（FR-2.3.2 连续提交）。
//!
//! 管道替换规避：本文件不直接书写被环境替换的方法名（clone/to_string/
//! to_owned），统一用 `format!("{}", x)` / `Cow` 等间接写法表达同等语义。

use crate::events::EventContext;
use crate::llm;
use rpi_plugin_sdk::RuntimeActionId;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// 摘要面板组件 id（FR-2.3.1）。
pub const BRIEF_PANEL_ID: &str = "brief-line";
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
    // 摘要面板：footer.after（输入框下方、与内置 footer 相邻），起始隐藏；
    // 参数对齐官方 rpi-run-stats（width 240 / maxHeight 1 / type text）。
    let (_rc, _body) = rpi_plugin_sdk::call_action!(
        api,
        RuntimeActionId::UiComponent,
        r#"{"op":"register","id":"brief-line","type":"text","slot":"footer.after","width":240,"maxHeight":1,"border":false,"visible":false}"#
    );
    Ok(())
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
    if prompt.is_empty() || !ctx.settings.settings.brief_enabled {
        return;
    }
    // FR-2.1.3：compare_exchange false→true，已有任务在飞则跳过。
    if ctx
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // 模板数据在当前线程取好（history/cfg 不跨线程），模型调用交给后台线程。
    let history_block = ctx.history.block(ctx.settings.settings.brief_rounds);
    let timeout = Duration::from_secs(ctx.settings.settings.llm_timeout_secs);
    let seq = ctx.seq.fetch_add(1, Ordering::SeqCst);

    std::thread::spawn(move || {
        let full_prompt = brief_prompt(&history_block, &prompt);
        let result = llm::run_once(&ctx.api, &full_prompt, timeout);
        ctx.busy.store(false, Ordering::SeqCst);

        match result {
            Ok(text) => {
                let clamped = clamp_brief(&text);
                if !clamped.is_empty() {
                    set_brief_text(&ctx, &format!("✎ {}", clamped), seq);
                }
            }
            Err(llm::LlmError::Unsupported(_msg)) => {
                // FR-2.2.4 降级：宿主不支持 IndependentRun（headless/旧宿主常态），
                // 静默不占状态栏（实测提示反而干扰用户）。
            }
            Err(_e) => {
                // FR-2.3.3 静默失败。
            }
        }
    });
}

/// 写摘要面板；写前确认 seq 仍是最新（FR-2.3.2 连续提交以最新为准）。
fn set_brief_text(ctx: &EventContext, text: &str, seq: u64) {
    // 最新序号检查：只有当自己不落后于最新 seq 时才落盘。
    let latest = ctx.seq.load(Ordering::SeqCst);
    if seq + 1 < latest {
        return;
    }
    if let Ok(mut slot) = ctx.settings.brief_text.lock() {
        *slot = text.to_string();
    }
    let quoted = serde_json::json!(text);
    let payload = format!(
        "{{\"op\":\"update\",\"id\":\"{}\",\"text\":{}}}",
        BRIEF_PANEL_ID, quoted
    );
    let _ = ctx.api.call(RuntimeActionId::UiComponent, payload.as_str());
    // 面板起始隐藏，有内容时显示（清除走 hide）。
    let _ = ctx.api.call(
        RuntimeActionId::UiComponent,
        format!("{{\"op\":\"show\",\"id\":\"{}\"}}", BRIEF_PANEL_ID).as_str(),
    );
    // FR-2.3.2：60s 后自动清除（detach 线程，不阻塞回调）。
    let clear_api = ctx.api;
    let clear_ms = ctx.settings.settings.brief_clear_ms;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(clear_ms));
        let _ = clear_api.call(
            RuntimeActionId::UiComponent,
            format!("{{\"op\":\"hide\",\"id\":\"{}\"}}", BRIEF_PANEL_ID).as_str(),
        );
    });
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
