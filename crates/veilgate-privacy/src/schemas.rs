use serde::{Deserialize, Serialize};
use veilgate_core::model::{Complexity, TaskType};
pub use veilgate_core::usage::TokenUsage;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestAnalysis {
    pub contains_personal_data: bool,
    #[serde(default)]
    pub personal_data_types: Vec<String>,
    #[serde(default)]
    pub personal_data_values: Vec<String>,
    pub complexity: Complexity,
    pub task_type: TaskType,
    pub reason: String,
    #[serde(default)]
    pub usage: Option<TokenUsage>,
}
