use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::Stream;
use serde_json::{Map, Value};
use thiserror::Error;
use veilgate_core::message::ChatMessage;
use veilgate_core::model::{Locality, Thinking};
use veilgate_core::usage::TokenUsage;
#[derive(Debug, Clone, Error, PartialEq)]
pub enum ProviderError {
    #[error("{message}")]
    Status {
        status: u16,
        message: String,
        body: Option<Value>,
    },
    #[error("Connection error: {0}")]
    Connection(String),
    #[error("Request timed out: {0}")]
    Timeout(String),
    #[error("{0}")]
    Api(String),
}

impl ProviderError {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Status { .. } => "Status",
            Self::Connection(_) => "Connection",
            Self::Timeout(_) => "Timeout",
            Self::Api(_) => "Api",
        }
    }

    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
    /// The model answers nobody right now, so another one may do better.
    pub fn is_outage(&self) -> bool {
        match self {
            Self::Connection(_) | Self::Timeout(_) => true,
            Self::Status { status, .. } => *status == 429 || *status >= 500 || self.is_refusal(),
            Self::Api(_) => false,
        }
    }

    /// The key, the credit or the model itself is not there: asking again
    /// changes nothing.
    pub fn is_refusal(&self) -> bool {
        matches!(self.status_code(), Some(401..=404))
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ChatCompletion(pub Value);
#[derive(Debug, Clone, PartialEq)]
pub struct ChatCompletionChunk(pub Value);

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}
pub fn reasoning_text(part: Option<&Value>) -> String {
    let Some(part) = part else {
        return String::new();
    };
    for name in ["reasoning_content", "reasoning"] {
        if let Some(value) = part
            .get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        {
            return value.to_string();
        }
    }
    String::new()
}

pub fn token_usage(raw: Option<&Value>) -> Option<TokenUsage> {
    let raw = raw.filter(|v| !v.is_null())?;
    let field = |name: &str| raw.get(name).and_then(Value::as_u64).unwrap_or(0);
    Some(TokenUsage {
        prompt_tokens: field("prompt_tokens"),
        completion_tokens: field("completion_tokens"),
        total_tokens: field("total_tokens"),
    })
}

impl ChatCompletion {
    pub fn choices(&self) -> &[Value] {
        self.0
            .get("choices")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    pub fn message(&self) -> Option<&Value> {
        self.choices().first().and_then(|c| c.get("message"))
    }

    pub fn content(&self) -> Option<&str> {
        text(self.message().and_then(|m| m.get("content")))
    }

    pub fn reasoning(&self) -> String {
        reasoning_text(self.message())
    }

    pub fn tool_calls(&self) -> &[Value] {
        self.message()
            .and_then(|m| m.get("tool_calls"))
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    pub fn finish_reason(&self) -> Option<&str> {
        text(self.choices().first().and_then(|c| c.get("finish_reason")))
    }

    pub fn model(&self) -> Option<&str> {
        text(self.0.get("model"))
    }

    pub fn usage(&self) -> Option<TokenUsage> {
        token_usage(self.0.get("usage"))
    }
}

impl ChatCompletionChunk {
    pub fn choice(&self) -> Option<&Value> {
        self.0
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
    }

    pub fn delta(&self) -> Option<&Value> {
        self.choice().and_then(|c| c.get("delta"))
    }

    pub fn content(&self) -> Option<&str> {
        text(self.delta().and_then(|d| d.get("content")))
    }

    pub fn reasoning(&self) -> String {
        reasoning_text(self.delta())
    }

    pub fn finish_reason(&self) -> Option<&str> {
        text(self.choice().and_then(|c| c.get("finish_reason")))
    }

    pub fn model(&self) -> Option<&str> {
        text(self.0.get("model")).filter(|m| !m.is_empty())
    }

    pub fn usage(&self) -> Option<TokenUsage> {
        token_usage(self.0.get("usage"))
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: f64,
    pub thinking: Option<Thinking>,
    pub options: Map<String, Value>,
    /// Set while another model can take over: it is asked once, and a stream
    /// has to begin within this time.
    pub hurry: Option<Duration>,
    /// The gateway reserved budget for exactly one upstream request.
    pub single_attempt: bool,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<ChatMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            temperature: 0.2,
            thinking: None,
            options: Map::new(),
            hurry: None,
            single_attempt: false,
        }
    }
}

pub type ChunkStream =
    Pin<Box<dyn Stream<Item = Result<ChatCompletionChunk, ProviderError>> + Send>>;

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    fn locality(&self) -> Locality;
    async fn complete(&self, request: ChatRequest) -> Result<ChatCompletion, ProviderError>;
    async fn stream(&self, request: ChatRequest) -> Result<ChunkStream, ProviderError>;
    async fn embed(
        &self,
        model: &str,
        input: Value,
        options: Map<String, Value>,
    ) -> Result<Value, ProviderError>;

    async fn health_check(&self) -> Result<(), ProviderError>;
}
