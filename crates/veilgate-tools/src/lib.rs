pub mod builtin;
#[cfg(feature = "demo")]
pub mod demo_server;
pub mod http_tool;
pub mod mcp_tool;
pub mod netguard;
pub mod toolset;

pub use netguard::{BlockedDestination, ToolSettings};
pub use toolset::{ToolOutcome, ToolSpec, Toolset, build_toolset, http_spec};

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("{0}")]
    Blocked(String),
    #[error("{0}")]
    Failed(String),
    #[error("The tool took too long.")]
    Timeout,
}

impl From<BlockedDestination> for ToolError {
    fn from(value: BlockedDestination) -> Self {
        Self::Blocked(value.0)
    }
}

impl ToolError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}
