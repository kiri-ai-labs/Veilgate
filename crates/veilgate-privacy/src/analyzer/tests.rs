use serde_json::json;
use veilgate_core::model::{Complexity, TaskType};

use super::*;

const ANALYSIS: &str = r#"{"complexity": "simple", "task_type": "general", "contains_personal_data": false, "personal_data_types": [], "personal_data_values": [], "reason": "ok"}"#;

#[test]
fn analyzer_marks_regex_detected_pii_even_when_model_misses_it() {
    let user_input = "Contact alex@example.com or 0912-345-678";
    let reply = json!({
        "contains_personal_data": false,
        "personal_data_types": ["name"],
        "complexity": "simple",
        "task_type": "general",
        "reason": "A simple request.",
    })
    .to_string();

    let result = parse_analysis(&reply, None, user_input, None).unwrap();

    assert!(result.contains_personal_data);
    assert_eq!(
        result.personal_data_types,
        vec!["name", "email", "taiwan_mobile"]
    );
    let messages = analysis_messages(user_input);
    assert_eq!(
        messages[1].content,
        json!("Contact [EMAIL] or [TAIWAN_MOBILE]")
    );
}

#[test]
fn analyzer_preserves_model_analysis_when_no_patterns_match() {
    let payload = json!({
        "contains_personal_data": false,
        "personal_data_types": [],
        "personal_data_values": [],
        "complexity": "moderate",
        "task_type": "reasoning",
        "reason": "Requires several steps.",
        "usage": null,
    });

    let result = parse_analysis(
        &payload.to_string(),
        None,
        "Explain how this algorithm works.",
        None,
    )
    .unwrap();

    assert_eq!(serde_json::to_value(&result).unwrap(), payload);
}
#[test]
fn the_analysis_is_found_after_thinking_text_and_around_fences() {
    let replies = [
        ANALYSIS.to_string(),
        format!("<think>The user says hello.</think>\n\n{ANALYSIS}"),
        format!("The user says hello, so it is simple.\n</think>\n\n{ANALYSIS}"),
        format!("```json\n{ANALYSIS}\n```"),
        format!("Sure! Here is the result: {ANALYSIS} Hope that helps."),
        format!("<think>maybe {{'a': 1}} or {{\"x\": 2}}</think>{ANALYSIS}"),
    ];
    for reply in replies {
        let result = parse_analysis(&reply, None, "hello", None).unwrap();
        assert_eq!(
            (result.complexity, result.task_type),
            (Complexity::Simple, TaskType::General),
            "{reply:?}"
        );
    }
}

#[test]
fn the_analysis_falls_back_to_a_separate_reasoning_field() {
    let result = parse_analysis(
        "",
        Some(&format!("thinking... final: {ANALYSIS}")),
        "hello",
        None,
    )
    .unwrap();

    assert_eq!(result.complexity, Complexity::Simple);
}

#[test]
fn a_reply_without_an_analysis_is_still_an_error() {
    for reply in ["", "<think>cut off while thinking", "no json at all"] {
        let error = parse_analysis(reply, None, "hello", None).unwrap_err();
        assert!(
            error.to_string().contains("invalid analysis result"),
            "{reply:?}"
        );
    }
}

#[test]
fn values_reported_by_the_model_must_appear_in_the_input() {
    let reply = json!({
        "contains_personal_data": false, "personal_data_values": [" 王小明 ", "不在輸入裡", ""],
        "complexity": "simple", "task_type": "general", "reason": "r",
    })
    .to_string();

    let result = parse_analysis(&reply, None, "我叫 王小明 ", None).unwrap();

    assert_eq!(result.personal_data_values, vec!["王小明".to_string()]);
    assert!(result.contains_personal_data);
}
