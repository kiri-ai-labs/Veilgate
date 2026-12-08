mod common;

use axum::http::Method;
use common::{Env, run};
use serde_json::json;

#[test]
fn the_price_list_can_be_read_corrected_and_checked() {
    run(async {
        let env = Env::new().await;
        let put = |body| env.send(Method::PUT, "/v1/veilgate/pricing", &[], Some(body));

        let shown = env.get("/v1/veilgate/pricing").await.json();
        assert_eq!(shown["custom"], json!([]));
        assert!(shown["catalog"].as_array().unwrap().len() >= 40);
        assert!(shown["unit"].as_str().is_some_and(|u| !u.is_empty()) || !shown["unit"].is_null());

        let saved = put(json!({"custom": [{"id": "acme/my-model", "input": 1.5, "output": 3, "note": "contract"}]})).await;
        assert_eq!(
            saved.json()["custom"],
            json!([{"id": "acme/my-model", "input": 1.5, "output": 3.0, "note": "contract"}]),
            "{}",
            saved.text()
        );
        assert_eq!(
            env.get("/v1/veilgate/pricing").await.json()["custom"][0]["id"],
            "acme/my-model"
        );

        let found = env
            .get("/v1/veilgate/pricing/match?name=my-model-20260101")
            .await
            .json();
        assert_eq!(found["source"], "custom");
        assert_eq!(found["matched"], "acme/my-model");
        assert_eq!(found["input"], 1.5);
        let missing = env
            .get("/v1/veilgate/pricing/match?name=nope-9")
            .await
            .json();
        assert_eq!(missing["source"], "unknown");

        let clash = put(json!({"custom": [{"id": "a-b", "input": 1, "output": 1}, {"id": "A.B", "input": 2, "output": 2}]})).await;
        assert_eq!(clash.code(), 422);
        let negative = put(json!({"custom": [{"id": "x", "input": -1, "output": 1}]})).await;
        assert_eq!(negative.code(), 422);
    });
}
