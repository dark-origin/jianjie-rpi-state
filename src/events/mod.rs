//! 事件订阅与数据采集（T2.1 + FFI 接线）。
//!
//! 按职责拆分：
//! - [`store`]：`StateStore` 会话状态快照、usage 增量、assistant 文本提取；
//! - [`dispatch`]：`on_event` 事件分发（更新 store / history）；
//! - [`registry`]：FFI 回调注册、全局句柄、1s 定时刷新线程与生命周期钩子。

pub mod dispatch;
pub mod registry;
pub mod store;

pub use dispatch::on_event;
pub use registry::{new_event_context, register, EventContext};
pub use store::{apply_usage, assistant_text, StateStore};
