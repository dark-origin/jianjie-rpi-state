//! ActionApi：宿主 outbound 调用能力的最小快照。
//!
//! `Copy`：函数指针与不透明指针，无所有权；生命周期由宿主注册保证
//! （reload 期间宿主保留旧映像回调上下文，见 authoring 文档）。可经
//! [`crate::host::command`] 在注册期快照、命令回调期恢复。

/// 宿主 outbound 调用能力的最小快照（duck-typed，见 SDK callbacks.rs FakeHost）。
#[derive(Clone, Copy)]
pub struct ActionApi {
    /// `PluginApi::runtime_action` 函数指针。
    pub runtime_action: rpi_plugin_sdk::RuntimeActionFn,
    /// `PluginApi::free_string` 函数指针。
    pub free_string: rpi_plugin_sdk::FreeStringFn,
    /// `PluginApi::user_data` 不透明指针。
    pub user_data: *mut std::ffi::c_void,
}

// SAFETY: 三个字段都是宿主提供的稳定值；user_data 按宿主 API 约定可在
// 任意线程用于 runtime_action 调用（authoring 文档「从工作线程调用同步
// runtime action」节明确允许）。
unsafe impl Send for ActionApi {}
unsafe impl Sync for ActionApi {}

impl ActionApi {
    /// 从注册期 `&PluginApi` 复制 outbound 快照。
    pub fn from_api(api: &rpi_plugin_sdk::PluginApi) -> Self {
        Self {
            runtime_action: api.runtime_action,
            free_string: api.free_string,
            user_data: api.user_data,
        }
    }

    /// 调用一个 runtime action，返回 `(rc, body)`。
    ///
    /// 与 `call_action!` 等价，但接受自持快照，可在任意线程调用。
    pub fn call(&self, id: rpi_plugin_sdk::RuntimeActionId, args: &str) -> (i32, String) {
        let mut out = rpi_plugin_sdk::StbString::empty();
        let rc = (self.runtime_action)(
            u32::from(id),
            rpi_plugin_sdk::StbStringRef::from_str(args),
            &mut out,
            self.user_data,
        );
        // SAFETY: 宿主为本次调用写入 out 并移交插件；读出后经宿主
        // free_string 归还分配（SDK call_action! 相同契约）。
        let text = unsafe { out.to_string_lossy() };
        unsafe { (self.free_string)(out) };
        (rc, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_api_is_copy() {
        // 静态确认 ActionApi 可 Copy（跨线程移交的前提）。
        fn assert_copy<T: Copy>() {}
        assert_copy::<ActionApi>();
    }
}
