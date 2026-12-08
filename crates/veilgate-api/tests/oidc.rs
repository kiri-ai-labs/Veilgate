mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::http::Method;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{Env, PASSWORD, Reply, run};
use serde_json::{Value, json};
use veilgate_services::oidc::OidcSettings;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const BROWSER: &str = "browser-value-1234567890";
const CALLBACK: &str = "https://testserver/v1/veilgate/auth/oidc/callback";

fn jwt(claims: &Value) -> String {
    let encode = |part: &Value| URL_SAFE_NO_PAD.encode(part.to_string());
    format!(
        "{}.{}.signature",
        encode(&json!({"alg": "RS256"})),
        encode(claims)
    )
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_of(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn fragment_of(url: &str) -> HashMap<String, String> {
    let fragment = url::Url::parse(url)
        .unwrap()
        .fragment()
        .unwrap_or_default()
        .to_string();
    url::form_urlencoded::parse(fragment.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn location(reply: &Reply) -> String {
    reply.header("location").unwrap().to_string()
}

struct Provider {
    server: MockServer,
    nonce: Arc<Mutex<String>>,
    person: Arc<Mutex<Value>>,
    claims: Arc<Mutex<Value>>,
    form: Arc<Mutex<HashMap<String, String>>>,
}

impl Provider {
    async fn start() -> Self {
        let server = MockServer::start().await;
        let issuer = server.uri();
        let nonce = Arc::new(Mutex::new(String::new()));
        let person = Arc::new(Mutex::new(
            json!({"sub": "123", "email": "dana@corp.example"}),
        ));
        let claims = Arc::new(Mutex::new(json!({})));
        let form = Arc::new(Mutex::new(HashMap::new()));
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
            })))
            .mount(&server)
            .await;
        let (n, p, c, f, iss) = (
            nonce.clone(),
            person.clone(),
            claims.clone(),
            form.clone(),
            issuer,
        );
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(move |request: &Request| {
                let parsed: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                *f.lock().unwrap() = parsed.clone();
                if parsed.get("code").map(String::as_str) != Some("good-code") {
                    return ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"}));
                }
                let mut all = json!({
                    "iss": iss, "aud": "veilgate", "nonce": *n.lock().unwrap(), "exp": now() + 300.0,
                });
                for source in [p.lock().unwrap().clone(), c.lock().unwrap().clone()] {
                    for (k, v) in source.as_object().unwrap() {
                        all[k] = v.clone();
                    }
                }
                ResponseTemplate::new(200).set_body_json(json!({"id_token": jwt(&all)}))
            })
            .mount(&server)
            .await;
        Self {
            server,
            nonce,
            person,
            claims,
            form,
        }
    }

    fn netloc(&self) -> String {
        let url = url::Url::parse(&self.server.uri()).unwrap();
        format!("{}:{}", url.host_str().unwrap(), url.port().unwrap())
    }
}

struct SsoEnv {
    env: Env,
    provider: Provider,
}

impl SsoEnv {
    async fn new() -> Self {
        Self {
            env: Env::new().await,
            provider: Provider::start().await,
        }
    }

