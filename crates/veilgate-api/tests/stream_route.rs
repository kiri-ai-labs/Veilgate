mod common;

use std::sync::Arc;

use common::{
    Env, FailsMidStream, FakeAnalyzer, FakeProvider, Options, Reply, analysis, run, text_chunk,
};
use serde_json::{Value, json};
use veilgate_core::model::Complexity;

fn events(reply: &Reply) -> Vec<Value> {
    reply
        .text()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

async fn stream(options: Options) -> Reply {
    let env = Env::build(
        Options {
            analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
            cloud_api_key: "",
            cloud_enabled: false,
            ..options
        },
        |s| {
            s.local_model = "local-model".into();
        },
    )
    .await;
    env.post(
        "/v1/veilgate/chat/stream",
        json!({"messages": [{"role": "user", "content": "hi"}]}),
    )
    .await
}

#[test]
fn stream_route_emits_deltas_and_result() {
    run(async {
        let local = FakeProvider::new();
        local.set_chunks(vec![text_chunk("a"), text_chunk("b")]);
        let reply = stream(Options {
            local: Some(local),
            ..Options::default()
        })
        .await;
        let events = events(&reply);
        let kinds: Vec<_> = events
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(kinds[kinds.len() - 3..], ["delta", "delta", "result"]);
        assert_eq!(events.last().unwrap()["data"]["content"], "ab");
    });
}

#[test]
fn stream_route_reports_errors_after_partial_output() {
    run(async {
        let failing = Arc::new(FailsMidStream {
            text: "a".into(),
            calls: Default::default(),
        });
        let reply = stream(Options {
            local_dyn: Some(failing),
            ..Options::default()
        })
        .await;
        let events = events(&reply);
        assert_eq!(
            events[events.len() - 2],
            json!({"type": "delta", "content": "a"})
        );
        assert_eq!(events.last().unwrap()["type"], "error");
    });
}

#[test]
fn stream_errors_do_not_expose_upstream_details() {
    run(async {
        let local = FakeProvider::new();
        *local.error.lock().unwrap() = Some(veilgate_providers::ProviderError::Connection(
            "upstream said: key sk-secret invalid".into(),
        ));
        let reply = stream(Options {
            local: Some(local),
            ..Options::default()
        })
        .await;
        let error = events(&reply).pop().unwrap();
        assert_eq!(
            error,
            json!({"type": "error", "detail": "Model provider request failed"})
        );
    });
}
