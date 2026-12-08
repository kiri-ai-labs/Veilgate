pub mod custom;

use std::sync::LazyLock;

use fancy_regex::Regex;
use veilgate_core::model::{Complexity, TaskType};

use crate::pii::{compile, detect_personal_data};
use crate::schemas::RequestAnalysis;

const MODERATE_LENGTH: usize = 280;

const TASK_CUES: &[(TaskType, &str)] = &[
    (
        TaskType::Coding,
        r#"(?i)```|\bdef |\bclass |\bfunction\b|\bimport |traceback|exception|\b(?:python|javascript|typescript|java|golang|rust|sql|regex|bug|compile|stack trace)\b|程式|程式碼|函式|除錯|報錯"#,
    ),
    (TaskType::Translation, r#"(?i)\btranslat|翻譯|譯成|翻成"#),
    (
        TaskType::Summarization,
        r#"(?i)\bsummar|\btl;?dr\b|摘要|總結|重點整理|歸納"#,
    ),
    (
        TaskType::Reasoning,
        r#"(?i)\bwhy\b|\bprove\b|\breason|為什麼|推理|證明|邏輯"#,
    ),
];

static TASK_PATTERNS: LazyLock<Vec<(TaskType, Regex)>> = LazyLock::new(|| {
    TASK_CUES
        .iter()
        .map(|(task, pattern)| (*task, compile(pattern)))
        .collect()
});

pub fn rule_analysis(user_input: &str) -> RequestAnalysis {
    let personal_data_types = detect_personal_data(user_input);
    let task = TASK_PATTERNS
        .iter()
        .find(|(_, pattern)| pattern.is_match(user_input).unwrap_or(false))
        .map_or(TaskType::General, |(task, _)| *task);
    RequestAnalysis {
        contains_personal_data: !personal_data_types.is_empty(),
        personal_data_types,
        personal_data_values: Vec::new(),
        complexity: if user_input.chars().count() >= MODERATE_LENGTH {
            Complexity::Moderate
        } else {
            Complexity::Simple
        },
        task_type: task,
        reason: "Rule-based analysis.".into(),
        usage: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_analysis_detects_task_type() {
        let cases = [
            (
                "Why does this fail?\n```python\nprint(x)\n```",
                TaskType::Coding,
            ),
            ("請把這段翻譯成英文", TaskType::Translation),
            ("幫我摘要這篇文章", TaskType::Summarization),
            ("為什麼天空是藍的", TaskType::Reasoning),
            ("hello there", TaskType::General),
        ];
        for (text, expected) in cases {
            assert_eq!(rule_analysis(text).task_type, expected, "{text:?}");
        }
    }

    #[test]
    fn rule_analysis_reports_regex_personal_data_and_length() {
        let result = rule_analysis(&format!("call 0912-345-678 {}", "x".repeat(300)));

        assert!(result.contains_personal_data);
        assert_eq!(
            result.personal_data_types,
            vec!["taiwan_mobile".to_string()]
        );
        assert_eq!(result.complexity, Complexity::Moderate);
    }
}
