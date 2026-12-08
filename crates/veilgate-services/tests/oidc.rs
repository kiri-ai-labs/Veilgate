use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use veilgate_services::oidc::{OidcClient, OidcSettings, username_from};
use veilgate_store::SecretBox;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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

struct Provider {
    server: MockServer,
    nonce: Arc<Mutex<String>>,
    extra: Arc<Mutex<Value>>,
    form: Arc<Mutex<HashMap<String, String>>>,
}

impl Provider {
    async fn start() -> Self {
        let server = MockServer::start().await;
        let issuer = server.uri();
        let (nonce, extra, form) = (
            Arc::new(Mutex::new(String::new())),
            Arc::new(Mutex::new(json!({}))),
            Arc::new(Mutex::new(HashMap::new())),
        );
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
            })))
            .mount(&server)
            .await;
        let (n, e, f, iss) = (nonce.clone(), extra.clone(), form.clone(), issuer.clone());
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(move |request: &Request| {
                let parsed: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                *f.lock().unwrap() = parsed.clone();
                if parsed.get("code").map(String::as_str) != Some("good-code") {
                    return ResponseTemplate::new(400)
                        .set_body_json(json!({"error": "invalid_grant"}));
                }
                let mut claims = json!({
                    "iss": iss, "aud": "veilgate", "nonce": *n.lock().unwrap(),
                    "exp": now() + 300.0, "sub": "123", "email": "dana@corp.example",
                });
                for (k, v) in e.lock().unwrap().as_object().unwrap() {
                    claims[k] = v.clone();
                }
                ResponseTemplate::new(200).set_body_json(json!({"id_token": jwt(&claims)}))
            })
            .mount(&server)
            .await;
        Self {
            server,
            nonce,
            extra,
            form,
        }
    }

    fn settings(&self) -> OidcSettings {
        OidcSettings::from_value(&json!({
            "enabled": true, "issuer": self.server.uri(), "client_id": "veilgate", "client_secret": "shh",
        }))
        .unwrap()
    }

    fn claims(&self, claims: Value) {
        *self.extra.lock().unwrap() = claims;
    }

    async fn begin(&self, client: &OidcClient, settings: &OidcSettings) -> String {
        let url = client
            .authorization_url(
                settings,
                "https://testserver/v1/veilgate/auth/oidc/callback",
                "browser-1",
                "",
            )
            .await
            .unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let query: HashMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["scope"], "openid email profile");
        *self.nonce.lock().unwrap() = query["nonce"].clone();
        query["state"].clone()
    }
}

#[tokio::test]
async fn a_sign_in_returns_the_identity_and_sends_pkce() {
    let provider = Provider::start().await;
    let client = OidcClient::new();
    let settings = provider.settings();
    let state = provider.begin(&client, &settings).await;
    assert_eq!(client.browser_for(&state), "browser-1");
    assert_eq!(
        client.take_redirect_uri(&state).as_deref(),
        Some("https://testserver/v1/veilgate/auth/oidc/callback")
    );
    let identity = client.finish(&settings, "good-code", &state).await.unwrap();
    assert_eq!(identity.subject, format!("{}|123", settings.issuer));
    assert_eq!(identity.email.as_deref(), Some("dana@corp.example"));
    assert_eq!(identity.name_hint, "dana");
    {
        let form = provider.form.lock().unwrap();
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["client_secret"], "shh");
        assert!(form["code_verifier"].len() >= 32);
    }
    let again = client
        .finish(&settings, "good-code", &state)
        .await
        .unwrap_err();
    assert!(again.0.contains("expired"));
}

