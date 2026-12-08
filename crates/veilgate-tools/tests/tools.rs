use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect};
use axum::routing::get;
use serde_json::{Value, json};
use veilgate_store::SecretBox;
use veilgate_store::repo::tools::ToolItem;
use veilgate_tools::builtin::calculate;
use veilgate_tools::netguard::{check_url, host_is_allowed, is_public, parse_allowed};
use veilgate_tools::{ToolSettings, build_toolset};

fn settings(allowed: &[&str]) -> ToolSettings {
    ToolSettings {
        enabled: true,
        allowed_hosts: allowed.iter().map(|s| s.to_string()).collect(),
        timeout: Duration::from_secs(5),
        max_result_chars: 6000,
        items_per_user: 20,
    }
}

#[test]
fn the_calculator_does_arithmetic_and_nothing_else() {
    assert_eq!(calculate("2 + 3 * 4").unwrap(), "14");
    assert_eq!(calculate("sqrt(16) + 2 ** 3").unwrap(), "12.0");
    for bad in [
        "__import__('os').system('id')",
        "open('x')",
        "1; 2",
        "9 ** 99999",
    ] {
        assert!(calculate(bad).is_err(), "{bad} must be refused");
    }
}

#[tokio::test]
async fn tools_cannot_reach_private_addresses() {
    let none = settings(&[]);
    for url in [
        "http://127.0.0.1/",
        "http://10.1.2.3:8080/x",
        "http://192.168.0.5/",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]/",
        "http://[::ffff:127.0.0.1]/",
        "http://0.0.0.0/",
        "file:///etc/passwd",
        "ftp://example.com/",
        "http://user:pass@93.184.216.34/",
    ] {
        assert!(
            check_url(url, &none).await.is_err(),
            "{url} must be blocked"
        );
    }
    check_url("http://93.184.216.34/", &none).await.unwrap();
}

#[tokio::test]
async fn the_administrator_can_allow_a_private_host() {
    let local = settings(&["127.0.0.1", "localhost"]);
    check_url("http://127.0.0.1:9/", &local).await.unwrap();
    assert!(host_is_allowed("localhost", &local.allowed_hosts));
    assert!(!host_is_allowed("evil.example.com", &local.allowed_hosts));
    assert!(host_is_allowed(
        "api.corp.example.com",
        &["*.corp.example.com".to_string()]
    ));
    assert_eq!(
        parse_allowed(" 127.0.0.1 , LocalHost,,"),
        vec!["127.0.0.1", "localhost"]
    );
}

#[test]
fn is_public_matches_the_ip_corpus() {
    let corpus = include_str!("ip_corpus.txt");
    let mut checked = 0;
    for line in corpus.lines() {
        let (address, expected) = line.split_once(' ').unwrap();
        let ip: IpAddr = address.parse().unwrap();
        assert_eq!(is_public(ip), expected == "1", "{address}");
        checked += 1;
    }
    assert!(checked > 800);
}

type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

async fn spawn_web() -> (String, Seen) {
    let seen: Seen = Arc::default();
    async fn orders(
        State(seen): State<Seen>,
        path: Path<String>,
        request: Request,
    ) -> impl IntoResponse {
        let token = request
            .headers()
            .get("x-token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        seen.lock()
            .unwrap()
            .push((request.uri().to_string(), token));
        let _ = path;
        (
            [(header::CONTENT_TYPE, "text/plain")],
            "Contact: bob@example.com, order 42",
        )
    }
    async fn boom() -> impl IntoResponse {
        (StatusCode::INTERNAL_SERVER_ERROR, "x".repeat(900))
    }
    async fn hop(Path(n): Path<u32>) -> Redirect {
        Redirect::temporary(&format!("/hop/{}", n + 1))
    }
    async fn to_private() -> Redirect {
        Redirect::temporary("http://10.1.2.3/secret")
    }
    async fn echo(headers: HeaderMap, body: String) -> String {
        format!(
            "{}|{}",
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(""),
            body
        )
    }
    async fn long() -> String {
        "y".repeat(50_000)
    }
    let app = Router::new()
        .route("/orders/{id}", get(orders))
        .route("/boom", get(boom))
        .route("/hop/{n}", get(hop))
        .route("/to-private", get(to_private))
        .route("/echo", axum::routing::post(echo))
        .route("/long", get(long))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), seen)
}

fn http_item(name: &str, config: Value) -> ToolItem {
    ToolItem {
        id: format!("id-{name}"),
        owner_id: Some("u".into()),
        kind: "http".into(),
        name: name.into(),
        config,
        created_at: 0.0,
        updated_at: 0.0,
    }
}

fn toolset_for(
    items: &[ToolItem],
    names: &[&str],
    settings: ToolSettings,
    sealer: &SecretBox,
) -> (veilgate_tools::Toolset, Vec<String>) {
    let names: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    build_toolset(&names, items, sealer, &Arc::new(settings), 6, None)
}

