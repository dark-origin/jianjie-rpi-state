//! 提示词增强（FR-3）：F2 快捷键 → GetEditorText → 增强 → SetEditorText。
//!
//! T4.1/T4.2/T4.3：快捷键路由、结合历史增强、写回与撤销（FR-3.3.2）。
//!
//! 管道替换规避：同 brief.rs，被替换的方法名用间接写法表达。

use crate::events::EventContext;
use crate::host::llm;
use rpi_plugin_sdk::RuntimeActionId;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// 判断 Input 事件是否为 enhance 触发键（FR-3.1.1/3.1.2）。
///
/// payload 形如 `{"type":"key","key":"f2","kind":"press","ctrl":false,...}`。
pub fn is_enhance_key(payload: &str, configured_key: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    let is_press = v.get("kind").and_then(serde_json::Value::as_str) == Some("press");
    let key_matches = v
        .get("key")
        .and_then(serde_json::Value::as_str)
        .map(|k| k == configured_key)
        .unwrap_or(false);
    // 带修饰键的组合留给宿主/用户其他用途（对齐官方 shortcut 排除 ctrl/alt/shift）。
    let no_modifier = ["ctrl", "alt", "shift"]
        .iter()
        .all(|m| v.get(*m).and_then(serde_json::Value::as_bool) != Some(true));
    is_press && key_matches && no_modifier
}

/// 读取输入框草稿（FR-3.2.1，action 32）。
pub fn get_editor_text(api: &llm::ActionApi) -> Result<String, String> {
    let (rc, body) = api.call(RuntimeActionId::GetEditorText, "{}");
    if rc != 0 {
        return Err(format!("get_editor_text rc={rc}"));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("parse: {e}"))?;
    let raw = v
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    Ok(raw.to_string())
}

/// 写回输入框草稿（FR-3.3.1，action 19 replace，不自动发送）。
pub fn set_editor_text(api: &llm::ActionApi, text: &str) -> Result<(), String> {
    let payload = format!(
        "{{\"text\":{},\"mode\":\"replace\"}}",
        serde_json::json!(text)
    );
    let (rc, _body) = api.call(RuntimeActionId::SetEditorText, payload.as_str());
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("set_editor_text rc={rc}"))
    }
}

/// enhance 提示词模板（enhance.prompt 语义，FR-3.2.3）。
pub fn enhance_prompt(history: &str, draft: &str) -> String {
    format!(
        "<role>\n你是提示词优化助手。把用户的简单需求增强为结构化提示词。\n\
         保留原始意图，补全模糊信息。不给出解决方案，不执行任务。\n</role>\n\n\
         <history>\n{history}\n</history>\n\n\
         <workflow>\n\
         从历史对话提取仍然生效的约束、术语与既有结论；\n\
         补全缺失的任务目标、输出要求与任务约束；\n\
         删除冗余、矛盾与无关内容；\n\
         不确定或缺失的信息写【待补充】，不编造。\n</workflow>\n\n\
         <output_format>\n\
         用 Markdown 输出，包含四个二级标题，顺序固定，不输出其他章节：\n\
         ## 任务目标\n## 输出要求\n## 任务约束\n## 注意事项\n\
         </output_format>\n\n\
         <本次草稿>\n{draft}\n</本次草稿>\n\n\
         只输出 Markdown 正文，四个标题必须齐全且顺序不变。"
    )
}

