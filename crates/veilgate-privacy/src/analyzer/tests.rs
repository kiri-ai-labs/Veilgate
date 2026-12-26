use serde_json::json;

use super::*;

const ANALYSIS: &str =
    r#"{"contains_personal_data": false, "personal_data_types": [], "personal_data_values": []}"#;

#[test]
fn analyzer_marks_regex_detected_pii_even_when_model_misses_it() {
    let user_input = "Contact alex@example.com or 0912-345-678";
    let reply = json!({
        "contains_personal_data": false,
        "personal_data_types": ["name"],

    })
    .to_string();

    let result = parse_analysis(&reply, None, user_input, None).unwrap();

    assert!(result.contains_personal_data);
    assert_eq!(
        result.personal_data_types,
        vec!["name", "email", "taiwan_mobile"]
    );
    let messages = analysis_messages(user_input);
    assert_eq!(
        messages[1].content,
        json!("Contact [EMAIL] or [TAIWAN_MOBILE]")
    );
}

#[test]
fn analyzer_preserves_model_analysis_when_no_patterns_match() {
    let payload = json!({
        "contains_personal_data": false,
        "personal_data_types": [],
        "personal_data_values": [],

        "usage": null,
    });

    let result = parse_analysis(
        &payload.to_string(),
        None,
        "Explain how this algorithm works.",
        None,
    )
    .unwrap();

    assert_eq!(serde_json::to_value(&result).unwrap(), payload);
}
#[test]
fn the_analysis_is_found_after_thinking_text_and_around_fences() {
    let replies = [
        ANALYSIS.to_string(),
        format!("<think>The user says hello.</think>\n\n{ANALYSIS}"),
        format!("The user says hello, so it is simple.\n</think>\n\n{ANALYSIS}"),
        format!("```json\n{ANALYSIS}\n```"),
        format!("Sure! Here is the result: {ANALYSIS} Hope that helps."),
        format!("<think>maybe {{'a': 1}} or {{\"x\": 2}}</think>{ANALYSIS}"),
    ];
    for reply in replies {
        let result = parse_analysis(&reply, None, "hello", None).unwrap();

        assert!(!result.contains_personal_data);
    }
}

#[test]
fn the_analysis_falls_back_to_a_separate_reasoning_field() {
    let result = parse_analysis(
        "",
        Some(&format!("thinking... final: {ANALYSIS}")),
        "hello",
        None,
    )
    .unwrap();
    assert!(!result.contains_personal_data);
}

#[test]
fn a_reply_without_an_analysis_is_still_an_error() {
    for reply in ["", "<think>cut off while thinking", "no json at all"] {
        let error = parse_analysis(reply, None, "hello", None).unwrap_err();
        assert!(
            error.to_string().contains("invalid analysis result"),
            "{reply:?}"
        );
    }
}

#[test]
fn an_invalid_reply_is_rejected_without_echoing_its_content() {
    let replies = [
        "我的身分證字號是 A123456789，電話 0912345678",
        r#"{"contains_personal_data": "A123456789", "personal_data_types": 0912345678}"#,
        r#"{"contains_personal_data": "maybe", "personal_data_values": "A123456789"}"#,
    ];
    for reply in replies {
        let error = parse_analysis(reply, None, "hello", None).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("invalid analysis result"), "{reply:?}");
        assert!(!message.contains("A123456789"), "{message}");
        assert!(!message.contains("0912345678"), "{message}");
    }
}

#[test]
fn values_reported_by_the_model_must_appear_in_the_input() {
    let reply = json!({
        "contains_personal_data": false, "personal_data_values": [" 王小明 ", "不在輸入裡", ""],

    })
    .to_string();

    let result = parse_analysis(&reply, None, "我叫 王小明 ", None).unwrap();

    assert_eq!(result.personal_data_values, vec!["王小明".to_string()]);
    assert!(result.contains_personal_data);
}

