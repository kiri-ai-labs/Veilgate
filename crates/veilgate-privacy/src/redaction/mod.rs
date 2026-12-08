pub mod placeholder;
pub mod stream;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::pii::{
    CustomFinder, FindOptions, find_personal_data, longest_first, replace_all_with, value_pattern,
};
pub use placeholder::*;
pub use stream::StreamRestorer;

static WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z][A-Za-z'’-]*|[\x{4e00}-\x{9fff}]+").expect("valid pattern")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultEntry {
    pub placeholder: String,
    pub kind: String,
    pub value: String,
}

pub struct RedactionVault {
    skip_types: HashSet<String>,
    known_words: HashSet<String>,
    custom: CustomFinder,
    additional_values: Vec<String>,
    placeholder_by_value: HashMap<String, String>,
    entries: Vec<VaultEntry>,
    index_by_placeholder: HashMap<String, usize>,
    counters: HashMap<String, u32>,
    reserved: HashSet<String>,
}

impl Default for RedactionVault {
    fn default() -> Self {
        Self::new(&[], CustomFinder::Installed, &[])
    }
}

impl RedactionVault {
    pub fn new(additional_values: &[String], custom: CustomFinder, skip_types: &[String]) -> Self {
        let values = longest_first(
            additional_values
                .iter()
                .filter(|v| v.chars().count() >= 2)
                .cloned()
                .collect(),
        );
        Self {
            skip_types: skip_types.iter().cloned().collect(),
            known_words: HashSet::new(),
            custom,
            additional_values: values,
            placeholder_by_value: HashMap::new(),
            entries: Vec::new(),
            index_by_placeholder: HashMap::new(),
            counters: HashMap::new(),
            reserved: HashSet::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn allow_words<'a>(&mut self, texts: impl IntoIterator<Item = &'a str>) {
        for text in texts {
            for word in WORD.find_iter(text) {
                self.known_words.insert(word.as_str().to_lowercase());
            }
        }
    }

    fn is_known_word(&self, value: &str) -> bool {
        let mut words = WORD.find_iter(value).peekable();
        words.peek().is_some()
            && words.all(|m| self.known_words.contains(&m.as_str().to_lowercase()))
    }

    pub fn values(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.value.clone()).collect()
    }

    pub fn entries(&self) -> &[VaultEntry] {
        &self.entries
    }

    pub fn reserve<'a>(&mut self, texts: impl IntoIterator<Item = &'a str>) {
        for text in texts {
            for m in PLACEHOLDER_PATTERN.find_iter(text) {
                self.reserved.insert(m.as_str().to_string());
            }
        }
    }

    pub fn redact(&mut self, text: &str, trusted: bool) -> String {
        let mut redacted = text.to_string();
        let options = FindOptions {
            custom: self.custom.clone(),
            entities: !trusted,
        };
        for m in find_personal_data(text, &options).iter().rev() {
            if self.skip_types.contains(&m.kind)
                || (m.kind == "person_name" && self.is_known_word(&m.value))
            {
                continue;
            }
            let placeholder = self.placeholder(&m.value, &m.label, &m.kind);
            redacted.replace_range(m.start..m.end, &placeholder);
        }

        if trusted || self.skip_types.contains("other") {
            return redacted;
        }
        for value in self.additional_values.clone() {
            if redacted.contains(value.as_str()) {
                redacted = replace_all_with(&value_pattern(&value), &redacted, || {
                    self.placeholder(&value, ADDITIONAL_VALUE_LABEL, "other")
                });
            }
        }
        redacted
    }

    pub fn restore(&self, text: &str) -> String {
        if self.entries.is_empty() {
            return text.to_string();
        }
        PLACEHOLDER_PATTERN
            .replace_all(text, |caps: &regex::Captures| {
                self.index_by_placeholder
                    .get(&caps[0])
                    .map_or_else(|| caps[0].to_string(), |&i| self.entries[i].value.clone())
            })
            .into_owned()
    }

    fn placeholder(&mut self, value: &str, label: &str, kind: &str) -> String {
        if let Some(existing) = self.placeholder_by_value.get(value) {
            return existing.clone();
        }
        let placeholder = loop {
            let counter = self.counters.entry(label.to_string()).or_insert(0);
            *counter += 1;
            let candidate = format!("[{label}_{counter}]");
            if !self.reserved.contains(&candidate) {
                break candidate;
            }
        };
        self.placeholder_by_value
            .insert(value.to_string(), placeholder.clone());
        self.index_by_placeholder
            .insert(placeholder.clone(), self.entries.len());
        self.entries.push(VaultEntry {
            placeholder: placeholder.clone(),
            kind: kind.into(),
            value: value.into(),
        });
        placeholder
    }
}

#[cfg(test)]
mod tests;
