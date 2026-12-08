mod common;

use axum::http::Method;
use base64::Engine;
use common::{Env, PASSWORD, run};
use serde_json::{Value, json};

fn png(extra: usize) -> String {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend(vec![0u8; extra]);
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn first_account_is_admin_and_locks_the_gateway() {
    run(async {
        let env = Env::new().await;
        assert_eq!(
            env.get("/v1/veilgate/auth/status").await.json(),
            json!({"accounts_enabled": true, "has_users": false, "registration_open": true, "sso": null})
        );
        assert_eq!(env.chat(None, json!({})).await.code(), 200);

        let first = env.register("alice", PASSWORD).await;
        assert_eq!(first.code(), 201);
        let body = first.json();
        assert!(body["token"].as_str().unwrap().starts_with("ugs_"));
        assert_eq!(body["user"]["username"], "alice");
        assert_eq!(body["user"]["is_admin"], true);
        assert!(body["user"].get("password_hash").is_none());

        assert_eq!(env.chat(None, json!({})).await.code(), 401);
        assert_eq!(
            env.chat(body["token"].as_str(), json!({})).await.code(),
            200
        );
        let second = env.register("bob", PASSWORD).await.json();
        assert_eq!(second["user"]["is_admin"], false);
    });
}

#[test]
fn login_logout_and_wrong_password() {
    run(async {
        let env = Env::new().await;
        env.token("alice").await;

        assert_eq!(env.login("alice", "wrong password").await.code(), 401);
        assert_eq!(env.login("nobody", PASSWORD).await.code(), 401);
        assert_eq!(env.login("ALICE", PASSWORD).await.code(), 200);

        let token = env.login("alice", PASSWORD).await.json()["token"]
            .as_str()
            .unwrap()
            .to_string();
        let me = env.user_get("/v1/veilgate/auth/me", &token).await;
        assert_eq!(me.code(), 200);
        assert_eq!(me.json()["username"], "alice");

        assert_eq!(
            env.user_post("/v1/veilgate/auth/logout", &token, json!({}))
                .await
                .code(),
            204
        );
        assert_eq!(
            env.user_get("/v1/veilgate/auth/me", &token).await.code(),
            401
        );
        assert_eq!(env.chat(Some(&token), json!({})).await.code(), 401);
    });
}

#[test]
fn usernames_are_unique_and_validated() {
    run(async {
        let env = Env::new().await;
        env.token("alice").await;
        assert_eq!(env.register("Alice", PASSWORD).await.code(), 409);
        assert_eq!(env.register("a", PASSWORD).await.code(), 422);
        assert_eq!(env.register("has space", PASSWORD).await.code(), 422);
        assert_eq!(env.register("carol", "short").await.code(), 422);
    });
}

#[test]
fn registration_can_be_closed_after_the_first_account() {
    run(async {
        let env = Env::with(|s| s.allow_registration = false).await;
        assert_eq!(
            env.get("/v1/veilgate/auth/status").await.json()["registration_open"],
            true
        );
        assert_eq!(env.register("alice", PASSWORD).await.code(), 201);
        assert_eq!(
            env.get("/v1/veilgate/auth/status").await.json()["registration_open"],
            false
        );
        assert_eq!(env.register("bob", PASSWORD).await.code(), 403);
    });
}

#[test]
fn members_see_only_their_own_usage() {
    run(async {
        let env = Env::new().await;
        let admin = env.token("alice").await;
        let member = env.token("bob").await;
        assert_eq!(env.chat(Some(&admin), json!({})).await.code(), 200);
        assert_eq!(env.chat(Some(&member), json!({})).await.code(), 200);
        assert_eq!(env.chat(Some(&member), json!({})).await.code(), 200);

        let completed = |token: String| {
            let env = &env;
            async move { env.user_get("/v1/veilgate/stats", &token).await.json()["completed"].clone() }
        };
        assert_eq!(completed(member.clone()).await, 2);
        assert_eq!(completed(admin.clone()).await, 3);

        let rows = env.user_get("/v1/veilgate/requests", &admin).await.json();
        let alice_id = rows["data"]
            .as_array()
            .unwrap()
            .iter()
            .rfind(|r| !r["user_id"].is_null())
            .unwrap()["id"]
            .clone();
        let other = env
            .user_post(
                "/v1/veilgate/feedback",
                &member,
                json!({"request_id": alice_id, "rating": 1}),
            )
            .await;
        assert_eq!(other.code(), 404);
    });
}

#[test]
fn only_admin_accounts_manage_api_keys() {
    run(async {
        let env = Env::new().await;
        let admin = env.token("alice").await;
        let member = env.token("bob").await;

        assert_eq!(env.user_get("/v1/veilgate/keys", &member).await.code(), 403);
        assert_eq!(env.get("/v1/veilgate/keys").await.code(), 403);
        let created = env
            .user_post("/v1/veilgate/keys", &admin, json!({"name": "team"}))
            .await;
        assert_eq!(created.code(), 201);
        assert_eq!(
            env.chat(created.json()["key"].as_str(), json!({}))
                .await
                .code(),
            200
        );
    });
}

#[test]
fn delete_account_needs_the_password_and_removes_its_data() {
    run(async {
        let env = Env::new().await;
        let admin = env.token("alice").await;
        let member = env.token("bob").await;
        assert_eq!(env.chat(Some(&member), json!({})).await.code(), 200);

        let wrong = env
            .as_user(
                Method::DELETE,
                "/v1/veilgate/auth/me",
                &member,
                Some(json!({"password": "nope"})),
            )
            .await;
        assert_eq!(wrong.code(), 403);
        let deleted = env
            .as_user(
                Method::DELETE,
                "/v1/veilgate/auth/me",
                &member,
                Some(json!({"password": PASSWORD})),
            )
            .await;
        assert_eq!(deleted.code(), 204);

        assert_eq!(env.chat(Some(&member), json!({})).await.code(), 401);
        assert_eq!(env.login("bob", PASSWORD).await.code(), 401);
        assert_eq!(
            env.user_get("/v1/veilgate/stats", &admin).await.json()["requests"],
            0
        );
        assert_eq!(env.register("bob", PASSWORD).await.code(), 201);
    });
}

#[test]
fn last_admin_leaving_promotes_the_oldest_member() {
    run(async {
        let env = Env::new().await;
        let admin = env.token("alice").await;
        env.token("bob").await;
        env.token("carol").await;

        env.as_user(
            Method::DELETE,
            "/v1/veilgate/auth/me",
            &admin,
            Some(json!({"password": PASSWORD})),
        )
        .await;

        assert_eq!(
            env.login("bob", PASSWORD).await.json()["user"]["is_admin"],
            true
        );
        assert_eq!(
            env.login("carol", PASSWORD).await.json()["user"]["is_admin"],
            false
        );
        assert_eq!(env.chat(None, json!({})).await.code(), 401);
    });
}

#[test]
fn sign_in_attempts_are_rate_limited() {
    run(async {
        let env = Env::new().await;
        env.token("alice").await;
        let mut codes = Vec::new();
        for _ in 0..12 {
            codes.push(env.login("alice", "wrong password").await.code());
        }
        assert_eq!(codes[..9], [401; 9]);
        assert_eq!(*codes.last().unwrap(), 429);
    });
}

#[test]
fn api_is_also_served_under_the_api_prefix() {
    run(async {
        let env = Env::new().await;
        for path in ["/api/health", "/health"] {
            assert_eq!(env.get(path).await.json(), json!({"status": "ok"}));
        }
    });
}

#[test]
fn avatar_can_be_set_and_removed() {
    run(async {
        let env = Env::new().await;
        let token = env.token("alice").await;
        let image = png(32);

        let saved = env
            .user_put(
                "/v1/veilgate/auth/me/avatar",
                &token,
                json!({"image": image}),
            )
            .await;
        assert_eq!(saved.code(), 200);
        assert_eq!(saved.json()["avatar"], image);
        assert_eq!(
            env.user_get("/v1/veilgate/auth/me", &token).await.json()["avatar"],
            image
        );
        assert_eq!(
            env.login("alice", PASSWORD).await.json()["user"]["avatar"],
            image
        );

        let removed = env
            .user_put(
                "/v1/veilgate/auth/me/avatar",
                &token,
                json!({"image": null}),
            )
            .await;
        assert_eq!(removed.json()["avatar"], Value::Null);
        let anonymous = env
            .send(
                Method::PUT,
                "/v1/veilgate/auth/me/avatar",
                &[],
                Some(json!({"image": image})),
            )
            .await;
        assert_eq!(anonymous.code(), 401);
    });
}

#[test]
fn avatar_rejects_anything_but_a_small_image() {
    let big: String = png(210_000).chars().take(299_000).collect();
    let images = [
        format!(
            "data:image/svg+xml;base64,{}",
            b64(b"<svg onload=alert(1)>")
        ),
        format!("data:image/png;base64,{}", b64(b"<html>not a png</html>")),
        "data:image/png;base64,***".to_string(),
        "https://example.com/me.png".to_string(),
        big,
    ];
    run(async move {
        let env = Env::new().await;
        let token = env.token("alice").await;
        for image in images {
            let response = env
                .user_put(
                    "/v1/veilgate/auth/me/avatar",
                    &token,
                    json!({"image": image}),
                )
                .await;
            assert_eq!(response.code(), 422, "{}", &image[..image.len().min(60)]);
        }
    });
}

#[test]
fn configuration_endpoints_need_sign_in() {
    run(async {
        let env = Env::new().await;
        let token = env.token("alice").await;
        for path in [
            "/v1/veilgate/config",
            "/v1/veilgate/providers",
            "/v1/models",
        ] {
            assert_eq!(env.get(path).await.code(), 401, "{path}");
            assert_eq!(env.user_get(path, &token).await.code(), 200, "{path}");
        }
    });
}
