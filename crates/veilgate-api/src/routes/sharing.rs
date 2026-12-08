use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_services::auth::SESSION_PREFIX;
use veilgate_store::Store;
use veilgate_store::repo::users::UserView;

use super::conversations::{SavedConversation, decode, encode};
use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Valid, Validate};
use crate::state::AppState;

const SHARE_VIEWS_PER_MINUTE: u64 = 60;
const MAX_MEMBERS: usize = 50;

fn require_store(state: &AppState) -> ApiResult<&Store> {
    state
        .store()
        .ok_or_else(|| ApiError::new(503, "Sharing needs a database"))
}

async fn viewer(state: &AppState, caller: &Caller) -> ApiResult<Option<UserView>> {
    let store = require_store(state)?;
    if caller.presented.starts_with(SESSION_PREFIX) {
        Ok(store.find_session(&caller.presented).await?)
    } else {
        Ok(None)
    }
}

async fn signed_in(state: &AppState, caller: &Caller) -> ApiResult<(Store, UserView)> {
    match viewer(state, caller).await? {
        Some(user) => Ok((require_store(state)?.clone(), user)),
        None => Err(ApiError::new(401, "Sign in to share conversations")),
    }
}

pub fn snapshot(conversation: &Map<String, Value>) -> Map<String, Value> {
    let turns: Vec<Value> = conversation
        .get("turns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|turn| {
            let result = turn
                .get("result")
                .filter(|r| crate::state::truthy(r))
                .cloned()
                .unwrap_or_else(|| json!({}));
            json!({
                "id": turn.get("id").cloned().unwrap_or(Value::Null),
                "user": turn.get("user").cloned().unwrap_or(json!("")),
                "author": turn.get("author").cloned().unwrap_or(Value::Null),
                "answer": result.get("content").cloned().unwrap_or(Value::Null),
                "model": result.get("model").cloned().unwrap_or(Value::Null),
                "provider": result.get("provider").cloned().unwrap_or(Value::Null),
                "stopped": result.get("stopped").is_some_and(crate::state::truthy),
            })
        })
        .collect();
    let title = match conversation.get("title") {
        Some(t) if crate::state::truthy(t) => t.clone(),
        _ => json!("Conversation"),
    };
    let mut out = Map::new();
    out.insert("title".into(), title);
    out.insert("turns".into(), Value::Array(turns));
    out
}

#[derive(Deserialize)]
pub struct ShareRequest {
    conversation: SavedConversation,
    #[serde(default = "accounts")]
    visibility: String,
}

fn accounts() -> String {
    "accounts".into()
}

impl Validate for ShareRequest {
    fn validate(&mut self, checks: &mut Checks) {
        self.conversation.check("conversation", checks);
        if self.visibility != "accounts" && self.visibility != "public" {
            checks.fail("visibility", "Input should be 'accounts' or 'public'");
        }
    }
}

async fn create_share(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<ShareRequest>,
) -> ApiResult<Json<Value>> {
    let (store, user) = signed_in(&state, &caller).await?;
    let data = encode(&state, &snapshot(&body.conversation.dump()))?;
    let meta = store
        .save_share(&user.id, body.conversation.id(), &body.visibility, &data)
        .await?;
    Ok(Json(json!(meta)))
}

async fn list_shares(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let (store, user) = signed_in(&state, &caller).await?;
    Ok(Json(json!({"data": store.list_shares(&user.id).await?})))
}

