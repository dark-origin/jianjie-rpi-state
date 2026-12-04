//! 插槽选择器（FR-Slots）：`/slots` 命令驱动，验证 0.36 TUI 槽位全集。
//!
//! 宿主（rpi-cli 0.36.0 / rpi-extensions 0.36.0）支持的 dock 槽位
//! （status.rs `component` 解析）：
//! - `footer.after` → Footer 布局：内置 footer 下方一行；
//! - `editor.above` → EditorAbove 布局：输入框上方（0.36 新增）；
//! - `editor.below` → EditorBelow 布局：输入框下方、footer 之上（0.36 新增）；
//! - `sidebar.left/right`、`overlay` → 侧栏与浮动（不进本 demo 选择器）。
//!
//! 0.36 新增能力：
//! - `anchor` 支持 top-left / top-center / top-right 等三向对齐（DockedPanels
//!   `align_row`）；
//! - `footerVisibility`（full/context/hidden）请求内置 footer 显示级别，
//!   `--tui-footer auto`（默认）时聚合所有可见 dock 面板的请求取最大值。
//!
//! 交互流程：`/slots` → selector 列出槽位+对齐+footer 可见性 → 选中后注册
//! 面板、写示例文本、按需请求隐藏内置 footer（切换时全部还原）。

use crate::host::action::ActionApi;
use rpi_plugin_sdk::{RuntimeActionId, StbString, StbStringRef};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;

/// 当前活跃面板（slot 名；None=未选择）。
static ACTIVE_SLOT: Mutex<Option<&'static str>> = Mutex::new(None);

/// 槽位清单：`(slot, 默认 anchor, 说明)`。
const SLOTS: &[(&str, &str, &str)] = &[
    ("editor.above", "top-left", "输入框上方（0.36 新增）"),
    ("editor.above", "top-center", "输入框上方 · 居中"),
    ("editor.above", "top-right", "输入框上方 · 居右"),
    ("editor.below", "top-left", "输入框下方（0.36 新增）"),
    ("editor.below", "top-center", "输入框下方 · 居中"),
    ("editor.below", "top-right", "输入框下方 · 居右"),
    ("footer.after", "top-left", "内置 footer 下方一行"),
    ("footer.after", "top-center", "内置 footer 下方 · 居中"),
    ("set-status", "", "降级：SetStatus footer 追加文本"),
];

/// 面板 id 前缀。
const PANEL_PREFIX: &str = "slots-demo";
/// 演示隐藏内置 footer 时给面板加的 footerVisibility。
const HIDE_FOOTER_SLOT: &str = "footer.after";

// 宿主 outbound 函数指针：命令回调拿不到 &PluginApi，注册期先快照。
static HOST_RUNTIME_ACTION: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
static HOST_FREE_STRING: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

/// 注册期快照宿主 outbound 指针（仅供命令回调使用）。
pub fn snapshot_host_api(api: &rpi_plugin_sdk::PluginApi) {
    HOST_RUNTIME_ACTION.store(api.runtime_action as *mut (), Ordering::SeqCst);
    HOST_FREE_STRING.store(api.free_string as *mut (), Ordering::SeqCst);
}

/// 从快照与本次回调的 user_data 组装 ActionApi。
fn host_api(user_data: *mut std::ffi::c_void) -> Option<ActionApi> {
    let runtime_action = HOST_RUNTIME_ACTION.load(Ordering::SeqCst);
    let free_string = HOST_FREE_STRING.load(Ordering::SeqCst);
    if runtime_action.is_null() || free_string.is_null() {
        return None;
    }
    // SAFETY: 注册期由 snapshot_host_api 存入的合法函数指针，回调期只读。
    let runtime_action: rpi_plugin_sdk::RuntimeActionFn =
        unsafe { std::mem::transmute(runtime_action) };
    let free_string: rpi_plugin_sdk::FreeStringFn = unsafe { std::mem::transmute(free_string) };
    Some(ActionApi { runtime_action, free_string, user_data })
}

