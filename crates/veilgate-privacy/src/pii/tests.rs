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

fn names(text: &str) -> Vec<String> {
    pairs(text)
        .into_iter()
        .filter(|(kind, _)| kind == "person_name")
        .map(|(_, value)| value)
        .collect()
}

#[test]
fn assignment_prefix_and_workflow_verb_bracket_a_person_name() {
    for (text, name) in [
        ("此案由王小明負責", "王小明"),
        ("請交由陳怡君審閱後回傳", "陳怡君"),
        ("煩請林志豪覆核", "林志豪"),
        ("麻煩明天下午李安協助處理", "李安"),
        ("請洽歐陽娜娜回覆", "歐陽娜娜"),
        ("後續由張簡明接續處理", "張簡明"),
        ("由今天起先由黃雅婷簽核", "黃雅婷"),
    ] {
        assert_eq!(names(text), vec![name.to_string()], "{text}");
    }
}

#[test]
fn assignment_rule_needs_both_sides_and_ignores_org_or_project_words() {
    for text in [
        "由王小明處理",
        "王小明負責這件事",
        "此案由林口分公司負責",
        "請洽高雄服務處協助",
        "由專案名稱負責",
        "由某地負責",
        "由公司負責審閱",
        "理由王小明負責",
        "由周一負責",
    ] {
        assert!(names(text).is_empty(), "{text}");
    }
}

#[test]
fn bare_assignment_rejects_locality_short_forms_but_name_fields_accept_them() {
    for text in ["由林園負責", "此案由楊梅負責", "由楠梓負責審閱"] {
        assert!(names(text).is_empty(), "{text}");
    }
    assert_eq!(names("姓名：林園"), vec!["林園"]);
    assert_eq!(names("聯絡人：楊梅"), vec!["楊梅"]);
}

#[test]
fn english_name_before_contact_word_needs_a_real_contact_value() {
    assert!(names("Release Note: Email settings").is_empty());
    assert!(names("Release Note, Email settings updated").is_empty());
    assert_eq!(
        names("Emily Chen, email emily@example.com"),
        vec!["Emily Chen"]
    );
}

#[test]
fn task_phrase_with_time_and_action_marks_a_person_name() {
    for (text, name) in [
        ("請王明於週五前覆核", "王明"),
        ("請陳怡君於週五前覆核報告", "陳怡君"),
        ("交由歐陽娜娜於月底前完成審閱", "歐陽娜娜"),
        ("由張簡明於下週三前回覆", "張簡明"),
    ] {
        assert_eq!(names(text), vec![name.to_string()], "{text}");
    }
    for text in [
        "請於週五前覆核",
        "請財務部於週五前覆核",
        "請各位於月底前完成審閱",
        "請林口分公司於週五前覆核",
        "請王小明回覆",
        "請王小明於週五前出席",
        "理由王小明於週五前覆核",
    ] {
        assert!(names(text).is_empty(), "{text}");
    }
}

#[test]
fn greeting_name_needs_punctuation_on_both_sides() {
    assert_eq!(names("您好，王小明，請問有什麼需要"), vec!["王小明"]);
    assert_eq!(names("你好，歐陽靖：已收到"), vec!["歐陽靖"]);
    for text in [
        "您好王小明請問",
        "您好，馬上為您處理",
        "您好，高雄分行，歡迎",
        "您好，林先生，歡迎",
    ] {
        assert!(names(text).is_empty(), "{text}");
    }
}

#[test]
fn staff_and_beneficiary_fields_need_an_action_or_private_follow() {
    for (text, name) in [
        ("值班人員林美惠已回電", "林美惠"),
        ("受益人：張雅雯的配偶", "張雅雯"),
        ("服務人員陳安，將於明日到場", "陳安"),
        ("客服人員吳佩珊的手機是公開的嗎", "吳佩珊"),
    ] {
        assert_eq!(names(text), vec![name.to_string()], "{text}");
    }
    for text in [
        "值班人員將於明日到場",
        "服務人員馬上處理",
        "客服人員王小姐回電",
        "受益人資料待補",
    ] {
        assert!(names(text).is_empty(), "{text}");
    }
}

