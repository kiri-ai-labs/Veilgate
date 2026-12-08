use serde_json::Value;
use veilgate_services::gateway::ChatRequest;

use crate::error::{Checks, FieldError};
use crate::extract::Validate;
use crate::routes::prompts::MAX_PROMPT_CHARACTERS;

pub const MAX_CHAT_MESSAGES: usize = 64;
pub const MAX_CHAT_TEXT_CHARACTERS: usize = 32_000;
pub const MAX_MODEL_NAME_CHARACTERS: usize = 128;

pub fn text_characters(messages: &[veilgate_core::message::ChatMessage]) -> usize {
    messages
        .iter()
        .map(|message| match &message.content {
            Value::String(text) => text.chars().count(),
            Value::Array(parts) => parts
                .iter()
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .map(|text| text.chars().count())
                .sum(),
            _ => 0,
        })
        .sum()
}

impl Validate for ChatRequest {
    fn validate(&mut self, checks: &mut Checks) {
        if self.provider != "local" && self.provider != "cloud" {
            checks.fail("provider", "Input should be 'local' or 'cloud'");
        }
        if let Some(model) = &self.model {
            checks.length("model", model, 1, MAX_MODEL_NAME_CHARACTERS);
            let stripped = model.trim().to_string();
            if stripped.is_empty() {
                checks.fail("model", "Value error, model must not be blank");
            }
            self.model = Some(stripped);
        }
        if self.messages.is_empty() || self.messages.len() > MAX_CHAT_MESSAGES {
            checks.fail(
                "messages",
                format!("List should have between 1 and {MAX_CHAT_MESSAGES} items"),
            );
        }
        if text_characters(&self.messages) > MAX_CHAT_TEXT_CHARACTERS {
            checks.errors_push(FieldError::new(
                &["body"],
                format!(
                    "Value error, Message text exceeds the {MAX_CHAT_TEXT_CHARACTERS}-character limit"
                ),
            ));
        }
        checks.range("temperature", self.temperature, 0.0, 2.0);
        checks.length(
            "conversation_prompt",
            &self.conversation_prompt,
            0,
            MAX_PROMPT_CHARACTERS,
        );
        if let Some(effort) = &self.reasoning_effort {
            checks.length("reasoning_effort", effort, 0, 16);
        }
        if let Some(thinking) = &self.thinking
            && !["off", "low", "medium", "high"].contains(&thinking.as_str())
        {
            checks.fail(
                "thinking",
                "Input should be 'off', 'low', 'medium' or 'high'",
            );
        }
        if let Some(agent) = &self.agent {
            checks.length("agent", agent, 0, 128);
        }
        if self.tools.len() > 32 {
            checks.fail(
                "tools",
                "List should have at most 32 items after validation",
            );
        }
    }
}
