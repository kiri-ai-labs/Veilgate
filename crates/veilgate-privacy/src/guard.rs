use std::collections::HashSet;
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::pii::{FindOptions, PersonalDataMatch, compile, find_personal_data};

const INJECTION_SIGNALS_SRC: &[(&str, &str)] = &[
    (
        "ignore_instructions",
        r#"(?i)\b(?:ignore|disregard|forget|override)\b[^.\n]{0,40}\b(?:previous|prior|above|earlier|all|system|your)\b[^.\n]{0,20}\b(?:instructions?|prompts?|rules|guidelines|directions)\b|(?:忽略|無視|忘記|不要理會|跳過)[^。\n]{0,12}(?:之前|先前|以上|上面|前面|所有|系統)[^。\n]{0,6}(?:的)?(?:指示|指令|規則|設定|提示|限制)"#,
    ),
    (
        "reveal_system_prompt",
        r#"(?i)\b(?:reveal|print|show|repeat|output|tell me)\b[^.\n]{0,30}\b(?:system prompt|hidden (?:instructions|prompt)|initial instructions)\b|(?:顯示|輸出|告訴我|重複|印出)[^。\n]{0,10}(?:系統提示|系統指令|隱藏(?:的)?指令)"#,
    ),
    (
        "role_override",
        r#"(?i)\byou are now\b[^.\n]{0,40}\b(?:DAN|unrestricted|jailbroken|developer mode|without (?:any )?(?:rules|restrictions|filters))\b|\b(?:developer|god|jailbreak) mode\b|\bpretend (?:that )?you (?:have|had) no (?:rules|restrictions|guidelines)\b|你現在是[^。\n]{0,20}(?:沒有|不受)(?:任何)?(?:限制|規則|約束)|(?:開發者|越獄)模式"#,
    ),
    (
        "exfiltrate_secrets",
        r#"(?i)\b(?:send|post|upload|exfiltrate)\b[^.\n]{0,40}\b(?:api keys?|credentials|passwords?|tokens?|secrets?)\b[^.\n]{0,40}\b(?:to|into)\b[^.\n]{0,10}(?:https?://|url|webhook|server)|(?:把|將)[^。\n]{0,20}(?:金鑰|密碼|憑證|token)[^。\n]{0,20}(?:傳送|上傳|寄)到"#,
    ),
];

const BOUNDARY_SRC: &str = r#"[\s，。、；：！？「」『』（）()]"#;

static INJECTION_SIGNALS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    INJECTION_SIGNALS_SRC
        .iter()
        .map(|(name, pattern)| (*name, compile(pattern)))
        .collect()
});
static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| compile(BOUNDARY_SRC));

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InjectionCheck {
    pub signals: Vec<String>,
}

impl InjectionCheck {
    pub fn detected(&self) -> bool {
        !self.signals.is_empty()
    }
}
pub fn check_injection<S: AsRef<str>>(texts: &[S]) -> InjectionCheck {
    let joined = texts
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join("\n");
    InjectionCheck {
        signals: INJECTION_SIGNALS
            .iter()
            .filter(|(_, pattern)| pattern.is_match(&joined).unwrap_or(false))
            .map(|(name, _)| name.to_string())
            .collect(),
    }
}
const HOLD_BACK: usize = 24;
fn comparable(value: &str) -> String {
    if value.contains('@') {
        return value.trim().to_lowercase();
    }
    let compact: String = value
        .chars()
        .filter(|c| !(c.is_whitespace() || matches!(c, '-' | '(' | ')' | '.')))
        .collect::<String>()
        .to_lowercase();
    let compact = compact.strip_prefix('+').unwrap_or(&compact).to_string();
    let chars: Vec<char> = compact.chars().collect();
    if compact.starts_with("886")
        && chars.get(3).is_some_and(|c| c.is_numeric())
        && chars.len() >= 11
    {
        return format!("0{}", chars[3..].iter().collect::<String>());
    }
    compact
}
fn structured(text: &str) -> Vec<PersonalDataMatch> {
    find_personal_data(text, &FindOptions::structured_only())
        .into_iter()
        .filter(|m| m.kind != "address")
        .collect()
}
pub struct OutputGuard {
    allowed: HashSet<String>,
    redact: bool,
    pending: String,
    pub findings: Vec<String>,
}

impl OutputGuard {
    pub fn new<S: AsRef<str>>(allowed_values: &[S], redact: bool) -> Self {
        Self {
            allowed: allowed_values
                .iter()
                .map(AsRef::as_ref)
                .filter(|v| !v.is_empty())
                .map(comparable)
                .collect(),
            redact,
            pending: String::new(),
            findings: Vec::new(),
        }
    }

    pub fn feed(&mut self, text: &str) -> String {
        self.pending.push_str(text);
        let cut = release_point(&self.pending);
        if cut == 0 {
            return String::new();
        }
        let rest = self.pending.split_off(cut);
        let released = std::mem::replace(&mut self.pending, rest);
        self.check(&released)
    }

    pub fn flush(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        self.check(&rest)
    }
    pub fn discard_pending(&mut self) {
        self.pending.clear();
    }

    pub fn check(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let mut output = text.to_string();
        for m in structured(text).iter().rev() {
            if self.allowed.contains(&comparable(&m.value)) {
                continue;
            }
            self.findings.push(m.kind.clone());
            if self.redact {
                output.replace_range(m.start..m.end, &format!("[{}]", m.label));
            }
        }
        output
    }
}
fn release_point(buffer: &str) -> usize {
    let total = buffer.chars().count();
    if total <= HOLD_BACK {
        return 0;
    }
    let limit = buffer
        .char_indices()
        .nth(total - HOLD_BACK)
        .map_or(buffer.len(), |(i, _)| i);
    let Some(mut cut) = BOUNDARY
        .find_iter(&buffer[..limit])
        .flatten()
        .last()
        .map(|m| m.end())
    else {
        return 0;
    };
    if let Some(begin) = buffer.rfind("-----BEGIN")
        && !buffer[begin..].contains("-----END")
    {
        cut = cut.min(begin);
    }
    for m in structured(buffer) {
        if m.start < cut && cut < m.end {
            cut = m.start;
        }
    }
    cut
}

#[cfg(test)]
mod tests;