#[tokio::test]
async fn sso_rejections() {
    let provider = Provider::start().await;
    let client = OidcClient::new();
    let mut settings = provider.settings();

    settings.allowed_domains = vec!["other.example".into()];
    let state = provider.begin(&client, &settings).await;
    let error = client
        .finish(&settings, "good-code", &state)
        .await
        .unwrap_err();
    assert!(error.0.contains("domain"), "{error}");
    settings.allowed_domains.clear();

    let state = provider.begin(&client, &settings).await;
    let error = client
        .finish(&settings, "bad-code", &state)
        .await
        .unwrap_err();
    assert!(
        error.0.contains("refused") && error.0.contains("invalid_grant"),
        "{error}"
    );

    for (claims, expected) in [
        (json!({"aud": "someone-else"}), "different application"),
        (json!({"nonce": "replayed"}), "does not belong"),
        (json!({"exp": now() - 3600.0}), "expired"),
        (json!({"iss": "https://evil.example"}), "different issuer"),
        (json!({"sub": ""}), "does not identify"),
    ] {
        provider.claims(claims);
        let state = provider.begin(&client, &settings).await;
        let error = client
            .finish(&settings, "good-code", &state)
            .await
            .unwrap_err();
        assert!(error.0.contains(expected), "{expected}: {error}");
    }
    provider.claims(json!({}));

    let stale = client
        .finish(&settings, "good-code", "made-up")
        .await
        .unwrap_err();
    assert!(stale.0.contains("expired"));
}

#[tokio::test]
async fn unverified_emails_are_ignored_and_discovery_is_checked() {
    let provider = Provider::start().await;
    let client = OidcClient::new();
    let settings = provider.settings();
    provider.claims(json!({"email_verified": false, "preferred_username": "dana.lee"}));
    let state = provider.begin(&client, &settings).await;
    let identity = client.finish(&settings, "good-code", &state).await.unwrap();
    assert_eq!(identity.email, None);
    assert_eq!(identity.name_hint, "dana.lee");

    let mut other = settings.clone();
    other.issuer = format!("{}/x", settings.issuer);
    let error = client.discover(&other.issuer, true).await.unwrap_err();
    assert!(
        error.0.contains("Cannot read the provider's configuration"),
        "{error}"
    );
}

#[tokio::test]
async fn link_tickets_and_results_are_single_use_and_owner_bound() {
    let client = OidcClient::new();
    let ticket = client.issue_link_ticket("user-1");
    assert_eq!(
        client.redeem_link_ticket(&ticket).as_deref(),
        Some("user-1")
    );
    assert_eq!(client.redeem_link_ticket(&ticket), None);

    let identity = veilgate_services::oidc::Identity {
        subject: "i|1".into(),
        email: None,
        name_hint: "x".into(),
    };
    let code = client.store_link_result("user-1", identity.clone());
    assert_eq!(client.redeem_link_result(&code, "user-2"), None);
    assert_eq!(client.redeem_link_result(&code, "user-1"), Some(identity));
    assert_eq!(client.redeem_link_result(&code, "user-1"), None);
}

#[test]
fn username_from_cases() {
    for (hint, expected) in [
        ("dana.lee@corp.example", "dana.lee".to_string()),
        ("Dana Lee", "Dana-Lee".into()),
        ("李小明", "user".into()),
        ("ab", "user-ab".into()),
        (&"x".repeat(40), "x".repeat(28)),
    ] {
        assert_eq!(username_from(hint), expected, "{hint}");
    }
}

#[test]
fn settings_validation_and_secret_handling() {
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let settings = OidcSettings::from_value(&json!({
        "enabled": true, "issuer": " https://id.example.com/ ", "client_id": "veilgate",
        "client_secret": "shh", "allowed_domains": ["@Corp.Example", " ", "b.example"],
    }))
    .unwrap();
    assert_eq!(settings.issuer, "https://id.example.com");
    assert_eq!(settings.allowed_domains, ["corp.example", "b.example"]);
    assert!(settings.ready() && settings.provider() == "oidc");
    assert!(OidcSettings::from_value(&json!({"issuer": "ftp://x"})).is_err());
    assert!(OidcSettings::from_value(&json!({"client_id": "x".repeat(301)})).is_err());

    let sealed = settings.sealed(&sealer);
    assert!(!sealed.to_string().contains("shh"));
    assert_eq!(OidcSettings::unsealed(&sealed, &sealer).unwrap(), settings);
    let view = settings.public_view();
    assert_eq!(view["client_secret"], "");
    assert_eq!(view["client_secret_set"], true);

    let google =
        OidcSettings::from_value(&json!({"issuer": "https://accounts.google.com/"})).unwrap();
    assert_eq!(google.provider(), "google");
}
