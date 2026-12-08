pub mod generic;
#[cfg(feature = "ner")]
pub mod ner;
pub mod patterns;
pub mod taiwan;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, RwLock};

use fancy_regex::Regex;

use patterns::*;

pub(crate) fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("bad built-in pattern {pattern:?}: {e}"))
}

pub(crate) fn digit_value(c: char) -> Option<u32> {
    if let Some(d) = c.to_digit(10) {
        return Some(d);
    }
    const ZEROS: &[u32] = &[
        0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
        0x0D66, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x17E0, 0x1810, 0xFF10,
    ];
    let cp = c as u32;
    ZEROS
        .iter()
        .find(|&&z| (z..z + 10).contains(&cp))
        .map(|&z| cp - z)
}

pub(crate) fn ascii_digits(s: &str) -> String {
    s.chars()
        .filter_map(digit_value)
        .map(|d| char::from(b'0' + d as u8))
        .collect()
}

pub(crate) fn is_all_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| digit_value(c).is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalDataMatch {
    pub kind: String,
    pub label: String,
    pub start: usize,
    pub end: usize,
    pub value: String,
}

impl PersonalDataMatch {
    pub fn new(kind: &str, label: &str, start: usize, end: usize, value: &str) -> Self {
        Self {
            kind: kind.into(),
            label: label.into(),
            start,
            end,
            value: value.into(),
        }
    }
}

pub struct Detector {
    pub kind: &'static str,
    pub label: &'static str,
    pub pattern: Regex,
    pub validate: Option<fn(&str) -> bool>,
    has_value_group: bool,
}

impl Detector {
    fn new(
        kind: &'static str,
        label: &'static str,
        pattern: &str,
        validate: Option<fn(&str) -> bool>,
    ) -> Self {
        let pattern = compile(pattern);
        let has_value_group = pattern.capture_names().flatten().any(|n| n == "value");
        Self {
            kind,
            label,
            pattern,
            validate,
            has_value_group,
        }
    }

    pub fn matches(&self, text: &str) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        for caps in self.pattern.captures_iter(text).flatten() {
            let group = if self.has_value_group {
                caps.name("value")
            } else {
                caps.get(0)
            };
            let Some(m) = group else { continue };
            if self.validate.is_none_or(|check| check(m.as_str())) {
                out.push((m.start(), m.end(), m.as_str().to_string()));
            }
        }
        out
    }
}

pub static DETECTORS: LazyLock<Vec<Detector>> = LazyLock::new(|| {
    vec![
        Detector::new("private_key", "PRIVATE_KEY", PRIVATE_KEY_PATTERN, None),
        Detector::new("api_key", "API_KEY", API_KEY_PATTERN, None),
        Detector::new("jwt", "TOKEN", JWT_PATTERN, None),
        Detector::new("password", "PASSWORD", PASSWORD_PATTERN, None),
        Detector::new("email", "EMAIL", EMAIL_PATTERN, None),
        Detector::new(
            "taiwan_mobile",
            "TAIWAN_MOBILE",
            TAIWAN_MOBILE_PATTERN,
            None,
        ),
        Detector::new(
            "taiwan_id",
            "TAIWAN_ID",
            TAIWAN_ID_PATTERN,
            Some(taiwan::is_valid_taiwan_id),
        ),
        Detector::new(
            "taiwan_resident_certificate",
            "TAIWAN_ARC",
            TAIWAN_ARC_PATTERN,
            Some(taiwan::is_valid_resident_certificate),
        ),
        Detector::new(
            "taiwan_resident_certificate",
            "TAIWAN_ARC",
            TAIWAN_OLD_ARC_PATTERN,
            Some(taiwan::is_valid_resident_certificate),
        ),
        Detector::new(
            "taiwan_ubn",
            "TAIWAN_UBN",
            TAIWAN_UBN_PATTERN,
            Some(taiwan::is_valid_ubn),
        ),
        Detector::new("passport", "PASSPORT", PASSPORT_PATTERN, None),
        Detector::new("nhi_card", "NHI_CARD", NHI_CARD_PATTERN, None),
        Detector::new(
            "credit_card",
            "CREDIT_CARD",
            CREDIT_CARD_PATTERN,
            Some(generic::is_valid_credit_card),
        ),
        Detector::new(
            "taiwan_landline",
            "TAIWAN_LANDLINE",
            TAIWAN_LANDLINE_PATTERN,
            Some(generic::is_landline),
        ),
        Detector::new("address", "ADDRESS", TAIWAN_ADDRESS_PATTERN, None),
        Detector::new("address", "ADDRESS", STREET_ADDRESS_PATTERN, None),
    ]
});

pub const TYPE_ORDER: &[&str] = &[
    "email",
    "taiwan_mobile",
    "taiwan_landline",
    "taiwan_id",
    "taiwan_resident_certificate",
    "taiwan_ubn",
    "passport",
    "nhi_card",
    "credit_card",
    "address",
    "api_key",
    "jwt",
    "private_key",
    "password",
];

pub type Finder = Arc<dyn Fn(&str) -> Vec<PersonalDataMatch> + Send + Sync>;

#[derive(Default)]
struct Registry {
    extra_finders: Vec<Finder>,
    extra_types: HashSet<String>,
    custom_finder: Option<Finder>,
    custom_types: HashSet<String>,
}

static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(|| RwLock::new(Registry::default()));

fn registry() -> std::sync::RwLockReadGuard<'static, Registry> {
    REGISTRY.read().unwrap_or_else(|e| e.into_inner())
}

fn registry_mut() -> std::sync::RwLockWriteGuard<'static, Registry> {
    REGISTRY.write().unwrap_or_else(|e| e.into_inner())
}

