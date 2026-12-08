use serde::Deserialize;

pub const MAX_PREVIOUS_CHARS: usize = 8_000;
pub const MAX_MESSAGE_CHARS: usize = 32_000;
pub const MAX_MESSAGES: usize = 64;
pub const MAX_TOTAL_CHARS: usize = 60_000;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MemoryMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MemoryRequest {
    #[serde(default)]
    pub previous: String,
    pub messages: Vec<MemoryMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    Invalid(String),
    TooLarge,
}

impl MemoryRequest {
    pub fn validate(&self) -> Result<(), MemoryError> {
        let invalid = |m: &str| Err(MemoryError::Invalid(m.into()));
        if self.previous.chars().count() > MAX_PREVIOUS_CHARS {
            return invalid("previous: too long");
        }
        if self.messages.is_empty() || self.messages.len() > MAX_MESSAGES {
            return invalid("messages: expected between 1 and 64 items");
        }
        for message in &self.messages {
            if message.role != "user" && message.role != "assistant" {
                return invalid("messages.role: must be 'user' or 'assistant'");
            }
            if message.content.chars().count() > MAX_MESSAGE_CHARS {
                return invalid("messages.content: too long");
            }
        }
        let total: usize = self
            .messages
            .iter()
            .map(|m| m.content.chars().count())
            .sum();
        if total > MAX_TOTAL_CHARS {
            return Err(MemoryError::TooLarge);
        }
        Ok(())
    }

    pub fn pairs(&self) -> Vec<(String, String)> {
        self.messages
            .iter()
            .map(|m| (m.role.clone(), m.content.clone()))
            .collect()
    }
}
