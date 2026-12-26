pub mod generic;
#[cfg(feature = "ner")]
pub mod ner;
pub mod patterns;
pub mod taiwan;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, RwLock};

use fancy_regex::Regex;

use patterns::*;

pub const EVAL_CASES_JSON: &str = include_str!("../../data/pii_eval.json");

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

fn is_plausible_person_name(value: &str) -> bool {
    !CHINESE_NAME_REJECT.iter().any(|w| value.contains(w))
        && value
            .chars()
            .last()
            .is_some_and(|c| !CHINESE_NAME_REJECT_LAST.contains(c))
}

pub(crate) fn is_contextual_person_name(value: &str) -> bool {
    is_plausible_person_name(value)
        && !CHINESE_NAME_COMMON.iter().any(|w| value.starts_with(w))
        && !["電話", "手機", "信箱", "號碼", "分機"]
            .iter()
            .any(|w| value.contains(w))
}

fn is_task_person_name(value: &str) -> bool {
    is_contextual_person_name(value) && (2..=4).contains(&value.chars().count())
}

fn is_assigned_person_name(value: &str) -> bool {
    is_contextual_person_name(value)
        && !CHINESE_LOCALITY_SHORT.contains(&value)
        && !(value.starts_with(['週', '周'])
            && value
                .chars()
                .nth(1)
                .is_some_and(|c| "一二三四五六日".contains(c)))
}

fn is_english_person_name(value: &str) -> bool {
    !value
        .split([' ', '-'])
        .any(|word| ENGLISH_NAME_ORG_WORDS.contains(&word))
}

fn is_full_person_name(value: &str) -> bool {
    value.chars().count() >= 3 && is_contextual_person_name(value)
}

static CONTACT_NAME: LazyLock<Regex> = LazyLock::new(|| {
    compile(&format!(
        r"(?:^|[\n。！？!?；;，,、:：「『（(\[【\s]){CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?P<gap>(?>[（(，,、:：/|｜\s]*)(?:(?P<label>{CONTACT_LABEL})(?>\s*)[:：]?(?>\s*)[（(]?)?)(?=\+?[0-9０-９＋]|[A-Za-z0-9_.+-]+@)"
    ))
});

fn has_contact_field_before(text: &str, start: usize) -> bool {
    let head = text[..start].trim_end();
    let Some(head) = head.strip_suffix([':', '：']) else {
        return false;
    };
    let head = head.trim_end();
    CONTACT_FIELD_LEFT.iter().any(|f| {
        head.get(head.len().saturating_sub(f.len())..)
            .is_some_and(|tail| tail.len() == f.len() && tail.eq_ignore_ascii_case(f))
    })
}

fn contact_adjacent_names(text: &str, found: &[PersonalDataMatch]) -> Vec<PersonalDataMatch> {
    let mut out = Vec::new();
    for caps in CONTACT_NAME.captures_iter(text).flatten() {
        let (Some(name), Some(gap)) = (caps.name("value"), caps.name("gap")) else {
            continue;
        };
        let Some(target) = found.iter().find(|m| {
            m.start == gap.end()
                && matches!(
                    m.kind.as_str(),
                    "email" | "taiwan_mobile" | "taiwan_landline"
                )
        }) else {
            continue;
        };
        let parenthesized_email = target.kind == "email"
            && matches!(gap.as_str(), "(" | "（")
            && text[target.end..].starts_with([')', '）']);
        let evidenced = caps.name("label").is_some()
            || parenthesized_email
            || has_contact_field_before(text, name.start());
        if evidenced && is_contextual_person_name(name.as_str()) {
            out.push(PersonalDataMatch::new(
                "person_name",
                "PERSON_NAME",
                name.start(),
                name.end(),
                name.as_str(),
            ));
        }
    }
    out
}

