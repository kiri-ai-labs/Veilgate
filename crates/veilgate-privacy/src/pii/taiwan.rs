use super::{digit_value, is_all_digits};

const ID_LETTERS: &str = "ABCDEFGHJKLMNPQRSTUVXYWZIO";

fn id_code(letter: char) -> Option<u32> {
    let upper = letter.to_ascii_uppercase();
    ID_LETTERS.find(upper).map(|i| i as u32 + 10)
}

const ID_WEIGHTS: [u32; 9] = [8, 7, 6, 5, 4, 3, 2, 1, 1];

fn letter_checksum(letter: char) -> Option<u32> {
    id_code(letter).map(|code| code / 10 + (code % 10) * 9)
}

fn weighted(first: u32, digits: &[u32]) -> u32 {
    first
        + digits
            .iter()
            .zip(ID_WEIGHTS)
            .map(|(d, w)| d * w)
            .sum::<u32>()
}

pub fn is_valid_taiwan_id(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let rest: String = chars.collect();
    let Some(checksum) = letter_checksum(first) else {
        return false;
    };
    if !is_all_digits(&rest) {
        return false;
    }
    let digits: Vec<u32> = rest.chars().filter_map(digit_value).collect();
    weighted(checksum, &digits).is_multiple_of(10)
}

pub fn is_valid_resident_certificate(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() < 2 {
        return false;
    }
    if let Some(category) = digit_value(chars[1]) {
        return matches!(category, 8 | 9) && is_valid_taiwan_id(value);
    }
    let (Some(checksum), Some(gender)) = (letter_checksum(chars[0]), id_code(chars[1])) else {
        return false;
    };
    let mut digits = vec![gender % 10];
    digits.extend(chars[2..].iter().filter_map(|c| digit_value(*c)));
    weighted(checksum, &digits).is_multiple_of(10)
}

pub fn is_valid_ubn(value: &str) -> bool {
    let digits: Vec<u32> = value.chars().filter_map(digit_value).collect();
    if digits.len() != 8 {
        return false;
    }
    let total: u32 = digits
        .iter()
        .zip([1u32, 2, 1, 2, 1, 2, 4, 1])
        .map(|(d, w)| {
            let product = d * w;
            product / 10 + product % 10
        })
        .sum();
    total.is_multiple_of(5) || (digits[6] == 7 && (total + 1).is_multiple_of(5))
}

#[cfg(test)]
#[test]
fn regional_id_letter_codes_match_the_official_table() {
    for (letter, code) in [('W', 32), ('X', 30), ('Y', 31), ('I', 34), ('O', 35)] {
        assert_eq!(id_code(letter), Some(code), "{letter}");
    }
}
