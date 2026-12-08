use std::net::SocketAddr;

use serde_json::Value;
use veilgate_api::AppState;
use veilgate_config::settings::Settings;
use wiremock::MockServer;

pub struct Stack {
    pub base: String,
    pub local: MockServer,
    pub cloud: MockServer,
    pub http: reqwest::Client,
    _dir: tempfile::TempDir,
}

impl Stack {
    pub async fn start() -> Self {
        Self::with(&[]).await
    }

    pub async fn with(extra: &[(&str, &str)]) -> Self {
        let local = MockServer::start().await;
        let cloud = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let mut raw: std::collections::HashMap<String, String> = [
            ("LOCAL_BASE_URL", format!("{}/v1", local.uri())),
            ("LOCAL_MODEL", "qwen".into()),
            ("CLOUD_BASE_URL", format!("{}/v1", cloud.uri())),
            ("CLOUD_API_KEY", "cloud-secret".into()),
            ("CLOUD_MODEL", "pro".into()),
            ("ANALYSIS_MODE", "llm".into()),
            ("MAX_RETRIES", "0".into()),
            (
                "USAGE_DB_PATH",
                dir.path().join("veilgate.db").to_string_lossy().into(),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        for (k, v) in extra {
            raw.insert((*k).into(), (*v).into());
        }
        let settings = Settings::from_map(&raw).unwrap();
        let state = AppState::new(settings).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = veilgate_api::app(state).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            local,
            cloud,
            http: reqwest::Client::new(),
            _dir: dir,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub async fn chat(&self, key: Option<&str>, body: Value) -> reqwest::Response {
        let mut request = self.http.post(self.url("/v1/chat/completions")).json(&body);
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        request.send().await.unwrap()
    }
}

pub fn user(text: &str) -> Value {
    serde_json::json!({
        "model": "veilgate-auto",
        "messages": [{"role": "user", "content": text}],
    })
}
