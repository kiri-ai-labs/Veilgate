mod common;

use common::{Env, Reply, Script, completion, run, scripted_env};
use serde_json::{Value, json};
use std::sync::Arc;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use veilgate_tools::demo_server as demo;

fn local_hosts(settings: &mut veilgate_config::settings::Settings) {
    settings.tool_allowed_hosts = "127.0.0.1,localhost".into();
}

async fn web() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/plain")
                .set_body_string("Contact: bob@example.com, order 42"),
        )
        .mount(&server)
        .await;
    server
}

async fn seen(server: &MockServer) -> (String, Option<String>) {
    let request = server.received_requests().await.unwrap().pop().unwrap();
    let mut path = request.url.path().to_string();
    if let Some(query) = request.url.query() {
        path = format!("{path}?{query}");
    }
    let token = request
        .headers
        .get("x-token")
        .map(|v| v.to_str().unwrap().to_string());
    (path, token)
}

async fn make(env: &Env, token: &str, path: &str, body: Value) -> Reply {
    env.user_post(&format!("/v1/veilgate/{path}"), token, body)
        .await
}

fn merge(a: Value, b: Value) -> Value {
    let mut out = a;
    for (k, v) in b.as_object().unwrap() {
        out[k] = v.clone();
    }
    out
}

async fn env() -> Env {
    Env::with(local_hosts).await
}

#[test]
fn a_private_host_is_refused_when_saving_a_tool() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let saved = make(
            &env,
            &alice,
            "tools",
            json!({"name": "meta", "url": "http://169.254.169.254/latest", "method": "GET"}),
        )
        .await;
        assert_eq!(saved.code(), 400);
        assert!(
            saved.json()["detail"]
                .as_str()
                .unwrap()
                .contains("TOOL_ALLOWED_HOSTS")
        );
    });
}

#[test]
fn an_http_tool_is_made_run_and_kept_private() {
    run(async {
        let web = web().await;
        let env = env().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let url = format!("{}/orders/{{order_id}}", web.uri());

        let created = make(
            &env,
            &alice,
            "tools",
            json!({
                "name": "orders", "description": "Look an order up", "url": url, "method": "GET",
                "parameters": {
                    "type": "object",
                    "properties": {"order_id": {"type": "string"}, "verbose": {"type": "string"}},
                    "required": ["order_id"],
                },
                "headers": {"X-Token": "s3cret"},
            }),
        )
        .await;
        assert_eq!(created.code(), 200, "{}", created.text());
        let tool = created.json();
        assert_eq!(tool["headers"], json!(["X-Token"]));
        assert!(!created.text().contains("s3cret"));
        assert_eq!(tool["editable"], true);
        assert_eq!(tool["shared"], false);

        assert!(
            env.store
                .list_tool_items(None, None)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            env.store
                .dump_text()
                .await
                .iter()
                .all(|v| !v.contains("s3cret"))
        );

        let ran = make(
            &env,
            &alice,
            "tools/run",
            json!({"name": "orders", "arguments": {"order_id": "A 1", "verbose": "yes"}}),
        )
        .await
        .json();
        assert_eq!(ran["ok"], true, "{ran}");
        assert!(ran["result"].as_str().unwrap().contains("order 42"));
        assert_eq!(
            seen(&web).await,
            (
                "/orders/A%201?verbose=yes".to_string(),
                Some("s3cret".to_string())
            )
        );

        let catalog = env.user_get("/v1/veilgate/tools", &bob).await.json();
        assert_eq!(catalog["tools"], json!([]));
        assert_eq!(
            make(&env, &bob, "tools/run", json!({"name": "orders"}))
                .await
                .code(),
            404
        );
        let id = tool["id"].as_str().unwrap();
        assert_eq!(
            env.user_delete(&format!("/v1/veilgate/tools/{id}"), &bob)
                .await
                .code(),
            404
        );

        let edited = env
            .user_put(
                &format!("/v1/veilgate/tools/{id}"),
                &alice,
                json!({"name": "orders", "url": url, "headers": {"X-Token": ""}}),
            )
            .await;
        assert_eq!(edited.code(), 200, "{}", edited.text());
        make(
            &env,
            &alice,
            "tools/run",
            json!({"name": "orders", "arguments": {"order_id": "7"}}),
        )
        .await;
        assert_eq!(seen(&web).await.1.as_deref(), Some("s3cret"));

        let deleted = env
            .user_delete(&format!("/v1/veilgate/tools/{id}"), &alice)
            .await;
        assert_eq!(deleted.json(), json!({"deleted": true}));
        assert_eq!(
            make(&env, &alice, "tools/run", json!({"name": "orders"}))
                .await
                .code(),
            404
        );
    });
}

