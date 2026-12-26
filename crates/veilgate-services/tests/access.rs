mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::run;
use veilgate_config::settings::Settings;
use veilgate_services::auth::{Access, presented_api_key};
use veilgate_services::budget::key_restriction;
use veilgate_services::memory::{MemoryError, MemoryMessage, MemoryRequest};
use veilgate_services::ratelimit::{InMemoryRateLimiter, RateLimiter};
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::UsageRecord;

fn settings(gateway: &str, admin: &str) -> Settings {
    Settings {
        gateway_api_key: gateway.into(),
        admin_api_key: admin.into(),
        ..Settings::default()
    }
}

fn access(gateway: &str, admin: &str) -> Access {
    Access::new(
        &settings(gateway, admin),
        Arc::new(InMemoryRateLimiter::new()),
    )
}

#[test]
fn the_window_slides_and_buckets_are_independent() {
    let now = Arc::new(AtomicU64::new(0));
    let clock = {
        let now = now.clone();
        Arc::new(move || now.load(Ordering::SeqCst) as f64)
    };
    let limiter = InMemoryRateLimiter::with_clock(clock);
    assert!(limiter.hit("a", 2, 60.0));
    assert!(limiter.hit("a", 2, 60.0));
    assert!(!limiter.hit("a", 2, 60.0));
    assert!(limiter.hit("b", 2, 60.0));
    now.store(61, Ordering::SeqCst);
    assert!(limiter.hit("a", 2, 60.0));
}

#[test]
fn idle_buckets_are_swept() {
    let now = Arc::new(AtomicU64::new(0));
    let clock = {
        let now = now.clone();
        Arc::new(move || now.load(Ordering::SeqCst) as f64)
    };
    let limiter = InMemoryRateLimiter::with_clock(clock);
    for i in 0..10 {
        limiter.hit(&format!("ip:{i}"), 5, 60.0);
    }
    assert_eq!(limiter.len(), 10);
    now.store(400, Ordering::SeqCst);
    limiter.hit("fresh", 5, 60.0);
    assert_eq!(limiter.len(), 1);
    limiter.clear();
    assert!(limiter.is_empty());
}

#[test]
fn the_key_comes_from_either_header() {
    assert_eq!(presented_api_key(Some("k1"), None), "k1");
    assert_eq!(presented_api_key(None, Some("Bearer k2")), "k2");
    assert_eq!(presented_api_key(None, Some("bearer k3")), "k3");
    assert_eq!(presented_api_key(None, None), "");
    assert_eq!(presented_api_key(Some("k1"), Some("Bearer k2")), "k1");
}

#[test]
fn master_and_admin_keys_identify_an_unrestricted_caller() {
    run(async {
        let a = access("master", "admin");
        for key in ["master", "admin"] {
            let p = a.identify(key, None).await.unwrap();
            assert!(p.allow_cloud && p.is_admin && p.api_key_id.is_none());
        }
        assert!(a.identify("nope", None).await.is_none());
        assert!(a.identify("", None).await.is_none());
    });
}

#[test]
fn sessions_and_api_keys_identify_through_the_store() {
    run(async {
        let store = Store::memory().await.unwrap();
        let user = store.create_user("alice", "pw-123456789").await.unwrap();
        let (token, _) = store.create_session(&user.id, 3600.0).await.unwrap();
        let (view, secret) = store.create_key("k", false, None, Some(5)).await.unwrap();
        let a = access("", "");
        let by_session = a.identify(&token, Some(&store)).await.unwrap();
        assert_eq!(by_session.user_id.as_deref(), Some(user.id.as_str()));
        let by_key = a.identify(&secret, Some(&store)).await.unwrap();
        assert_eq!(by_key.api_key_id.as_deref(), Some(view.id.as_str()));
        assert!(!by_key.allow_cloud);
        assert!(a.identify("ugs_unknown", Some(&store)).await.is_none());
    });
}

