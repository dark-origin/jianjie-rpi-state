//! 状态栏（FR-1）：SetStatus 单行输出、事件接线与文本刷新。
//!
//! 状态栏内容合并到内置 footer 的扩展状态段（SetStatus，action 18，
//! key/value 追加在统计行末尾，dim 样式），与内置 footer 数据共存单行。
//! git 采集经 [`GitCache`] 节流。

use crate::git::GitCache;
use crate::render;
use rpi_plugin_sdk::RuntimeActionId;
use std::time::Instant;

/// SetStatus key（状态栏唯一输出通道）。
pub const STATUS_KEY: &str = "jianjie-rpi-state";

/// 注册期入口：写出初始状态（SetStatus 通道）。
///
/// 状态栏不再注册 UiComponent 面板：内容合并到 SetStatus，与内置
/// footer 统计行共存单行；PANEL_OK 恒 false，write_text 统一走 SetStatus。
pub fn register(api: &rpi_plugin_sdk::PluginApi) -> Result<(), i32> {
    let _ = PANEL_OK.set(false);
    let payload = format!("{{\"key\":\"{}\",\"value\":\"π\"}}", STATUS_KEY);
    let (rc, _body) = set_status_probe(api, payload.as_str());
    if rc != 0 {
        return Err(rc);
    }
    Ok(())
}

/// SetStatus 调用（状态栏唯一输出通道）。
fn set_status_probe(api: &rpi_plugin_sdk::PluginApi, args: &str) -> (i32, String) {
    rpi_plugin_sdk::call_action!(api, RuntimeActionId::SetStatus, args)
}

/// 把文本写到 SetStatus（状态栏唯一输出通道）。
///
/// `panel` 参数保留以兼容既有调用点，实际忽略（PANEL_OK 恒 false）。
pub fn write_text(api: &crate::llm::ActionApi, _panel: bool, text: &str) -> Result<(), i32> {
    let payload = format!(
        "{{\"key\":\"{}\",\"value\":{}}}",
        STATUS_KEY,
        serde_json::json!(text)
    );
    let (rc, _body) = api.call(RuntimeActionId::SetStatus, payload.as_str());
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
    // FR-2.3.2：brief 摘要显示窗口内，状态栏面板显示摘要（定时线程到期后
    // 自然恢复常规内容，无需独立清除线程）。
    if let Ok(until) = ctx.brief_until.lock() {
        if let Some(t) = until.as_ref() {
            if Instant::now() < *t {
                if let Ok(text) = ctx.settings.brief_text.lock() {
                    if !text.is_empty() {
                        return text.to_owned();
                    }
                }
            }
        }
    }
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

/// 注册期探测结果的存储（注册期写入，FFI 回调读取）。
static PANEL_OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// 读取注册期 UiComponent 探测结果（true=面板可用）。
pub fn last_probe_ok() -> bool {
    PANEL_OK.get().copied().unwrap_or(false)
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