#[test]
fn a_tool_can_be_tried_before_it_is_saved() {
    run(async {
        let web = web().await;
        let env = env().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let draft = json!({
            "name": "orders",
            "url": format!("{}/orders/{{order_id}}", web.uri()),
            "headers": {"X-Token": "typed"},
            "arguments": {"order_id": "9"},
        });

        let tried = make(&env, &alice, "tools/test", draft.clone()).await;
        assert_eq!(tried.code(), 200, "{}", tried.text());
        assert_eq!(tried.json()["ok"], true);
        assert!(
            tried.json()["result"]
                .as_str()
                .unwrap()
                .contains("order 42")
        );
        assert_eq!(
            seen(&web).await,
            ("/orders/9".to_string(), Some("typed".to_string()))
        );
        let blocked = make(
            &env,
            &alice,
            "tools/test",
            merge(draft.clone(), json!({"url": "http://10.0.0.1/x"})),
        )
        .await;
        assert_eq!(blocked.code(), 400);
        assert_eq!(
            env.user_get("/v1/veilgate/tools", &alice).await.json()["tools"],
            json!([])
        );

        let saved = make(
            &env,
            &alice,
            "tools",
            json!({"name": "orders", "url": format!("{}/o", web.uri()), "headers": {"X-Token": "kept"}}),
        )
        .await
        .json();
        let reuse = merge(
            draft.clone(),
            json!({"id": saved["id"], "headers": {"X-Token": ""}}),
        );
        let again = make(&env, &alice, "tools/test", reuse.clone()).await;
        assert_eq!(again.json()["ok"], true);
        assert_eq!(seen(&web).await.1.as_deref(), Some("kept"));
        assert_eq!(make(&env, &bob, "tools/test", reuse).await.code(), 404);
    });
}

#[test]
fn mcp_tool_schemas_are_listed_for_the_trying_forms() {
    run(async {
        let url = serve_demo().await;
        let env = env().await;
        let alice = env.token("alice").await;
        make(
            &env,
            &alice,
            "mcp-servers",
            json!({"name": "demo", "url": url}),
        )
        .await;

        let server = env.user_get("/v1/veilgate/tools", &alice).await.json()["mcp"][0].clone();

        let word_count = server["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "demo__word_count")
            .unwrap();
        assert_eq!(
            word_count["parameters"]["properties"]["text"]["type"],
            "string"
        );
    });
}

async fn serve_demo() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, demo::app()).await.unwrap() });
    format!("http://127.0.0.1:{port}/mcp")
}

#[test]
fn names_are_checked_and_unique() {
    run(async {
        let web = web().await;
        let env = env().await;
        let alice = env.token("alice").await;
        let url = format!("{}/x", web.uri());
        let with = |name: &str, extra: Value| merge(json!({"name": name, "url": url}), extra);

        assert_eq!(
            make(&env, &alice, "tools", with("bad name", json!({})))
                .await
                .code(),
            400
        );
        assert_eq!(
            make(&env, &alice, "tools", with("calculator", json!({})))
                .await
                .code(),
            400
        );
        assert_eq!(
            make(&env, &alice, "tools", with("ok", json!({})))
                .await
                .code(),
            200
        );
        assert_eq!(
            make(&env, &alice, "tools", with("ok", json!({})))
                .await
                .code(),
            409
        );
        let wrong = make(
            &env,
            &alice,
            "tools",
            with("p", json!({"parameters": {"type": "string"}})),
        )
        .await;
        assert_eq!(wrong.code(), 400);
    });
}

#[test]
fn an_administrator_can_share_with_everyone() {
    run(async {
        let web = web().await;
        let env = env().await;
        let admin = env.token("alice").await;
        let bob = env.token("bob").await;
        let url = format!("{}/x", web.uri());

        let denied = make(
            &env,
            &bob,
            "tools",
            json!({"name": "t", "url": url, "shared": true}),
        )
        .await;
        assert_eq!(denied.code(), 403);
        let shared = make(
            &env,
            &admin,
            "tools",
            json!({"name": "status", "url": url, "shared": true}),
        )
        .await;
        assert_eq!(shared.code(), 200);
        assert_eq!(shared.json()["shared"], true);

        let listed = env.user_get("/v1/veilgate/tools", &bob).await.json()["tools"].clone();
        let names: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        assert_eq!(names, [json!("status")]);
        assert_eq!(listed[0]["editable"], false);
        assert_eq!(
            make(&env, &bob, "tools/run", json!({"name": "status"}))
                .await
                .json()["ok"],
            true
        );
        let id = shared.json()["id"].as_str().unwrap().to_string();
        assert_eq!(
            env.user_delete(&format!("/v1/veilgate/tools/{id}"), &bob)
                .await
                .code(),
            403
        );
    });
}

