pub mod embeddings;
pub mod openai_compat;
pub mod provider;
pub mod reasoning;
pub mod sse;

pub use openai_compat::{ClientConfig, OpenAiCompatibleProvider};
pub use provider::{
    ChatCompletion, ChatCompletionChunk, ChatRequest, ChunkStream, Provider, ProviderError,
};
