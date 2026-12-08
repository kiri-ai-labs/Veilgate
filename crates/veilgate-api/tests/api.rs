mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::Method;
use common::{Env, FakeAnalyzer, FakeProvider, Options, analysis, make_service, run};
use serde_json::{Map, Value, json};
use veilgate_api::error::http_error_for;
use veilgate_core::error::GatewayError;
use veilgate_core::model::{Complexity, Locality};
use veilgate_providers::{
    ChatCompletion, ChatRequest as ProviderRequest, ChunkStream, Provider, ProviderError,
};

#[test]
fn health_returns_ok() {
    run(async {
        let env = Env::new().await;
        let reply = env.get("/health").await;
        assert_eq!(reply.code(), 200);
        assert_eq!(reply.json(), json!({"status": "ok"}));
    });
}

#[test]
fn api_access_requires_key_and_applies_per_ip_rate_limit() {
    run(async {
        let env = Env::with(|s| {
            s.gateway_api_key = "secret".into();
            s.rate_limit_requests = 1;
            s.local_model = "configured".into();
        })
        .await;
        let body = json!({"messages": [{"role": "user", "content": "hi"}]});

        assert_eq!(
            env.post("/v1/veilgate/chat", body.clone()).await.code(),
            401
        );
        let headers = [("x-api-key", "secret")];
        let first = env
            .send(
                Method::POST,
                "/v1/veilgate/chat",
                &headers,
                Some(body.clone()),
            )
            .await;
        assert_eq!(first.code(), 200);
        let second = env
            .send(Method::POST, "/v1/veilgate/chat", &headers, Some(body))
            .await;
        assert_eq!(second.code(), 429);
    });
}

#[test]
fn chat_handler_returns_gateway_response() {
    run(async {
        let env = Env::new().await;
        let reply = env
            .post(
                "/v1/veilgate/chat",
                json!({"messages": [{"role": "user", "content": "hi"}]}),
            )
            .await;
        assert_eq!(reply.code(), 200);
        let body = reply.json();
        assert_eq!(body["content"], "hello");
        assert!(body["routing"]["reason"].is_string());
    });
}

#[test]
fn chat_handler_maps_errors_to_http() {
    for (error, status, detail) in [
        (
            GatewayError::Configuration("model not configured".into()),
            503,
            "model not configured",
        ),
        (
            GatewayError::Unexpected("provider offline".into()),
            502,
            "Model provider request failed",
        ),
    ] {
        assert_eq!(http_error_for(&error), (status, detail.to_string()));
    }
}

#[test]
fn a_provider_failure_reaches_the_client_as_a_502_without_its_message() {
    run(async {
        let cloud = FakeProvider::new();
        *cloud.error.lock().unwrap() = Some(ProviderError::Status {
            status: 500,
            message: "secret upstream detail".into(),
            body: None,
        });
        let env = Env::build(
            Options {
                cloud: Some(cloud),
                local: Some(FakeProvider::new()),
                ..Options::default()
            },
            |_| {},
        )
        .await;
        let reply = env.chat(None, json!({"provider_selection": "cloud"})).await;
        assert!(
            reply.code() == 502 || reply.code() == 503,
            "{}",
            reply.text()
        );
        assert!(!reply.text().contains("secret upstream detail"));
    });
}

#[test]
fn ready_explains_an_invalid_configuration() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("routing.yaml");
        std::fs::write(&path, "providers: [: not yaml").unwrap();
        let settings = veilgate_config::settings::Settings {
            routing_config: path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let state = veilgate_api::AppState::with_parts(settings, None, None).unwrap();
        let app = veilgate_api::app(state);
        let env = Env {
            app,
            ..Env::new().await
        };
        let reply = env.get("/ready").await;
        assert_eq!(reply.code(), 503);
        assert_eq!(reply.json()["status"], "not_ready");
        assert!(
            reply.json()["reason"]
                .as_str()
                .unwrap()
                .contains("configuration")
        );
    });
}

struct Down {
    calls: Mutex<usize>,
    fail: bool,
}

#[async_trait]
impl Provider for Down {
    fn name(&self) -> &str {
        "down"
    }
    fn locality(&self) -> Locality {
        Locality::Local
    }
    async fn complete(&self, _r: ProviderRequest) -> Result<ChatCompletion, ProviderError> {
        Err(ProviderError::Connection("down".into()))
    }
    async fn stream(&self, _r: ProviderRequest) -> Result<ChunkStream, ProviderError> {
        Err(ProviderError::Connection("down".into()))
    }
    async fn embed(
        &self,
        _m: &str,
        _i: Value,
        _o: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({}))
    }
    async fn health_check(&self) -> Result<(), ProviderError> {
        *self.calls.lock().unwrap() += 1;
        if self.fail {
            Err(ProviderError::Connection("connection refused".into()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn ready_names_the_unreachable_provider() {
    run(async {
        let down = Arc::new(Down {
            calls: Mutex::new(0),
            fail: true,
        });
        let env = Env::build(
            Options {
                local_dyn: Some(down),
                ..Options::default()
            },
            |_| {},
        )
        .await;
        let reply = env.get("/ready").await;
        assert_eq!(reply.code(), 503);
        assert_eq!(
            reply.json()["reason"],
            "Provider 'local' is not reachable; see the server logs"
        );
    });
}

#[test]
fn ready_reuses_a_recent_provider_check() {
    run(async {
        let counting = Arc::new(Down {
            calls: Mutex::new(0),
            fail: false,
        });
        let rig = make_service(Options {
            local_dyn: Some(counting.clone()),
            cloud_api_key: "",
            analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
            ..Options::default()
        })
        .await;
        for _ in 0..3 {
            assert_eq!(rig.service.readiness_problem().await, None);
        }
        assert_eq!(*counting.calls.lock().unwrap(), 1);
    });
}

#[test]
fn responses_carry_security_headers() {
    run(async {
        let env = Env::new().await;
        let reply = env.get("/health").await;
        assert!(
            reply
                .header("content-security-policy")
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("x-frame-options"), Some("DENY"));
    });
}

#[test]
fn the_api_prefix_serves_the_same_routes() {
    run(async {
        let env = Env::new().await;
        assert_eq!(env.get("/api/health").await.json(), json!({"status": "ok"}));
    });
}