#[test]
fn the_gateway_is_open_only_until_something_is_configured() {
    run(async {
        let store = Store::memory().await.unwrap();
        let open = access("", "");
        assert!(!open.is_managed(Some(&store)).await);
        assert!(open.authenticate("", "1.1.1.1", Some(&store)).await.is_ok());
        assert!(access("master", "").is_managed(None).await);
        assert!(access("", "admin").is_managed(None).await);
        let (_, secret) = store.create_key("k", true, None, None).await.unwrap();
        assert!(open.is_managed(Some(&store)).await);
        let keys = store.list_keys().await.unwrap();
        store.revoke_key(&keys[0].id).await.unwrap();
        assert!(open.is_managed(Some(&store)).await);
        assert_eq!(
            open.authenticate("", "1.1.1.1", Some(&store))
                .await
                .unwrap_err()
                .status,
            401
        );
        let _ = secret;
    });
}

#[test]
fn wrong_keys_are_refused_and_throttled_per_address() {
    run(async {
        let a = access("master", "");
        let err = a.authenticate("", "9.9.9.9", None).await.unwrap_err();
        assert_eq!(
            (err.status, err.detail.as_str()),
            (401, "Sign in or provide a valid API key")
        );
        for _ in 0..20 {
            assert_eq!(
                a.authenticate("bad", "9.9.9.9", None)
                    .await
                    .unwrap_err()
                    .status,
                401
            );
        }
        let err = a.authenticate("bad", "9.9.9.9", None).await.unwrap_err();
        assert_eq!(
            (err.status, err.detail.as_str()),
            (429, "Too many invalid keys; wait a minute")
        );
        assert_eq!(
            a.authenticate("bad", "8.8.8.8", None)
                .await
                .unwrap_err()
                .status,
            401
        );
        assert!(a.authenticate("master", "9.9.9.9", None).await.is_ok());
    });
}

#[test]
fn each_key_has_its_own_rate_limit() {
    run(async {
        let store = Store::memory().await.unwrap();
        let (_, limited) = store.create_key("l", true, None, Some(2)).await.unwrap();
        let (_, other) = store.create_key("o", true, None, Some(2)).await.unwrap();
        let a = access("master", "");
        assert!(a.authenticate(&limited, "c", Some(&store)).await.is_ok());
        assert!(a.authenticate(&limited, "c", Some(&store)).await.is_ok());
        let err = a
            .authenticate(&limited, "c", Some(&store))
            .await
            .unwrap_err();
        assert_eq!(
            (err.status, err.detail.as_str()),
            (429, "Rate limit exceeded")
        );
        assert!(a.authenticate(&other, "c", Some(&store)).await.is_ok());
    });
}

#[test]
fn the_default_limit_applies_to_the_master_key_by_address() {
    run(async {
        let s = Settings {
            rate_limit_requests: 1,
            ..settings("master", "")
        };
        let a = Access::new(&s, Arc::new(InMemoryRateLimiter::new()));
        assert!(a.authenticate("master", "1.1.1.1", None).await.is_ok());
        assert_eq!(
            a.authenticate("master", "1.1.1.1", None)
                .await
                .unwrap_err()
                .status,
            429
        );
        assert!(a.authenticate("master", "2.2.2.2", None).await.is_ok());
    });
}

#[test]
fn admin_access_rules() {
    run(async {
        let store = Store::memory().await.unwrap();
        assert!(
            access("", "")
                .check_admin_access("", Some(&store))
                .await
                .is_ok()
        );
        let a = access("master", "");
        assert!(a.check_admin_access("master", None).await.is_ok());
        assert_eq!(
            a.check_admin_access("x", None).await.unwrap_err().status,
            401
        );
        let a = access("master", "admin");
        assert!(a.check_admin_access("admin", None).await.is_ok());
        assert_eq!(
            a.check_admin_access("master", None)
                .await
                .unwrap_err()
                .detail,
            "Invalid admin API key"
        );
        let first = store.create_user("root", "pw-123456789").await.unwrap();
        let open = access("", "");
        assert_eq!(
            open.check_admin_access("", Some(&store))
                .await
                .unwrap_err()
                .status,
            403
        );
        let (admin_token, _) = store.create_session(&first.id, 3600.0).await.unwrap();
        assert!(
            open.check_admin_access(&admin_token, Some(&store))
                .await
                .is_ok()
        );
        let tenant = store.create_user("bob", "pw-123456789").await.unwrap();
        let (tenant_token, _) = store.create_session(&tenant.id, 3600.0).await.unwrap();
        let err = open
            .check_admin_access(&tenant_token, Some(&store))
            .await
            .unwrap_err();
        assert_eq!(
            (err.status, err.detail.as_str()),
            (403, "Administrators only")
        );
        let err = open
            .check_admin_access("ugs_gone", Some(&store))
            .await
            .unwrap_err();
        assert_eq!(
            (err.status, err.detail.as_str()),
            (401, "Session expired; sign in again")
        );
    });
}