#[tokio::test]
async fn an_http_tool_fills_placeholders_sends_headers_and_the_rest_as_query() {
    let (web, seen) = spawn_web().await;
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let item = http_item(
        "lookup",
        json!({
            "method": "GET",
            "url": format!("{web}/orders/{{order_id}}"),
            "description": "Look up an order",
            "parameters": {"type": "object", "properties": {"order_id": {"type": "string"}}},
            "headers": {"X-Token": sealer.seal("s3cret")},
        }),
    );
    let (toolset, missing) = toolset_for(&[item], &["lookup"], settings(&["127.0.0.1"]), &sealer);
    assert!(missing.is_empty());
    let outcome = toolset
        .call("lookup", r#"{"order_id": "A 1", "verbose": "yes"}"#)
        .await;
    assert!(outcome.ok, "{}", outcome.text);
    assert_eq!(outcome.text, "Contact: bob@example.com, order 42");
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0, "/orders/A%201?verbose=yes");
    assert_eq!(seen[0].1.as_deref(), Some("s3cret"));
}

#[tokio::test]
async fn http_tools_post_json_follow_redirects_and_report_errors() {
    let (web, _) = spawn_web().await;
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let items = [
        http_item(
            "post",
            json!({"method": "POST", "url": format!("{web}/echo")}),
        ),
        http_item(
            "boom",
            json!({"method": "GET", "url": format!("{web}/boom")}),
        ),
        http_item(
            "loop",
            json!({"method": "GET", "url": format!("{web}/hop/0")}),
        ),
        http_item(
            "escape",
            json!({"method": "GET", "url": format!("{web}/to-private")}),
        ),
        http_item(
            "big",
            json!({"method": "GET", "url": format!("{web}/long")}),
        ),
    ];
    let (toolset, _) = toolset_for(
        &items,
        &["post", "boom", "loop", "escape", "big"],
        settings(&["127.0.0.1"]),
        &sealer,
    );

    let posted = toolset.call("post", r#"{"a": 1, "b": "x"}"#).await;
    assert!(posted.ok, "{}", posted.text);
    assert!(posted.text.starts_with("application/json"));
    assert!(
        posted.text.ends_with(r#"{"a":1,"b":"x"}"#),
        "{}",
        posted.text
    );

    let failed = toolset.call("boom", "{}").await;
    assert!(!failed.ok);
    assert!(failed.text.starts_with("The tool failed: HTTP 500: xxx"));
    assert_eq!(failed.text.matches('x').count(), 500);

    let looped = toolset.call("loop", "{}").await;
    assert_eq!(looped.text, "The tool failed: Too many redirects");

    let escaped = toolset.call("escape", "{}").await;
    assert!(!escaped.ok);
    assert!(escaped.text.starts_with("Blocked: "), "{}", escaped.text);

    let big = toolset.call("big", "{}").await;
    assert!(big.ok);
    assert!(big.text.ends_with("\n… (shortened)"));
    assert_eq!(
        big.text.chars().count(),
        6000 + "\n… (shortened)".chars().count()
    );
}

#[tokio::test]
async fn a_private_host_is_blocked_unless_allowed_even_by_name() {
    let (web, _) = spawn_web().await;
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let port = web.rsplit(':').next().unwrap();
    let item = http_item(
        "t",
        json!({"method": "GET", "url": format!("http://localhost:{port}/long")}),
    );
    let (toolset, _) = toolset_for(
        std::slice::from_ref(&item),
        &["t"],
        settings(&["127.0.0.1"]),
        &sealer,
    );
    let outcome = toolset.call("t", "{}").await;
    assert!(!outcome.ok);
    assert!(outcome.text.starts_with("Blocked: "), "{}", outcome.text);
    let (toolset, _) = toolset_for(&[item], &["t"], settings(&["localhost"]), &sealer);
    assert!(toolset.call("t", "{}").await.ok);
}

#[tokio::test]
async fn a_toolset_reports_failures_to_the_model_instead_of_raising() {
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let (toolset, missing) = toolset_for(
        &[],
        &["calculator", "current_time", "nope"],
        settings(&[]),
        &sealer,
    );
    assert_eq!(missing, vec!["nope"]);
    assert_eq!(toolset.schemas().len(), 2);
    assert_eq!(
        toolset.call("ghost", "{}").await.text,
        "There is no tool named ghost."
    );
    let bad = toolset.call("calculator", "[1]").await;
    assert!(!bad.ok && bad.text.starts_with("The arguments were not valid: "));
    let broken = toolset.call("calculator", "{").await;
    assert!(broken.text.starts_with("The arguments were not valid: "));
    let ok = toolset
        .call("calculator", r#"{"expression": "2+3*4"}"#)
        .await;
    assert!(ok.ok);
    assert_eq!(ok.text, "14");
    let failed = toolset
        .call("calculator", r#"{"expression": "open('x')"}"#)
        .await;
    assert!(!failed.ok && failed.text.starts_with("The tool failed: "));
}

#[test]
fn tools_can_be_turned_off_and_have_safe_defaults() {
    let sealer = SecretBox::for_database(":memory:", "test-key").unwrap();
    let mut off = settings(&[]);
    off.enabled = false;
    let (toolset, missing) = toolset_for(&[], &["calculator"], off, &sealer);
    assert!(toolset.is_empty());
    assert_eq!(missing, vec!["calculator"]);
    let defaults = ToolSettings::from_settings(&veilgate_config::Settings::default());
    assert!(defaults.enabled);
    assert!(defaults.allowed_hosts.is_empty());
}