/// 注册期入口：注册 `/slots` 斜杠命令。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    snapshot_host_api(api);
    let Some(register_command) = api.register_command else {
        return Ok(()); // 老宿主无命令注册：demo 静默跳过。
    };
    let rc = register_command(
        StbStringRef::from_str("slots"),
        StbStringRef::from_str("插槽 Demo：选择 TUI 槽位/对齐/隐藏 footer 并输出示例内容"),
        slots_command_handler,
    );
    if rc != 0 {
        return Err(rc);
    }
    Ok(())
}

/// 写出 JSON 响应；写失败返回 1（宿主按空响应处理）。
fn write_output(out: *mut StbString, text: &str) -> i32 {
    // SAFETY: 本次调用的输出槽位有效且独占。
    let mut output = unsafe { rpi_plugin_sdk::callbacks::Output::from_raw(out) };
    i32::from(!output.write(text.to_owned()))
}

/// `/slots` 命令 FFI 回调：首帧返回 selector，提交帧按所选槽位注册面板。
extern "C" fn slots_command_handler(
    args_json: StbStringRef,
    out: *mut StbString,
    user_data: *mut std::ffi::c_void,
) -> i32 {
    // SAFETY: 宿主保证本次调用期内 args_json 与输出槽位有效。
    let args_text = unsafe { args_json.as_str() }.to_owned();
    let parsed: serde_json::Value = serde_json::from_str(&args_text).unwrap_or_default();

    // 首帧（无 action）：弹 selector。value 编码为 "slot|anchor|hide"。
    let Some(_action) = parsed.get("action").and_then(|v| v.as_str()) else {
        let items: Vec<serde_json::Value> = SLOTS
            .iter()
            .map(|(slot, anchor, desc)| {
                let hide = if *slot == HIDE_FOOTER_SLOT { "1" } else { "0" };
                let anchor = if anchor.is_empty() { "-" } else { anchor };
                serde_json::json!({
                    "value": format!("{slot}|{anchor}|{hide}"),
                    "label": slot,
                    "description": format!("{desc}（选中将隐藏内置 footer）"),
                })
            })
            .collect();
        let reply = serde_json::json!({
            "kind": "selector",
            "title": "选择状态栏槽位（对齐 / 是否隐藏内置 footer）",
            "items": items,
        });
        return write_output(out, &reply.to_string());
    };

    // 提交帧：{"action":"select","value":"slot|anchor|hide"}。
    let Some(raw) = parsed.get("value").and_then(|v| v.as_str()) else {
        return 0;
    };
    let parts: Vec<&str> = raw.split('|').collect();
    let (slot, anchor, hide) = match parts.as_slice() {
        [s, a, h] => (*s, *a, *h == "1"),
        _ => return 0,
    };
    let mut note = String::new();
    if let Some(api) = host_api(user_data) {
        note = apply_slot(&api, slot, anchor, hide);
    }
    let reply = serde_json::json!({
        "kind": "message",
        "text": if note.is_empty() {
            format!("slots-demo：已在 `{slot}`（{anchor}）输出示例内容")
        } else {
            note
        },
    });
    write_output(out, &reply.to_string())
}

