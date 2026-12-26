use serde_json::Value;
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::usage::TokenUsage;

use std::sync::LazyLock;

use regex::Regex;

use crate::pii::patterns::{CHINESE_GIVEN_NAME, CHINESE_SURNAME};
use crate::pii::{
    FindOptions, compile, find_personal_data, in_display_order, redact_personal_data,
};
use crate::prompts::REQUEST_ANALYSIS_SYSTEM_PROMPT;
use crate::schemas::RequestAnalysis;
use crate::thinking::strip_thinking;
pub fn extract_json_object(text: &str) -> Option<serde_json::Map<String, Value>> {
    for (start, _) in text.match_indices('{') {
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        if let Some(Ok(Value::Object(map))) = values.next()
            && map.contains_key("contains_personal_data")
        {
            return Some(map);
        }
    }
    None
}
pub fn analysis_messages(user_input: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage::text("system", REQUEST_ANALYSIS_SYSTEM_PROMPT),
        ChatMessage::text("user", &redact_personal_data(user_input, &[])),
    ]
}
pub fn parse_analysis(
    content: &str,
    reasoning_content: Option<&str>,
    user_input: &str,
    usage: Option<TokenUsage>,
) -> Result<RequestAnalysis, GatewayError> {
    let payload = extract_json_object(&strip_thinking(content))
        .or_else(|| extract_json_object(content))
        .or_else(|| reasoning_content.and_then(extract_json_object));
    let invalid = || GatewayError::ProviderRequest {
        message: "Analysis model returned an invalid analysis result".into(),
        status_code: None,
    };
    let mut payload = payload.ok_or_else(invalid)?;
    let semantic_intent = payload.remove("semantic_intent").and_then(|value| {
        value
            .as_str()
            .filter(|label| label.len() <= 16)
            .map(str::to_owned)
    });
    let analysis: RequestAnalysis =
        serde_json::from_value(Value::Object(payload)).map_err(|_| invalid())?;

    let found = find_personal_data(user_input, &FindOptions::default());
    let rule_spans: Vec<(usize, usize)> = found.iter().map(|m| (m.start, m.end)).collect();
    let detected_types = in_display_order(found.into_iter().map(|m| m.kind).collect());
    let mut proposed_values: Vec<String> = Vec::new();
    for value in &analysis.personal_data_values {
        let stripped = value.trim();
        if !stripped.is_empty()
            && user_input.contains(stripped)
            && !proposed_values.iter().any(|v| v == stripped)
        {
            proposed_values.push(stripped.to_string());
        }
    }
    let public_keys = public_key_ranges(user_input);
    let reported_values: Vec<String> = proposed_values
        .iter()
        .filter(|value| !is_public_non_personal(value, user_input, &rule_spans, &public_keys))
        .cloned()
        .collect();
    let mut personal_data_types: Vec<String> = Vec::new();
    for data_type in analysis.personal_data_types.iter().chain(&detected_types) {
        if !personal_data_types.contains(data_type) {
            personal_data_types.push(data_type.clone());
        }
    }
    Ok(RequestAnalysis {
        contains_personal_data: analysis.contains_personal_data
            || !detected_types.is_empty()
            || !proposed_values.is_empty(),
        personal_data_types,
        personal_data_values: reported_values,
        semantic_intent,
        usage,
    })
}

