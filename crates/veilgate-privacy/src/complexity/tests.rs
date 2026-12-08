use serde::Deserialize;
use veilgate_core::model::Complexity::{self, Complex, Moderate, Simple};

use super::*;

#[derive(Deserialize)]
struct Case {
    text: String,
    previous: Option<String>,
    label: String,
}

fn cases() -> Vec<Case> {
    serde_json::from_str(CASES_JSON).expect("complexity_cases.json")
}
#[test]
fn rules_are_never_wrong_when_they_are_sure() {
    let cases = cases();
    let mut wrong = Vec::new();
    let mut certain = 0;
    for case in &cases {
        let result = assess_complexity(&case.text, case.previous.as_deref());
        if result.certain {
            certain += 1;
            if (result.complexity == Simple) != (case.label == "simple") {
                wrong.push((case.text.clone(), result.complexity, case.label.clone()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        certain as f64 / cases.len() as f64 >= 0.3,
        "certain: {certain}"
    );
}

#[test]
fn rules_only_mode_gets_most_requests_right() {
    let cases = cases();
    let wrong = cases
        .iter()
        .filter(|c| {
            (assess_complexity(&c.text, c.previous.as_deref()).complexity == Simple)
                != (c.label == "simple")
        })
        .count();
    assert!(wrong as f64 / cases.len() as f64 <= 0.2, "wrong: {wrong}");
}

fn check(text: &str, previous: Option<&str>, complexity: Complexity, certain: bool) {
    let result = assess_complexity(text, previous);
    assert_eq!(
        (result.complexity, result.certain),
        (complexity, certain),
        "{text:?}"
    );
}

#[test]
fn examples() {
    check("你好", None, Simple, true);
    check("幫我設計一句生日祝福", None, Simple, true);
    check("什麼是微服務", None, Simple, true);
    check("What is system design?", None, Simple, true);
    check("幫我設計一個會員系統", None, Complex, true);
    check("證明根號2是無理數", None, Complex, true);
    check("implement an LRU cache", None, Complex, true);
    let brief = format!(
        "請設計一套適用於資源受限環境的 AI Gateway 路由判定系統，使用 Python 實作。\n\
         需求：\n1. 實作 classify_by_rules(text)\n2. 實作 classify_request(text)\n\
         3. 提供至少 20 個 pytest 測試案例，並用 mock 驗證模型呼叫次數\n{}",
        "環境限制：本地模型可能逾時或無法連線，必須有安全降級策略。".repeat(4)
    );
    check(&brief, None, Complex, true);
    check("設計一套可容錯的微服務架構", None, Complex, true);
    let passage = format!(
        "幫我翻譯成英文：\n{}",
        "我們設計了一套分散式系統，處理高併發與容錯。".repeat(8)
    );
    check(&passage, None, Simple, true);
    check(
        "第二點再詳細一點",
        Some("幫我設計一個會員系統"),
        Complex,
        true,
    );
    check("謝謝，很清楚！", Some("幫我設計一個會員系統"), Simple, true);
    check("為什麼 TCP 需要三次握手而不是兩次", None, Moderate, false);
    check("solve this", None, Simple, false);
}

#[test]
fn the_instruction_line_decides_not_pasted_text() {
    let article =
        "我們團隊去年完成了一套分散式系統的重構，處理高併發與容錯，也做了除錯與效能優化。"
            .repeat(6);
    let code = "def add(a, b):\n    return a - b\n\nprint(add(1, 2))\n".repeat(3);
    check(
        &format!("請把以下翻譯成英文：\n{article}"),
        None,
        Simple,
        true,
    );
    check(
        &format!("{article}\n\n請把上面這段翻譯成英文"),
        None,
        Simple,
        true,
    );
    check(
        &format!(
            "{}\n\nTranslate the above into Traditional Chinese.",
            "We rebuilt our distributed system and debugged race conditions. ".repeat(6)
        ),
        None,
        Simple,
        true,
    );
    check(
        &format!("{article}\n\n這篇在講什麼？"),
        None,
        Moderate,
        false,
    );
    check(
        &format!(
            "{}\n{}",
            "我們公司今年要導入新的會員系統，需要和舊的 POS 與客服系統整合，".repeat(5),
            "另外要注意資料遷移、權限控管與高併發時的穩定性。".repeat(5)
        ),
        None,
        Moderate,
        false,
    );
    check(
        &format!("{code}\n請解釋這段程式碼在做什麼"),
        None,
        Moderate,
        false,
    );
    check(&format!("{code}\n幫我除錯這段程式"), None, Complex, true);
    check(
        &format!("背景：我們是 20 人的電商團隊。\n{article}\n請幫我設計一套可容錯的微服務架構"),
        None,
        Complex,
        true,
    );
    check(
        &format!("{article}\n\n翻譯成英文，然後分析它的論證並提出反駁"),
        None,
        Simple,
        false,
    );
}