#[test]
fn english_contact_names_need_a_label_or_contact_context() {
    for (text, name) in [
        ("Callback: Emily Chen at the front desk", "Emily Chen"),
        ("Handler is Michael Lee-Wong today", "Michael Lee-Wong"),
        ("Point of contact: Sarah Jane Miller", "Sarah Jane Miller"),
        ("Please reach Emily Chen (phone 0912345678)", "Emily Chen"),
        ("Please reach Emily Chen (phone 02-2345-6789)", "Emily Chen"),
    ] {
        assert_eq!(names(text), vec![name.to_string()], "{text}");
    }
    for text in [
        "Callback: Customer Support today",
        "Handler: Technical Support Team",
        "Release Note: Phone 2",
        "The Taipei Office (phone 02-2345-6789)",
        "We met Emily Chen at the airport",
        "Emily Chen visited Taipei",
    ] {
        assert!(names(text).is_empty(), "{text}");
    }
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
fn fullwidth_card_is_not_split_into_taiwan_mobile() {
    let card = "６０１１０００９９０１３９４２４";
    assert_eq!(
        pairs(&format!("卡號 {card}")),
        vec![("credit_card".to_string(), card.to_string())]
    );
    assert_eq!(
        pairs("電話０９１２３４５６７８"),
        vec![(
            "taiwan_mobile".to_string(),
            "０９１２３４５６７８".to_string()
        )]
    );
}

#[test]
fn bounded_document_fields_keep_labels_out_of_mask_spans() {
    for (text, kind, value) in [
        ("Passport No.（護照號碼）：X2037481", "passport", "X2037481"),
        (
            "field=passport_no | X2037481 | qa=true",
            "passport",
            "X2037481",
        ),
        (
            "NHI card no. (健保卡號): 0000-1234-5678",
            "nhi_card",
            "0000-1234-5678",
        ),
        (
            "保險理賠 / 全民健保 IC 卡卡號：000012345678",
            "nhi_card",
            "000012345678",
        ),
        ("廠商統一編號（統編）：22099131", "taiwan_ubn", "22099131"),
        (
            "居留證號：A８０００００００５",
            "taiwan_resident_certificate",
            "A８０００００００５",
        ),
        (
            "field=arc_number | value=AC00000003",
            "taiwan_resident_certificate",
            "AC00000003",
        ),
        (
            "The passport number on file is X2037481.",
            "passport",
            "X2037481",
        ),
        (
            "Document type: P, Document no.: X2037481, Issuing country: TWN",
            "passport",
            "X2037481",
        ),
        (
            "National Health Insurance card number: 000012345678.",
            "nhi_card",
            "000012345678",
        ),
        (
            "ins_type=NHI | card_number=000012345678",
            "nhi_card",
            "000012345678",
        ),
        (
            "健保卡資料匯入批次\n卡號：0000-1234-5678\n筆數：1",
            "nhi_card",
            "0000-1234-5678",
        ),
        ("seller_ubn=22099131", "taiwan_ubn", "22099131"),
        (
            "resident_certificate_no=AC00000003",
            "taiwan_resident_certificate",
            "AC00000003",
        ),
    ] {
        assert_eq!(
            pairs(text),
            vec![(kind.to_string(), value.to_string())],
            "{text}"
        );
    }
    assert!(pairs("護照號碼 Passport Number 尚未提供").is_empty());
    assert!(pairs("Document type: P, Document no.: X2037481, Department: TWN").is_empty());
    assert!(pairs("Document type: PRJ, Document no.: X2037481, Issuing country: TWN").is_empty());
    assert!(pairs("健保卡欄位說明，下方為參考文件").is_empty());
    assert!(pairs("ins_type=private | card_number=000012345678").is_empty());
    assert!(pairs("統一編號：22099132").is_empty());
}

#[test]
fn bounded_password_prose_masks_a_credential_but_keeps_annotations_and_policy_text() {
    for text in [
        "初始密碼 Initial password: Fixture!0461DoNotUse（教學用，請立即更換）",
        "密碼欄位填入 Fixture!0461DoNotUse（假資料）",
        "維運紀錄：密碼欄位 Fixture!0461DoNotUse 以及 SSH 私鑰",
        "範例弱密碼 Fixture!0461DoNotUse 僅用於登入測試",
        "db_password=Fixture!0461DoNotUse",
        "field=passwd | value=Fixture!0461DoNotUse | source=form",
        "The reset password provided to the user was Fixture!0461DoNotUse",
    ] {
        assert_eq!(
            pairs(text),
            vec![("password".to_string(), "Fixture!0461DoNotUse".to_string())],
            "{text}"
        );
    }
    assert!(pairs("密碼 8 碼以上，請立即更換").is_empty());
    assert!(pairs("密碼欄位示意 unavailable，尚未開通").is_empty());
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
        redact_personal_data("朋友小明，住台北", &strs(&["小明"])),
        "朋友[PERSONAL_DATA]，住台北"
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
    let names: Finder = Arc::new(|text: &str| match text.find("Kiki") {
        None => vec![],
        Some(start) => vec![PersonalDataMatch::new(
            "nickname",
            "NICKNAME",
            start,
            start + "Kiki".len(),
            "Kiki",
        )],
    });
    register_finder(names, strs(&["nickname"]));
    let result = std::panic::catch_unwind(|| {
        assert_eq!(
            detect_personal_data("Kiki alex@example.com"),
            strs(&["email", "nickname"])
        );
        assert!(supported_types().contains("nickname"));
        assert_eq!(redact_personal_data("I am Kiki", &[]), "I am [NICKNAME]");
    });
    clear_registered_finders();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    assert!(!supported_types().contains("nickname"));
}

#[test]
fn chinese_names_are_found_from_context() {
    let cases: &[(&str, &[&str])] = &[
        ("我叫王小明，住在台北", &["王小明"]),
        ("姓名：陳美玲", &["陳美玲"]),
        ("病患林志豪今天回診", &["林志豪"]),
        ("請轉交給歐陽娜娜小姐", &["歐陽娜娜"]),
        ("張大衛先生和李雅婷醫師都到了", &["張大衛", "李雅婷"]),
        ("我是學生", &[]),
        ("陳先生來電", &[]),
        ("今天天氣很好", &[]),
    ];
    for (text, expected) in cases {
        let found: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
            .into_iter()
            .filter(|m| m.kind == "person_name")
            .map(|m| m.value)
            .collect();
        assert_eq!(&found, expected, "{text}");
    }
}

#[test]
fn chinese_names_are_found_in_bounded_fields_and_greetings() {
    let cases: &[(&str, &[&str])] = &[
        ("預約人：林佳穎\n服務項目：洗牙", &["林佳穎"]),
        ("報修人: 吳明 電話請留言", &["吳明"]),
        ("客戶姓名：歐陽娜娜，編號 A1", &["歐陽娜娜"]),
        ("承辦人：張簡宇軒先生", &["張簡宇軒"]),
        ("親愛的陳雅婷，您的訂單已出貨", &["陳雅婷"]),
        ("尊敬的李明先生", &["李明"]),
        ("王小明您好，已收到申請", &["王小明"]),
        ("司馬中達，你好", &["司馬中達"]),
        ("預約人：王經理", &[]),
        ("預約人：林口分行", &[]),
        ("收件人：高雄市政府", &[]),
        ("承辦人：黃金店", &[]),
        ("聯絡窗口：客服中心", &[]),
        ("預約人：王小明明天來", &[]),
        ("稱呼：先生", &[]),
        ("大家好，周末愉快", &[]),
        ("老王你好", &[]),
        ("親愛的客戶您好", &[]),
    ];
    for (text, expected) in cases {
        let found: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
            .into_iter()
            .filter(|m| m.kind == "person_name")
            .map(|m| m.value)
            .collect();
        assert_eq!(&found, expected, "{text}");
    }
}

#[test]
fn chinese_names_are_found_in_everyday_person_contexts() {
    let cases: &[(&str, &[&str])] = &[
        ("聯絡人是林志豪，請回電", &["林志豪"]),
        ("負責人為陳美玲", &["陳美玲"]),
        ("客戶：王小明", &["王小明"]),
        ("Contact person: 林志豪", &["林志豪"]),
        ("CONTACT: 林志豪", &["林志豪"]),
        ("Assigned to 王小明", &["王小明"]),
        ("Requester：吳明", &["吳明"]),
        ("承辦人林志豪已簽核", &["林志豪"]),
        ("聯絡人：林中華", &["林中華"]),
        (
            "病患林志豪今天回診，林志豪的血壓正常",
            &["林志豪", "林志豪"],
        ),
        ("病患林志豪回診，林志豪傑另有約", &["林志豪"]),
        ("Requester: 王經理", &[]),
        ("負責人是林口門市", &[]),
    ];
    for (text, expected) in cases {
        let found: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
            .into_iter()
            .filter(|m| m.kind == "person_name")
            .map(|m| m.value)
            .collect();
        assert_eq!(&found, expected, "{text}");
    }
}

fn person_names(text: &str) -> Vec<String> {
    find_personal_data(text, &FindOptions::structured_only())
        .into_iter()
        .filter(|m| m.kind == "person_name")
        .map(|m| m.value)
        .collect()
}

#[test]
fn round_two_role_fields_recipients_and_subjects_are_found() {
    let cases: &[(&str, &[&str])] = &[
        ("來電者：林志豪，請回撥", &["林志豪"]),
        ("處理人：陳美玲\n狀態：結案", &["陳美玲"]),
        ("帳戶持有人是黃雅婷", &["黃雅婷"]),
        ("會員：吳明", &["吳明"]),
        ("確認收件人：歐陽娜娜", &["歐陽娜娜"]),
        ("登記人王小明已完成登記", &["王小明"]),
        ("Dear 王小明, your order shipped", &["王小明"]),
        ("Attn: 林志豪", &["林志豪"]),
        ("Account holder: 陳美玲", &["陳美玲"]),
        ("請通知林志豪確認出貨", &["林志豪"]),
        ("已轉交給王小明處理", &["王小明"]),
        ("通知陳美玲，電話 0912-345-678", &["陳美玲"]),
        ("王小明的媽媽今天會來", &["王小明"]),
        ("我的老婆是張雅惠", &["張雅惠"]),
        ("林志豪來電詢問進度", &["林志豪"]),
        ("已收到。陳美玲親自到場簽收", &["陳美玲"]),
        ("王小明（wang@example.com）", &["王小明"]),
        ("聯絡陳美玲，手機：0922333444", &["陳美玲"]),
        (
            "來電者林志豪已留言，林志豪明天再回電",
            &["林志豪", "林志豪"],
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(&person_names(text), expected, "{text}");
    }
}

#[test]
fn round_two_rules_ignore_organizations_places_and_common_words() {
    for text in [
        "處理人：林口分行",
        "會員：高雄市政府",
        "來電者林口門市已留言",
        "通知林口分公司確認",
        "聯絡王子公司處理",
        "通知馬上處理",
        "馬上辦理即可",
        "簡單說明如下",
        "曾經申請過",
        "夏令營報名開始",
        "林口的朋友今天會來",
        "Dear customer, hello team",
        "Owner: 王經理",
        "會員制度已更新",
        "請找客服確認",
        "我們在台北辦理活動",
        "客服 0800-000-123",
        "0912-345-678",
    ] {
        assert_eq!(person_names(text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn round_two_name_offsets_are_exact_utf8() {
    let text = "備註：處理人：陳美玲 與 通知林志豪確認";
    for m in find_personal_data(text, &FindOptions::structured_only()) {
        assert_eq!(&text[m.start..m.end], m.value);
    }
    assert_eq!(person_names(text), vec!["陳美玲", "林志豪"]);
}

#[test]
fn round_two_keeps_other_detectors_and_custom_precedence() {
    let text = "來電者：林志豪 0912-345-678 住 台北市中山區南京東路100號";
    let kinds: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
        .into_iter()
        .map(|m| m.kind)
        .collect();
    assert_eq!(kinds, vec!["person_name", "taiwan_mobile", "address"]);
}

#[test]
fn repeated_names_ignore_identifier_tokens_but_keep_bounded_mentions() {
    let text = "我叫王小明，帳號 ID_王小明_7 與 王小明已到";
    let starts: Vec<usize> = find_personal_data(text, &FindOptions::structured_only())
        .into_iter()
        .filter(|m| m.kind == "person_name")
        .map(|m| m.start)
        .collect();
    assert_eq!(
        starts,
        vec![text.find("王小明").unwrap(), text.rfind("王小明").unwrap()]
    );
}

#[test]
fn explicit_custom_spans_win_over_inferred_repeated_names() {
    let text = "我叫王小明，王小明的帳號";
    let custom: Finder = Arc::new(|text: &str| {
        text.find("小明的帳號")
            .map(|start| {
                let end = start + "小明的帳號".len();
                vec![PersonalDataMatch::new(
                    "account",
                    "ACCOUNT",
                    start,
                    end,
                    &text[start..end],
                )]
            })
            .unwrap_or_default()
    });
    let options = FindOptions {
        custom: CustomFinder::Only(Some(custom)),
        entities: false,
    };
    let kinds: Vec<(String, String)> = find_personal_data(text, &options)
        .into_iter()
        .map(|m| (m.kind, m.value))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("person_name".to_string(), "王小明".to_string()),
            ("account".to_string(), "小明的帳號".to_string()),
        ]
    );
    let without_custom: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
        .into_iter()
        .map(|m| m.kind)
        .collect();
    assert_eq!(without_custom, vec!["person_name", "person_name"]);
}

#[test]
fn bare_nearby_contact_values_do_not_make_a_topic_a_name() {
    for text in [
        "旺季專案：王國 0912-345-678，負責此專案的同仁請查閱附件。",
        "林志豪 0912-345-678",
    ] {
        assert_eq!(person_names(text), Vec::<String>::new(), "{text}");
    }
    let kinds: Vec<String> = find_personal_data(
        "旺季專案：王國 0912-345-678，負責此專案的同仁請查閱附件。",
        &FindOptions::structured_only(),
    )
    .into_iter()
    .map(|m| m.kind)
    .collect();
    assert_eq!(kinds, vec!["taiwan_mobile"]);
}

#[test]
fn contact_names_need_a_field_label_or_a_parenthesized_email() {
    let cases: &[(&str, &[&str])] = &[
        ("聯絡資料：陳昕 0912-345-678", &["陳昕"]),
        ("收件欄：王可（receiver@example.test）", &["王可"]),
        ("王可（receiver@example.test）", &["王可"]),
        ("旺季專案：王國 手機 0912-345-678", &["王國"]),
    ];
    for (text, expected) in cases {
        assert_eq!(&person_names(text), expected, "{text}");
    }
}

#[test]
fn inferred_contact_names_yield_to_custom_spans_and_are_not_repeat_seeds() {
    let text = "聯絡資料：陳昕 0912-345-678，陳昕 明天到";
    let custom: Finder = Arc::new(|text: &str| {
        let start = text.find("陳昕").unwrap();
        let end = start + "陳昕".len();
        vec![PersonalDataMatch::new(
            "account",
            "ACCOUNT",
            start,
            end,
            &text[start..end],
        )]
    });
    let options = FindOptions {
        custom: CustomFinder::Only(Some(custom)),
        entities: false,
    };
    let found: Vec<(String, usize)> = find_personal_data(text, &options)
        .into_iter()
        .map(|m| (m.kind, m.start))
        .collect();
    assert_eq!(
        found,
        vec![
            ("account".to_string(), text.find("陳昕").unwrap()),
            ("taiwan_mobile".to_string(), text.find("0912").unwrap()),
        ]
    );
    assert_eq!(person_names(text), vec!["陳昕", "陳昕"]);
}

#[test]
fn labeled_contacts_that_are_organizations_or_places_are_not_names() {
    for text in [
        "負責人：林口門市",
        "聯絡人：林口分公司",
        "負責人：黃金店",
        "聯絡人：王大區",
        "承辦人林口分行已確認",
    ] {
        let found: Vec<String> = find_personal_data(text, &FindOptions::structured_only())
            .into_iter()
            .filter(|m| m.kind == "person_name")
            .map(|m| m.value)
            .collect();
        assert!(found.is_empty(), "{text}: {found:?}");
    }
}

#[test]
fn chinese_names_are_redacted() {
    assert_eq!(
        redact_personal_data("我叫王小明，手機 0912-345-678", &[]),
        "我叫[PERSON_NAME]，手機 [TAIWAN_MOBILE]"
    );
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

#[test]
fn leading_text_before_a_city_prefixed_address_stays_readable() {
    let cases = [
        ("寄送至臺北市中山區星橋路42號3樓", "寄送至[ADDRESS]"),
        (
            "寄送地址更新為臺北市中山區星橋路42號3樓",
            "寄送地址更新為[ADDRESS]",
        ),
        (
            "請寄至新北市板橋區文化路一段188巷44號3樓",
            "請寄至[ADDRESS]",
        ),
        ("轉送至高雄市前鎮區中山二路2號", "轉送至[ADDRESS]"),
        ("改為台中市西屯區臺灣大道三段99號5樓", "改為[ADDRESS]"),
        ("寄送至臺北市中山路1號", "寄送至[ADDRESS]"),
    ];
    for (text, redacted) in cases {
        assert_eq!(redact_personal_data(text, &[]), redacted, "{text:?}");
    }
}

#[test]
fn county_and_city_with_the_same_name_stay_in_one_address() {
    for address in [
        "花蓮縣花蓮市中正路1號",
        "新竹縣新竹市光復路2號",
        "嘉義縣嘉義市中山路3號",
    ] {
        let text = format!("寄送至{address}");
        assert_eq!(
            pairs(&text),
            vec![("address".to_string(), address.to_string())],
            "{text:?}"
        );
    }
}

#[test]
fn road_and_district_names_with_boundary_characters_are_kept() {
    for (text, address) in [
        ("臺北市士林區至善路二段221號", "臺北市士林區至善路二段221號"),
        (
            "寄送至臺北市士林區至善路二段221號",
            "臺北市士林區至善路二段221號",
        ),
        ("至善路二段221號", "至善路二段221號"),
        ("為民路58號", "為民路58號"),
        ("新北市板橋區為民路58號", "新北市板橋區為民路58號"),
    ] {
        let found = pairs(text);
        assert_eq!(
            found,
            vec![("address".to_string(), address.to_string())],
            "{text:?}"
        );
    }
}

#[test]
fn a_district_before_a_city_like_road_name_stays_in_the_address() {
    for address in [
        "中山區臺北市民大道一段20號",
        "信義區新北大道二段5號",
        "大安區台中路100號",
        "板橋區高雄街8號",
    ] {
        let text = format!("地址：{address}");
        assert_eq!(
            pairs(&text),
            vec![("address".to_string(), address.to_string())],
            "{text:?}"
        );
    }
}

#[test]
fn an_address_after_the_word_for_address_starts_at_the_city() {
    assert_eq!(
        redact_personal_data("地址台北市信義區松仁路100號5樓", &[]),
        "地址[ADDRESS]"
    );
}