const CLAUSE_BREAKS: &[char] = &['。', '，', '、', '；', ';', '！', '!', '？', '?', ',', '\n'];
const REFERENCE_LABELS: &[&str] = &[
    "ticket",
    "issue",
    "work order",
    "work-order",
    "workorder",
    "document",
    "reference",
    "ref ",
    "ref.",
    "announcement",
    "record",
    "case",
    "工單",
    "公文",
    "文號",
    "文件",
    "公告",
    "紀錄",
    "記錄",
    "參考",
    "案件",
    "議題",
];
const CLEAR_REFERENCE_LABELS: &[&str] = &[
    "工單編號",
    "專案代號",
    "課程代碼",
    "文號",
    "工單",
    "變更單號",
    "公告編號",
    "參考代碼",
    "參考編號",
    "公文字號",
    "ref",
    "案件編號",
    "ticket",
    "work order",
    "change request",
    "reference code",
    "public case id",
    "document id",
    "document no",
    "doc id",
    "issue id",
    "ticket id",
    "pull request",
    "advisory",
    "cve id",
    "cve",
    "rfc",
    "公文編號",
    "發文字號",
    "公告字號",
    "議題編號",
    "公開招標案號",
];
const HOST_FIELD_LABELS: &[&str] = &[
    "domain",
    "hostname",
    "host",
    "dns",
    "fqdn",
    "網域",
    "域名",
    "主機",
    "主機名稱",
];
const VERSION_FIELD_LABELS: &[&str] = &[
    "version",
    "release",
    "package",
    "pkg",
    "dependency",
    "版本",
    "套件",
    "依賴",
];
const FIELD_SEPARATORS: &[char] = &[' ', ':', '：', '#', '=', '"', '\'', '`', '\u{3000}'];
const LABEL_SEPARATORS: &[char] = &[' ', ':', '：', '#', '\u{3000}'];
const CONTEXT_CHARS: usize = 40;
const PERSONAL_CODE_CUES: &[&str] = &[
    "passport",
    "護照",
    "身分證",
    "身份證",
    "national id",
    "ssn",
    "patient",
    "病患",
    "病歷",
    "medical",
    "健保",
    "insurance",
    "保險",
    "member",
    "會員",
    "account",
    "帳號",
    "帳戶",
    "employee",
    "員工",
    "student",
    "學號",
    "flight",
    "booking",
    "reservation",
    "訂位",
    "機票",
    "boarding",
    "license",
    "駕照",
    "card",
    "卡號",
    "bank",
    "銀行",
    "salary",
    "tax",
    "稅",
    "password",
    "密碼",
    "passcode",
    "secret",
    "token",
    "權杖",
    "private key",
    "私鑰",
];
const PERSON_FIELD_CUES: &[&str] = &[
    "name",
    "recipient",
    "attn",
    "姓名",
    "名字",
    "我叫",
    "收件人",
    "聯絡人",
    "聯絡窗口",
    "本人",
    "客戶",
];
const PRIVATE_ADDRESS_CUES: &[&str] = &[
    "address", "home", "residen", "lives", "living", "mailing", "billing", "地址", "住址", "住家",
    "家裡", "住在", "居住", "戶籍", "寄到", "配送",
];
const STREET_CHARS: &[char] = &['路', '街', '巷', '弄', '號', '段', '樓'];
const ADMIN_CHARS: &[char] = &['區', '市', '縣', '鄉', '鎮', '村', '里'];

static REFERENCE_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z]{2,10}(?:-[A-Za-z0-9]{1,10})*-[0-9]{2,}$").expect("valid pattern")
});
static ROUTED_REFERENCE_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z]{2,10}(?:-[A-Za-z0-9]{1,10})*-[0-9]{2,}-[A-Za-z]{1,4}$")
        .expect("valid pattern")
});
static RESERVED_HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:[a-z0-9-]{1,63}\.)*(?:example\.(?:com|org|net)|[a-z0-9-]{1,63}\.(?:example|test|invalid|localhost))$",
    )
    .expect("valid pattern")
});
static SEMVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^v?\d{1,4}\.\d{1,4}\.\d{1,4}(?:[-+][0-9A-Za-z.-]{1,24})?$").expect("valid pattern")
});
static PUBLIC_KEY_ENVELOPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"-----BEGIN (?P<begin>(?:RSA |EC |DSA |OPENSSH )?PUBLIC KEY)-----(?P<body>[A-Za-z0-9+/=\s]+)-----END (?P<end>(?:RSA |EC |DSA |OPENSSH )?PUBLIC KEY)-----",
    )
    .expect("valid pattern")
});
static PERSON_NAME_SHAPE: LazyLock<fancy_regex::Regex> =
    LazyLock::new(|| compile(&format!("^{CHINESE_SURNAME}{CHINESE_GIVEN_NAME}$")));
