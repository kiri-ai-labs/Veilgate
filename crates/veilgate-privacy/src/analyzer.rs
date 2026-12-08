use serde_json::Value;
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::usage::TokenUsage;

use crate::pii::{detect_personal_data, redact_personal_data};
use crate::prompts::REQUEST_ANALYSIS_SYSTEM_PROMPT;
use crate::schemas::RequestAnalysis;
use crate::thinking::strip_thinking;
pub fn extract_json_object(text: &str) -> Option<serde_json::Map<String, Value>> {
    for (start, _) in text.match_indices('{') {
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        if let Some(Ok(Value::Object(map))) = values.next()
            && map.contains_key("complexity")
        {
            return Some(map);
        }
    }
    None
}
pub fn analysis_messages(user_input: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage::text("system", REQUEST_ANALYSIS_SYSTEM_PROMPT),
        ChatMessage::text("user", &redact_personal_data(user_input, &[])),
    ]
}
pub fn parse_analysis(
    content: &str,
    reasoning_content: Option<&str>,
    user_input: &str,
    usage: Option<TokenUsage>,
) -> Result<RequestAnalysis, GatewayError> {
    let payload = extract_json_object(&strip_thinking(content))
        .or_else(|| extract_json_object(content))
        .or_else(|| reasoning_content.and_then(extract_json_object));
    let invalid = || GatewayError::ProviderRequest {
        message: "Analysis model returned an invalid analysis result".into(),
        status_code: None,
    };
    let analysis: RequestAnalysis =
        serde_json::from_value(Value::Object(payload.ok_or_else(invalid)?))
            .map_err(|_| invalid())?;

    let detected_types = detect_personal_data(user_input);
    let mut reported_values: Vec<String> = Vec::new();
    for value in &analysis.personal_data_values {
        let stripped = value.trim();
        if !stripped.is_empty()
            && user_input.contains(value.as_str())
            && !reported_values.iter().any(|v| v == stripped)
        {
            reported_values.push(stripped.to_string());
        }
    }
    let mut personal_data_types: Vec<String> = Vec::new();
    for data_type in analysis.personal_data_types.iter().chain(&detected_types) {
        if !personal_data_types.contains(data_type) {
            personal_data_types.push(data_type.clone());
        }
    }
    Ok(RequestAnalysis {
        contains_personal_data: analysis.contains_personal_data
            || !detected_types.is_empty()
            || !reported_values.is_empty(),
        personal_data_types,
        personal_data_values: reported_values,
        usage,
        ..analysis
    })
}

#[cfg(test)]
mod tests;
