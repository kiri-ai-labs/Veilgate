use veilgate_store::Store;
use veilgate_store::repo::now;
use veilgate_store::repo::usage::{Scope, UsageRecord, token_cost};

fn record(id: &str, f: impl FnOnce(&mut UsageRecord)) -> UsageRecord {
    let mut r = UsageRecord::new(id);
    f(&mut r);
    r
}

#[test]
fn token_cost_matches() {
    let cost = token_cost(1_000_000, 500_000, 0.3, 2.5);
    assert!((cost - 1.55).abs() < 1e-9);
}

#[tokio::test]
async fn stats_totals_savings_daily_and_feedback() {
    let usage = Store::memory().await.unwrap();
    let current = now();
    let records = [
        record("a", |r| {
            r.provider = Some("local".into());
            r.completion_tokens = 100;
            r.generation_ms = 1000.0;
            r.baseline_cost_usd = 0.5;
            r.personal_data_types = vec!["email".into()];
            r.redacted_values = 2;
        }),
        record("b", |r| {
            r.provider = Some("cloud".into());
            r.rule = Some("long".into());
            r.completion_tokens = 300;
            r.generation_ms = 1000.0;
            r.cost_usd = 0.2;
            r.baseline_cost_usd = 0.2;
            r.analysis_source = Some("rules".into());
        }),
        record("c", |r| {
            r.status = "error".into();
            r.error = Some("ProviderOutage".into());
        }),
        record("old", |r| {
            r.provider = Some("cloud".into());
            r.created_at = current - 30.0 * 86_400.0;
        }),
    ];
    for r in &records {
        usage.record(r).await.unwrap();
    }
    let any = Scope::default();
    assert!(usage.set_feedback("a", 1, any).await.unwrap());
    assert!(usage.set_feedback("b", -1, any).await.unwrap());
    assert!(usage.set_feedback("b", 1, any).await.unwrap());
    assert!(!usage.set_feedback("missing", 1, any).await.unwrap());

    let stats = usage.stats(7, 0, any).await.unwrap();

    assert_eq!(stats["requests"], 3);
    assert_eq!(
        (&stats["completed"], &stats["failed"]),
        (&2.into(), &1.into())
    );
    assert_eq!((&stats["local"], &stats["cloud"]), (&1.into(), &1.into()));
    assert_eq!(stats["tokens_per_second"], 200.0);
    assert!((stats["cost_usd"].as_f64().unwrap() - 0.2).abs() < 1e-9);
    assert!((stats["savings_usd"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    assert_eq!(stats["with_personal_data"], 1);
    assert_eq!(stats["redacted_values"], 2);
    assert_eq!(stats["analysis_rules"], 1);
    assert_eq!(stats["feedback"], serde_json::json!({"up": 2, "down": 0}));
    let daily: i64 = stats["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| day["requests"].as_i64().unwrap())
        .sum();
    assert_eq!(daily, 3);
    let rules: std::collections::HashMap<String, i64> = stats["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["rule"].as_str().unwrap().to_string(),
                row["requests"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rules,
        [("default".to_string(), 1), ("long".to_string(), 1)].into()
    );
}

#[tokio::test]
async fn daily_buckets_follow_the_client_time_zone() {
    let usage = Store::memory().await.unwrap();
    let timestamp = 1_704_151_800.0;
    usage
        .record(&record("x", |r| r.created_at = timestamp))
        .await
        .unwrap();
    for (offset, day) in [(0_i64, "2024-01-01"), (480, "2024-01-02")] {
        let found: String =
            sqlx::query_scalar("SELECT date(created_at + ?, 'unixepoch') FROM requests")
                .bind((offset * 60) as f64)
                .fetch_one(usage.pool())
                .await
                .unwrap();
        assert_eq!(found, day);
    }
}

#[tokio::test]
async fn stats_daily_uses_the_offset() {
    let usage = Store::memory().await.unwrap();
    let stamp = now() - 3600.0;
    usage
        .record(&record("x", |r| r.created_at = stamp))
        .await
        .unwrap();
    let stats = usage.stats(1, 0, Scope::default()).await.unwrap();
    assert_eq!(stats["daily"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn recent_pages_newest_first() {
    let usage = Store::memory().await.unwrap();
    for index in 0..5 {
        usage
            .record(&record(&index.to_string(), |r| {
                r.created_at = 100.0 + f64::from(index)
            }))
            .await
            .unwrap();
    }
    let any = Scope::default();
    let first = usage.recent(2, None, any).await.unwrap();
    let before = first.last().unwrap()["created_at"].as_f64().unwrap();
    let second = usage.recent(2, Some(before), any).await.unwrap();
    let ids = |rows: &[serde_json::Map<String, serde_json::Value>]| -> Vec<String> {
        rows.iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&first), ["4", "3"]);
    assert_eq!(ids(&second), ["2", "1"]);
}

#[tokio::test]
async fn store_file_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("veilgate.db");
    let store = Store::open(path.to_str().unwrap()).await.unwrap();
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(store.pool())
            .await
            .unwrap();
    store.close().await;
    for name in ["requests", "feedback", "audit"] {
        assert!(tables.iter().any(|t| t == name), "{name} missing");
    }
}

#[tokio::test]
async fn records_round_trip_with_lists() {
    let usage = Store::memory().await.unwrap();
    usage
        .record(&record("r", |r| {
            r.personal_data_types = vec!["email".into()];
            r.injection_signals = vec!["x".into()];
            r.provider = Some("cloud".into());
        }))
        .await
        .unwrap();
    let row = &usage.recent(1, None, Scope::default()).await.unwrap()[0];
    assert_eq!(row["personal_data_types"], serde_json::json!(["email"]));
    assert_eq!(row["injection_signals"], serde_json::json!(["x"]));
    assert_eq!(row["rating"], serde_json::Value::Null);
}

#[tokio::test]
async fn secrets_are_stored_only_as_hashes() {
    let usage = Store::memory().await.unwrap();
    let (view, secret) = usage.create_key("team", true, None, None).await.unwrap();
    assert!(secret.starts_with("ugk_"));
    assert_eq!(view.prefix, secret[..10]);
    let hash: String = sqlx::query_scalar("SELECT key_hash FROM api_keys")
        .fetch_one(usage.pool())
        .await
        .unwrap();
    assert_ne!(hash, secret);
    assert_eq!(hash.len(), 64);
    let found = usage.find_key(&secret).await.unwrap().unwrap();
    assert_eq!(found.id, view.id);
    assert!(usage.find_key("ugk_wrong").await.unwrap().is_none());
    assert!(usage.has_keys().await.unwrap());
}

#[tokio::test]
async fn revoked_keys_stop_working() {
    let usage = Store::memory().await.unwrap();
    let (view, secret) = usage.create_key("x", true, None, None).await.unwrap();
    let listed = usage.list_keys().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].prefix, secret[..10]);
    assert!(usage.revoke_key(&view.id).await.unwrap());
    assert!(usage.find_key(&secret).await.unwrap().is_none());
    assert!(!usage.revoke_key(&view.id).await.unwrap());
    assert!(usage.has_keys().await.unwrap());
}

#[tokio::test]
async fn month_spend_and_monthly_usage() {
    let usage = Store::memory().await.unwrap();
    let (view, _) = usage
        .create_key("k", true, Some(1.0), Some(5))
        .await
        .unwrap();
    for id in ["one", "two"] {
        usage
            .record(&record(id, |r| {
                r.api_key_id = Some(view.id.clone());
                r.cost_usd = 0.75;
            }))
            .await
            .unwrap();
    }
    assert!((usage.month_spend(&view.id).await.unwrap() - 1.5).abs() < 1e-9);
    let listed = usage.list_keys().await.unwrap();
    assert_eq!(listed[0].month_requests, Some(2));
    assert_eq!(listed[0].monthly_budget_usd, Some(1.0));
    assert_eq!(listed[0].rate_limit_per_minute, Some(5));
}

#[tokio::test]
async fn reads_and_feedback_are_scoped() {
    let usage = Store::memory().await.unwrap();
    usage
        .record(&record("mine", |r| r.api_key_id = Some("key_a".into())))
        .await
        .unwrap();
    usage
        .record(&record("theirs", |r| r.api_key_id = Some("key_b".into())))
        .await
        .unwrap();
    let mine = Scope {
        api_key_id: Some("key_a"),
        user_id: None,
    };
    let rows = usage.recent(10, None, mine).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "mine");
    assert_eq!(usage.stats(7, 0, mine).await.unwrap()["completed"], 1);
    assert!(!usage.set_feedback("theirs", 1, mine).await.unwrap());
    assert!(usage.set_feedback("mine", 1, mine).await.unwrap());
}
