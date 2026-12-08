use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler, schemars, tool, tool_handler, tool_router};

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TextArgs {
    pub text: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TemperatureArgs {
    pub value: f64,
    pub to: String,
}

#[derive(Debug, Clone)]
pub struct Demo {
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
}

impl Demo {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }
}

impl Default for Demo {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router]
impl Demo {
    #[tool(description = "Count the words in a text.")]
    fn word_count(&self, Parameters(TextArgs { text }): Parameters<TextArgs>) -> String {
        text.split_whitespace().count().to_string()
    }

    #[tool(description = "Reverse a text, character by character.")]
    fn reverse_text(&self, Parameters(TextArgs { text }): Parameters<TextArgs>) -> String {
        text.chars().rev().collect()
    }

    #[tool(description = "Convert a temperature: `to` is \"celsius\" or \"fahrenheit\".")]
    fn convert_temperature(
        &self,
        Parameters(TemperatureArgs { value, to }): Parameters<TemperatureArgs>,
    ) -> Result<String, ErrorData> {
        match to.as_str() {
            "fahrenheit" => Ok(format!("{:.1} °F", value * 9.0 / 5.0 + 32.0)),
            "celsius" => Ok(format!("{:.1} °C", (value - 32.0) * 5.0 / 9.0)),
            _ => Err(ErrorData::invalid_params(
                "to must be \"celsius\" or \"fahrenheit\"",
                None,
            )),
        }
    }
}

#[tool_handler]
impl ServerHandler for Demo {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Small text and unit helpers.")
    }
}

pub fn app() -> axum::Router {
    let service = StreamableHttpService::new(
        || Ok(Demo::new()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );
    axum::Router::new().route_service("/mcp", service)
}
