use serde_json::Value;
pub fn prompt_tokens(response: &Value) -> u64 {
    response
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn prompt_tokens_come_from_usage() {
        let response =
            json!({"object": "list", "data": [], "usage": {"prompt_tokens": 7, "total_tokens": 7}});
        assert_eq!(prompt_tokens(&response), 7);
        assert_eq!(prompt_tokens(&json!({})), 0);
    }
}