fn repeated_name_matches<'a>(
    text: &str,
    seeds: impl Iterator<Item = &'a PersonalDataMatch>,
) -> Vec<PersonalDataMatch> {
    let names = longest_first(
        seeds
            .filter(|m| m.kind == "person_name" && is_plausible_person_name(&m.value))
            .map(|m| m.value.clone())
            .collect(),
    );
    let is_han = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = Vec::new();
    for name in names {
        let long = name.chars().count() >= 3;
        for (start, _) in text.match_indices(name.as_str()) {
            let end = start + name.len();
            let before = text[..start].chars().next_back();
            let after = text[end..].chars().next();
            if before.is_some_and(is_word) || after.is_some_and(is_word) {
                continue;
            }
            let left_ok = !before.is_some_and(is_han)
                || (long && before.is_some_and(|c| REPEAT_NAME_LEFT.contains(c)));
            let right_ok = !after.is_some_and(is_han)
                || ["先生", "小姐", "女士", "太太"]
                    .iter()
                    .any(|t| text[end..].starts_with(t))
                || (long && after.is_some_and(|c| REPEAT_NAME_RIGHT.contains(c)));
            if left_ok && right_ok {
                out.push(PersonalDataMatch::new(
                    "person_name",
                    "PERSON_NAME",
                    start,
                    end,
                    &name,
                ));
            }
        }
    }
    out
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
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_NAME_CUE}(?>\s*)(?:[:：](?>\s*))?{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})"
            ),
            None,
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_NAME_ROLE}\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?={CHINESE_NAME_VERB})"
            ),
            Some(is_plausible_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{ENGLISH_NAME_LABEL}(?>\s*)(?:[:：](?>\s*))?{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_plausible_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(r"(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})(?={CHINESE_NAME_TITLE})"),
            None,
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_NAME_FIELD}{CHINESE_NAME_SEP}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_plausible_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?:親愛的|敬愛的|尊敬的)\s*(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_plausible_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?<![\x{{4e00}}-\x{{9fff}}])(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})(?=(?>\s*)(?:[，,、](?>\s*))?{CHINESE_NAME_GREETING})"
            ),
            Some(is_plausible_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_ROLE_STRUCT}{CHINESE_NAME_SEP}{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_ROLE_WEAK}\s*[:：]\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?:{CHINESE_ROLE_STRUCT}|{CHINESE_ROLE_WEAK})\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?={CHINESE_NAME_ACTION})"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?:(?:{ENGLISH_NAME_SALUTATION})(?>\s*)(?:[,，:：](?>\s*))?|(?:{ENGLISH_NAME_ROLE})\s*(?:[:：]|\bis\b)\s*){CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_RECIPIENT_VERB}\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})(?=(?>\s*)(?:[，,、](?>\s*))?(?:{CHINESE_RECIPIENT_FOLLOW}|的?{CHINESE_RELATION}|{CHINESE_CONTACT_GAP}{CHINESE_CONTACT_MARK}))"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?:(?<!{CHINESE_HAN})|{CHINESE_RECIPIENT_VERB})(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})的{CHINESE_RELATION}"
            ),
            Some(is_full_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_RELATION}\s*(?:是|叫|名叫|為|名為)\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}){CHINESE_NAME_END}"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_SENTENCE_START}{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})(?={CHINESE_PERSONAL_ACTION})"
            ),
            Some(is_full_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_ASSIGN_PREFIX}\s*{CHINESE_ASSIGN_TIME}{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?={CHINESE_ASSIGN_VERB})"
            ),
            Some(is_assigned_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_TASK_PREFIX}\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?={CHINESE_TASK_TIME}{CHINESE_TASK_VERB})"
            ),
            Some(is_task_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_NAME_GREETING}\s*[，,、:：]\s*{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME})(?=\s*[，,、:：。！!])"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{CHINESE_STAFF_FIELD}(?>\s*)(?:[:：是為](?>\s*))?{CHINESE_NOT_ORG}(?P<value>{CHINESE_SURNAME}{CHINESE_GIVEN_NAME_LAZY})(?=(?>\s*)(?:[，,、](?>\s*))?(?:{CHINESE_NAME_ACTION}|{CHINESE_POSSESSIVE_PRIVATE}))"
            ),
            Some(is_contextual_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"{ENGLISH_CONTACT_LABEL}\s*(?:[:：-]|\bis\b)\s*(?P<value>{ENGLISH_FULL_NAME})(?![A-Za-z])"
            ),
            Some(is_english_person_name),
        ),
        Detector::new(
            "person_name",
            "PERSON_NAME",
            &format!(
                r"(?<![A-Za-z])(?P<value>{ENGLISH_FULL_NAME})\s*[(（,，:：-]\s*{ENGLISH_CONTACT_AFTER}(?=(?:{EMAIL_PATTERN}|{TAIWAN_MOBILE_PATTERN}|{TAIWAN_LANDLINE_PATTERN}))"
            ),
            Some(is_english_person_name),
        ),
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
    "person_name",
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

/// Find configured custom types for routing before overlapping masking spans are resolved.
pub fn matched_custom_types<'a>(
    texts: impl IntoIterator<Item = &'a str>,
    selected: &[String],
) -> HashSet<String> {
    let finder = {
        let reg = registry();
        if !selected.iter().any(|kind| reg.custom_types.contains(kind)) {
            return HashSet::new();
        }
        reg.custom_finder.clone()
    };
    let Some(finder) = finder else {
        return HashSet::new();
    };
    texts
        .into_iter()
        .flat_map(|text| finder(text))
        .filter_map(|matched| selected.contains(&matched.kind).then_some(matched.kind))
        .collect()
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
    fn add(found: &mut Vec<PersonalDataMatch>, candidate: PersonalDataMatch) -> bool {
        let free = !found
            .iter()
            .any(|o| candidate.start < o.end && o.start < candidate.end);
        if free {
            found.push(candidate);
        }
        free
    }
    for detector in DETECTORS.iter() {
        for (start, end, value) in detector.matches(text) {
            add(
                &mut found,
                PersonalDataMatch {
                    kind: detector.kind.into(),
                    label: detector.label.into(),
                    start,
                    end,
                    value,
                },
            );
        }
    }
    let builtin_count = found.len();
    let contact_names = contact_adjacent_names(text, &found);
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
            add(&mut found, candidate);
        }
    }
    let kept_contact_names: Vec<PersonalDataMatch> = contact_names
        .into_iter()
        .filter(|candidate| add(&mut found, candidate.clone()))
        .collect();
    let repeats = repeated_name_matches(
        text,
        found[..builtin_count].iter().chain(&kept_contact_names),
    );
    for candidate in repeats {
        add(&mut found, candidate);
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

pub(crate) fn in_display_order(types: HashSet<String>) -> Vec<String> {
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
