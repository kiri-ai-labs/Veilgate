mod common;

use common::{Env, FakeProvider, Options, run};
use serde_json::json;
use veilgate_store::repo::usage::UsageRecord;

#[test]
fn first_key_locks_the_open_gateway() {
    run(async {
        let env = Env::new().await;
        assert_eq!(env.chat(None, json!({})).await.code(), 200);

        let created = env.create_key(None, json!({})).await;
        let key = created["key"].as_str().unwrap();

        assert!(key.starts_with("ugk_"));
        assert_eq!(env.chat(None, json!({})).await.code(), 401);
        assert_eq!(env.chat(Some(key), json!({})).await.code(), 200);
        assert_eq!(env.get("/v1/veilgate/keys").await.code(), 403);
        assert_eq!(env.get_as("/v1/veilgate/keys", key).await.code(), 403);
    });
}

#[test]
fn admin_key_manages_keys_and_revocation_takes_effect() {
    run(async {
        let env = Env::with(|s| s.admin_api_key = "admin".into()).await;
        assert_eq!(
            env.post("/v1/veilgate/keys", json!({"name": "x"}))
                .await
                .code(),
            401
        );

        let created = env.create_key(Some("admin"), json!({})).await;
        let listed = env.get_as("/v1/veilgate/keys", "admin").await.json()["data"].clone();
        let id = created["id"].as_str().unwrap();
        let revoked = env
            .delete_as(&format!("/v1/veilgate/keys/{id}"), "admin")
            .await;

        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], created["id"]);
        assert!(listed[0].get("key").is_none() && listed[0].get("key_hash").is_none());
        let key = created["key"].as_str().unwrap();
        assert_eq!(listed[0]["prefix"], key[..10]);
        assert_eq!(revoked.code(), 204);
        assert_eq!(env.chat(Some(key), json!({})).await.code(), 401);
        assert_eq!(
            env.delete_as(&format!("/v1/veilgate/keys/{id}"), "admin")
                .await
                .code(),
            404
        );
    });
}

#[test]
fn master_key_still_works_alongside_api_keys() {
    run(async {
        let env = Env::with(|s| s.gateway_api_key = "master".into()).await;
        env.create_key(Some("master"), json!({})).await;

        assert_eq!(env.chat(Some("master"), json!({})).await.code(), 200);
        assert_eq!(env.chat(Some("wrong"), json!({})).await.code(), 401);
    });
}

#[test]
fn secrets_are_stored_only_as_hashes() {
    run(async {
        let env = Env::new().await;
        let created = env.create_key(None, json!({})).await;
        let key = created["key"].as_str().unwrap();

        let rows: Vec<(String,)> = sqlx_dump(&env).await;
        assert!(rows.iter().all(|(row,)| !row.contains(key)));
    });
}

async fn sqlx_dump(env: &Env) -> Vec<(String,)> {
    env.store
        .dump_text()
        .await
        .into_iter()
        .map(|row| (row,))
        .collect()
}

#[test]
fn each_key_has_its_own_rate_limit() {
    run(async {
        let env = Env::with(|s| s.admin_api_key = "admin".into()).await;
        let limited = env
            .create_key(Some("admin"), json!({"rate_limit_per_minute": 1}))
            .await;
        let other = env.create_key(Some("admin"), json!({})).await;
        let (limited, other) = (
            limited["key"].as_str().unwrap(),
            other["key"].as_str().unwrap(),
        );

        assert_eq!(env.chat(Some(limited), json!({})).await.code(), 200);
        assert_eq!(env.chat(Some(limited), json!({})).await.code(), 429);
        assert_eq!(env.chat(Some(other), json!({})).await.code(), 200);
    });
}

#[test]
fn local_only_keys_never_reach_the_cloud() {
    run(async {
        let env = Env::new().await;
        let key = env.create_key(None, json!({"allow_cloud": false})).await["key"]
            .as_str()
            .unwrap()
            .to_string();

        let auto = env.chat(Some(&key), json!({})).await.json();
        let forced = env
            .chat(Some(&key), json!({"provider_selection": "cloud"}))
            .await
            .json();

        for body in [auto, forced] {
            assert_eq!(body["provider"], "local");
            assert_eq!(body["routing"]["rule"], "key.local_only");
        }
        assert!(env.cloud.calls().is_empty());
    });
}