pub fn set_custom_finder(finder: Option<Finder>, types: impl IntoIterator<Item = String>) {
    let mut reg = registry_mut();
    reg.custom_finder = finder;
    reg.custom_types = types.into_iter().collect();
}

pub fn register_finder(finder: Finder, types: impl IntoIterator<Item = String>) {
    let mut reg = registry_mut();
    reg.extra_finders.push(finder);
    reg.extra_types.extend(types);
}

pub fn clear_registered_finders() {
    let mut reg = registry_mut();
    reg.extra_finders.clear();
    reg.extra_types.clear();
}

pub fn supported_types() -> HashSet<String> {
    let reg = registry();
    DETECTORS
        .iter()
        .map(|d| d.kind.to_string())
        .chain(reg.extra_types.iter().cloned())
        .chain(reg.custom_types.iter().cloned())
        .collect()
}

pub fn redaction_types() -> Vec<String> {
    let mut types: HashSet<String> = DETECTORS.iter().map(|d| d.kind.to_string()).collect();
    types.extend(registry().extra_types.iter().cloned());
    in_display_order(types)
}

pub fn has_slow_finders() -> bool {
    !registry().extra_finders.is_empty()
}

#[derive(Clone, Default)]
pub enum CustomFinder {
    #[default]
    Installed,
    Only(Option<Finder>),
}

#[derive(Clone)]
pub struct FindOptions {
    pub custom: CustomFinder,
    pub entities: bool,
}

impl Default for FindOptions {
    fn default() -> Self {
        Self {
            custom: CustomFinder::Installed,
            entities: true,
        }
    }
}

impl FindOptions {
    pub fn structured_only() -> Self {
        Self {
            entities: false,
            ..Self::default()
        }
    }
}

pub fn find_personal_data(text: &str, options: &FindOptions) -> Vec<PersonalDataMatch> {
    let mut found: Vec<PersonalDataMatch> = Vec::new();
    let mut add = |candidate: PersonalDataMatch| {
        if !found
            .iter()
            .any(|o| candidate.start < o.end && o.start < candidate.end)
        {
            found.push(candidate);
        }
    };
    for detector in DETECTORS.iter() {
        for (start, end, value) in detector.matches(text) {
            add(PersonalDataMatch {
                kind: detector.kind.into(),
                label: detector.label.into(),
                start,
                end,
                value,
            });
        }
    }
    let (installed_custom, extras) = {
        let reg = registry();
        (
            reg.custom_finder.clone(),
            if options.entities {
                reg.extra_finders.clone()
            } else {
                Vec::new()
            },
        )
    };
    let custom = match &options.custom {
        CustomFinder::Installed => installed_custom,
        CustomFinder::Only(finder) => finder.clone(),
    };
    for finder in custom.into_iter().chain(extras) {
        for candidate in finder(text) {
            add(candidate);
        }
    }
    found.sort_by_key(|m| m.start);
    found
}

pub fn detect_personal_data(text: &str) -> Vec<String> {
    in_display_order(
        find_personal_data(text, &FindOptions::default())
            .into_iter()
            .map(|m| m.kind)
            .collect(),
    )
}

fn in_display_order(types: HashSet<String>) -> Vec<String> {
    let mut ordered: Vec<String> = TYPE_ORDER
        .iter()
        .filter(|t| types.contains(**t))
        .map(|t| t.to_string())
        .collect();
    let mut rest: Vec<String> = types
        .into_iter()
        .filter(|t| !TYPE_ORDER.contains(&t.as_str()))
        .collect();
    rest.sort();
    ordered.extend(rest);
    ordered
}

pub(crate) fn longest_first(mut values: Vec<String>) -> Vec<String> {
    values.sort_by(|a, b| {
        b.chars()
            .count()
            .cmp(&a.chars().count())
            .then_with(|| a.cmp(b))
    });
    values.dedup();
    values
}

pub fn value_pattern_source(value: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let left = if value.chars().next().is_some_and(is_word) {
        NOT_AFTER_WORD
    } else {
        ""
    };
    let right = if value.chars().next_back().is_some_and(is_word) {
        NOT_BEFORE_WORD
    } else {
        ""
    };
    format!("{left}{}{right}", fancy_regex::escape(value))
}

pub fn value_pattern(value: &str) -> Regex {
    compile(&value_pattern_source(value))
}

pub(crate) fn replace_all_with(
    pattern: &Regex,
    text: &str,
    mut replacement: impl FnMut() -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in pattern.find_iter(text).flatten() {
        out.push_str(&text[last..m.start()]);
        out.push_str(&replacement());
        last = m.end();
    }
    out.push_str(&text[last..]);
    out
}

pub fn redact_personal_data(text: &str, additional_values: &[String]) -> String {
    let mut redacted = text.to_string();
    for m in find_personal_data(text, &FindOptions::default())
        .iter()
        .rev()
    {
        redacted.replace_range(m.start..m.end, &format!("[{}]", m.label));
    }
    let values = longest_first(
        additional_values
            .iter()
            .filter(|v| v.chars().count() >= 2)
            .cloned()
            .collect(),
    );
    for value in values {
        if redacted.contains(value.as_str()) {
            redacted = replace_all_with(&value_pattern(&value), &redacted, || {
                "[PERSONAL_DATA]".to_string()
            });
        }
    }
    redacted
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Mutex, MutexGuard};

    static GLOBAL_STATE: Mutex<()> = Mutex::new(());

    pub fn lock() -> MutexGuard<'static, ()> {
        GLOBAL_STATE.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests;
