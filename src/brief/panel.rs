//! 摘要独立面板生命周期，位置为输入框上方 editor.above。

use crate::host::action::ActionApi;
use rpi_plugin_sdk::RuntimeActionId;

const PANEL_ID: &str = "jianjie-brief-summary";

/// 注册独立摘要面板并请求隐藏宿主内置 footer（仅此面板不请求隐藏）。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), String> {
    let args = serde_json::json!({
        "op": "register",
        "id": PANEL_ID,
        "type": "text",
        "slot": "editor.above",
        "width": 240,
        "maxHeight": 2,
        "border": false,
        "visible": false,
        "minScreenWidth": 60,
        "order": -100,
    });
    let (rc, body) =
        rpi_plugin_sdk::call_action!(api, RuntimeActionId::UiComponent, args.to_string().as_str());
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("摘要面板注册失败 rc={rc}: {body}"))
    }
}

/// 更新摘要文本并确保面板可见。
pub fn show(api: &ActionApi, text: &str) -> Result<(), String> {
    let update = serde_json::json!({"op":"update","id":PANEL_ID,"text":text});
    call(api, update)?;
    call(api, serde_json::json!({"op":"show","id":PANEL_ID}))?;
    Ok(())
}

/// 隐藏摘要面板但保留注册。
pub fn hide(api: &ActionApi) -> Result<(), String> {
    call(api, serde_json::json!({"op":"hide","id":PANEL_ID}))
}

fn call(api: &ActionApi, args: serde_json::Value) -> Result<(), String> {
    let payload = args.to_string();
    let (rc, body) = api.call(RuntimeActionId::UiComponent, &payload);
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("摘要面板操作失败 rc={rc}: {body}"))
    }
}
