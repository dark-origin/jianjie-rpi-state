//! 文本截断工具：单条与整块的保头保尾截断（brief/enhance 历史共用）。

/// 单条消息截断上限（字符）。
pub const MAX_MESSAGE_CHARS: usize = 1500;
/// 历史整块截断上限（字符）。
pub const MAX_HISTORY_CHARS: usize = 8000;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_message_untouched() {
        assert_eq!(truncate_message("hi"), "hi");
    }

    #[test]
    fn long_message_truncated_with_marker() {
        let long = "x".repeat(MAX_MESSAGE_CHARS + 500);
        let out = truncate_message(&long);
        assert!(out.contains("省略"));
        assert!(out.chars().count() < MAX_MESSAGE_CHARS + 100);
    }
}