async fn delete_share(
    State(state): State<AppState>,
    caller: Caller,
    Path(share_id): Path<String>,
) -> ApiResult<StatusCode> {
    let (store, user) = signed_in(&state, &caller).await?;
    if !store.delete_share(&share_id, &user.id).await? {
        return Err(ApiError::not_found("Unknown share link"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn view_share(
    State(state): State<AppState>,
    caller: Caller,
    Path(share_id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !state.limiter.hit(
        &format!("share:{}", caller.client),
        SHARE_VIEWS_PER_MINUTE,
        60.0,
    ) {
        return Err(ApiError::new(429, "Too many requests; wait a minute"));
    }
    let viewer = viewer(&state, &caller).await?;
    let store = require_store(&state)?;
    let Some(share) = store.get_share(&share_id).await? else {
        return Err(ApiError::not_found(
            "This link was removed or never existed",
        ));
    };
    if share.visibility != "public" && viewer.is_none() {
        return Err(ApiError::new(401, "Sign in to open this conversation"));
    }
    let Some(Value::Object(mut content)) = decode(&state, &share.data) else {
        return Err(ApiError::new(500, "This link cannot be read"));
    };
    content.insert("owner".into(), json!(share.owner));
    content.insert("visibility".into(), json!(share.visibility));
    content.insert("updated_at".into(), json!(share.updated_at));
    content.insert(
        "is_owner".into(),
        json!(viewer.as_ref().is_some_and(|v| v.id == share.owner_id)),
    );
    Ok(Json(Value::Object(content)))
}

#[derive(Deserialize)]
pub struct SharedChatRequest {
    conversation: SavedConversation,
    members: Vec<String>,
}

impl Validate for SharedChatRequest {
    fn validate(&mut self, checks: &mut Checks) {
        self.conversation.check("conversation", checks);
        if self.members.is_empty() || self.members.len() > MAX_MEMBERS {
            checks.fail(
                "members",
                format!("List should have between 1 and {MAX_MEMBERS} items"),
            );
        }
    }
}

#[derive(Deserialize)]
pub struct MemberChange {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

impl Validate for MemberChange {
    fn validate(&mut self, checks: &mut Checks) {
        if self.add.len() > MAX_MEMBERS {
            checks.fail(
                "add",
                format!("List should have at most {MAX_MEMBERS} items"),
            );
        }
        if self.remove.len() > MAX_MEMBERS {
            checks.fail(
                "remove",
                format!("List should have at most {MAX_MEMBERS} items"),
            );
        }
    }
}

async fn member_ids(store: &Store, usernames: &[String]) -> ApiResult<Vec<String>> {
    let found = store.find_usernames(usernames).await?;
    let missing: Vec<&str> = usernames
        .iter()
        .filter(|name| !found.contains_key(*name))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::not_found(format!(
            "No active account named {}",
            missing.join(", ")
        )));
    }
    let mut ids: Vec<String> = Vec::new();
    for name in usernames {
        if let Some(id) = found.get(name)
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    }
    Ok(ids)
}

async fn create_shared_chat(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<SharedChatRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (store, user) = signed_in(&state, &caller).await?;
    let ids = member_ids(&store, &body.members).await?;
    let mut bytes = [0u8; 8];
    rand::rng().fill_bytes(&mut bytes);
    let chat_id = format!(
        "shared-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let mut conversation = body.conversation.dump();
    conversation.insert("id".into(), json!(chat_id));
    store
        .create_shared_chat(&chat_id, &user.id, &encode(&state, &conversation)?, &ids)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"id": chat_id}))))
}

async fn change_members(
    State(state): State<AppState>,
    caller: Caller,
    Path(chat_id): Path<String>,
    Valid(body): Valid<MemberChange>,
) -> ApiResult<Json<Value>> {
    let (store, user) = signed_in(&state, &caller).await?;
    let add = if body.add.is_empty() {
        Vec::new()
    } else {
        member_ids(&store, &body.add).await?
    };
    let remove = if body.remove.is_empty() {
        Vec::new()
    } else {
        member_ids(&store, &body.remove).await?
    };
    if !store
        .change_shared_chat_members(&chat_id, &user.id, &add, &remove)
        .await?
    {
        return Err(ApiError::new(403, "Only the owner can change members"));
    }
    Ok(Json(json!({"status": "ok"})))
}

async fn leave_shared_chat(
    State(state): State<AppState>,
    caller: Caller,
    Path(chat_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let (store, user) = signed_in(&state, &caller).await?;
    let outcome = store.leave_shared_chat(&chat_id, &user.id).await?;
    if outcome.is_empty() {
        return Err(ApiError::not_found("You are not in this shared chat"));
    }
    Ok(Json(json!({"status": outcome})))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/shares", post(create_share).get(list_shares))
        .route(
            "/v1/veilgate/shares/{share_id}",
            get(view_share).delete(delete_share),
        )
        .route("/v1/veilgate/shared-chats", post(create_shared_chat))
        .route(
            "/v1/veilgate/shared-chats/{chat_id}",
            patch(change_members).delete(leave_shared_chat),
        )
}
