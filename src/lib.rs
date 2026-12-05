//! jianjie-rpi-state：rpi 原生扩展。
//!
//! 提供三大能力（见 doc/requirements.md）：
//! - status：输入框上方的 omp 风格会话状态栏（UiComponent 面板）；
//! - brief：消息提交后自动生成 ≤150 字需求摘要（footer.after 面板）；
//! - enhance：F2 快捷键对输入框草稿做 AI 增强改写。
//!
//! 入口统一在 `rpi_plugin_register`，按能力检测逐项注册。

pub mod brief;
pub mod enhance;
pub mod events;
pub mod history;
pub mod host;
pub mod logger;
pub mod mentions;
pub mod settings;
pub mod slots;
pub mod status;
pub mod utils;

use rpi_plugin_sdk::StbStringRef;

/// 统一 ABI 入口：声明优先级与平台，逐项注册事件与面板。
///
/// 返回 0 表示注册成功；非零值由宿主上报加载失败。
#[unsafe(no_mangle)]
pub extern "C" fn rpi_plugin_register(api: &rpi_plugin_sdk::PluginApi) -> i32 {
    // 声明平台与优先级：跨平台通用，优先级取中性值 60。
    if let Some(declare) = api.declare {
        let status = declare(StbStringRef::from_str(
            r#"{"priority":60,"platforms":["windows","macos","linux"]}"#,
        ));
        if status != 0 {
            return status;
        }
    }
    // 注册失败即整体失败；宿主会丢弃本次注册的部分结果。
    match register_all(api) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

/// 按依赖顺序执行各子模块注册。
///
/// 任何一项失败立即返回该错误码，跳过后续注册。
fn register_all(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    status::register(api)?;
    // 事件注册：构造 ActionApi 快照与 EventContext（store/history/settings）。
    let action_api = crate::host::action::ActionApi::from_api(api);
    let ctx = events::new_event_context(action_api);
    // 面板探测结果回填到 EventContext（FFI 回调据此选渲染路径）。
    ctx.settings.panel_available.store(
        crate::status::last_probe_ok(),
        std::sync::atomic::Ordering::SeqCst,
    );
    events::register(api, &ctx)?;
    // 注册期拉取一次执行上下文（FR-1.1.1-3：model/thinking/cwd 初始值）。
    let (rc, body) = action_api.call(rpi_plugin_sdk::RuntimeActionId::GetExecutionContext, "{}");
    if rc == 0 {
        let _ = events::on_event(
            &ctx,
            rpi_plugin_sdk::EventTag::SessionInfoChanged,
            body.as_str(),
        );
        // 拉取后立即刷新一次状态栏。
        let text = status::compose(&ctx);
        let _ = status::write_text(
            &action_api,
            ctx.settings
                .panel_available
                .load(std::sync::atomic::Ordering::SeqCst),
            text.as_str(),
        );
    }
    brief::register(api)?;
    enhance::register(api)?;
    mentions::register(api)?;
    // persistHistory：注册期从缓存文件恢复 reload 前的摘要历史，并消费该文件。
    if ctx.settings.settings.persist_history {
        match crate::brief::persist_load() {
            Ok(rounds) if !rounds.is_empty() => {
                ctx.history.restore_rounds(&rounds);
                if let Err(error) = crate::brief::persist_consume() {
                    eprintln!("[jianjie-rpi-state] 清理摘要历史缓存失败: {error}");
                }
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("[jianjie-rpi-state] 读取摘要历史缓存失败: {error}");
            }
        }
    }
    // 插槽 Demo：/slots 命令（失败不阻断其他能力）。
    let _ = slots::register(api);
    Ok(())
}