static ADMIN_PLACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[\p{Han}]{1,4}[縣市區鄉鎮]|(?:[臺台]北|新北|桃園|[臺台]中|[臺台]南|高雄|基隆|新竹|嘉義)市[\p{Han}]{1,3}區|(?:新竹|苗栗|彰化|南投|雲林|嘉義|屏東|宜蘭|花蓮|[臺台]東|澎湖|金門|連江)縣[\p{Han}]{1,3}[鄉鎮市]|[A-Z][a-z]+(?: [A-Z][a-z]+)* (?:City|County|District|Province))$")
        .expect("valid pattern")
});
static PUBLIC_FACILITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:航廈|機場|服務台|服務處|服務站|客服處|品保處|會議室|大廳|中心|圖書館|博物館|車站|\b(?:terminal|airport|service desk|help desk|conference room|meeting room|center|centre|library|museum|station|lobby)(?: \d{1,2}[a-z]?)?)$",
    )
    .expect("valid pattern")
});
static STREET_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:road|rd|street|st|avenue|ave|boulevard|blvd|lane|floor|suite)\b|\d{3,}")
        .expect("valid pattern")
});

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn tail(text: &str, count: usize) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(count).collect();
    chars.reverse();
    chars.into_iter().collect()
}

fn head(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn is_token_boundary(text: &str, start: usize, label: &str) -> bool {
    let end = start + label.len();
    let left_ok = !label.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !text[..start].ends_with(|c: char| c.is_ascii_alphanumeric());
    let right_ok = !label.ends_with(|c: char| c.is_ascii_alphanumeric())
        || !text[end..].starts_with(|c: char| c.is_ascii_alphanumeric());
    left_ok && right_ok
}

fn reference_label_before(before: &str, labels: &[&str]) -> bool {
    let window_start = before.len() - tail(before, 30).len();
    labels.iter().any(|label| {
        before
            .match_indices(label)
            .any(|(start, _)| start >= window_start && is_token_boundary(before, start, label))
    })
}

fn reference_label_after(after: &str, labels: &[&str]) -> bool {
    let window_end = head(after, 12).len();
    labels.iter().any(|label| {
        after.match_indices(label).any(|(start, _)| {
            start + label.len() <= window_end && is_token_boundary(after, start, label)
        })
    })
}

fn strip_clear_label(value: &str) -> Option<&str> {
    CLEAR_REFERENCE_LABELS.iter().find_map(|label| {
        let prefix = value.get(..label.len())?;
        if !prefix.eq_ignore_ascii_case(label) {
            return None;
        }
        let rest = &value[label.len()..];
        let code = rest.trim_start_matches(LABEL_SEPARATORS);
        (!code.is_empty() && (!label.is_ascii() || code.len() < rest.len())).then_some(code)
    })
}

fn ends_with_clear_label(before: &str) -> bool {
    let trimmed = before.trim_end_matches(LABEL_SEPARATORS);
    CLEAR_REFERENCE_LABELS.iter().any(|label| {
        let Some(head) = trimmed.strip_suffix(label) else {
            return false;
        };
        !label.is_ascii()
            || (!head.ends_with(|c: char| c.is_ascii_alphanumeric())
                && (*label != "ref" || trimmed.len() < before.len()))
    })
}

fn ends_with_field_label(before: &str, labels: &[&str]) -> bool {
    let trimmed = before.trim_end_matches(FIELD_SEPARATORS);
    let trimmed = trimmed
        .strip_suffix("記為")
        .or_else(|| trimmed.strip_suffix("設定為"))
        .unwrap_or(trimmed)
        .trim_end_matches(FIELD_SEPARATORS);
    labels.iter().any(|label| {
        trimmed.strip_suffix(label).is_some_and(|head| {
            !label.is_ascii() || !head.ends_with(|c: char| c.is_ascii_alphanumeric())
        })
    })
}

fn is_standalone(before: &str, after: &str) -> bool {
    !before
        .ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '/' | '-' | '_'))
        && !after.starts_with(|c: char| {
            c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '/' | '?' | '#' | '-' | '_')
        })
}

fn is_public_structured_value(value: &str, before: &str, after: &str) -> bool {
    let labels = if RESERVED_HOST.is_match(value) {
        HOST_FIELD_LABELS
    } else if SEMVER.is_match(value) {
        VERSION_FIELD_LABELS
    } else {
        return false;
    };
    let clause = format!("{before}{value}{after}");
    !contains_any(&clause, PERSONAL_CODE_CUES)
        && is_standalone(before, after)
        && ends_with_field_label(before, labels)
}