    async fn configure(&self, admin: &str, extra: Value) -> Reply {
        let mut body = json!({
            "enabled": true, "issuer": self.provider.server.uri(),
            "client_id": "veilgate", "client_secret": "shh",
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        self.env.user_put("/v1/veilgate/sso", admin, body).await
    }

    async fn start(&self, extra: &str, prefix: &str) -> Reply {
        let path = format!("{prefix}/v1/veilgate/auth/oidc/start?{extra}");
        self.env.get(&path).await
    }

    async fn callback(&self, code: &str, state: &str, prefix: &str) -> Reply {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", code)
            .append_pair("state", state)
            .finish();
        self.env
            .get(&format!("{prefix}/v1/veilgate/auth/oidc/callback?{query}"))
            .await
    }

    async fn sign_in(&self, code: &str) -> String {
        let start = self.start(&format!("browser={BROWSER}"), "").await;
        assert_eq!(start.code(), 302);
        let target = location(&start);
        let parsed = url::Url::parse(&target).unwrap();
        let netloc = format!(
            "{}:{}",
            parsed.host_str().unwrap_or_default(),
            parsed.port().unwrap_or(0)
        );
        if netloc != self.provider.netloc() {
            return parsed.fragment().unwrap_or_default().to_string();
        }
        let query = query_of(&target);
        *self.provider.nonce.lock().unwrap() = query["nonce"].clone();
        let done = self.callback(code, &query["state"], "").await;
        assert_eq!(done.code(), 302);
        let fragment = url::Url::parse(&location(&done))
            .unwrap()
            .fragment()
            .unwrap_or_default()
            .to_string();
        let result: HashMap<String, String> = url::form_urlencoded::parse(fragment.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let Some(sso) = result.get("sso") else {
            return fragment;
        };
        assert_eq!(result["browser"], BROWSER);
        format!("sso={sso}")
    }

    async fn token(&self) -> String {
        self.sign_in("good-code")
            .await
            .strip_prefix("sso=")
            .unwrap()
            .to_string()
    }

    async fn me(&self, token: &str) -> Value {
        self.env
            .user_get("/v1/veilgate/auth/me", token)
            .await
            .json()
    }
}

#[test]
fn sso_creates_an_account_and_signs_it_in() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        assert_eq!(
            env.env.get("/v1/veilgate/auth/status").await.json()["sso"],
            Value::Null
        );

        let saved = env
            .configure(&admin, json!({"button_label": "Sign in with Corp"}))
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        assert_eq!(saved.json()["client_secret"], "");
        assert_eq!(saved.json()["client_secret_set"], true);
        assert_eq!(saved.json()["callback_url"], CALLBACK);
        let stored = env.env.store.load_setting("oidc").await.unwrap().unwrap();
        assert!(!stored.to_string().contains("shh"));
        assert_eq!(
            env.env.get("/v1/veilgate/auth/status").await.json()["sso"],
            json!({"label": "Sign in with Corp", "provider": "oidc"})
        );

        let start = env.start(&format!("browser={BROWSER}"), "").await;
        let query = query_of(&location(&start));
        assert_eq!(query["redirect_uri"], CALLBACK);
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["scope"], "openid email profile");

        let fragment = env.sign_in("good-code").await;
        assert!(fragment.starts_with("sso=ugs_"));
        let token = fragment.strip_prefix("sso=").unwrap().to_string();
        let form = env.provider.form.lock().unwrap().clone();
        assert_eq!(form["client_secret"], "shh");
        assert!(!form["code_verifier"].is_empty());
        let me = env.me(&token).await;
        assert_eq!(me["username"], "dana");
        assert_eq!(me["sso"], true);
        assert_eq!(me["has_password"], false);
        assert_eq!(me["is_admin"], false);
        assert_eq!(me["email"], "dana@corp.example");

        let again = env.token().await;
        assert_eq!(env.me(&again).await["id"], me["id"]);
        assert!([401, 422].contains(&env.env.login("dana", "!").await.code()));
    });
}

#[test]
fn sso_username_collisions_get_a_suffix() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("dana").await;
        env.configure(&admin, json!({})).await;
        let token = env.token().await;
        assert_eq!(env.me(&token).await["username"], "dana-2");
    });
}

#[test]
fn sso_rejections() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(
            &admin,
            json!({"allowed_domains": ["@Other.example"], "auto_create": true}),
        )
        .await;
        let first = env.sign_in("good-code").await;
        assert!(first.contains("sso_error="), "{first}");
        assert!(unquote(&env.sign_in("good-code").await).contains("domain"));

        env.configure(&admin, json!({"allowed_domains": []})).await;
        let bad = unquote(&env.sign_in("bad-code").await);
        assert!(bad.contains("expired") || bad.contains("refused"), "{bad}");

        *env.provider.claims.lock().unwrap() = json!({"aud": "someone-else"});
        assert!(unquote(&env.sign_in("good-code").await).contains("different application"));
        *env.provider.claims.lock().unwrap() = json!({"nonce": "replayed"});
        assert!(unquote(&env.sign_in("good-code").await).contains("does not belong"));
        *env.provider.claims.lock().unwrap() = json!({"exp": now() - 3600.0});
        assert!(unquote(&env.sign_in("good-code").await).contains("expired"));
        *env.provider.claims.lock().unwrap() = json!({});

        let stale = env.callback("good-code", "made-up", "").await;
        assert!(unquote(&location(&stale)).contains("expired"));

        env.configure(&admin, json!({"auto_create": false})).await;
        assert!(unquote(&env.sign_in("good-code").await).contains("No account"));
    });
}

#[test]
fn disabled_sso_account_cannot_sign_in() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({})).await;
        let token = env.token().await;
        let user_id = env.me(&token).await["id"].as_str().unwrap().to_string();
        let patched = env
            .env
            .as_user(
                Method::PATCH,
                &format!("/v1/veilgate/users/{user_id}"),
                &admin,
                Some(json!({"disabled": true})),
            )
            .await;
        assert_eq!(patched.code(), 200);
        assert!(unquote(&env.sign_in("good-code").await).contains("disabled"));
    });
}