#[test]
fn spent_budget_keeps_the_key_local() {
    run(async {
        let cloud = FakeProvider::with(json!({
            "model": "gpt-4o-mini",
            "choices": [{"message": {"content": "hello"}}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 10, "total_tokens": 20},
        }));
        let env = Env::build(
            Options {
                cloud_model: "gpt-4o-mini",
                cloud: Some(cloud),
                ..Options::default()
            },
            |_| {},
        )
        .await;
        let created = env
            .create_key(None, json!({"monthly_budget_usd": 1.0}))
            .await;
        let key = created["key"].as_str().unwrap();
        assert_eq!(
            env.chat(Some(key), json!({"provider_selection": "cloud"}))
                .await
                .json()["provider"],
            "cloud"
        );
        let cost = env.get_as("/v1/veilgate/whoami", key).await.json()["month_cost_usd"]
            .as_f64()
            .unwrap();
        assert!(cost > 0.0 && cost < 0.001);

        env.store
            .record(&{
                let mut record = UsageRecord::new("spent");
                record.api_key_id = created["id"].as_str().map(String::from);
                record.cost_usd = 1.5;
                record
            })
            .await
            .unwrap();
        let body = env
            .chat(Some(key), json!({"provider_selection": "cloud"}))
            .await
            .json();

        assert_eq!(body["provider"], "local");
        assert_eq!(body["routing"]["rule"], "key.budget");
        let whoami = env.get_as("/v1/veilgate/whoami", key).await.json();
        assert!((whoami["month_cost_usd"].as_f64().unwrap() - 1.5 - cost).abs() < 1e-9);
        assert_eq!(whoami["monthly_budget_usd"], 1.0);
    });
}

#[test]
fn missing_cloud_usage_keeps_the_estimated_charge() {
    run(async {
        let env = Env::build(
            Options {
                cloud_model: "gpt-4o-mini",
                ..Options::default()
            },
            |_| {},
        )
        .await;
        let created = env
            .create_key(None, json!({"monthly_budget_usd": 1.0}))
            .await;
        let key = created["key"].as_str().unwrap();
        let answer = env
            .chat(Some(key), json!({"provider_selection": "cloud"}))
            .await
            .json();
        assert_eq!(answer["provider"], "cloud");
        let rows = env.get_as("/v1/veilgate/requests", key).await.json();
        let row = &rows["data"][0];
        assert_eq!(row["id"], answer["id"]);
        assert_eq!(row["price_source"], "estimated");
        assert!(row["cost_usd"].as_f64().unwrap() > 0.0);
        assert_eq!(
            env.get_as("/v1/veilgate/whoami", key).await.json()["month_cost_usd"],
            row["cost_usd"]
        );
    });
}

#[test]
fn tenants_only_see_and_rate_their_own_requests() {
    run(async {
        let env = Env::with(|s| s.admin_api_key = "admin".into()).await;
        let first = env.create_key(Some("admin"), json!({})).await["key"]
            .as_str()
            .unwrap()
            .to_string();
        let second = env.create_key(Some("admin"), json!({})).await["key"]
            .as_str()
            .unwrap()
            .to_string();
        let own = env.chat(Some(&first), json!({})).await.json()["id"].clone();
        let others = env.chat(Some(&second), json!({})).await.json()["id"].clone();

        let rows = env.get_as("/v1/veilgate/requests", &first).await.json()["data"].clone();
        let ids: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect();
        assert_eq!(ids, vec![own]);
        assert_eq!(
            env.get_as("/v1/veilgate/stats", &first).await.json()["completed"],
            1
        );
        let feedback = env
            .post_as(
                "/v1/veilgate/feedback",
                &first,
                json!({"request_id": others, "rating": 1}),
            )
            .await;
        assert_eq!(feedback.code(), 404);
    });
}

#[test]
fn keys_list_reports_monthly_usage() {
    run(async {
        let env = Env::with(|s| s.admin_api_key = "admin".into()).await;
        let created = env.create_key(Some("admin"), json!({})).await;
        let key = created["key"].as_str().unwrap();
        env.chat(Some(key), json!({})).await;
        env.chat(Some(key), json!({})).await;

        let listed = env.get_as("/v1/veilgate/keys", "admin").await.json();

        assert_eq!(listed["data"][0]["month_requests"], 2);
    });
}

#[test]
fn admin_key_can_chat_and_sees_all_usage() {
    run(async {
        let env = Env::with(|s| s.admin_api_key = "admin".into()).await;
        let tenant = env.create_key(Some("admin"), json!({})).await["key"]
            .as_str()
            .unwrap()
            .to_string();
        env.chat(Some(&tenant), json!({})).await;

        assert_eq!(env.chat(None, json!({})).await.code(), 401);
        assert_eq!(env.chat(Some("admin"), json!({})).await.code(), 200);
        let stats = env.get_as("/v1/veilgate/stats", "admin").await.json();
        assert_eq!(stats["completed"], 2);
    });
}

#[test]
fn invalid_keys_are_throttled_per_address() {
    run(async {
        let env = Env::new().await;
        env.create_key(None, json!({})).await;
        let mut statuses = Vec::new();
        for n in 0..22 {
            statuses.push(
                env.chat(Some(&format!("ugk_guess_{n}")), json!({}))
                    .await
                    .code(),
            );
        }
        assert_eq!(statuses[..20], [401; 20]);
        assert_eq!(statuses[20..], [429, 429]);
    });
}