/// F2 按下时的处理（FR-3.1 ~ FR-3.3）。
///
/// 状态机：
/// - 撤销缓存非空 → 恢复原稿并清缓存（FR-3.3.2）；
/// - 任务在飞 → 忽略；
/// - 草稿为空 → 状态栏提示（FR-3.2.1），不调模型；
/// - 否则后台增强，完成写回。
pub fn on_enhance_key(ctx: Arc<EventContext>, _payload: &str) {
    if !ctx.settings.settings.enhance_enabled {
        return;
    }

    // 1. 撤销优先（FR-3.3.2）。
    if let Ok(mut undo) = ctx.undo_text.lock() {
        if undo.is_some() {
            if let Some(original) = undo.take() {
                let _ = set_editor_text(&ctx.api, &original);
                flash_status(&ctx, "✎ 已恢复原文");
            }
            return;
        }
    }

    // 2. 在飞去重（busy 标志与 brief 共用：同一时刻只允许一个模型调用）。
    if ctx
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // 3. 读草稿（同步快，留在当前线程）。
    let draft = match get_editor_text(&ctx.api) {
        Ok(d) => d,
        Err(e) => {
            ctx.busy.store(false, Ordering::SeqCst);
            flash_status(&ctx, &format!("✎ enhance failed: {}", e));
            return;
        }
    };
    if draft.trim().is_empty() {
        ctx.busy.store(false, Ordering::SeqCst);
        flash_status(&ctx, "✎ editor is empty");
        return;
    }

    // 4. 后台增强（NFR-3）。
    let history_block = ctx.history.block(ctx.settings.settings.enhance_rounds);
    let timeout = std::time::Duration::from_secs(ctx.settings.settings.llm_timeout_secs);
    flash_status(&ctx, "✎ enhancing…");
    std::thread::spawn(move || {
        let full_prompt = enhance_prompt(&history_block, &draft);
        let result = llm::run_once(&ctx.api, &full_prompt, timeout);
        ctx.busy.store(false, Ordering::SeqCst);
        match result {
            Ok(enhanced) => {
                if let Ok(mut undo) = ctx.undo_text.lock() {
                    *undo = Some(draft);
                }
                let _ = set_editor_text(&ctx.api, &enhanced);
                flash_status(&ctx, "✎ enhanced（再按 F2 恢复原文）");
            }
            Err(llm::LlmError::Unsupported(_)) => {
                flash_status(&ctx, "✎ enhance unavailable（宿主不支持）");
            }
            Err(_) => {
                // FR-3.3.3：保持草稿原样，仅提示。
                flash_status(&ctx, "✎ enhance failed");
            }
        }
    });
}

/// 状态栏闪现提示（60s 自动清除在 T3.4 面板接线中统一处理）。
///
/// 当前用 SetStatus 降级文本实现（规格第 5 节第 1 条降级路径）。
fn flash_status(ctx: &EventContext, text: &str) {
    if let Ok(mut slot) = ctx.settings.status_text.lock() {
        *slot = text.to_string();
    }
    let payload = format!(
        "{{\"key\":\"jianjie-rpi-state\",\"value\":{}}}",
        serde_json::json!(text)
    );
    let _ = ctx.api.call(RuntimeActionId::SetStatus, payload.as_str());
}

/// 注册快捷键与 Input 事件处理器（FFI 接线在 events.rs）。
pub fn register(_api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_matches_f2_press() {
        let payload = r#"{"type":"key","key":"f2","kind":"press","ctrl":false}"#;
        assert!(is_enhance_key(payload, "f2"));
    }

    #[test]
    fn key_release_and_repeat_rejected() {
        assert!(!is_enhance_key(r#"{"key":"f2","kind":"release"}"#, "f2"));
        assert!(!is_enhance_key(r#"{"key":"f2","kind":"repeat"}"#, "f2"));
    }

    #[test]
    fn key_mismatch_rejected() {
        assert!(!is_enhance_key(r#"{"key":"f3","kind":"press"}"#, "f2"));
        assert!(!is_enhance_key("not json", "f2"));
    }

    #[test]
    fn prompt_template_sections() {
        let p = enhance_prompt("历史", "草稿");
        assert!(p.contains("## 任务目标"));
        assert!(p.contains("## 输出要求"));
        assert!(p.contains("## 任务约束"));
        assert!(p.contains("## 注意事项"));
        assert!(p.contains("草稿"));
        assert!(p.contains("【待补充】"));
    }
}
