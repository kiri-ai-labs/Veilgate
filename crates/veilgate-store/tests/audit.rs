use serde_json::json;
use veilgate_store::Store;

async fn three_entries() -> Store {
    let usage = Store::memory().await.unwrap();
    for _ in 0..3 {
        usage
            .append_audit(
                "request.ok",
                None,
                &json!({"status": "ok", "provider": "local"}),
            )
            .await
            .unwrap();
    }
    usage
}

#[tokio::test]
async fn entries_are_chained() {
    let usage = three_entries().await;
    let entries = usage.audit_entries(None, 1000).await.unwrap();
    assert!(entries.iter().all(|e| e.event == "request.ok"));
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[1].prev_hash, entries[0].hash);
    assert_eq!(entries[0].prev_hash, "0".repeat(64));
    let verified = usage.verify_audit().await.unwrap();
    assert!(verified.ok);
    assert_eq!(verified.entries, 3);
    assert_eq!(verified.first_invalid_seq, None);
}

#[tokio::test]
async fn changing_an_entry_breaks_verification() {
    let usage = three_entries().await;
    sqlx::query(
        "UPDATE audit SET detail = '{\"status\": \"ok\", \"provider\": \"cloud\"}' WHERE seq = 2",
    )
    .execute(usage.pool())
    .await
    .unwrap();
    let result = usage.verify_audit().await.unwrap();
    assert!(!result.ok);
    assert!(matches!(result.first_invalid_seq, Some(2 | 3)));
}

#[tokio::test]
async fn deleting_an_entry_breaks_verification() {
    let usage = three_entries().await;
    sqlx::query("DELETE FROM audit WHERE seq = 2")
        .execute(usage.pool())
        .await
        .unwrap();
    let result = usage.verify_audit().await.unwrap();
    assert!(!result.ok);
    assert!(matches!(result.first_invalid_seq, Some(2 | 3)));
}

#[tokio::test]
async fn export_without_since_returns_the_newest_entries() {
    let usage = Store::memory().await.unwrap();
    for number in 0..5 {
        usage
            .append_audit(&format!("event_{number}"), None, &json!({}))
            .await
            .unwrap();
    }
    let events = |entries: Vec<veilgate_store::audit::AuditEntry>| -> Vec<String> {
        entries.into_iter().map(|e| e.event).collect()
    };
    assert_eq!(
        events(usage.audit_entries(None, 2).await.unwrap()),
        ["event_3", "event_4"]
    );
    assert_eq!(
        events(usage.audit_entries(Some(0.0), 2).await.unwrap()),
        ["event_0", "event_1"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chain_survives_several_writers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("veilgate.db");
    let path = path.to_str().unwrap().to_string();
    Store::open(&path).await.unwrap().close().await;
    let mut tasks = Vec::new();
    for _ in 0..3 {
        let path = path.clone();
        tasks.push(tokio::spawn(async move {
            let store = Store::open(&path).await.unwrap();
            for _ in 0..30 {
                store
                    .append_audit("request.ok", None, &json!({}))
                    .await
                    .unwrap();
            }
            store.close().await;
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let result = Store::open(&path)
        .await
        .unwrap()
        .verify_audit()
        .await
        .unwrap();
    assert!(result.ok);
    assert_eq!(result.entries, 90);
    assert_eq!(result.first_invalid_seq, None);
}
