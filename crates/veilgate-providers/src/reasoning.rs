use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::{Level, Style, Thinking};
pub const LOCAL_WAYS: [&str; 3] = ["chat_template", "extra_body", "no_think"];
pub const CLOUD_WAYS: [&str; 1] = ["reasoning_effort"];
#[derive(Debug, Clone, PartialEq)]
pub struct Way {
    pub name: &'static str,
    pub fields: Map<String, Value>,
    pub note: &'static str,
}

impl Way {
    pub fn messages(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        let mut adjusted = messages.to_vec();
        if self.note.is_empty() {
            return adjusted;
        }
        for message in adjusted.iter_mut().rev() {
            if message.role == "user"
                && let Some(content) = message.content.as_str()
            {
                message.content = Value::String(format!("{content}{}", self.note));
                break;
            }
        }
        adjusted
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Default => "default",
        Level::Off => "off",
        Level::Low => "low",
        Level::Medium => "medium",
        Level::High => "high",
    }
}

fn style_name(style: Style) -> Option<&'static str> {
    match style {
        Style::ReasoningEffort => Some("reasoning_effort"),
        Style::ChatTemplate => Some("chat_template"),
        Style::ExtraBody => Some("extra_body"),
        Style::NoThink => Some("no_think"),
        Style::Auto | Style::None => None,
    }
}

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn way(name: &'static str, level: Level) -> Way {
    let on = level != Level::Off;
    if name == "reasoning_effort" {
        let effort = if level == Level::Off {
            "none"
        } else {
            level_name(level)
        };
        return Way {
            name,
            fields: fields(json!({"reasoning_effort": effort})),
            note: "",
        };
    }
    let template = json!({"chat_template_kwargs": {"enable_thinking": on}});
    match name {
        "chat_template" => Way {
            name,
            fields: fields(json!({"extra_body": template})),
            note: "",
        },
        "extra_body" => Way {
            name,
            fields: fields(json!({"extra_body": {"extra_body": template}})),
            note: "",
        },
        _ => Way {
            name: "no_think",
            fields: Map::new(),
            note: if on { " /think" } else { " /no_think" },
        },
    }
}
pub fn ways(thinking: &Thinking, local: bool) -> Vec<Way> {
    let mut order: Vec<&'static str> = if local {
        LOCAL_WAYS.to_vec()
    } else {
        CLOUD_WAYS.to_vec()
    };
    if let Some(style) = style_name(thinking.style) {
        if let Some(position) = order.iter().position(|n| *n == style) {
            let name = order.remove(position);
            order.insert(0, name);
        } else {
            order.insert(0, style);
        }
    }
    order
        .into_iter()
        .map(|name| way(name, thinking.level))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn off() -> Thinking {
        Thinking {
            level: Level::Off,
            style: Style::Auto,
        }
    }
    #[test]
    fn the_ways_of_asking_depend_on_where_the_model_runs() {
        let names = |local| {
            ways(&off(), local)
                .iter()
                .map(|w| w.name)
                .collect::<Vec<_>>()
        };

        assert_eq!(names(true), vec!["chat_template", "extra_body", "no_think"]);
        assert_eq!(names(false), vec!["reasoning_effort"]);
        let pinned = Thinking {
            level: Level::High,
            style: Style::NoThink,
        };
        assert_eq!(ways(&pinned, true)[0].name, "no_think");
    }
    #[test]
    fn each_way_turns_the_level_into_what_that_server_understands() {
        let all = ways(&off(), true);
        let by_name = |name: &str| all.iter().find(|w| w.name == name).unwrap();

        assert_eq!(
            Value::Object(by_name("chat_template").fields.clone()),
            json!({"extra_body": {"chat_template_kwargs": {"enable_thinking": false}}})
        );
        assert_eq!(
            Value::Object(by_name("extra_body").fields.clone()),
            json!({"extra_body": {"extra_body": {"chat_template_kwargs": {"enable_thinking": false}}}})
        );
        let messages = vec![ChatMessage::text("user", "hi")];
        assert_eq!(
            by_name("no_think").messages(&messages)[0].content,
            json!("hi /no_think")
        );
        assert_eq!(messages, vec![ChatMessage::text("user", "hi")]);
        let high = &ways(
            &Thinking {
                level: Level::High,
                style: Style::Auto,
            },
            false,
        )[0];
        assert_eq!(
            Value::Object(high.fields.clone()),
            json!({"reasoning_effort": "high"})
        );
        assert_eq!(
            Value::Object(ways(&off(), false)[0].fields.clone()),
            json!({"reasoning_effort": "none"})
        );
    }

    #[test]
    fn a_style_from_the_other_side_is_tried_first() {
        let thinking = Thinking {
            level: Level::Low,
            style: Style::ChatTemplate,
        };
        let names: Vec<_> = ways(&thinking, false).iter().map(|w| w.name).collect();
        assert_eq!(names, vec!["chat_template", "reasoning_effort"]);
    }

    #[test]
    fn the_note_goes_on_the_last_plain_text_user_message() {
        let way = &ways(
            &Thinking {
                level: Level::High,
                style: Style::NoThink,
            },
            true,
        )[0];
        let messages = vec![
            ChatMessage::text("user", "first"),
            ChatMessage {
                role: "user".into(),
                content: json!([{"type": "text", "text": "parts"}]),
                extra: Map::new(),
            },
            ChatMessage::text("assistant", "a"),
        ];
        let adjusted = way.messages(&messages);
        assert_eq!(adjusted[0].content, json!("first /think"));
        assert_eq!(adjusted[1], messages[1]);
    }
}
