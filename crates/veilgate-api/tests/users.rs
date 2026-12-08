mod common;

use axum::http::Method;
use common::{Env, PASSWORD, run};
use serde_json::{Value, json};

struct UsersEnv {
    env: Env,
    admin: String,
    member: String,
    alice_id: String,
    bob_id: String,
}

impl UsersEnv {
    async fn new() -> Self {
        let env = Env::new().await;
        let admin = env.token("alice").await;
        let member = env.token("bob").await;
        let id = |reply: common::Reply| reply.json()["id"].as_str().unwrap().to_string();
        let bob_id = id(env.user_get("/v1/veilgate/auth/me", &member).await);
        let alice_id = id(env.user_get("/v1/veilgate/auth/me", &admin).await);
        Self {
            env,
            admin,
            member,
            alice_id,
            bob_id,
        }
    }

    async fn patch(&self, user_id: &str, body: Value, token: Option<&str>) -> common::Reply {
        self.env
            .as_user(
                Method::PATCH,
                &format!("/v1/veilgate/users/{user_id}"),
                token.unwrap_or(&self.admin),
                Some(body),
            )
            .await
    }

    async fn audit_events(&self) -> Vec<String> {
        let entries = self
            .env
            .user_get("/v1/veilgate/audit", &self.admin)
            .await
            .json();
        entries["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["event"].as_str().unwrap().to_string())
            .collect()
    }
}

#[test]
fn change_password_signs_out_other_sessions() {
    run(async {
        let t = UsersEnv::new().await;
        let other = t.env.login("bob", PASSWORD).await.json()["token"]
            .as_str()
            .unwrap()
            .to_string();
        let path = "/v1/veilgate/auth/me/password";
        let wrong = t
            .env
            .user_put(
                path,
                &t.member,
                json!({"current_password": "nope", "new_password": "new password 1"}),
            )
            .await;
        assert_eq!(wrong.code(), 403);
        let changed = t
            .env
            .user_put(
                path,
                &t.member,
                json!({"current_password": PASSWORD, "new_password": "new password 1"}),
            )
            .await;
        assert_eq!(changed.code(), 204);
        assert_eq!(
            t.env
                .user_get("/v1/veilgate/auth/me", &t.member)
                .await
                .code(),
            200
        );
        assert_eq!(
            t.env.user_get("/v1/veilgate/auth/me", &other).await.code(),
            401
        );
        assert_eq!(t.env.login("bob", PASSWORD).await.code(), 401);
        assert_eq!(t.env.login("bob", "new password 1").await.code(), 200);
    });
}

#[test]
fn admins_list_users_with_usage_and_members_cannot() {
    run(async {
        let t = UsersEnv::new().await;
        assert_eq!(t.env.chat(Some(&t.member), json!({})).await.code(), 200);
        assert_eq!(
            t.env.user_get("/v1/veilgate/users", &t.member).await.code(),
            403
        );
        let users = t.env.user_get("/v1/veilgate/users", &t.admin).await.json()["data"].clone();
        let bob = users
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["username"] == "bob")
            .unwrap();
        assert_eq!(bob["month_requests"], 1);
        assert_eq!(bob["is_admin"], false);
        assert!(!users.to_string().contains("password_hash"));
    });
}

#[test]
fn disabled_accounts_cannot_sign_in_and_lose_their_sessions() {
    run(async {
        let t = UsersEnv::new().await;
        assert_eq!(
            t.patch(&t.bob_id, json!({"disabled": true}), None)
                .await
                .code(),
            200
        );
        assert_eq!(t.env.chat(Some(&t.member), json!({})).await.code(), 401);
        let response = t.env.login("bob", PASSWORD).await;
        assert_eq!(response.code(), 403);
        assert!(
            response.json()["detail"]
                .as_str()
                .unwrap()
                .contains("disabled")
        );
        t.patch(&t.bob_id, json!({"disabled": false}), None).await;
        assert_eq!(t.env.login("bob", PASSWORD).await.code(), 200);
    });
}