/// 把示例内容写到所选槽位；返回给用户的反馈文本（含失败原因）。
fn apply_slot(api: &ActionApi, slot: &str, anchor: &str, hide: bool) -> String {
    // 还原：清理旧面板、旧 SetStatus、恢复内置 footer。
    if let Ok(mut active) = ACTIVE_SLOT.lock() {
        if let Some(prev) = active.take() {
            let payload =
                serde_json::json!({"op":"remove","id":format!("{PANEL_PREFIX}-{prev}")});
            let _ = api.call(RuntimeActionId::UiComponent, payload.to_string().as_str());
        }
    }
    let _ = api.call(
        RuntimeActionId::SetStatus,
        serde_json::json!({"key": PANEL_PREFIX, "value": ""})
            .to_string()
            .as_str(),
    );
    // set-status：SetStatus 追加文本行，不动内置 footer。
    if slot == "set-status" {
        let payload = serde_json::json!({
            "key": PANEL_PREFIX,
            "value": "slots-demo · SetStatus footer 追加文本",
        });
        let _ = api.call(RuntimeActionId::SetStatus, payload.to_string().as_str());
        return "slots-demo：已在 SetStatus 位置（footer 统计行末尾追加）输出示例内容".into();
    }
    // 面板槽位：register（含 anchor 与可选 footerVisibility）→ update。
    let id = format!("{PANEL_PREFIX}-{slot}");
    let mut register_args = serde_json::json!({"op":"register","id":id,"type":"text",
        "slot":slot,"width":240,"maxHeight":2,"border":false,
        "visible":true,"minScreenWidth":60});
    if !anchor.is_empty() && anchor != "-" {
        register_args["anchor"] = serde_json::json!(anchor);
    }
    if hide {
        // 0.36：请求内置 footer 隐藏（--tui-footer auto 时生效）。
        register_args["footerVisibility"] = serde_json::json!("hidden");
    }
    let (rc, body) = api.call(RuntimeActionId::UiComponent, register_args.to_string().as_str());
    if rc != 0 {
        return format!("slots-demo：`{slot}` 注册失败 rc={rc}：{body}");
    }
    let text = sample_text(slot, anchor);
    let update = serde_json::json!({"op":"update","id":id,"text":text});
    let _ = api.call(RuntimeActionId::UiComponent, update.to_string().as_str());
    if let Ok(mut active) = ACTIVE_SLOT.lock() {
        let key: &'static str = SLOTS
            .iter()
            .find(|(s, _, _)| *s == slot)
            .map(|(s, _, _)| *s)
            .unwrap_or("");
        if !key.is_empty() {
            *active = Some(key);
        }
    }
    if hide {
        format!(
            "slots-demo：已在 `{slot}`（{anchor}）输出示例内容，并请求隐藏内置 footer（需 --tui-footer auto）"
        )
    } else {
        format!("slots-demo：已在 `{slot}`（{anchor}）输出示例内容")
    }
}

/// 槽位示例文本。
fn sample_text(slot: &str, anchor: &str) -> String {
    match slot {
        "editor.above" => {
            format!("slots-demo · editor.above · {anchor} · 第 2 行")
        }
        "editor.below" => {
            format!("slots-demo · editor.below · {anchor} · 第 2 行")
        }
        "footer.after" => {
            format!("slots-demo · footer.after · {anchor}")
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_table_matches_host_supported_slots() {
        // 全部 slot 值都能被宿主 0.36 status.rs 解析（另含 set-status 降级项）。
        for (slot, _, _) in SLOTS {
            assert!(
                matches!(*slot, "footer.after" | "editor.above" | "editor.below" | "set-status"),
                "未知槽位 {slot}"
            );
        }
    }

    #[test]
    fn hide_option_only_on_footer_after() {
        for (slot, _, _) in SLOTS {
            if *slot != HIDE_FOOTER_SLOT && *slot != "set-status" {
                // 非 footer.after 的选择项不携带隐藏选项（hide=0）。
                let desc_has_hide = SLOTS
                    .iter()
                    .any(|(s, _, d)| *s == *slot && d.contains("隐藏内置 footer"));
                assert!(!desc_has_hide || *slot == HIDE_FOOTER_SLOT);
            }
        }
    }

    #[test]
    fn sample_text_has_content_for_panel_slots() {
        for (slot, anchor, _) in SLOTS {
            if *slot != "set-status" {
                let text = sample_text(slot, anchor);
                assert!(!text.is_empty(), "{slot} 示例文本为空");
                assert!(text.contains(slot), "{slot} 示例文本不含槽位名");
            }
        }
    }
}
