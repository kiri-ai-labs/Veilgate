use std::collections::HashSet;
use std::io::{Read, Write};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_store::repo::conversations::ConversationSave;
use veilgate_store::{Store, StoreError};

use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Params, Valid, Validate};
use crate::state::AppState;

pub const MAX_CONVERSATION_BYTES: usize = 5_000_000;

pub fn valid_id(id: &str) -> bool {
    Regex::new(r"^[A-Za-z0-9_-]{1,64}$")
        .expect("valid pattern")
        .is_match(id)
}

#[derive(Deserialize, Clone)]
#[serde(transparent)]
pub struct SavedConversation(pub Map<String, Value>);

impl SavedConversation {
    pub fn id(&self) -> &str {
        self.0.get("id").and_then(Value::as_str).unwrap_or("")
    }

    pub fn dump(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("id".into(), json!(self.id()));
        for (key, value) in &self.0 {
            if key != "id" {
                out.insert(key.clone(), value.clone());
            }
        }
        out
    }

    pub fn check(&self, field: &str, checks: &mut Checks) {
        match self.0.get("id") {
            Some(Value::String(id)) if valid_id(id) => {}
            Some(Value::String(_)) => {
                checks.fail(field, "String should match pattern '^[A-Za-z0-9_-]{1,64}$'")
            }
            Some(_) => checks.fail(field, "Input should be a valid string"),
            None => checks.fail(field, "Field required"),
        }
    }
}

