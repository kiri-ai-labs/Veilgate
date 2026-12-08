use std::sync::Arc;

use super::*;

fn opts() -> FindOptions {
    FindOptions::default()
}

fn pairs(text: &str) -> Vec<(String, String)> {
    find_personal_data(text, &opts())
        .into_iter()
        .map(|m| (m.kind, m.value))
        .collect()
}

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn detects_email_addresses() {
    for email in [
        "alex@example.com",
        "alex.smith+work@example.co.uk",
        "alex_smith-2@sub.example.com",
    ] {
        assert_eq!(
            detect_personal_data(&format!("Contact me at {email}.")),
            strs(&["email"]),
            "{email}"
        );
    }
}

#[test]
fn detects_taiwan_mobile_numbers() {
    for phone in [
        "0912345678",
        "0912-345-678",
        "0912 345 678",
        "+886912345678",
        "+886 912 345 678",
        "886-912-345-678",
    ] {
        assert_eq!(
            detect_personal_data(&format!("Call me: {phone}")),
            strs(&["taiwan_mobile"]),
            "{phone}"
        );
    }
}

#[test]
fn detects_multiple_categories_in_stable_order() {
    assert_eq!(
        detect_personal_data("Email alex@example.com or call 0912-345-678."),
        strs(&["email", "taiwan_mobile"])
    );
}

#[test]
fn reports_each_category_once_when_multiple_values_are_present() {
    let text = "alex@example.com, sam@example.org, 0912345678, +886 912 345 678";
    assert_eq!(
        detect_personal_data(text),
        strs(&["email", "taiwan_mobile"])
    );
}

#[test]
fn returns_empty_for_text_without_supported_personal_data() {
    for text in [
        "",
        "No contact information is included.",
        "alex@example",
        "alex@example..com",
        "091234567",
        "09123456789",
        "88691234567",
        "Call 1234567890 instead.",
    ] {
        assert!(detect_personal_data(text).is_empty(), "{text:?}");
    }
}

#[test]
fn does_not_match_identifiers_embedded_in_word_like_text() {
    for text in ["alex@example.com-", "x0912345678", "0912345678x"] {
        assert!(detect_personal_data(text).is_empty(), "{text:?}");
    }
}

#[test]
fn redacts_detected_personal_data() {
    let cases = [
        ("Email alex@example.com", "Email [EMAIL]"),
        ("Call 0912-345-678", "Call [TAIWAN_MOBILE]"),
        (
            "alex@example.com / +886 912 345 678",
            "[EMAIL] / [TAIWAN_MOBILE]",
        ),
        ("No personal data here", "No personal data here"),
    ];
    for (text, expected) in cases {
        assert_eq!(redact_personal_data(text, &[]), expected, "{text:?}");
    }
}

