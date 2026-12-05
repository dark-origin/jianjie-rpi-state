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
        let Some(round) = rounds.iter_mut().rev().find(|round| round.user.is_some()) else {
            // 扩展加载前的 assistant 回复没有对应 user 输入，不纳入对话历史。
            return;
        };
        match round.assistant.as_mut() {
            None => round.assistant = Some(text),
            Some(existing) if existing == &text || existing.contains(&text) => {
                // MessageEnd 与 AfterProviderResponse 可能广播同一回复；
                // 已完整包含的内容不重复追加。
            }
            Some(existing) => {
                existing.push_str("\n\n");
                existing.push_str(&text);
                *existing = truncate_message(existing);
            }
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
                messages.push(format!("<user>{user}</user>"));
            }
            if let Some(assistant) = &round.assistant {
                messages.push(format!("<assistant>{assistant}</assistant>"));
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

/// 一轮对话的公开快照（用于持久化缓存）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundSnapshot {
    pub user: String,
    pub assistant: String,
}

impl History {
    /// 导出最近 `max_rounds` 个完整轮次（仅含 user 与 assistant 均存在的轮次）。
    pub fn snapshot(&self, max_rounds: usize) -> Vec<RoundSnapshot> {
        let Ok(rounds) = self.rounds.lock() else {
            return Vec::new();
        };
        rounds
            .iter()
            .rev()
            .filter_map(|round| {
                let (Some(user), Some(assistant)) = (&round.user, &round.assistant) else {
                    return None;
                };
                Some(RoundSnapshot {
                    user: user.clone(),
                    assistant: assistant.clone(),
                })
            })
            .take(max_rounds)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }

    /// 从持久化缓存回填轮次；清空现有内容后按顺序插入。
    pub fn restore_rounds(&self, snapshots: &[RoundSnapshot]) {
        let Ok(mut rounds) = self.rounds.lock() else {
            return;
        };
        rounds.clear();
        for snapshot in snapshots {
            rounds.push(ConversationRound {
                user: Some(snapshot.user.clone()),
                assistant: Some(snapshot.assistant.clone()),
            });
        }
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
        assert_eq!(
            history.block(1),
            "<user>需求二</user>\n\n<assistant>回复二</assistant>"
        );
    }

    #[test]
    fn assistant_messages_pair_with_latest_unanswered_user() {
        let history = History::default();
        history.push_user("先问");
        history.push_user("后问");
        history.push_assistant("回答");
        assert_eq!(
            history.block(2),
            "<user>先问</user>\n\n<user>后问</user>\n\n<assistant>回答</assistant>"
        );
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
    fn assistant_events_merge_into_their_user_turn_and_deduplicate() {
        let history = History::default();
        history.push_user("user request");
        history.push_assistant("assistant part one");
        history.push_assistant("assistant part one");
        history.push_assistant("assistant part two");
        assert_eq!(history.len(), 1);
        assert_eq!(
            history.block(3),
            "<user>user request</user>\n\n<assistant>assistant part one\n\nassistant part two</assistant>"
        );
    }

    #[test]
    fn assistant_events_without_a_user_turn_are_not_added() {
        let history = History::default();
        history.push_assistant("old assistant reply");
        assert!(history.is_empty());
    }

    #[test]
    fn snapshot_exports_only_complete_rounds_in_order() {
        let history = History::default();
        history.push_user("u1");
        history.push_assistant("a1");
        history.push_user("u2");
        let snapshot = history.snapshot(5);
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].user, "u1");
        assert_eq!(snapshot[0].assistant, "a1");
    }

    #[test]
    fn restore_rounds_replaces_current_history() {
        let history = History::default();
        history.push_user("old");
        history.push_assistant("old reply");
        history.restore_rounds(&[
            RoundSnapshot {
                user: "r1".into(),
                assistant: "ra1".into(),
            },
            RoundSnapshot {
                user: "r2".into(),
                assistant: "ra2".into(),
            },
        ]);
        assert_eq!(history.len(), 2);
        assert_eq!(
            history.block(5),
            "<user>r1</user>\n\n<assistant>ra1</assistant>\n\n<user>r2</user>\n\n<assistant>ra2</assistant>"
        );
    }

    #[test]
    fn empty_messages_are_ignored() {
        let history = History::default();
        history.push_user(" \n ");
        history.push_assistant("");
        assert!(history.is_empty());
    }
}