fn public_key_ranges(input: &str) -> Vec<(usize, usize)> {
    if !input.contains("PUBLIC KEY-----") {
        return Vec::new();
    }
    PUBLIC_KEY_ENVELOPE
        .captures_iter(input)
        .filter_map(|caps| {
            let whole = caps.get(0)?;
            let body = caps.name("body")?.as_str();
            (caps["begin"] == caps["end"] && body.chars().any(|c| c.is_ascii_alphanumeric()))
                .then_some((whole.start(), whole.end()))
        })
        .collect()
}

fn is_public_reference_code(value: &str, before: &str, after: &str) -> bool {
    let (code, prefixed) = strip_clear_label(value).map_or((value, false), |code| (code, true));
    let routed = ROUTED_REFERENCE_CODE.is_match(code);
    if code.len() > 24 || !(routed || REFERENCE_CODE.is_match(code)) {
        return false;
    }
    let clause = format!("{before}{value}{after}");
    if contains_any(&clause, PERSONAL_CODE_CUES) {
        return false;
    }
    let labeled = prefixed || ends_with_clear_label(before);
    if routed {
        return labeled;
    }
    labeled
        || reference_label_before(before, REFERENCE_LABELS)
        || reference_label_after(after, REFERENCE_LABELS)
}

fn looks_like_person_name(value: &str) -> bool {
    PERSON_NAME_SHAPE.is_match(value).unwrap_or(false)
}

pub fn is_validated_chinese_name(value: &str) -> bool {
    looks_like_person_name(value)
        && crate::pii::is_contextual_person_name(value)
        && !is_public_place(value, "", "")
}

fn is_public_place(value: &str, before: &str, after: &str) -> bool {
    let length = value.chars().count();
    if !(2..=24).contains(&length)
        || value.contains(STREET_CHARS)
        || value.contains('的')
        || value.contains("'s")
        || STREET_WORDS.is_match(value)
    {
        return false;
    }
    let clause = format!("{before}{value}{after}");
    if contains_any(&clause, PERSON_FIELD_CUES) || contains_any(&clause, PRIVATE_ADDRESS_CUES) {
        return false;
    }
    if ADMIN_PLACE.is_match(value) {
        let following = head(after, 4);
        return !following.contains(STREET_CHARS)
            && !following.contains(ADMIN_CHARS)
            && !following.chars().any(|c| c.is_ascii_digit());
    }
    !looks_like_person_name(value) && PUBLIC_FACILITY.is_match(value)
}

fn context_before(input: &str, start: usize) -> &str {
    let mut from = start;
    for (i, c) in input[..start].char_indices().rev().take(CONTEXT_CHARS) {
        if CLAUSE_BREAKS.contains(&c) {
            break;
        }
        from = i;
    }
    &input[from..start]
}

fn context_after(input: &str, end: usize) -> &str {
    let mut to = end;
    for (i, c) in input[end..].char_indices().take(CONTEXT_CHARS) {
        if CLAUSE_BREAKS.contains(&c) {
            break;
        }
        to = end + i + c.len_utf8();
    }
    &input[end..to]
}

fn is_public_non_personal(
    value: &str,
    input: &str,
    rule_spans: &[(usize, usize)],
    public_keys: &[(usize, usize)],
) -> bool {
    let mut seen = false;
    for (start, _) in input.match_indices(value) {
        let end = start + value.len();
        if rule_spans.iter().any(|&(s, e)| start < e && s < end) {
            return false;
        }
        let before = context_before(input, start).to_lowercase();
        let after = context_after(input, end).to_lowercase();
        if !(is_public_reference_code(value, &before, &after)
            || is_public_place(value, &before, &after)
            || is_public_structured_value(value, &before, &after)
            || public_keys.iter().any(|&(s, e)| s <= start && end <= e)
                && !contains_any(&before, PERSONAL_CODE_CUES)
                && !contains_any(&after, PERSONAL_CODE_CUES))
        {
            return false;
        }
        seen = true;
    }
    seen
}

#[cfg(test)]
mod tests;
