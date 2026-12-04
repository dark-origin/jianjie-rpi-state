//! 历史缓存：保留最近 user/assistant 对话轮次，供 brief/enhance 构造上下文。

use std::sync::Mutex;

const MAX_MESSAGE_CHARS: usize = 1500;
const MAX_HISTORY_CHARS: usize = 8000;
const MAX_ROUNDS: usize = 20;

/// 单条截断：超限时保留开头和结尾，并标注省略字符数。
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

/// 总块截断：超限时保留开头和结尾。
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

#[derive(Default)]
struct ConversationRound {
    user: Option<String>,
    assistant: Option<String>,
}

/// 有界对话历史（每次扩展注册独立实例）。
#[derive(Default)]
pub struct History {
    rounds: Mutex<Vec<ConversationRound>>,
}

impl History {
    /// 保存新提交的 user 输入；连续 user 输入会开始独立轮次。
    pub fn push_user(&self, text: &str) {
        let text = truncate_message(text.trim());
        if text.is_empty() {
            return;
        }
        let Ok(mut rounds) = self.rounds.lock() else {
            return;
        };
        rounds.push(ConversationRound {
            user: Some(text),
            assistant: None,
        });
        trim_rounds(&mut rounds);
    }

    /// 将 assistant 回复配对到最近一个尚无 assistant 回复的 user 轮次。
    pub fn push_assistant(&self, text: &str) {
        let text = truncate_message(text.trim());
        if text.is_empty() {
            return;
        }
        let Ok(mut rounds) = self.rounds.lock() else {
            return;
        };
        if let Some(round) = rounds
            .iter_mut()
            .rev()
            .find(|round| round.assistant.is_none())
        {
            round.assistant = Some(text);
        } else if rounds.last().and_then(|round| round.assistant.as_deref()) != Some(text.as_str())
        {
            // 同一回复可能同时由 MessageEnd 和 AfterProviderResponse 广播。
            rounds.push(ConversationRound {
                user: None,
                assistant: Some(text),
            });
        }
        trim_rounds(&mut rounds);
    }

    /// 兼容现有调用：assistant 文本作为未配对回复保存。
    pub fn push(&self, text: &str) {
        self.push_assistant(text);
    }

    /// 取最近 N 个对话轮次，按 user/assistant 顺序输出并限制总长。
    pub fn block(&self, rounds: usize) -> String {
        let Ok(rounds_data) = self.rounds.lock() else {
            return String::new();
        };
        let start = rounds_data.len().saturating_sub(rounds);
        let mut messages = Vec::new();
        for round in &rounds_data[start..] {
            if let Some(user) = &round.user {
                messages.push(format!("用户：{user}"));
            }
            if let Some(assistant) = &round.assistant {
                messages.push(format!("助手：{assistant}"));
            }
        }
        truncate_block(&messages.join("\n\n"))
    }

    /// 当前保留的轮次数。
    pub fn len(&self) -> usize {
        self.rounds.lock().map(|rounds| rounds.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn trim_rounds(rounds: &mut Vec<ConversationRound>) {
    if rounds.len() > MAX_ROUNDS {
        let drop = rounds.len() - MAX_ROUNDS;
        rounds.drain(..drop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_keeps_marker_and_tail() {
        let text = "a".repeat(3000);
        let result = truncate_message(&text);
        assert!(result.chars().count() < 1700 && result.chars().count() > 1400);
        assert!(result.contains("省略"));
    }

    #[test]
    fn block_pairs_recent_user_and_assistant_messages() {
        let history = History::default();
        history.push_user("需求一");
        history.push_assistant("回复一");
        history.push_user("需求二");
        history.push_assistant("回复二");
        assert_eq!(history.block(1), "用户：需求二\n\n助手：回复二");
    }

    #[test]
    fn assistant_messages_pair_with_latest_unanswered_user() {
        let history = History::default();
        history.push_user("先问");
        history.push_user("后问");
        history.push_assistant("回答");
        assert_eq!(history.block(2), "用户：先问\n\n用户：后问\n\n助手：回答");
    }

    #[test]
    fn long_conversation_is_bounded() {
        let history = History::default();
        for index in 0..25 {
            history.push_user(&format!("user-{index}"));
            history.push_assistant(&format!("assistant-{index}"));
        }
        assert_eq!(history.len(), MAX_ROUNDS);
        assert!(history.block(MAX_ROUNDS).contains("user-24"));
        assert!(!history.block(MAX_ROUNDS).contains("user-0"));
    }

    #[test]
    fn duplicate_adjacent_assistant_event_is_ignored() {
        let history = History::default();
        history.push_assistant("same reply");
        history.push_assistant("same reply");
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn empty_messages_are_ignored() {
        let history = History::default();
        history.push_user(" \n ");
        history.push_assistant("");
        assert!(history.is_empty());
    }
}