#[test]
fn sso_settings_validation_and_secret_handling() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        let member = env.env.token("bob").await;
        assert_eq!(
            env.env.user_get("/v1/veilgate/sso", &member).await.code(),
            403
        );
        assert_eq!(
            env.env
                .user_put("/v1/veilgate/sso", &admin, json!({"enabled": true}))
                .await
                .code(),
            422
        );
        assert_eq!(
            env.configure(&admin, json!({"issuer": "not a url"}))
                .await
                .code(),
            422
        );

        env.configure(&admin, json!({})).await;
        env.env
            .user_put("/v1/veilgate/sso", &admin, json!({"button_label": "Corp"}))
            .await;
        let view = env.env.user_get("/v1/veilgate/sso", &admin).await.json();
        assert_eq!(view["client_secret_set"], true);
        assert_eq!(view["button_label"], "Corp");
        env.env
            .user_put(
                "/v1/veilgate/sso",
                &admin,
                json!({"clear_client_secret": true}),
            )
            .await;
        assert_eq!(
            env.env.user_get("/v1/veilgate/sso", &admin).await.json()["client_secret_set"],
            false
        );

        let test = env
            .env
            .user_post("/v1/veilgate/sso/test", &admin, json!({}))
            .await
            .json();
        assert_eq!(test["ok"], true, "{test}");
        let bad = env
            .env
            .user_post(
                "/v1/veilgate/sso/test",
                &admin,
                json!({"issuer": "https://elsewhere.example"}),
            )
            .await
            .json();
        assert_eq!(bad["ok"], false);
    });
}

#[test]
fn callback_url_keeps_the_api_prefix() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        let view = env
            .env
            .user_get("/api/v1/veilgate/sso", &admin)
            .await
            .json();
        assert_eq!(
            view["callback_url"],
            "https://testserver/api/v1/veilgate/auth/oidc/callback"
        );
        env.configure(&admin, json!({})).await;
        let start = env.start(&format!("browser={BROWSER}"), "/api").await;
        let query = query_of(&location(&start));
        *env.provider.nonce.lock().unwrap() = query["nonce"].clone();
        let done = env.callback("good-code", &query["state"], "/api").await;
        assert!(
            location(&done).starts_with("https://testserver/#sso=ugs_"),
            "{}",
            location(&done)
        );
    });
}

#[test]
fn sso_account_password_and_deletion() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({})).await;
        let token = env.token().await;
        let set = env
            .env
            .user_put(
                "/v1/veilgate/auth/me/password",
                &token,
                json!({"new_password": PASSWORD}),
            )
            .await;
        assert_eq!(set.code(), 204);
        assert_eq!(env.env.login("dana", PASSWORD).await.code(), 200);

        let token = env.token().await;
        let wrong = env
            .env
            .as_user(
                Method::DELETE,
                "/v1/veilgate/auth/me",
                &token,
                Some(json!({"password": "nope"})),
            )
            .await;
        assert_eq!(wrong.code(), 403);

        *env.provider.person.lock().unwrap() = json!({"sub": "456", "preferred_username": "erin"});
        let erin = env.token().await;
        let nope = env
            .env
            .as_user(
                Method::DELETE,
                "/v1/veilgate/auth/me",
                &erin,
                Some(json!({"username": "nope"})),
            )
            .await;
        assert_eq!(nope.code(), 403);
        let ok = env
            .env
            .as_user(
                Method::DELETE,
                "/v1/veilgate/auth/me",
                &erin,
                Some(json!({"username": "ERIN"})),
            )
            .await;
        assert_eq!(ok.code(), 204);
    });
}

#[test]
fn first_account_can_come_from_sso() {
    run(async {
        let env = SsoEnv::new().await;
        let settings = OidcSettings::from_value(&json!({
            "enabled": true, "issuer": env.provider.server.uri(), "client_id": "veilgate",
        }))
        .unwrap();
        env.env
            .store
            .save_setting("oidc", &settings.sealed(&env.env.state.secret_box))
            .await
            .unwrap();
        let token = env.token().await;
        assert_eq!(env.me(&token).await["is_admin"], true);
    });
}

