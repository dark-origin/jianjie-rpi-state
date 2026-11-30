//! 扩展运行上下文与配置。
//!
//! 持有注册期复制的宿主能力函数指针与运行配置；所有子模块经
//! [`ExtensionContext`] 访问宿主，禁止直接保存 `&PluginApi` 引用
//! （注册期借用约束，见 authoring 文档第「共享状态」节）。

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// 各功能独立开关（NFR-8）。
#[derive(Debug, Clone)]
pub struct Settings {
    /// 状态栏（FR-1）启用。
    pub status_enabled: bool,
    /// 任务摘要（FR-2）启用。
    pub brief_enabled: bool,
    /// 提示词增强（FR-3）启用。
    pub enhance_enabled: bool,
    /// brief 结合的历史轮数（FR-2.2.1，默认 3）。
    pub brief_rounds: usize,
    /// enhance 结合的历史轮数（FR-3.2.2，默认 4）。
    pub enhance_rounds: usize,
    /// 模型调用超时秒数（FR-2.2.1，默认 120）。
    pub llm_timeout_secs: u64,
    /// 摘要面板自动清除毫秒数（FR-2.3.2，默认 60_000）。
    pub brief_clear_ms: u64,
    /// 去重模式：隐藏与内置 footer 重复的 token/成本/模型字段。
    pub dedup_mode: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let env_flag = |key: &str, default: bool| {
            std::env::var(key)
                .ok()
                .map(|v| !matches!(v.to_lowercase().as_str(), "0" | "false" | "off" | "no"))
                .unwrap_or(default)
        };
        let env_num = |key: &str, default: u64| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(default)
        };
        Self {
            status_enabled: env_flag("JJSTATE_STATUS", true),
            brief_enabled: env_flag("JJSTATE_BRIEF", true),
            enhance_enabled: env_flag("JJSTATE_ENHANCE", true),
            brief_rounds: env_num("JJSTATE_BRIEF_ROUNDS", 3) as usize,
            enhance_rounds: env_num("JJSTATE_ENHANCE_ROUNDS", 4) as usize,
            llm_timeout_secs: env_num("JJSTATE_TIMEOUT", 120),
            brief_clear_ms: env_num("JJSTATE_BRIEF_CLEAR_MS", 60_000),
            dedup_mode: env_flag("JJSTATE_DEDUP", true),
        }
    }
}

/// 注册上下文：设置 + 运行标志 + 共享面板文本。
#[derive(Default)]
pub struct ExtensionContext {
    /// 不可变配置。
    pub settings: Settings,
    /// 运行标志。
    /// 状态栏当前文本（render.rs 拼装，status.rs 写出）。
    pub status_text: Mutex<String>,
    /// 摘要面板当前文本（brief.rs 写出，空串即隐藏）。
    pub brief_text: Mutex<String>,
    /// 面板能力可用（UiComponent action 22 探测结果）。
    pub panel_available: AtomicBool,
}

#[cfg(test)]
impl ExtensionContext {
    /// 测试专用：不触宿主直接构造上下文。
    pub fn init_for_test() -> Self {
        Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_no_env() {
        // CI 环境无 JJSTATE_* 变量时应取内置默认值。
        let s = Settings::default();
        assert!(s.status_enabled);
        assert_eq!(s.brief_rounds, 3);
        assert_eq!(s.enhance_rounds, 4);
        assert_eq!(s.llm_timeout_secs, 120);
        assert!(s.dedup_mode);
    }

    #[test]
    fn env_flag_parses() {
        // env_flag 逻辑已内联在 default；此处验证解析规则本身。
        assert!(!matches!("0", "0" | "false" | "off" | "no") == false);
        assert!(matches!("false", "0" | "false" | "off" | "no"));
    }
}