#[test]
fn local_only_keys_and_budgets_keep_requests_local() {
    run(async {
        let store = Store::memory().await.unwrap();
        let local_only = Principal {
            allow_cloud: false,
            ..Principal::default()
        };
        let (reason, rule) = key_restriction(None, &local_only).await.unwrap();
        assert_eq!(
            (reason.as_str(), rule.as_str()),
            ("This API key may only use local models.", "key.local_only")
        );
        assert!(
            key_restriction(
                None,
                &Principal {
                    allow_cloud: true,
                    ..Principal::default()
                }
            )
            .await
            .is_none()
        );

        let (view, _) = store.create_key("k", true, Some(1.0), None).await.unwrap();
        let by_key = Principal {
            api_key_id: Some(view.id.clone()),
            allow_cloud: true,
            monthly_budget_usd: Some(1.0),
            ..Principal::default()
        };
        assert_eq!(
            key_restriction(None, &by_key).await.unwrap().1,
            "budget.unavailable"
        );
        assert!(key_restriction(Some(&store), &by_key).await.is_none());
        let mut record = UsageRecord::new("r1");
        record.api_key_id = Some(view.id.clone());
        record.cost_usd = 1.5;
        record.created_at = veilgate_store::repo::now();
        store.record(&record).await.unwrap();
        let (_, rule) = key_restriction(Some(&store), &by_key).await.unwrap();
        assert_eq!(rule, "key.budget");

        let user = store.create_user("carol", "pw-123456789").await.unwrap();
        let by_user = Principal {
            user_id: Some(user.id.clone()),
            allow_cloud: true,
            monthly_budget_usd: Some(1.0),
            ..Principal::default()
        };
        assert!(key_restriction(Some(&store), &by_user).await.is_none());
        let mut record = UsageRecord::new("r2");
        record.user_id = Some(user.id.clone());
        record.cost_usd = 2.0;
        record.created_at = veilgate_store::repo::now();
        store.record(&record).await.unwrap();
        let (reason, rule) = key_restriction(Some(&store), &by_user).await.unwrap();
        assert_eq!(
            (reason.as_str(), rule.as_str()),
            ("Your monthly cloud budget is used up.", "user.budget")
        );
    });
}

fn memory(previous: &str, messages: Vec<(&str, String)>) -> MemoryRequest {
    MemoryRequest {
        previous: previous.into(),
        messages: messages
            .into_iter()
            .map(|(role, content)| MemoryMessage {
                role: role.into(),
                content,
            })
            .collect(),
    }
}

#[test]
fn memory_requests_are_validated() {
    let ok = memory("", vec![("user", "hi".into()), ("assistant", "yo".into())]);
    assert_eq!(ok.validate(), Ok(()));
    assert_eq!(ok.pairs()[1], ("assistant".to_string(), "yo".to_string()));
    assert!(matches!(
        memory("", vec![]).validate(),
        Err(MemoryError::Invalid(_))
    ));
    assert!(matches!(
        memory("", vec![("system", "x".into())]).validate(),
        Err(MemoryError::Invalid(_))
    ));
    assert!(matches!(
        memory(&"x".repeat(8_001), vec![("user", "x".into())]).validate(),
        Err(MemoryError::Invalid(_))
    ));
    assert!(matches!(
        memory("", vec![("user", "x".repeat(32_001))]).validate(),
        Err(MemoryError::Invalid(_))
    ));
    let many = (0..65).map(|_| ("user", "x".into())).collect();
    assert!(matches!(
        memory("", many).validate(),
        Err(MemoryError::Invalid(_))
    ));
    let big = vec![("user", "x".repeat(30_000)), ("user", "x".repeat(30_001))];
    assert_eq!(memory("", big).validate(), Err(MemoryError::TooLarge));
}