#[test]
fn the_number_of_items_is_limited() {
    run(async {
        let web = web().await;
        let env = Env::with(|s| {
            local_hosts(s);
            s.tool_items_per_user = 2;
        })
        .await;
        let alice = env.token("alice").await;
        let url = format!("{}/x", web.uri());

        assert_eq!(
            make(&env, &alice, "tools", json!({"name": "a", "url": url}))
                .await
                .code(),
            200
        );
        assert_eq!(
            make(&env, &alice, "agents", json!({"name": "b"}))
                .await
                .code(),
            200
        );
        assert_eq!(
            make(&env, &alice, "tools", json!({"name": "c", "url": url}))
                .await
                .code(),
            409
        );
    });
}

#[test]
fn tools_can_be_turned_off() {
    run(async {
        let env = Env::with(|s| s.tools_enabled = false).await;
        let alice = env.token("alice").await;
        assert_eq!(
            env.user_get("/v1/veilgate/tools", &alice).await.json()["enabled"],
            false
        );
        assert_eq!(
            make(&env, &alice, "tools/run", json!({"name": "calculator"}))
                .await
                .code(),
            403
        );
        let response = env
            .chat(Some(&alice), json!({"tools": ["calculator"]}))
            .await;
        assert_eq!(response.code(), 403);
    });
}

fn tool_messages(messages: &[Value]) -> Vec<&Value> {
    messages.iter().filter(|m| m["role"] == "tool").collect()
}

