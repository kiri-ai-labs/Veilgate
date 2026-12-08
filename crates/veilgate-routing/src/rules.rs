use veilgate_config::routing::Condition;
use veilgate_core::model::TaskType;
use veilgate_privacy::schemas::RequestAnalysis;

fn task_name(task: TaskType) -> String {
    serde_json::to_value(task)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn matches(condition: &Condition, analysis: &RequestAnalysis, chars: u64) -> bool {
    if let Some(list) = &condition.complexity
        && !list.contains(&analysis.complexity)
    {
        return false;
    }
    if let Some(list) = &condition.task_type
        && !list.contains(&task_name(analysis.task_type))
    {
        return false;
    }
    if let Some(wanted) = condition.contains_personal_data
        && analysis.contains_personal_data != wanted
    {
        return false;
    }
    if let Some(types) = &condition.personal_data_types
        && !types
            .iter()
            .any(|t| analysis.personal_data_types.contains(t))
    {
        return false;
    }
    if let Some(min) = condition.min_chars
        && chars < min
    {
        return false;
    }
    condition.max_chars.is_none_or(|max| chars <= max)
}
