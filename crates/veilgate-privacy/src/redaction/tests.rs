use super::*;

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn vault_round_trips_detected_and_additional_values() {
    let mut vault = RedactionVault::new(&strs(&["Alex Chen"]), CustomFinder::Installed, &[]);

    let redacted = vault.redact("Alex Chen: alex@example.com, 0912-345-678", false);

    assert_eq!(redacted, "[PERSONAL_DATA_1]: [EMAIL_1], [TAIWAN_MOBILE_1]");
    assert_eq!(vault.len(), 3);
    assert_eq!(
        vault.restore(&redacted),
        "Alex Chen: alex@example.com, 0912-345-678"
    );
}

#[test]
fn vault_skips_placeholders_already_present_in_input() {
    let mut vault = RedactionVault::default();
    let text = "Literal [EMAIL_1] and alex@example.com";
    vault.reserve([text]);

    let redacted = vault.redact(text, false);

    assert_eq!(redacted, "Literal [EMAIL_1] and [EMAIL_2]");
    assert_eq!(vault.restore(&redacted), text);
}

#[test]
fn restore_leaves_unknown_or_altered_placeholders_alone() {
    let mut vault = RedactionVault::default();
    vault.redact("alex@example.com", false);

    assert_eq!(
        vault.restore("[EMAIL_9] [email_1] [EMAIL_1]"),
        "[EMAIL_9] [email_1] alex@example.com"
    );
}

#[test]
fn stream_restorer_holds_partial_placeholders_until_complete() {
    let mut vault = RedactionVault::default();
    vault.redact("alex@example.com", false);
    let mut restorer = StreamRestorer::new();

    let out: Vec<String> = ["Hi [", "EMAIL", "_1", "]!"]
        .iter()
        .map(|c| restorer.feed(&vault, c))
        .collect();

    assert_eq!(out, vec!["Hi ", "", "", "alex@example.com!"]);
    assert_eq!(restorer.flush(&vault), "");
}

#[test]
fn stream_restorer_releases_brackets_that_are_not_placeholders() {
    let vault = RedactionVault::default();
    let mut restorer = StreamRestorer::new();

    assert_eq!(restorer.feed(&vault, "see [docs"), "see [docs");
    assert_eq!(restorer.feed(&vault, " [A"), " ");
    assert_eq!(restorer.flush(&vault), "[A");
}
