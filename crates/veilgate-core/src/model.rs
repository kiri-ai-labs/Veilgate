use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Locality {
    Local,
    Cloud,
}

impl Locality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Complexity {
    Simple,
    Moderate,
    Complex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskType {
    General,
    Coding,
    Reasoning,
    Summarization,
    Translation,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Default,
    Off,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Auto,
    None,
    ReasoningEffort,
    ChatTemplate,
    ExtraBody,
    NoThink,
}

pub fn effort_level(effort: &str) -> Option<Level> {
    Some(match effort {
        "none" => Level::Off,
        "minimal" | "low" => Level::Low,
        "medium" => Level::Medium,
        "high" | "xhigh" | "max" => Level::High,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thinking {
    pub level: Level,
    pub style: Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Reasoning {
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub prefilled: bool,
}

impl Reasoning {
    pub fn level_for(&self, effort: Option<&str>, analysis: bool) -> Level {
        if analysis {
            return Level::Off;
        }
        effort.and_then(effort_level).unwrap_or(self.level)
    }

    pub fn thinking(&self, effort: Option<&str>, analysis: bool) -> Option<Thinking> {
        let level = self.level_for(effort, analysis);
        if self.style == Style::None || level == Level::Default {
            return None;
        }
        Some(Thinking {
            level,
            style: self.style,
        })
    }

    pub fn thinks(&self, effort: Option<&str>) -> bool {
        self.prefilled && self.level_for(effort, false) != Level::Off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_asked_until_a_level_is_chosen() {
        let reasoning = |level, style| Reasoning {
            level,
            style,
            prefilled: false,
        };
        assert_eq!(Reasoning::default().thinking(None, false), None);
        assert_eq!(
            reasoning(Level::High, Style::None).thinking(None, false),
            None
        );
        assert_eq!(
            reasoning(Level::Off, Style::Auto).thinking(None, false),
            Some(Thinking {
                level: Level::Off,
                style: Style::Auto
            })
        );
        assert_eq!(
            reasoning(Level::High, Style::Auto)
                .thinking(None, true)
                .unwrap()
                .level,
            Level::Off
        );
        assert_eq!(
            reasoning(Level::High, Style::Auto)
                .thinking(Some("none"), false)
                .unwrap()
                .level,
            Level::Off
        );
        assert_eq!(
            Reasoning::default()
                .thinking(Some("low"), false)
                .unwrap()
                .level,
            Level::Low
        );
    }

    #[test]
    fn level_for_resolves_effort() {
        let r = Reasoning {
            level: Level::High,
            style: Style::Auto,
            prefilled: true,
        };
        assert_eq!(r.level_for(None, true), Level::Off);
        assert_eq!(r.level_for(Some("none"), false), Level::Off);
        assert_eq!(r.level_for(Some("minimal"), false), Level::Low);
        assert_eq!(r.level_for(Some("bogus"), false), Level::High);
        assert!(r.thinks(None));
        assert!(!r.thinks(Some("none")));
    }
}
