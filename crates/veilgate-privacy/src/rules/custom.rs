use std::collections::HashSet;
use std::sync::Arc;

use fancy_regex::Regex;
use serde::{Deserialize, Serialize};

use crate::pii::{Finder, PersonalDataMatch, longest_first, value_pattern_source};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    #[default]
    Keyword,
    Regex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRule {
    pub name: String,
    #[serde(default)]
    pub kind: RuleKind,
    pub pattern: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub keep_local: bool,
}

fn name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-')
}

impl CustomRule {
    pub fn validated(mut self) -> Result<Self, String> {
        let name_len = self.name.chars().count();
        if name_len == 0 || name_len > 40 {
            return Err("name must be 1 to 40 characters".into());
        }
        let pattern_len = self.pattern.chars().count();
        if pattern_len == 0 || pattern_len > 2000 {
            return Err("pattern must be 1 to 2000 characters".into());
        }
        self.name = self.name.trim().to_string();
        if !name_is_valid(&self.name) {
            return Err("Use letters, digits, spaces, dashes or underscores in names".into());
        }
        match self.kind {
            RuleKind::Regex => {
                if pattern_len > 300 {
                    return Err("Keep regular expressions under 300 characters".into());
                }
                let compiled = Regex::new(&self.pattern)
                    .map_err(|e| format!("Invalid regular expression: {e}"))?;
                if compiled.is_match("").unwrap_or(false) {
                    return Err("The regular expression must not match empty text".into());
                }
            }
            RuleKind::Keyword => {
                if self.terms().is_empty() {
                    return Err("Add at least one keyword".into());
                }
            }
        }
        Ok(self)
    }

    pub fn terms(&self) -> Vec<String> {
        self.pattern
            .lines()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect()
    }

    pub fn slug(&self) -> String {
        let lowered = self.name.to_lowercase();
        let mut slug = String::new();
        let mut in_gap = false;
        for c in lowered.chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                slug.push(c);
                in_gap = false;
            } else if !in_gap {
                slug.push('_');
                in_gap = true;
            }
        }
        let slug = slug.trim_matches('_').to_string();
        if slug.is_empty() { "term".into() } else { slug }
    }

    pub fn kind_name(&self) -> String {
        format!("custom:{}", self.slug())
    }

    pub fn label(&self) -> String {
        self.slug().to_uppercase()
    }

    pub fn compiled(&self) -> Result<Regex, String> {
        let flags = if self.case_sensitive { "" } else { "(?i)" };
        let source = match self.kind {
            RuleKind::Regex => self.pattern.clone(),
            RuleKind::Keyword => {
                let terms = longest_first(self.terms());
                terms
                    .iter()
                    .map(|t| value_pattern_source(t))
                    .collect::<Vec<_>>()
                    .join("|")
            }
        };
        Regex::new(&format!("{flags}{source}")).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettings {
    #[serde(default)]
    pub rules: Vec<CustomRule>,
}

impl PrivacySettings {
    pub fn validated(self) -> Result<Self, String> {
        if self.rules.len() > 100 {
            return Err("rules: at most 100 items".into());
        }
        let rules = self
            .rules
            .into_iter()
            .map(CustomRule::validated)
            .collect::<Result<Vec<_>, _>>()?;
        let slugs: HashSet<String> = rules.iter().map(CustomRule::slug).collect();
        if slugs.len() != rules.len() {
            return Err("Rule names must be different".into());
        }
        Ok(Self { rules })
    }

    pub fn never_cloud_types(&self) -> Vec<String> {
        self.rules
            .iter()
            .filter(|r| r.keep_local)
            .map(CustomRule::kind_name)
            .collect()
    }
}

pub fn rules_finder(rules: &[CustomRule]) -> Result<Finder, String> {
    let compiled: Vec<(CustomRule, Regex)> = rules
        .iter()
        .map(|r| r.compiled().map(|c| (r.clone(), c)))
        .collect::<Result<_, _>>()?;
    Ok(Arc::new(move |text: &str| {
        let mut out = Vec::new();
        for (rule, pattern) in &compiled {
            for m in pattern.find_iter(text).flatten() {
                if m.end() > m.start() {
                    out.push(PersonalDataMatch {
                        kind: rule.kind_name(),
                        label: rule.label(),
                        start: m.start(),
                        end: m.end(),
                        value: m.as_str().to_string(),
                    });
                }
            }
        }
        out
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pii::{FindOptions, find_personal_data, set_custom_finder, testing};

    fn rule(name: &str, kind: RuleKind, pattern: &str) -> CustomRule {
        CustomRule {
            name: name.into(),
            kind,
            pattern: pattern.into(),
            case_sensitive: false,
            keep_local: false,
        }
    }

    #[test]
    fn keywords_match_whole_terms_case_insensitively_also_in_cjk() {
        let _guard = testing::lock();
        let finder = rules_finder(&[rule("Project", RuleKind::Keyword, "Falcon\nBlue Sky")
            .validated()
            .unwrap()])
        .unwrap();
        set_custom_finder(Some(finder), vec!["custom:project".to_string()]);
        let found = find_personal_data(
            "falcon, Falconry, 藍天計畫 Blue Sky 與Falcon合作",
            &FindOptions::default(),
        );
        set_custom_finder(None, Vec::new());
        let values: Vec<&str> = found.iter().map(|m| m.value.as_str()).collect();
        assert_eq!(values, vec!["falcon", "Blue Sky", "Falcon"]);
        assert!(found.iter().all(|m| m.label == "PROJECT"));
    }

    #[test]
    fn regex_rules_and_validation() {
        let finder = rules_finder(&[rule("Ticket", RuleKind::Regex, r"OPS-\d{4}")
            .validated()
            .unwrap()])
        .unwrap();
        let values: Vec<String> = finder("see OPS-1234 and OPS-12")
            .into_iter()
            .map(|m| m.value)
            .collect();
        assert_eq!(values, vec!["OPS-1234".to_string()]);

        let bad = rule("Bad", RuleKind::Regex, "(unclosed")
            .validated()
            .unwrap_err();
        assert!(bad.contains("Invalid regular expression"), "{bad}");
        let empty = rule("Empty", RuleKind::Regex, "x*")
            .validated()
            .unwrap_err();
        assert!(empty.contains("empty"), "{empty}");

        let duplicate = PrivacySettings {
            rules: vec![
                rule("Project", RuleKind::Keyword, "Falcon"),
                rule("project", RuleKind::Keyword, "Falcon"),
            ],
        }
        .validated()
        .unwrap_err();
        assert!(duplicate.contains("different"), "{duplicate}");

        let legacy: PrivacySettings =
            serde_json::from_str(r#"{"never_cloud": ["email"]}"#).unwrap();
        assert!(legacy.never_cloud_types().is_empty());
    }
}