#[test]
fn callback_url_uses_https_behind_a_proxy() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        let bearer = format!("Bearer {admin}");
        let callback = |headers: Vec<(&'static str, String)>| {
            let (env, bearer) = (&env, bearer.clone());
            async move {
                let mut all: Vec<(&str, &str)> = vec![("authorization", bearer.as_str())];
                for (k, v) in &headers {
                    all.push((k, v));
                }
                env.env
                    .send(Method::GET, "/api/v1/veilgate/sso", &all, None)
                    .await
                    .json()["callback_url"]
                    .as_str()
                    .unwrap()
                    .to_string()
            }
        };
        let path = "/api/v1/veilgate/auth/oidc/callback";
        assert_eq!(
            callback(vec![("host", "veilgate.example.com".into())]).await,
            format!("https://veilgate.example.com{path}")
        );
        assert_eq!(
            callback(vec![
                ("host", "veilgate.example.com".into()),
                ("x-forwarded-proto", "https".into())
            ])
            .await,
            format!("https://veilgate.example.com{path}")
        );
        assert_eq!(
            callback(vec![("host", "localhost:7126".into())]).await,
            format!("http://localhost:7126{path}")
        );
        assert_eq!(
            callback(vec![("host", "192.168.1.20:7126".into())]).await,
            format!("http://192.168.1.20:7126{path}")
        );
        assert_eq!(
            callback(vec![
                ("host", "localhost:7126".into()),
                ("x-forwarded-proto", "https".into())
            ])
            .await,
            format!("https://localhost:7126{path}")
        );
    });
}

#[test]
fn sign_on_must_start_from_the_dashboard() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({})).await;
        let start = env.start("", "").await;
        assert!(
            location(&start).contains("sso_error="),
            "{}",
            location(&start)
        );
    });
}

async fn link(env: &SsoEnv, token: &str) -> Reply {
    let ticket = env
        .env
        .user_post("/v1/veilgate/auth/oidc/link", token, json!({}))
        .await;
    assert_eq!(ticket.code(), 200, "{}", ticket.text());
    let ticket = ticket.json()["ticket"].as_str().unwrap().to_string();
    let start = env
        .start(&format!("browser={BROWSER}&link={ticket}"), "")
        .await;
    let query = query_of(&location(&start));
    *env.provider.nonce.lock().unwrap() = query["nonce"].clone();
    let done = env.callback("good-code", &query["state"], "").await;
    let result = fragment_of(&location(&done));
    assert_eq!(result["browser"], BROWSER);
    assert!(!result.contains_key("sso"));
    env.env
        .user_post(
            "/v1/veilgate/auth/oidc/link/complete",
            token,
            json!({"code": result["sso_link"]}),
        )
        .await
}

#[test]
fn link_sso_to_an_existing_account() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({"auto_create": false})).await;
        let linked = link(&env, &admin).await;
        assert_eq!(linked.code(), 200, "{}", linked.text());
        assert_eq!(linked.json()["sso"], true);
        assert_eq!(linked.json()["has_password"], true);

        let token = env.token().await;
        let me = env.me(&token).await;
        assert_eq!(me["username"], "alice");
        assert_eq!(me["is_admin"], true);

        let unlinked = env
            .env
            .user_delete("/v1/veilgate/auth/me/sso", &admin)
            .await;
        assert_eq!(unlinked.code(), 200);
        assert_eq!(unlinked.json()["sso"], false);
        assert!(unquote(&env.sign_in("good-code").await).contains("No account"));
    });
}

#[test]
fn link_refuses_an_identity_used_by_another_account() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({})).await;
        env.sign_in("good-code").await;
        let taken = link(&env, &admin).await;
        assert_eq!(taken.code(), 409);
        assert!(taken.json()["detail"].as_str().unwrap().contains("'dana'"));
    });
}

#[test]
fn link_result_only_works_for_the_account_that_started_it() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        let bob = env.env.token("bob").await;
        env.configure(&admin, json!({})).await;
        let ticket = env
            .env
            .user_post("/v1/veilgate/auth/oidc/link", &bob, json!({}))
            .await
            .json()["ticket"]
            .as_str()
            .unwrap()
            .to_string();
        let start = env
            .start(&format!("browser={BROWSER}&link={ticket}"), "")
            .await;
        let query = query_of(&location(&start));
        *env.provider.nonce.lock().unwrap() = query["nonce"].clone();
        let done = env.callback("good-code", &query["state"], "").await;
        let code = fragment_of(&location(&done))["sso_link"].clone();
        let stolen = env
            .env
            .user_post(
                "/v1/veilgate/auth/oidc/link/complete",
                &admin,
                json!({"code": code}),
            )
            .await;
        assert_eq!(stolen.code(), 400);
        let reused = env
            .start(&format!("browser={BROWSER}&link={ticket}"), "")
            .await;
        assert!(unquote(&location(&reused)).contains("expired"));
    });
}

#[test]
fn password_less_accounts_cannot_unlink() {
    run(async {
        let env = SsoEnv::new().await;
        let admin = env.env.token("alice").await;
        env.configure(&admin, json!({})).await;
        let token = env.token().await;
        let refused = env
            .env
            .user_delete("/v1/veilgate/auth/me/sso", &token)
            .await;
        assert_eq!(refused.code(), 409);
    });
}