pub fn encode(state: &AppState, conversation: &Map<String, Value>) -> ApiResult<Vec<u8>> {
    let stored: Map<String, Value> = conversation
        .iter()
        .filter(|(key, _)| key.as_str() != "shared")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let raw = serde_json::to_vec(&stored).unwrap_or_default();
    if raw.len() > MAX_CONVERSATION_BYTES {
        return Err(ApiError::new(
            413,
            "This conversation is too long to save; start a new one",
        ));
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
    let _ = encoder.write_all(&raw);
    let compressed = encoder.finish().unwrap_or_default();
    Ok(state.secret_box.encrypt(&compressed))
}

pub fn decode(state: &AppState, data: &[u8]) -> Option<Value> {
    let compressed = state.secret_box.decrypt(data)?;
    let mut raw = Vec::new();
    ZlibDecoder::new(compressed.as_slice())
        .read_to_end(&mut raw)
        .ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn merge_shared(
    stored: &Map<String, Value>,
    incoming: &Map<String, Value>,
    removed: &HashSet<String>,
) -> Map<String, Value> {
    let is_removed = |turn: &Value| {
        turn.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| removed.contains(id))
    };
    let has_result = |turn: &Value| turn.get("result").is_some_and(crate::state::truthy);
    let mut turns: Vec<Value> = stored
        .get("turns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|turn| !is_removed(turn))
        .cloned()
        .collect();
    for turn in incoming
        .get("turns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if is_removed(turn) {
            continue;
        }
        let id = turn.get("id");
        match turns.iter().position(|t| t.get("id") == id) {
            None => turns.push(turn.clone()),
            Some(at) => {
                if has_result(turn) || !has_result(&turns[at]) {
                    turns[at] = turn.clone();
                }
            }
        }
    }
    let mut merged = stored.clone();
    merged.extend(incoming.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged.insert("turns".into(), Value::Array(turns));
    merged
}

async fn account<'a>(state: &'a AppState, caller: &Caller) -> ApiResult<(&'a Store, String)> {
    let Some(store) = state.store() else {
        return Err(ApiError::new(503, "Saving conversations needs a database"));
    };
    let token = &caller.presented;
    let user = if token.starts_with(veilgate_services::auth::SESSION_PREFIX) {
        store.find_session(token).await?
    } else {
        None
    };
    match user {
        Some(user) => Ok((store, user.id)),
        None => Err(ApiError::new(401, "Sign in to sync conversations")),
    }
}

fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

async fn list_conversations(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Json<Value>> {
    let since = params.float_opt("since")?;
    let (store, user_id) = account(&state, &caller).await?;
    let server_time = now_seconds();
    let (rows, ids) = store.list_conversations(&user_id, since).await?;
    let (chats, chat_ids) = store.shared_chats_for(&user_id, since).await?;
    let mut conversations = Vec::new();
    let mut unreadable = 0;
    for row in &rows {
        match decode(&state, &row.data) {
            Some(conversation) => conversations.push(conversation),
            None => unreadable += 1,
        }
    }
    for chat in &chats {
        let Some(mut conversation) = decode(&state, &chat.data) else {
            unreadable += 1;
            continue;
        };
        if let Some(map) = conversation.as_object_mut() {
            map.insert("id".into(), json!(chat.id));
            map.insert(
                "shared".into(),
                json!({
                    "owner": chat.owner,
                    "members": chat.members,
                    "role": if chat.owner_id == user_id { "owner" } else { "member" },
                }),
            );
        }
        conversations.push(conversation);
    }
    if unreadable > 0 {
        tracing::warn!(
            "{unreadable} saved conversation(s) cannot be decrypted; was secret.key or \
             SECRET_KEY changed?"
        );
    }
    let mut all_ids = ids;
    all_ids.extend(chat_ids);
    Ok(Json(json!({
        "conversations": conversations,
        "ids": all_ids,
        "server_time": server_time,
        "unreadable": unreadable,
    })))
}

#[derive(Deserialize)]
pub struct SyncRequest {
    #[serde(default)]
    save: Vec<SavedConversation>,
    #[serde(default)]
    delete: Vec<String>,
    #[serde(default)]
    removed_turns: std::collections::HashMap<String, Vec<String>>,
}

impl Validate for SyncRequest {
    fn validate(&mut self, checks: &mut Checks) {
        if self.save.len() > 500 {
            checks.fail(
                "save",
                "List should have at most 500 items after validation",
            );
        }
        for item in &self.save {
            item.check("save", checks);
        }
        if self.delete.len() > 5000 {
            checks.fail(
                "delete",
                "List should have at most 5000 items after validation",
            );
        }
        if self.delete.iter().any(|id| !valid_id(id)) {
            checks.fail(
                "delete",
                "String should match pattern '^[A-Za-z0-9_-]{1,64}$'",
            );
        }
    }
}

async fn sync_conversations(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<SyncRequest>,
) -> ApiResult<Json<Value>> {
    let (store, user_id) = account(&state, &caller).await?;
    let mut items = Vec::new();
    for conversation in &body.save {
        let id = conversation.id().to_string();
        if store.is_shared_chat(&id).await? {
            let incoming = conversation.dump();
            let removed: HashSet<String> = body
                .removed_turns
                .get(&id)
                .map(|ids| ids.iter().cloned().collect())
                .unwrap_or_default();
            let failure = std::sync::Mutex::new(None);
            let updated = store
                .update_shared_chat(&id, &user_id, |data| {
                    let merged = decode(&state, &data)
                        .and_then(|v| v.as_object().cloned())
                        .map(|stored| merge_shared(&stored, &incoming, &removed));
                    match merged.map(|m| encode(&state, &m)) {
                        Some(Ok(encoded)) => encoded,
                        Some(Err(error)) => {
                            *failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
                            data
                        }
                        None => data,
                    }
                })
                .await?;
            if let Some(error) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
                return Err(error);
            }
            if updated.is_none() {
                return Err(ApiError::new(403, "You are no longer in this shared chat"));
            }
            continue;
        }
        let data = encode(&state, &conversation.dump())?;
        let size = data.len() as i64;
        items.push(ConversationSave { id, data, size });
    }
    let mut personal_deletes = Vec::new();
    for id in &body.delete {
        if store.is_shared_chat(id).await? {
            store.leave_shared_chat(id, &user_id).await?;
        } else {
            personal_deletes.push(id.clone());
        }
    }
    let limit = (state.settings.conversation_storage_mb * 1_000_000.0) as i64;
    let server_time = match store
        .sync_conversations(&user_id, &items, &personal_deletes, limit)
        .await
    {
        Ok(time) => time,
        Err(StoreError::StorageFull(_)) => {
            return Err(ApiError::new(
                507,
                "Your saved conversations are full; delete some old ones",
            ));
        }
        Err(other) => return Err(other.into()),
    };
    Ok(Json(json!({"server_time": server_time})))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/conversations", get(list_conversations))
        .route("/v1/veilgate/conversations/sync", post(sync_conversations))
}
