//! 历史缓存（T3.1，FR-2.2.2）：滚动保留最近 N 轮 assistant 文本。
//!
//! 截断规则（对齐 OMP prompt-assist）：单条 1500 字符；历史总块
//! 8000 字符，超出时保头 60% + 尾 40%，中间标注省略量。

use std::sync::Mutex;

/// 单条消息最大字符数。
const MAX_MESSAGE_CHARS: usize = 1500;
/// 历史总块最大字符数。
const MAX_HISTORY_CHARS: usize = 8000;

/// 会话历史缓存（每次注册独立实例，NFR-6）。
#[derive(Default)]
pub struct History {
    /// 最近轮次的 assistant 文本（旧→新）。
    inner: Mutex<Vec<String>>,
}

/// 单条截断：超 1500 字符保头 70% 尾 30%（标注省略）。
pub fn truncate_message(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_MESSAGE_CHARS {
        return text.to_owned();
    }
    let head = MAX_MESSAGE_CHARS * 7 / 10;
    let tail = MAX_MESSAGE_CHARS * 3 / 10;
    let omitted = chars.len() - head - tail;
    format!(
        "{}…[省略{}字符]…{}",
        chars[..head].iter().collect::<String>(),
        omitted,
        chars[chars.len() - tail..].iter().collect::<String>()
    )
}

/// 总块截断：超 8000 字符保头 60% 尾 40%（FR-2.2.2）。
pub fn truncate_block(block: &str) -> String {
    let chars: Vec<char> = block.chars().collect();
    if chars.len() <= MAX_HISTORY_CHARS {
        return block.to_owned();
    }
    let head = MAX_HISTORY_CHARS * 6 / 10;
    let tail = MAX_HISTORY_CHARS * 4 / 10;
    let omitted = chars.len() - head - tail;
    format!(
        "{}\n…[历史中段省略{}字符]…\n{}",
        chars[..head].iter().collect::<String>(),
        omitted,
        chars[chars.len() - tail..].iter().collect::<String>()
    )
}

impl History {
    /// 追加一轮 assistant 文本（自动单条截断）。
    pub fn push(&self, text: &str) {
        let Ok(mut v) = self.inner.lock() else {
            return;
        };
        let trimmed = truncate_message(text);
        if !trimmed.is_empty() {
            v.push(trimmed);
        }
        // 只保留最近 20 轮，防止长会话内存增长。
        if v.len() > 20 {
            let drop = v.len() - 20;
            v.drain(..drop);
        }
    }

    /// 取最近 `rounds` 轮拼块（旧→新，空行分隔，总量截断）。
    pub fn block(&self, rounds: usize) -> String {
        let Ok(v) = self.inner.lock() else {
            return String::new();
        };
        let start = v.len().saturating_sub(rounds);
        let joined = v[start..].join("\n\n");
        truncate_block(&joined)
    }

    /// 当前缓存轮数。
    pub fn len(&self) -> usize {
        self.inner.lock().map(|v| v.len()).unwrap_or(0)
    }

    #[allow(dead_code)] // 测试与未来调用点共用
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_message_untouched() {
        assert_eq!(truncate_message("hi"), "hi");
    }

    #[test]
    fn long_message_truncated_with_marker() {
        let long = "a".repeat(3000);
        let out = truncate_message(&long);
        let n: usize = out.chars().count();
        assert!(n < 1700 && n > 1400);
        assert!(out.contains("省略"));
    }

    #[test]
    fn block_truncation_keeps_head_and_tail() {
        let h = History::default();
        // 每轮约 1400 字符（单条截断后），20 轮总量超出 8000 触发块截断。
        for i in 0..20 {
            h.push(&format!("第{}轮 {}", i, "x".repeat(1390)));
        }
        let block = h.block(20);
        assert!(block.chars().count() <= 8100);
        assert!(block.contains("省略"));
        // 尾部应含最新一轮。
        assert!(block.contains("第19轮"));
    }

    #[test]
    fn rounds_window() {
        let h = History::default();
        for i in 0..5 {
            h.push(&format!("r{i}"));
        }
        assert_eq!(h.block(3), "r2\n\nr3\n\nr4");
    }

    #[test]
    fn empty_text_skipped() {
        let h = History::default();
        h.push("");
        assert!(h.is_empty());
    }
}
