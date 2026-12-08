use std::collections::HashMap;

use serde_json::{Value, json};
use veilgate_services::pricing::{PriceBook, catalog, match_score, normalize};

#[test]
fn proxy_spellings_find_the_same_price() {
    for name in [
        "claude-haiku-5-5",
        "anthropic/claude-haiku-5-5",
        "openrouter/anthropic/claude-haiku-5-5",
        "claude-haiku-5-5-20260101",
        "claude-haiku-5.5",
        "CLAUDE-HAIKU-5-5",
        "us.anthropic.claude-haiku-5-5-v1:0",
        "vertex_ai/claude-haiku-5-5@20260101",
    ] {
        let price = PriceBook::default().lookup(name);
        assert_eq!(price.matched.as_deref(), Some("claude-haiku-5-5"), "{name}");
        assert_eq!((price.input, price.output), (0.10, 0.50), "{name}");
        assert!(
            price.source == "catalog" && price.confidence >= 0.95,
            "{name}"
        );
    }
}

#[test]
fn words_in_another_order_and_dated_previews_match() {
    let book = PriceBook::default();
    assert_eq!(
        book.lookup("claude-3-5-haiku").matched.as_deref(),
        Some("claude-haiku-3-5")
    );
    assert_eq!(
        book.lookup("gemini-2.5-flash-lite-preview-06-17")
            .matched
            .as_deref(),
        Some("gemini-2.5-flash-lite")
    );
    assert_eq!(
        book.lookup("o4-mini-2025-04-16").matched.as_deref(),
        Some("o4-mini")
    );
}

#[test]
fn a_small_typo_is_a_fuzzy_match_with_lower_confidence() {
    let price = PriceBook::default().lookup("claud-haiku-5-5");
    assert_eq!(price.matched.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(price.method.as_deref(), Some("fuzzy"));
    assert_eq!(price.label(), "catalog-fuzzy");
    assert!(price.confidence < 0.95);
}

#[test]
fn similar_but_different_models_are_not_matched() {
    for name in [
        "gpt-5-turbo",
        "claude-haiku-latest",
        "gpt-5.6",
        "my-finetune",
        "gemini-flash",
        "claude-sonnet-4-7",
    ] {
        assert!(!PriceBook::default().lookup(name).known(), "{name}");
    }
}

#[test]
fn versions_and_sizes_are_never_blurred() {
    let book = PriceBook::default();
    for name in [
        "gpt-5-mini",
        "gpt-5-nano",
        "gpt-5",
        "gpt-5.4-mini",
        "gemini-2.5-flash",
        "claude-sonnet-4",
        "claude-sonnet-4-5",
    ] {
        assert_eq!(book.lookup(name).matched.as_deref(), Some(name));
    }
}

#[test]
fn the_built_in_list_covers_the_main_vendors_and_is_well_formed() {
    let entries = catalog();
    let providers: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["provider"].as_str())
        .collect();
    for vendor in ["Anthropic", "OpenAI", "Google", "DeepSeek"] {
        assert!(providers.contains(&vendor));
    }
    assert!(entries.len() >= 40);
    let mut ids: Vec<String> = entries
        .iter()
        .map(|e| normalize(e["id"].as_str().unwrap()))
        .collect();
    let total = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), total);
    for entry in entries {
        assert!(entry["input"].as_f64().unwrap() >= 0.0);
        assert!(
            ["current", "legacy", "retired", "limited"]
                .contains(&entry["status"].as_str().unwrap())
        );
    }
}

#[test]
fn a_price_typed_for_a_model_beats_the_lists_and_custom_beats_built_in() {
    let book = PriceBook::new(vec![
        json!({"id": "claude-haiku-5-5", "input": 1.0, "output": 2.0}),
    ]);
    assert_eq!(book.lookup("anthropic/claude-haiku-5-5").source, "custom");
    let typed = book.resolve(&["claude-haiku-5-5"], false, 7.0, 9.0);
    assert_eq!(
        (typed.source.as_str(), typed.input, typed.output),
        ("configured", 7.0, 9.0)
    );
    let local = book.resolve(&["qwen3"], true, 0.0, 0.0);
    assert_eq!((local.source.as_str(), local.input), ("local", 0.0));
    assert!(!book.resolve(&["my-private-model"], false, 0.0, 0.0).known());
}

#[test]
fn matching_follows_the_corpus() {
    let rows: Vec<Vec<Value>> = serde_json::from_str(include_str!("pricing_corpus.json")).unwrap();
    let mut expected: HashMap<(String, String), (String, f64)> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    for row in &rows {
        let (name, other) = (
            row[0].as_str().unwrap().to_string(),
            row[1].as_str().unwrap().to_string(),
        );
        if other == "__norm__" {
            assert_eq!(
                normalize(&name),
                row[2].as_str().unwrap(),
                "normalize({name})"
            );
            names.push(name);
        } else {
            expected.insert(
                (name, other),
                (row[2].as_str().unwrap().into(), row[3].as_f64().unwrap()),
            );
        }
    }
    let mut checked = 0;
    for name in &names {
        for entry in catalog() {
            let mut candidates = vec![entry["id"].as_str().unwrap().to_string()];
            if let Some(a) = entry["aliases"].as_array() {
                candidates.extend(a.iter().map(|x| x.as_str().unwrap().to_string()));
            }
            for candidate in candidates {
                let got = match_score(name, &candidate).map(|(m, c)| (m.to_string(), c));
                assert_eq!(
                    got,
                    expected.get(&(name.clone(), candidate.clone())).cloned(),
                    "{name} vs {candidate}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 5000);
}