const POSITIVE_CASES: &[(&str, &str, &str)] = &[
    ("電話0912345678", "taiwan_mobile", "0912345678"),
    ("身分證A123456789。", "taiwan_id", "A123456789"),
    ("辦公室 02-2345-6789", "taiwan_landline", "02-2345-6789"),
    ("Office (02)2345-6789", "taiwan_landline", "(02)2345-6789"),
    (
        "Call +886-2-2345-6789",
        "taiwan_landline",
        "+886-2-2345-6789",
    ),
    ("高雄 07-123-4567", "taiwan_landline", "07-123-4567"),
    ("苗栗037-12-3456", "taiwan_landline", "037-12-3456"),
    (
        "居留證 A800000005",
        "taiwan_resident_certificate",
        "A800000005",
    ),
    (
        "舊居留證AC00000003",
        "taiwan_resident_certificate",
        "AC00000003",
    ),
    ("統編：22099131", "taiwan_ubn", "22099131"),
    ("公司統一編號 10458575", "taiwan_ubn", "10458575"),
    ("VAT number 04595257", "taiwan_ubn", "04595257"),
    ("護照號碼：312345678", "passport", "312345678"),
    ("passport no. X1234567", "passport", "X1234567"),
    ("健保卡號 0000-1234-5678", "nhi_card", "0000-1234-5678"),
    (
        "卡號 4111 1111 1111 1111",
        "credit_card",
        "4111 1111 1111 1111",
    ),
    (
        "key: sk-proj-abcdefghijklmnopqrstuvwx",
        "api_key",
        "sk-proj-abcdefghijklmnopqrstuvwx",
    ),
    (
        "AWS AKIAABCDEFGHIJKLMNOP",
        "api_key",
        "AKIAABCDEFGHIJKLMNOP",
    ),
    (
        "token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "api_key",
        "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    ),
    (
        "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N",
        "jwt",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N",
    ),
    ("password=hunter22", "password", "hunter22"),
    ("密碼：Abc12345，請保管", "password", "Abc12345"),
];

#[test]
fn expanded_detectors_find_the_exact_value() {
    for (text, kind, value) in POSITIVE_CASES {
        assert_eq!(
            pairs(text),
            vec![(kind.to_string(), value.to_string())],
            "{text:?}"
        );
    }
}

#[test]
fn private_key_blocks_are_detected() {
    let text = "here:\n-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAK\n-----END RSA PRIVATE KEY-----\nthanks";
    assert_eq!(detect_personal_data(text), strs(&["private_key"]));
    assert_eq!(
        redact_personal_data(text, &[]),
        "here:\n[PRIVATE_KEY]\nthanks"
    );
}

#[test]
fn expanded_detectors_ignore_near_misses() {
    for text in [
        "身分證A123456788",
        "日期 2024-01-31 結帳",
        "訂單編號 20231231",
        "統編：12345678",
        "金額 1234-5678 元",
        "版本 0.2.3，台北 101",
        "居留證 A800000004",
        "the password is long",
        "sk-short",
        "卡號 4111 1111 1111 1112",
    ] {
        assert!(find_personal_data(text, &opts()).is_empty(), "{text:?}");
    }
}

#[test]
fn keyword_stays_readable_when_only_the_value_is_redacted() {
    assert_eq!(
        redact_personal_data("統編：22099131，密碼: hunter22", &[]),
        "統編：[TAIWAN_UBN]，密碼: [PASSWORD]"
    );
}

#[test]
fn additional_values_are_redacted_inside_chinese_text() {
    assert_eq!(
        redact_personal_data("我叫王小明，住台北", &strs(&["王小明"])),
        "我叫[PERSONAL_DATA]，住台北"
    );
}

#[test]
fn additional_ascii_values_still_respect_word_boundaries() {
    assert_eq!(
        redact_personal_data("Al and Alice", &strs(&["Al"])),
        "[PERSONAL_DATA] and Alice"
    );
}

#[test]
fn registered_finders_extend_detection() {
    let _guard = testing::lock();
    let names: Finder = Arc::new(|text: &str| match text.find("王小明") {
        None => vec![],
        Some(start) => vec![PersonalDataMatch::new(
            "person_name",
            "PERSON",
            start,
            start + "王小明".len(),
            "王小明",
        )],
    });
    register_finder(names, strs(&["person_name"]));
    let result = std::panic::catch_unwind(|| {
        assert_eq!(
            detect_personal_data("王小明 alex@example.com"),
            strs(&["email", "person_name"])
        );
        assert!(supported_types().contains("person_name"));
        assert_eq!(redact_personal_data("我是王小明", &[]), "我是[PERSON]");
    });
    clear_registered_finders();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    assert!(!supported_types().contains("person_name"));
}

#[test]
fn card_numbers_need_an_issuer_prefix() {
    let cases: &[(&str, &[&str])] = &[
        ("卡號 4111 1111 1111 1111", &["4111 1111 1111 1111"]),
        ("card 5555-5555-5555-4444", &["5555-5555-5555-4444"]),
        ("Amex 378282246310005", &["378282246310005"]),
        ("Discover 6445644564456445", &["6445644564456445"]),
        ("Diners 36000000000008", &["36000000000008"]),
        ("Maestro 5018000000000009", &["5018000000000009"]),
        ("物流單號 1234567812345670", &[]),
        ("order 8000000000000002", &[]),
    ];
    for (text, expected) in cases {
        let found: Vec<String> = find_personal_data(text, &opts())
            .into_iter()
            .filter(|m| m.kind == "credit_card")
            .map(|m| m.value)
            .collect();
        assert_eq!(found, strs(expected), "{text:?}");
    }
}

#[test]
fn old_resident_certificates_need_a_keyword() {
    let cases: &[(&str, &[&str])] = &[
        ("居留證號碼 AB10000004", &["AB10000004"]),
        ("ARC: AB10000004", &["AB10000004"]),
        ("我的居留證號碼是AB10000004", &["AB10000004"]),
        ("居留證號碼（ARC）：AB10000004", &["AB10000004"]),
        ("my ARC number is AB10000004", &["AB10000004"]),
        (
            "Alien Resident Certificate (ARC) No.: AB10000004",
            &["AB10000004"],
        ),
        ("A810000008", &["A810000008"]),
        ("統一發票 AB10000004 中獎了嗎", &[]),
        ("AB10000004", &[]),
    ];
    for (text, expected) in cases {
        let found: Vec<String> = find_personal_data(text, &opts())
            .into_iter()
            .filter(|m| m.kind == "taiwan_resident_certificate")
            .map(|m| m.value)
            .collect();
        assert_eq!(found, strs(expected), "{text:?}");
    }
}

#[test]
fn street_addresses_are_personal_data() {
    let cases = [
        (
            "我住在台北市信義區松仁路 100 號",
            "台北市信義區松仁路 100 號",
        ),
        (
            "寄到臺中市西屯區臺灣大道三段99號5樓",
            "臺中市西屯區臺灣大道三段99號5樓",
        ),
        (
            "公司在新北市板橋區文化路一段188巷44號3樓之2",
            "新北市板橋區文化路一段188巷44號3樓之2",
        ),
        ("我家在松仁路100號附近", "松仁路100號"),
        ("I live at 221 Baker Street, London", "221 Baker Street"),
    ];
    for (text, address) in cases {
        assert_eq!(
            pairs(text),
            vec![("address".to_string(), address.to_string())],
            "{text:?}"
        );
    }
}

#[test]
fn place_names_alone_are_not_personal_data() {
    for text in [
        "台灣的首都是哪裡？",
        "去台南玩三天",
        "台北市大安區",
        "中山路很塞",
        "Where is Paris?",
    ] {
        assert!(find_personal_data(text, &opts()).is_empty(), "{text:?}");
    }
}
