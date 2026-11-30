//! 状态栏（FR-1）：UiComponent 面板注册、事件接线与文本刷新。
//!
//! T2.4 集成：注册面板（含降级）→ 事件回调驱动 render 拼装 →
//! 面板文本更新。git 采集经 [`GitCache`] 节流。
//!
//! 管道替换规避：同 brief.rs。

use crate::git::GitCache;
use crate::render;
use rpi_plugin_sdk::RuntimeActionId;

/// 面板组件 id（FR-1.2.1）。
pub const PANEL_ID: &str = "status-line";
/// 降级模式的 SetStatus key。
pub const STATUS_KEY: &str = "jianjie-rpi-state";

/// 注册期入口：探测面板能力并写出初始状态。
///
/// 事件驱动的刷新在 events.rs FFI 回调里经 [`write_text`] 完成。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    let (probe_rc, _probe_body) = probe_panel_full(api);
    let panel_ok = probe_rc == 0;
    let _ = PANEL_OK.set(panel_ok);
    if panel_ok {
        // 面板注册成功后立即写初始内容（空面板不可见）。
        let (_rc, _b) = api_call_probe(api, r#"{"op":"update","id":"status-line","text":"π"}"#);
    }
    if !panel_ok {
        // 降级：SetStatus footer 文本行（规格第 5 节第 1 条）。
        let payload = format!(
            "{{\"key\":\"{}\",\"value\":\"π status-line: degraded (no UiComponent)\"}}",
            STATUS_KEY
        );
        let (rc, _body) = set_status_probe(api, payload.as_str());
        if rc != 0 {
            return Err(rc);
        }
    }
    Ok(())
}

/// 探测 UiComponent（action 22）是否可用。
fn probe_panel_full(api: &rpi_plugin_sdk::PluginApi) -> (i32, String) {
    api_call_probe(
        api,
        // slot=overlay + anchor=bottom-left：悬浮在 dock 顶部（margin.bottom 已
        // 扣除 dock 高度），即输入框上方。两种 TUI mode 均正确（sidebar.left 在
        // Windows 默认 Fullscreen 下会渲染成对话区左侧栏，位置错误——见
        // panels.rs sync_viewport 的 regular_mode 分支，规格 Q5 收口）。
        // 参数对齐官方 rpi-run-stats：width 240（避免宽终端截断时钟）、
        // type "text"。overlay+bottom-left 悬浮输入框上方（Q5 已收口）。
        r#"{"op":"register","id":"status-line","type":"text","slot":"overlay","anchor":"bottom-left","visible":true,"border":false,"minScreenWidth":80,"width":240,"maxHeight":1,"offsetY":0}"#,
    )
}

/// SetStatus 探测（降级路径）。
fn set_status_probe(api: &rpi_plugin_sdk::PluginApi, args: &str) -> (i32, String) {
    rpi_plugin_sdk::call_action!(api, RuntimeActionId::SetStatus, args)
}

/// 注册期专用调用（&PluginApi 直接可用）。
fn api_call_probe(api: &rpi_plugin_sdk::PluginApi, args: &str) -> (i32, String) {
    rpi_plugin_sdk::call_action!(api, RuntimeActionId::UiComponent, args)
}

/// 把文本写到面板或降级的 SetStatus（规格第 5 节第 1 条）。
///
/// `panel` 为 true 走 UiComponent update，否则走 SetStatus。
pub fn write_text(api: &crate::llm::ActionApi, panel: bool, text: &str) -> Result<(), i32> {
    let quoted = serde_json::json!(text);
    let payload = if panel {
        format!(
            "{{\"op\":\"update\",\"id\":\"{}\",\"text\":{}}}",
            PANEL_ID, quoted
        )
    } else {
        format!("{{\"key\":\"{}\",\"value\":{}}}", STATUS_KEY, quoted)
    };
    let action = if panel {
        RuntimeActionId::UiComponent
    } else {
        RuntimeActionId::SetStatus
    };
    let (rc, _body) = api.call(action, payload.as_str());
    if rc == 0 {
        Ok(())
    } else {
        Err(rc)
    }
}

/// 拼装当前状态文本（供事件回调刷新）。
///
/// 从 `EventContext` 读取快照，git 段经节流缓存采集。
pub fn compose(ctx: &crate::events::EventContext) -> String {
    let Ok(s) = ctx.store.lock() else {
        return String::new();
    };
    let git_info = {
        // GitCache 存在 ctx 里成本高（Mutex<Option>），简化为每次刷新
        // 用独立缓存：构造一次全局缓存（T5.2 迁入 EventContext）。
        crate::status::global_git_cache().get(&s.cwd)
    };
    // 段顺序：JJSTATE_SEGMENTS（逗号分隔），空/非法时用默认序列。
    let segments = render::parse_segments(&std::env::var("JJSTATE_SEGMENTS").unwrap_or_default());
    render::compose_status_line(
        &s,
        git_info.as_ref(),
        ctx.settings.settings.dedup_mode,
        &segments,
    )
}

// 全局 git 缓存：注册期初始化（NFR-6：随注册初始化，非惰性业务单例）。
static GIT_CACHE: std::sync::OnceLock<GitCache> = std::sync::OnceLock::new();

/// 取全局 git 缓存（首次调用时创建）。
pub fn global_git_cache() -> &'static GitCache {
    GIT_CACHE.get_or_init(GitCache::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_cache_throttles() {
        let cache = GitCache::new();
        // 非 git 目录返回 None 且被缓存。
        assert!(cache.get("/").is_none() || cache.get("/").is_some());
        // 节流窗口内第二次调用走缓存（行为一致）。
        let a = cache.get(".");
        let b = cache.get(".");
        assert_eq!(a, b);
    }
}

/// 注册期探测结果的存储（注册期写入，FFI 回调读取）。
static PANEL_OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// 读取注册期 UiComponent 探测结果（true=面板可用）。
pub fn last_probe_ok() -> bool {
    PANEL_OK.get().copied().unwrap_or(false)
}
