use serde::Serialize;

use crate::types::{Conversation, ConversationTurn};

const KEEP_RECENT_TURNS: usize = 2;
const FOLD_BATCH_TURNS: usize = 3;
const FOLD_BATCH_CHARS: usize = 4_000;
const HARD_LIMIT: usize = 12_000;
pub const FOLD_CHUNK: usize = 40_000;

#[derive(Clone, Serialize)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}

pub fn turn_messages(turns: &[ConversationTurn]) -> Vec<ChatMessage> {
    turns
        .iter()
        .flat_map(|turn| {
            let mut messages = vec![ChatMessage {
                role: "user",
                content: turn.user.clone(),
            }];
            if let Some(result) = &turn.result {
                messages.push(ChatMessage {
                    role: "assistant",
                    content: result.content.clone(),
                });
            }
            messages
        })
        .collect()
}

pub fn size(turn: &ConversationTurn) -> usize {
    turn.user.encode_utf16().count()
        + turn
            .result
            .as_ref()
            .map_or(0, |r| r.content.encode_utf16().count())
}

pub fn turns_to_remember(
    conversation: &Conversation,
    pending: &ConversationTurn,
) -> Option<(usize, usize)> {
    let from = conversation.memory.as_ref().map_or(0, |m| m.covered_turns);
    let count = conversation.turns.len();
    let keep_from = from.max(count.saturating_sub(KEEP_RECENT_TURNS));
    let older = conversation.turns.get(from..keep_from).unwrap_or(&[]);
    let older_chars: usize = older.iter().map(size).sum();
    let mut to = from;
    if older.len() >= FOLD_BATCH_TURNS || older_chars >= FOLD_BATCH_CHARS {
        to = keep_from;
    }
    let mut remaining: usize = conversation
        .turns
        .get(to..)
        .unwrap_or(&[])
        .iter()
        .map(size)
        .sum::<usize>()
        + size(pending);
    while to < count && remaining > HARD_LIMIT {
        remaining -= size(&conversation.turns[to]);
        to += 1;
    }
    (to > from).then_some((from, to))
}

pub fn request_messages(
    conversation: &Conversation,
    turns: &[ConversationTurn],
) -> Vec<ChatMessage> {
    let covered = conversation.memory.as_ref().map_or(0, |m| m.covered_turns);
    let recent = turn_messages(turns.get(covered..).unwrap_or(&[]));
    match &conversation.memory {
        Some(memory) => {
            let mut messages = vec![ChatMessage {
                role: "system",
                content: format!(
                    "Memory of the earlier conversation (older messages were summarized):\n{}",
                    memory.text
                ),
            }];
            messages.extend(recent);
            messages
        }
        None => recent,
    }
}
