use std::sync::LazyLock;

use fancy_regex::Regex;

use super::{ascii_digits, compile, patterns::CARD_PREFIXES};

static CARD_PREFIX: LazyLock<Regex> = LazyLock::new(|| compile(&format!("^(?:{CARD_PREFIXES})$")));

pub fn is_valid_credit_card(value: &str) -> bool {
    let digits = ascii_digits(value);
    if !(13..=19).contains(&digits.len()) || !CARD_PREFIX.is_match(&digits).unwrap_or(false) {
        return false;
    }
    let checksum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            if i % 2 == 1 {
                if d * 2 > 9 { d * 2 - 9 } else { d * 2 }
            } else {
                d
            }
        })
        .sum();
    checksum.is_multiple_of(10)
}

pub fn is_landline(value: &str) -> bool {
    let mut digits = ascii_digits(value);
    if let Some(rest) = digits.strip_prefix("886") {
        digits = format!("0{rest}");
    }
    (9..=10).contains(&digits.len()) && !digits.starts_with("09")
}