#[test]
fn an_agent_calls_tools_and_the_model_never_sees_personal_data() {
    run(async {
        let web = web().await;
        let (env, script) = scripted_env(
            vec![
                completion(
                    None,
                    &[("orders", "{}"), ("calculator", r#"{"expression": "6*7"}"#)],
                ),
                completion(Some("Done: 42."), &[]),
            ],
            local_hosts,
        )
        .await;
        let alice = env.token("alice").await;
        make(
            &env,
            &alice,
            "tools",
            json!({"name": "orders", "description": "Orders", "url": format!("{}/o", web.uri())}),
        )
        .await;
        let agent = make(
            &env,
            &alice,
            "agents",
            json!({"name": "helper", "system_prompt": "You help with orders.", "tools": ["orders", "calculator"], "max_steps": 3}),
        )
        .await;
        assert_eq!(agent.code(), 200, "{}", agent.text());

        let response = env.chat(Some(&alice), json!({"agent": "helper"})).await;

        assert_eq!(response.code(), 200, "{}", response.text());
        assert_eq!(response.json()["content"], "Done: 42.");
        let calls = script.calls();
        let (first, second) = (&calls[0], &calls[1]);
        let names: Vec<_> = first.options["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].clone())
            .collect();
        assert_eq!(names, [json!("orders"), json!("calculator")]);
        let first_messages = script.messages(0);
        assert!(
            first_messages
                .iter()
                .filter(|m| m["role"] == "system")
                .any(|m| m["content"]
                    .as_str()
                    .unwrap()
                    .contains("You help with orders."))
        );
        let second_messages = script.messages(1);
        let tools = tool_messages(&second_messages);
        let ids: Vec<_> = tools.iter().map(|m| m["tool_call_id"].clone()).collect();
        assert_eq!(ids, [json!("call_0"), json!("call_1")]);
        assert_eq!(tools[1]["content"], "42");
        let order = tools[0]["content"].as_str().unwrap();
        assert!(
            !order.contains("bob@example.com") && order.contains("[EMAIL_"),
            "{order}"
        );
        assert!(
            !serde_json::to_string(&second_messages)
                .unwrap()
                .contains("bob@example.com")
        );
        let _ = second;
        assert_eq!(response.json()["usage"]["generation"]["total_tokens"], 14);
    });
}

#[test]
fn tool_events_are_streamed_and_audited() {
    run(async {
        let (env, _) = scripted_env(
            vec![
                completion(None, &[("calculator", r#"{"expression": "1+1"}"#)]),
                completion(Some("It is 2."), &[]),
            ],
            local_hosts,
        )
        .await;
        let alice = env.token("alice").await;

        let streamed = env
            .user_post(
                "/v1/veilgate/chat/stream",
                &alice,
                json!({"messages": [{"role": "user", "content": "please design a system"}], "tools": ["calculator"]}),
            )
            .await;

        let events: Vec<Value> = streamed
            .text()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let position = |kind: &str| events.iter().position(|e| e["type"] == kind).unwrap();
        assert!(
            position("tool_call") < position("tool_result")
                && position("tool_result") < position("delta")
        );
        let call = &events[position("tool_call")];
        let result = &events[position("tool_result")];
        assert_eq!(call["name"], "calculator");
        let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments, json!({"expression": "1+1"}));
        assert_eq!(result["ok"], true);
        assert_eq!(result["content"], "2");
        let last = events.last().unwrap();
        assert_eq!(last["type"], "result");
        assert_eq!(last["data"]["content"], "It is 2.");

        let audit: Vec<_> = env
            .store
            .audit_entries(None, 50)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "tool.call")
            .collect();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].detail["tool"], "calculator");
        assert_eq!(audit[0].detail["ok"], true);
        assert!(!audit[0].detail.to_string().contains("expression"));
    });
}

#[test]
fn a_failing_tool_is_reported_to_the_model_not_raised() {
    run(async {
        let (env, script) = scripted_env(
            vec![
                completion(None, &[("calculator", r#"{"expression": "1/0"}"#)]),
                completion(Some("I could not divide."), &[]),
            ],
            |_| {},
        )
        .await;
        let alice = env.token("alice").await;

        let response = env
            .chat(Some(&alice), json!({"tools": ["calculator"]}))
            .await;

        assert_eq!(response.code(), 200, "{}", response.text());
        let messages = script.messages(1);
        let tool = tool_messages(&messages)[0];
        assert!(
            tool["content"]
                .as_str()
                .unwrap()
                .starts_with("The tool failed"),
            "{tool}"
        );
    });
}

#[test]
fn the_model_must_answer_when_the_steps_run_out() {
    run(async {
        let again = completion(None, &[("calculator", r#"{"expression": "1"}"#)]);
        let (env, script) = scripted_env(
            vec![again.clone(), again, completion(Some("Enough."), &[])],
            |_| {},
        )
        .await;
        let alice = env.token("alice").await;
        make(
            &env,
            &alice,
            "agents",
            json!({"name": "short", "tools": ["calculator"], "max_steps": 2}),
        )
        .await;

        let response = env.chat(Some(&alice), json!({"agent": "short"})).await;

        assert_eq!(response.json()["content"], "Enough.");
        let offered: Vec<bool> = script
            .calls()
            .iter()
            .map(|c| c.options.contains_key("tools"))
            .collect();
        assert_eq!(offered, [true, true, false]);
    });
}

#[test]
fn unknown_agents_and_tools_are_rejected() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;

        assert_eq!(
            env.chat(Some(&alice), json!({"agent": "ghost"}))
                .await
                .code(),
            404
        );
        assert_eq!(
            env.chat(Some(&alice), json!({"tools": ["ghost"]}))
                .await
                .code(),
            404
        );
        let unknown = make(
            &env,
            &alice,
            "agents",
            json!({"name": "a", "tools": ["ghost"]}),
        )
        .await;
        assert_eq!(unknown.code(), 400);
        assert!(unknown.json()["detail"].as_str().unwrap().contains("ghost"));
    });
}

#[test]
fn an_agent_is_private_to_its_owner() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        make(&env, &alice, "agents", json!({"name": "mine"})).await;

        assert_eq!(
            env.chat(Some(&bob), json!({"agent": "mine"})).await.code(),
            404
        );
        assert_eq!(
            env.user_get("/v1/veilgate/tools", &bob).await.json()["agents"],
            json!([])
        );
    });
}

#[test]
fn the_openai_api_runs_an_agent_by_model_name() {
    run(async {
        let (env, _) = scripted_env(
            vec![
                completion(None, &[("calculator", r#"{"expression": "2*21"}"#)]),
                completion(Some("42"), &[]),
            ],
            |_| {},
        )
        .await;
        let alice = env.token("alice").await;
        make(
            &env,
            &alice,
            "agents",
            json!({"name": "calc", "tools": ["calculator"]}),
        )
        .await;

        let models = env.user_get("/v1/models", &alice).await.json()["data"].clone();
        assert!(
            models
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == "agent:calc")
        );
        let answered = env
            .user_post(
                "/v1/chat/completions",
                &alice,
                json!({"model": "agent:calc", "messages": [{"role": "user", "content": "please design a system"}]}),
            )
            .await;

        assert_eq!(answered.code(), 200, "{}", answered.text());
        assert_eq!(answered.json()["choices"][0]["message"]["content"], "42");
        let missing = env
            .user_post(
                "/v1/chat/completions",
                &alice,
                json!({"model": "agent:nope", "messages": [{"role": "user", "content": "hi"}]}),
            )
            .await;
        assert_eq!(missing.code(), 404);
    });
}

#[test]
fn an_mcp_server_offers_its_tools() {
    run(async {
        let url = serve_demo().await;
        let (env, script) = scripted_env(
            vec![
                completion(None, &[("demo__word_count", r#"{"text": "a b c d"}"#)]),
                completion(Some("It is 4."), &[]),
            ],
            local_hosts,
        )
        .await;
        let alice = env.token("alice").await;

        let created = make(
            &env,
            &alice,
            "mcp-servers",
            json!({"name": "demo", "url": url, "headers": {"X-Key": "k"}}),
        )
        .await;
        assert_eq!(created.code(), 200, "{}", created.text());
        let server = created.json();
        let mut names: Vec<_> = server["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        names.sort_by_key(|n| n.as_str().unwrap().to_string());
        assert_eq!(
            names,
            [
                json!("demo__convert_temperature"),
                json!("demo__reverse_text"),
                json!("demo__word_count")
            ]
        );
        assert_eq!(server["headers"], json!(["X-Key"]));
        assert!(!created.text().contains("\"k\""));

        let ran = make(
            &env,
            &alice,
            "tools/run",
            json!({"name": "demo__word_count", "arguments": {"text": "one two three"}}),
        )
        .await
        .json();
        assert_eq!(ran["ok"], true);
        assert_eq!(ran["result"], "3");
        let warm = make(&env, &alice, "tools/run", json!({"name": "demo__convert_temperature", "arguments": {"value": 100, "to": "fahrenheit"}})).await;
        assert_eq!(warm.json()["result"], "212.0 °F");

        make(
            &env,
            &alice,
            "agents",
            json!({"name": "adder", "tools": ["demo"]}),
        )
        .await;
        let response = env.chat(Some(&alice), json!({"agent": "adder"})).await;
        assert_eq!(
            response.json()["content"],
            "It is 4.",
            "{}",
            response.text()
        );
        let names: Vec<_> = script.calls()[0].options["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].clone())
            .collect();
        assert!(names.contains(&json!("demo__word_count")));
        let messages = script.messages(1);
        assert_eq!(tool_messages(&messages)[0]["content"], "4");

        let id = server["id"].as_str().unwrap();
        let refreshed = env
            .user_post(
                &format!("/v1/veilgate/mcp-servers/{id}/refresh"),
                &alice,
                json!({}),
            )
            .await;
        assert_eq!(refreshed.code(), 200, "{}", refreshed.text());
        assert_eq!(
            env.user_delete(&format!("/v1/veilgate/mcp-servers/{id}"), &alice)
                .await
                .code(),
            200
        );
    });
}

#[test]
fn an_mcp_server_that_cannot_be_reached_is_not_saved() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;

        let private = make(
            &env,
            &alice,
            "mcp-servers",
            json!({"name": "local", "url": "http://127.0.0.1:9/mcp"}),
        )
        .await;
        assert_eq!(private.code(), 400);
        assert!(
            private.json()["detail"]
                .as_str()
                .unwrap()
                .contains("TOOL_ALLOWED_HOSTS")
        );
        let bad = make(
            &env,
            &alice,
            "mcp-servers",
            json!({"name": "x__y", "url": "http://93.184.216.34/"}),
        )
        .await;
        assert_eq!(bad.code(), 400);
    });
}

#[test]
fn settings_have_safe_defaults() {
    let settings = veilgate_config::settings::Settings::default();
    assert!(settings.tools_enabled);
    assert_eq!(settings.tool_allowed_hosts, "");
    let _ = (Script::new(vec![]), Arc::new(0));
}