fn kept_values(input: &str, proposed: &[&str]) -> Vec<String> {
    let reply = json!({
        "contains_personal_data": false,
        "personal_data_types": ["name"],
        "personal_data_values": proposed,
    })
    .to_string();
    parse_analysis(&reply, None, input, None)
        .unwrap()
        .personal_data_values
}

#[test]
fn labeled_public_reference_codes_are_not_reported_as_personal_values() {
    let input = "Please review ticket OPS-20481 and the announcement DOC-STD-0192 today";
    let reply = json!({
        "contains_personal_data": false,
        "personal_data_types": ["name"],
        "personal_data_values": ["OPS-20481", "DOC-STD-0192"],
    })
    .to_string();

    let result = parse_analysis(&reply, None, input, None).unwrap();

    assert!(result.personal_data_values.is_empty());
    assert!(result.contains_personal_data);
    assert_eq!(result.personal_data_types, vec!["name"]);
    assert!(kept_values("請查看工單 AB-1024 的進度", &["AB-1024"]).is_empty());
}

#[test]
fn reference_like_codes_without_public_label_or_with_personal_context_are_kept() {
    for (input, value) in [
        ("My code is ZX-90417 please remember it", "ZX-90417"),
        ("Patient record MR-48213 was updated", "MR-48213"),
        ("Ticket for flight booking AB-102938", "AB-102938"),
        (
            "ticket AB-1024, and also AB-1024 is my member number",
            "AB-1024",
        ),
        ("請記住 AB-1024", "AB-1024"),
    ] {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}

#[test]
fn clearly_labeled_public_codes_may_end_with_a_routing_segment() {
    for (input, value) in [
        ("請參考文號 DOC-QA-4821-R 的內容", "DOC-QA-4821-R"),
        ("請查看工單 OPS-20481-B 的進度", "OPS-20481-B"),
        ("變更單號：CHG-0192-AB 已核准", "CHG-0192-AB"),
        ("公告編號 NT-2210-X 已發布", "NT-2210-X"),
        ("參考代碼: REF-ZK-7731-Q", "REF-ZK-7731-Q"),
        ("See public case ID CS-2210-AB for details", "CS-2210-AB"),
        ("公告編號：DOC-QA-4821-R 已發布", "公告編號：DOC-QA-4821-R"),
    ] {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
}

#[test]
fn routed_codes_without_a_clear_label_or_with_personal_cues_are_kept() {
    for (input, value) in [
        ("Please check DOC-QA-4821-R today", "DOC-QA-4821-R"),
        ("Patient case MR-48213-A was updated", "MR-48213-A"),
        ("Ticket for flight booking AB-102938-X", "AB-102938-X"),
        ("會員工單 AB-1024-R", "AB-1024-R"),
        ("請記住 AB-1024-R", "AB-1024-R"),
    ] {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}

fn assert_dropped(cases: &[(&str, &str)]) {
    for (input, value) in cases {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
}

fn assert_kept(cases: &[(&str, &str)]) {
    for (input, value) in cases {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}

#[test]
fn reserved_example_hosts_in_a_host_field_are_dropped_but_other_hosts_are_kept() {
    assert_dropped(&[
        ("domain: example.com", "example.com"),
        ("hostname: api.example.org for staging", "api.example.org"),
        ("網域：mail.example.net", "mail.example.net"),
        (
            "網站主機名稱：svc.example.test，用於檢查連線。",
            "svc.example.test",
        ),
        ("服務網域記為 svc.example.test。", "svc.example.test"),
        ("dns = app.service.test", "app.service.test"),
    ]);
    assert_kept(&[
        ("domain: acme-corp.com", "acme-corp.com"),
        ("contact jane at jane@example.com", "example.com"),
        ("my account domain: example.com", "example.com"),
        ("see example.com", "example.com"),
        ("domain: example.com/users/jane", "example.com"),
        ("host: example.com is the password", "example.com"),
        (
            "domain: example.com or mail jane@example.com",
            "example.com",
        ),
    ]);
}

#[test]
fn semantic_versions_in_a_version_field_are_dropped_but_unlabeled_numbers_are_kept() {
    assert_dropped(&[
        ("package version 2.14.0", "2.14.0"),
        ("upgrade serde to version: 1.0.203-rc.1", "1.0.203-rc.1"),
        ("套件版本：3.2.1", "3.2.1"),
    ]);
    assert_kept(&[
        ("my passcode is 2.14.0", "2.14.0"),
        ("version 2.14.0 of my account", "2.14.0"),
        ("call 2.14.0 later", "2.14.0"),
        ("version field: 10.20.30.40", "10.20.30"),
    ]);
}

#[test]
fn public_key_bodies_are_dropped_only_inside_an_explicit_public_envelope() {
    let body = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEexample";
    let public = format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----");
    assert_dropped(&[(public.as_str(), body)]);
    let private = format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----");
    let mixed = format!("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\nkey {body}");
    let open = format!("-----BEGIN PUBLIC KEY-----\n{body}\n");
    let mismatched = format!("-----BEGIN RSA PUBLIC KEY-----\n{body}\n-----END EC PUBLIC KEY-----");
    let labeled_secret =
        format!("-----BEGIN PUBLIC KEY-----\npassword {body}\n-----END PUBLIC KEY-----");
    let smuggled =
        format!("-----BEGIN PUBLIC KEY-----\n{body} jane@corp.io\n-----END PUBLIC KEY-----");
    assert_kept(&[
        (private.as_str(), body),
        (mixed.as_str(), body),
        (open.as_str(), body),
        (mismatched.as_str(), body),
        (labeled_secret.as_str(), body),
        (smuggled.as_str(), "jane@corp.io"),
    ]);
}

#[test]
fn clear_public_reference_labels_are_required_even_with_a_status_qualifier() {
    assert_dropped(&[
        ("details in CVE ID: CVE-2024-3094 today", "CVE-2024-3094"),
        ("see rfc: RFC-9110", "RFC-9110"),
        ("請見發文字號：DOC-QA-4821", "DOC-QA-4821"),
    ]);
    assert_kept(&[
        ("xrfc: AB-1024", "AB-1024"),
        ("member AB-1024 closed", "AB-1024"),
        ("sample AB-1024 and my account AB-1024", "AB-1024"),
        ("sample 123456789", "123456789"),
        ("OPS-20481 closed last week", "OPS-20481"),
        ("sample AB-1024 for the demo", "AB-1024"),
        ("範例 AB-1024", "AB-1024"),
    ]);
}

#[test]
fn an_unlabeled_name_with_a_facility_suffix_is_kept_but_real_facilities_are_not() {
    assert_eq!(
        kept_values("陳中心明天會來開會", &["陳中心"]),
        vec!["陳中心".to_string()]
    );
    for (input, value) in [
        ("請到服務中心詢問", "服務中心"),
        ("請到林口車站集合", "林口車站"),
        ("請到中心詢問", "中心"),
    ] {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
}

#[test]
fn unequivocal_public_reference_labels_are_filtered_but_personal_context_is_kept() {
    for (input, value) in [
        ("請見參考編號 AB-1024 的說明", "AB-1024"),
        ("公文字號：DOC-QA-4821-R 已發布", "DOC-QA-4821-R"),
        ("see ref: OPS-20481 for details", "OPS-20481"),
        ("請洽服務站詢問", "服務站"),
        ("請轉客服處", "客服處"),
        ("請聯絡品保處", "品保處"),
    ] {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
    for (input, value) in [
        ("booking ref: AB-1024", "AB-1024"),
        ("xref OPS-20481-R today", "OPS-20481-R"),
        ("會員參考編號 AB-1024", "AB-1024"),
        ("病患參考編號 AB-1024", "AB-1024"),
        ("姓名：陳服務站，明天會來", "陳服務站"),
        ("住址在新竹服務站路10號", "新竹服務站"),
    ] {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}

#[test]
fn xref_is_not_a_ref_label_but_a_real_ref_label_still_filters() {
    let cases = [
        ("xref AB-1024 today", "AB-1024", true),
        ("xref XRef-1024 today", "XRef-1024", true),
        ("ref AB-1024 today", "AB-1024", false),
        ("Ref: XRef-1024 today", "XRef-1024", false),
    ];
    for (input, value, kept) in cases {
        let reply = json!({
            "contains_personal_data": false,
            "personal_data_types": ["name"],
            "personal_data_values": [value],
        })
        .to_string();

        let result = parse_analysis(&reply, None, input, None).unwrap();

        let expected = if kept {
            vec![value.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(result.personal_data_values, expected, "{input}");
        assert!(result.contains_personal_data, "{input}");
        assert_eq!(result.personal_data_types, vec!["name"], "{input}");
    }
}

#[test]
fn context_is_bounded_on_long_punctuation_free_input() {
    let filler = "甲".repeat(50_000);
    let input = format!("{filler} 請查看工單 OPS-20481 的進度 {filler}");
    assert!(is_public_non_personal("OPS-20481", &input, &[], &[]));
    let cue_far_away = format!("會員{filler} 請查看工單 OPS-20481 的進度");
    assert!(is_public_non_personal("OPS-20481", &cue_far_away, &[], &[]));
}

#[test]
fn standalone_public_places_and_facilities_are_not_reported_as_personal_values() {
    for (input, value) in [
        ("Meet at Terminal 2 before boarding", "Terminal 2"),
        (
            "Ask the airport service desk about it",
            "airport service desk",
        ),
        ("The workshop is in Conference Room B", "Conference Room"),
        ("Visit the Taipei City office", "Taipei City"),
        ("請到資訊服務台詢問", "資訊服務台"),
        ("會議在大安區舉行", "大安區"),
    ] {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
}

#[test]
fn explicit_public_labels_and_complete_county_township_names_are_not_personal() {
    for (input, value) in [
        ("請查看工單編號 WO-2024-0012 的進度", "WO-2024-0012"),
        ("專案代號：PRJ-2024-07 已公開", "PRJ-2024-07"),
        ("課程代碼 CS-101 開放選課", "CS-101"),
        ("工單編號：WO-2024-0012 已結案", "工單編號：WO-2024-0012"),
        ("活動在嘉義縣布袋鎮舉行", "嘉義縣布袋鎮"),
        ("活動在台北市大安區舉行", "台北市大安區"),
    ] {
        assert!(kept_values(input, &[value]).is_empty(), "{input}");
    }
}

#[test]
fn booking_codes_and_private_or_street_level_places_stay_masked() {
    for (input, value) in [
        ("預約代碼 BK-20481", "BK-20481"),
        ("工單編號 WO-2024-0012 是會員帳號", "WO-2024-0012"),
        ("住在嘉義縣布袋鎮", "嘉義縣布袋鎮"),
        ("嘉義縣布袋鎮中山路10號", "嘉義縣布袋鎮"),
        ("嘉義縣布袋鎮新厝里", "嘉義縣布袋鎮"),
    ] {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}

#[test]
fn personal_names_ids_and_addresses_are_kept() {
    for (input, value) in [
        ("收件人：陳中心", "陳中心"),
        ("Recipient name: Terminal Chen", "Terminal Chen"),
        ("我家裡住在台北市大安區", "台北市大安區"),
        ("Home address: Daan District", "Daan District"),
        (
            "我住在台北市大安區和平東路二段10號",
            "台北市大安區和平東路二段10號",
        ),
        ("會議在台北市大安區和平東路舉行", "台北市"),
        ("身分證 A123456789 與 alex@example.com", "A123456789"),
        (
            "Mail alex@example.com about ticket OPS-20481",
            "alex@example.com",
        ),
        ("我叫 王小明", "王小明"),
    ] {
        assert_eq!(
            kept_values(input, &[value]),
            vec![value.to_string()],
            "{input}"
        );
    }
}
