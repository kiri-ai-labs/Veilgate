use std::sync::LazyLock;

use regex::Regex;

pub static PLACEHOLDER_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([A-Z][A-Z_]*)_(\d+)\]").expect("valid pattern"));
pub static PARTIAL_PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[[A-Z_]*\d*$").expect("valid pattern"));
pub const MAX_PLACEHOLDER_LENGTH: usize = 40;
pub const ADDITIONAL_VALUE_LABEL: &str = "PERSONAL_DATA";

pub const PLACEHOLDER_INSTRUCTION: &str = "Some values in this conversation were replaced with placeholders such as \
[EMAIL_1] to protect personal data. Keep every placeholder exactly as written \
when you refer to it, and never guess or invent the value behind it.";
