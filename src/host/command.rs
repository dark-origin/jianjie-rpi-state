//! ActionApi 快照：宿主 outbound 调用能力的最小复制（duck-typed）。
//!
//! 从 `&PluginApi` 复制三个函数指针与 `user_data`（authoring 文档
//! 「注册上下文」节要求），`Copy`，可安全移交后台线程。命令回调
//! （拿不到 `&PluginApi`）经 [`snapshot`] / [`restore`] 在注册期与回调期
//! 传递同一快照。

use std::sync::atomic::{AtomicPtr, Ordering};

/// 宿主 outbound 函数指针快照（进程级单槽，注册期写入一次）。
static HOST_RUNTIME_ACTION: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
static HOST_FREE_STRING: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

/// 注册期快照宿主 outbound 指针（供命令回调使用）。
pub fn snapshot(api: &rpi_plugin_sdk::PluginApi) {
    HOST_RUNTIME_ACTION.store(api.runtime_action as *mut (), Ordering::SeqCst);
    HOST_FREE_STRING.store(api.free_string as *mut (), Ordering::SeqCst);
}

/// 从快照与本次回调的 user_data 组装 [`ActionApi`]。
///
/// SAFETY（调用方保证）：仅在宿主命令回调内使用；user_data 是本次注册的
/// runtime 桥句柄（CommandHandlerFn 契约），不跨注册缓存。
pub fn restore(user_data: *mut std::ffi::c_void) -> Option<crate::host::action::ActionApi> {
    let runtime_action = HOST_RUNTIME_ACTION.load(Ordering::SeqCst);
    let free_string = HOST_FREE_STRING.load(Ordering::SeqCst);
    if runtime_action.is_null() || free_string.is_null() {
        return None;
    }
    // SAFETY: 注册期由 snapshot 存入的合法函数指针，回调期只读。
    let runtime_action: rpi_plugin_sdk::RuntimeActionFn =
        unsafe { std::mem::transmute(runtime_action) };
    let free_string: rpi_plugin_sdk::FreeStringFn = unsafe { std::mem::transmute(free_string) };
    Some(crate::host::action::ActionApi { runtime_action, free_string, user_data })
}
