use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use veilgate_services::pricing::{
    CUSTOM_SETTING, PriceBook, catalog_document, clean_custom, normalize,
};

use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Params, Valid, Validate};
use crate::state::AppState;

const MAX_CUSTOM: usize = 200;

#[derive(Deserialize)]
pub struct CustomPrice {
    id: String,
    input: f64,
    output: f64,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
pub struct CustomPrices {
    #[serde(default)]
    custom: Vec<CustomPrice>,
}

impl Validate for CustomPrices {
    fn validate(&mut self, checks: &mut Checks) {
        if self.custom.len() > MAX_CUSTOM {
            checks.fail(
                "custom",
                format!("List should have at most {MAX_CUSTOM} items after validation"),
            );
        }
        for price in &self.custom {
            checks.length("custom", &price.id, 1, 120);
            checks.range("custom", price.input, 0.0, 100_000.0);
            checks.range("custom", price.output, 0.0, 100_000.0);
            checks.length("custom", &price.note, 0, 200);
        }
    }
}

async fn get_pricing(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let document = catalog_document();
    let used = match state.store() {
        Some(store) => store.price_usage(30).await?,
        None => Vec::new(),
    };
    Ok(Json(json!({
        "updated": document["updated"],
        "note": document["note"],
        "unit": document["unit"],
        "catalog": document["models"],
        "custom": PriceBook::load(state.store()).await.custom(),
        "used": used,
    })))
}

async fn save_pricing(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<CustomPrices>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let Some(store) = state.store() else {
        return Err(ApiError::new(
            503,
            "Saving needs a database; set USAGE_DB_PATH",
        ));
    };
    let names: Vec<String> = body.custom.iter().map(|p| normalize(&p.id)).collect();
    let distinct: std::collections::HashSet<&String> = names.iter().collect();
    if names.iter().any(String::is_empty) || distinct.len() != names.len() {
        return Err(ApiError::unprocessable(
            "Each custom price needs its own, different model name",
        ));
    }
    let entries: Vec<Value> = body
        .custom
        .iter()
        .map(|p| json!({"id": p.id, "input": p.input, "output": p.output, "note": p.note}))
        .collect();
    let custom = clean_custom(&entries);
    store
        .save_setting(CUSTOM_SETTING, &json!({"custom": custom}))
        .await?;
    state.models_changed();
    let _ = state.gateway().await;
    let ids: Vec<Value> = custom.iter().map(|c| c["id"].clone()).collect();
    caller
        .audit(&state, "pricing_updated", json!({"models": ids}))
        .await;
    Ok(Json(json!({"custom": custom})))
}

async fn match_model(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Json<Value>> {
    let name = match params.get("name") {
        None => return Err(ApiError::field(&["query", "name"], "Field required")),
        Some(name) if name.is_empty() || name.chars().count() > 200 => {
            return Err(ApiError::field(
                &["query", "name"],
                "String should have between 1 and 200 characters",
            ));
        }
        Some(name) => name.to_string(),
    };
    caller.check_admin(&state).await?;
    let price = PriceBook::load(state.store()).await.lookup(&name);
    let mut out = json!({"name": name, "normalized": normalize(&name)});
    if let (Some(base), Value::Object(view)) = (out.as_object_mut(), price.view()) {
        base.extend(view);
    }
    Ok(Json(out))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/pricing", get(get_pricing).put(save_pricing))
        .route("/v1/veilgate/pricing/match", get(match_model))
}
