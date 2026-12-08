use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use veilgate_store::SecretBox;
use veilgate_store::repo::tools::ToolItem;
use veilgate_tools::mcp_tool::{call_mcp_tool, discover, tool_name};
use veilgate_tools::{ToolSettings, build_toolset};

use veilgate_tools::demo_server as demo;

fn settings() -> ToolSettings {
    ToolSettings {
        enabled: true,
        allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
        timeout: Duration::from_secs(10),
        max_result_chars: 6000,
        items_per_user: 20,
    }
}

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, demo::app()).await.unwrap() });
    format!("http://127.0.0.1:{port}/mcp")
}

#[test]
fn mcp_tool_names_are_safe_and_short() {
    assert_eq!(tool_name("demo", "word_count"), "demo__word_count");
    assert_eq!(tool_name("my server", "a.b c"), "my_server__a_b_c");
    assert_eq!(tool_name(&"s".repeat(80), "t").len(), 64);
}

#[tokio::test]
async fn an_mcp_server_offers_its_tools_and_runs_them() {
    let url = serve().await;
    let tools = discover(&url, &[("X-Key".into(), "k".into())], &settings())
        .await
        .unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["convert_temperature", "reverse_text", "word_count"]);
    assert_eq!(tools[0]["parameters"]["type"], "object");

    let args = |v: Value| -> Map<String, Value> { v.as_object().unwrap().clone() };
    let counted = call_mcp_tool(
        &url,
        &[],
        "word_count",
        &args(json!({"text": "one two three"})),
        &settings(),
    )
    .await
    .unwrap();
    assert_eq!(counted, "3");
    let warm = call_mcp_tool(
        &url,
        &[],
        "convert_temperature",
        &args(json!({"value": 100, "to": "fahrenheit"})),
        &settings(),
    )
    .await
    .unwrap();
    assert_eq!(warm, "212.0 °F");
    let bad = call_mcp_tool(
        &url,
        &[],
        "convert_temperature",
        &args(json!({"value": 1, "to": "kelvin"})),
        &settings(),
    )
    .await;
    assert!(bad.is_err());
}

#[tokio::test]
async fn an_agent_can_take_a_whole_server() {
    let url = serve().await;
    let discovered = discover(&url, &[], &settings()).await.unwrap();
    let item = ToolItem {
        id: "s1".into(),
        owner_id: Some("u".into()),
        kind: "mcp".into(),
        name: "demo".into(),
        config: json!({"url": url, "headers": {}, "tools": discovered}),
        created_at: 0.0,
        updated_at: 0.0,
    };
    let sealer = SecretBox::for_database(":memory:", "k").unwrap();
    let (toolset, missing) = build_toolset(
        &["demo".to_string()],
        std::slice::from_ref(&item),
        &sealer,
        &Arc::new(settings()),
        6,
        None,
    );
    assert!(missing.is_empty());
    let names: Vec<String> = toolset
        .schemas()
        .iter()
        .map(|s| s["function"]["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"demo__word_count".to_string()));
    let outcome = toolset
        .call("demo__word_count", r#"{"text": "a b c d"}"#)
        .await;
    assert!(outcome.ok, "{}", outcome.text);
    assert_eq!(outcome.text, "4");

    let (single, _) = build_toolset(
        &["demo__reverse_text".to_string()],
        &[item],
        &sealer,
        &Arc::new(settings()),
        6,
        None,
    );
    assert_eq!(
        single
            .call("demo__reverse_text", r#"{"text": "abc"}"#)
            .await
            .text,
        "cba"
    );
}

#[tokio::test]
async fn an_mcp_server_that_cannot_be_reached_gives_an_error() {
    let mut s = settings();
    s.timeout = Duration::from_secs(2);
    assert!(discover("http://127.0.0.1:9/mcp", &[], &s).await.is_err());
    s.allowed_hosts.clear();
    let err = discover("http://127.0.0.1:9/mcp", &[], &s)
        .await
        .unwrap_err();
    assert!(!err.to_string().is_empty());
}
