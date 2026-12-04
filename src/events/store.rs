//! 会话状态快照（FR-1.1 数据采集结果）与 usage 增量解析。

use std::time::Instant;

#[derive(Debug, Default, Clone)]
pub struct StateStore {
    /// 最近一次模型 id（FR-1.1.1）。
    pub model_id: String,
    /// thinking level（FR-1.1.2）。
    pub thinking_level: String,
    /// cwd（FR-1.1.3）。
    pub cwd: String,
    /// 累计 input tokens，含 cache_write（FR-1.1.5 ⤵）。
    pub input_tokens: u64,
    /// 累计 output tokens（FR-1.1.5 ⤴）。
    pub output_tokens: u64,
    /// 累计 cache_read tokens（FR-1.1.5 💾）。
    pub cache_read_tokens: u64,
    /// 累计成本（FR-1.1.6）。
    pub cost_total: f64,
    /// 最近一次请求的上下文占用（FR-1.1.7）。
    pub last_context_tokens: u64,
    /// 会话计时起点（FR-1.1.8，AgentStart 重置）。
    pub session_start: Option<Instant>,
    /// 代理回合数（AgentStart 计数，对齐官方 ↻）。
    pub rounds: u64,
    /// Provider 请求次数（BeforeProviderRequest 计数，官方 ◇）。
    pub requests: u64,
    /// 工具执行次数（ToolExecutionStart 计数，官方 ⌘）。
    pub tools: u64,
    /// 当前请求计时起点（BeforeProviderRequest 设置，MessageEnd 清除）。
    pub request_start: Option<Instant>,
    /// 首个非空 delta 到达时刻（TTFT 测量）。
    pub first_token_at: Option<Instant>,
    /// 最近一次请求端到端延迟（秒，含 TTFT）。
    pub last_latency: Option<f64>,
    /// 最近一次请求的输出速度（tok/s，output/latency）。
    pub last_speed: Option<f64>,
    /// 最近一次请求的总 token 数（单次 token）。
    pub last_turn_tokens: u64,
    /// 60 秒滑动窗口：(完成时刻, 该请求总 token)。
    pub recent: std::collections::VecDeque<(Instant, u64)>,
    /// 首次消息文本更新前是否等待中（用于等待提示，FR-1.1.9 可选）。
    /// 代理是否在运行（AgentStart/AgentEnd 维护）。
    pub running: bool,
    /// 流式进行中已收到的可见字符数（delta 累积；用于实时 tok/s 估算）。
    pub inflight_chars: u64,
    /// 当前回合已估算 token 数（chars/4 近似，MessageEnd 由 usage 替换）。
    pub inflight_tokens_est: u64,
    /// 当前回合开始时刻（MessageStart assistant，运行中每秒 tick）。
    pub turn_start: Option<Instant>,
    /// 会话 id 前 8 位（session 段）。
    pub session_id_short: String,
}

/// 回调共享上下文：`user_data` 裸指针指向的内容。

/// 应用一次 usage 增量（FR-1.1.5/1.1.6/1.1.7）。
///
/// `usage` 为 assistant 消息的 usage 对象（serde camelCase）。
/// 字段缺失按 0 处理。
pub fn apply_usage(store: &mut StateStore, usage: &serde_json::Value) {
    let val = |key: &str| {
        usage
            .get(key)
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
    };
    store.input_tokens += (val("input") + val("cacheWrite")).max(0) as u64;
    store.output_tokens += val("output").max(0) as u64;
    store.cache_read_tokens += val("cacheRead").max(0) as u64;
    store.last_context_tokens = (val("input") + val("cacheRead") + val("cacheWrite")).max(0) as u64;
    if let Some(total) = usage
        .get("cost")
        .and_then(|c| c.get("total"))
        .and_then(serde_json::Value::as_f64)
    {
        store.cost_total += total;
    }
}


/// 从 assistant 消息 JSON 提取纯文本内容块。
pub fn assistant_text(message: &serde_json::Value) -> String {
    message
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| {
                    if b.get("type").and_then(serde_json::Value::as_str) == Some("text") {
                        b.get("text").and_then(serde_json::Value::as_str)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

