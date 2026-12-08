use crate::types::Conversation;
use crate::util::{download, iso_minutes};

fn file_name(conversation: &Conversation, extension: &str) -> String {
    let mut name = String::new();
    let mut pending_dash = false;
    for c in conversation.title.chars() {
        if c.is_alphanumeric() {
            if pending_dash && !name.is_empty() {
                name.push('-');
            }
            pending_dash = false;
            name.push(c);
        } else {
            pending_dash = true;
        }
    }
    let name: String = name.chars().take(40).collect();
    let name = name.trim_end_matches('-');
    format!(
        "{}.{extension}",
        if name.is_empty() {
            "conversation"
        } else {
            name
        }
    )
}

pub fn conversation_markdown(conversation: &Conversation) -> String {
    let mut lines = vec![
        format!("# {}", conversation.title),
        String::new(),
        format!("_Exported {} UTC_", iso_minutes()),
        String::new(),
    ];
    if let Some(memory) = &conversation.memory {
        lines.extend([
            "## Memory of earlier messages".to_string(),
            String::new(),
            memory.text.clone(),
            String::new(),
        ]);
    }
    for turn in &conversation.turns {
        lines.extend([
            "## You".to_string(),
            String::new(),
            turn.user.clone(),
            String::new(),
        ]);
        if let Some(result) = &turn.result {
            let place = if result.provider == "cloud" {
                "cloud"
            } else {
                "local"
            };
            let stopped = if result.stopped == Some(true) {
                ", stopped"
            } else {
                ""
            };
            lines.extend([
                format!("## Kiri ({place}{stopped})"),
                String::new(),
                result.content.clone(),
                String::new(),
            ]);
        }
    }
    lines.join("\n")
}

pub fn download_conversation(conversation: &Conversation, format: &str) {
    if format == "markdown" {
        download(
            &file_name(conversation, "md"),
            &conversation_markdown(conversation),
            "text/markdown",
        );
    } else {
        let json = serde_json::to_string_pretty(conversation).unwrap_or_default();
        download(&file_name(conversation, "json"), &json, "application/json");
    }
}