#[test]
fn the_last_administrator_cannot_be_removed() {
    run(async {
        let t = UsersEnv::new().await;
        assert_eq!(
            t.patch(&t.alice_id, json!({"is_admin": false}), None)
                .await
                .code(),
            400
        );
        assert_eq!(
            t.patch(&t.bob_id, json!({"is_admin": true}), None)
                .await
                .code(),
            200
        );
        assert_eq!(
            t.patch(&t.alice_id, json!({"is_admin": false}), Some(&t.member))
                .await
                .code(),
            200
        );
        assert_eq!(
            t.patch(&t.bob_id, json!({"disabled": true}), Some(&t.member))
                .await
                .code(),
            400
        );
    });
}

#[test]
fn reset_password_returns_a_one_time_password() {
    run(async {
        let t = UsersEnv::new().await;
        let reset = t
            .env
            .user_post(
                &format!("/v1/veilgate/users/{}/reset-password", t.bob_id),
                &t.admin,
                json!({}),
            )
            .await;
        let password = reset.json()["password"].as_str().unwrap().to_string();
        assert!(password.len() >= 12);
        assert_eq!(t.env.chat(Some(&t.member), json!({})).await.code(), 401);
        assert_eq!(t.env.login("bob", &password).await.code(), 200);
    });
}

#[test]
fn admin_deletes_another_account() {
    run(async {
        let t = UsersEnv::new().await;
        assert_eq!(
            t.env
                .user_delete(&format!("/v1/veilgate/users/{}", t.bob_id), &t.admin)
                .await
                .code(),
            204
        );
        assert_eq!(t.env.login("bob", PASSWORD).await.code(), 401);
        assert_eq!(
            t.env
                .user_delete(&format!("/v1/veilgate/users/{}", t.alice_id), &t.admin)
                .await
                .code(),
            400
        );
    });
}

#[test]
fn a_users_cloud_budget_keeps_them_local_once_spent() {
    run(async {
        let t = UsersEnv::new().await;
        t.patch(&t.bob_id, json!({"monthly_budget_usd": 0}), None)
            .await;
        let response = t.env.chat(Some(&t.member), json!({})).await.json();
        assert_eq!(response["provider"], "local");
        assert_eq!(response["routing"]["rule"], "user.budget");
        t.patch(&t.bob_id, json!({"monthly_budget_usd": null}), None)
            .await;
        assert_eq!(
            t.env.chat(Some(&t.member), json!({})).await.json()["provider"],
            "cloud"
        );
    });
}

#[test]
fn registration_toggle_is_saved_from_the_dashboard() {
    run(async {
        let t = UsersEnv::new().await;
        let saved = t
            .env
            .user_put(
                "/v1/veilgate/settings",
                &t.admin,
                json!({"allow_registration": false}),
            )
            .await;
        assert_eq!(saved.code(), 200);
        assert_eq!(
            t.env.get("/v1/veilgate/auth/status").await.json()["registration_open"],
            false
        );
        assert_eq!(t.env.register("carol", PASSWORD).await.code(), 403);
        assert_eq!(
            t.env
                .user_put(
                    "/v1/veilgate/settings",
                    &t.member,
                    json!({"allow_registration": true})
                )
                .await
                .code(),
            403
        );
    });
}

#[test]
fn admin_actions_are_audited() {
    run(async {
        let t = UsersEnv::new().await;
        t.patch(&t.bob_id, json!({"monthly_budget_usd": 5}), None)
            .await;
        t.env
            .user_post("/v1/veilgate/keys", &t.admin, json!({"name": "team"}))
            .await;
        t.env
            .user_put(
                "/v1/veilgate/settings",
                &t.admin,
                json!({"allow_registration": false}),
            )
            .await;
        let events = t.audit_events().await;
        for event in [
            "account_created",
            "account_updated",
            "api_key_created",
            "settings_updated",
        ] {
            assert!(events.iter().any(|e| e == event), "{event} in {events:?}");
        }
        let verified = t
            .env
            .user_get("/v1/veilgate/audit/verify", &t.admin)
            .await
            .json();
        assert_eq!(verified["ok"], true);
    });
}
