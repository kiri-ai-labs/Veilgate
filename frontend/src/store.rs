use std::{cell::RefCell, collections::HashMap, rc::Rc};

use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;
use wasm_bindgen::{closure::Closure, JsCast};

use crate::api::{self, User};
use crate::types::{Conversation, SyncStatus};
use crate::util::{document, local_get, local_remove, local_set, sleep, window};

const STORAGE_KEY: &str = "veilgate-conversations-v1";
const SAVE_DELAY_MS: u32 = 800;
const REFRESH_MS: u32 = 30_000;
const SHARED_REFRESH_MS: u32 = 5_000;
const RETRY_MS: u32 = 10_000;

#[derive(Deserialize, Default)]
struct Listing {
    #[serde(default)]
    conversations: Vec<Conversation>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    server_time: f64,
    #[serde(default)]
    unreadable: u32,
}

#[derive(Default)]
struct Inner {
    synced: HashMap<String, Conversation>,
    since: Option<f64>,
    saving: bool,
    save_again: bool,
    save_gen: u64,
    migration: Vec<String>,
}

#[derive(Clone)]
pub struct Store {
    pub conversations: Signal<Vec<Conversation>>,
    pub status: Signal<SyncStatus>,
    pub sync_error: Signal<String>,
    busy: Memo<bool>,
    account: bool,
    inner: Rc<RefCell<Inner>>,
}

fn by_recent(mut items: Vec<Conversation>) -> Vec<Conversation> {
    items.sort_by(|a, b| {
        b.updated_at
            .partial_cmp(&a.updated_at)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    items
}

fn read_local(key: &str) -> Vec<Conversation> {
    local_get(key)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn forget_local_history(user: Option<&User>) {
    local_remove(&match user {
        Some(u) => format!("{STORAGE_KEY}:{}", u.id),
        None => STORAGE_KEY.to_string(),
    });
}

pub fn use_store(user: Option<User>, busy: Memo<bool>) -> Store {
    let account = user.is_some();
    let conversations = use_signal(move || {
        if account {
            Vec::new()
        } else {
            read_local(STORAGE_KEY)
        }
    });
    let status = use_signal(move || {
        if account {
            SyncStatus::Loading
        } else {
            SyncStatus::Local
        }
    });
    let sync_error = use_signal(String::new);
    let inner = use_hook(|| Rc::new(RefCell::new(Inner::default())));
    let store = Store {
        conversations,
        status,
        sync_error,
        busy,
        account,
        inner,
    };

    {
        let store = store.clone();
        use_hook(move || {
            let Some(user) = user else { return };
            let keys = [
                format!("{STORAGE_KEY}:{}", user.id),
                STORAGE_KEY.to_string(),
            ];
            let items: Vec<Conversation> = keys.iter().flat_map(|k| read_local(k)).collect();
            if !items.is_empty() {
                store.inner.borrow_mut().migration = keys.to_vec();
                let mut c = store.conversations;
                c.set(by_recent(items));
            }
            let first = store.clone();
            spawn(async move {
                first.pull().await;
                if first.inner.borrow().since.is_some() {
                    first.push().await;
                }
            });
            store.start_background();
        });
    }

    {
        let store = store.clone();
        use_effect(move || {
            let current = (store.conversations)();
            if !store.account {
                if let Ok(text) = serde_json::to_string(&current) {
                    local_set(STORAGE_KEY, &text);
                }
                return;
            }
            if store.inner.borrow().since.is_none() {
                return;
            }
            let generation = {
                let mut inner = store.inner.borrow_mut();
                inner.save_gen += 1;
                inner.save_gen
            };
            let store = store.clone();
            spawn(async move {
                sleep(SAVE_DELAY_MS).await;
                if store.inner.borrow().save_gen == generation {
                    store.push().await;
                }
            });
        });
    }
    store
}

impl Store {
    fn changes(&self) -> (Vec<Conversation>, Vec<String>) {
        let current = self.conversations.peek().clone();
        let inner = self.inner.borrow();
        let save: Vec<Conversation> = current
            .iter()
            .filter(|c| inner.synced.get(&c.id) != Some(*c))
            .cloned()
            .collect();
        let remove = inner
            .synced
            .keys()
            .filter(|id| !current.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        (save, remove)
    }

    pub async fn pull(&self) {
        if !self.account || self.inner.borrow().saving {
            return;
        }
        let since = self.inner.borrow().since;
        let query = since.map(|s| format!("?since={s}")).unwrap_or_default();
        let reply = match api::get(&format!("/v1/veilgate/conversations{query}")).await {
            Ok(r) if r.ok() => r,
            Ok(r) => return self.pull_failed(since, r.error()),
            Err(e) => return self.pull_failed(since, e),
        };
        let Ok(listing) = reply.json::<Listing>() else {
            return self.pull_failed(since, "Unexpected reply from the gateway".into());
        };
        let first = since.is_none();
        let latest = self.conversations.peek().clone();
        let mut current: HashMap<String, Conversation> =
            latest.iter().map(|c| (c.id.clone(), c.clone())).collect();
        {
            let mut inner = self.inner.borrow_mut();
            inner.since = Some(listing.server_time);
            for remote in &listing.conversations {
                let local = current.get(&remote.id);
                let base = inner.synced.get(&remote.id);
                let locally_deleted = base.is_some() && local.is_none();
                let keep_local = local.is_some_and(|l| {
                    Some(l) != base && (base.is_some() || l.updated_at > remote.updated_at)
                });
                inner.synced.insert(remote.id.clone(), remote.clone());
                if !locally_deleted && !keep_local {
                    current.insert(remote.id.clone(), remote.clone());
                }
            }
            let remaining: std::collections::HashSet<&String> = listing.ids.iter().collect();
            let gone: Vec<String> = inner
                .synced
                .keys()
                .filter(|id| !remaining.contains(id))
                .cloned()
                .collect();
            for id in gone {
                if let Some(base) = inner.synced.remove(&id) {
                    if current.get(&id) == Some(&base) {
                        current.remove(&id);
                    }
                }
            }
        }
        if first || !listing.conversations.is_empty() || current.len() != latest.len() {
            let mut signal = self.conversations;
            signal.set(by_recent(current.into_values().collect()));
        }
        let mut status = self.status;
        if *status.peek() == SyncStatus::Loading {
            status.set(SyncStatus::Synced);
        }
        if listing.unreadable > 0 {
            let mut e = self.sync_error;
            e.set(format!("{} saved conversation(s) cannot be decrypted; the gateway's secret key may have changed.", listing.unreadable));
        }
    }

    fn pull_failed(&self, since: Option<f64>, message: String) {
        if since.is_none() {
            let (mut status, mut error) = (self.status, self.sync_error);
            status.set(SyncStatus::Error);
            error.set(message);
        }
    }

    pub async fn push(&self) {
        if !self.account || self.inner.borrow().since.is_none() {
            return;
        }
        {
            let mut inner = self.inner.borrow_mut();
            inner.save_gen += 1;
            if inner.saving {
                inner.save_again = true;
                return;
            }
        }
        let (save, remove) = self.changes();
        if save.is_empty() && remove.is_empty() {
            return;
        }
        let mut removed_turns = serde_json::Map::new();
        {
            let inner = self.inner.borrow();
            for item in save.iter().filter(|c| c.shared.is_some()) {
                let Some(base) = inner.synced.get(&item.id) else {
                    continue;
                };
                let gone: Vec<&String> = base
                    .turns
                    .iter()
                    .filter(|t| !item.turns.iter().any(|k| k.id == t.id))
                    .map(|t| &t.id)
                    .collect();
                if !gone.is_empty() {
                    removed_turns.insert(item.id.clone(), json!(gone));
                }
            }
        }
        self.inner.borrow_mut().saving = true;
        let mut status = self.status;
        status.set(SyncStatus::Saving);
        let body = json!({"save": save, "delete": remove, "removed_turns": removed_turns});
        let result = match api::post("/v1/veilgate/conversations/sync", &body).await {
            Ok(r) if r.ok() => Ok(()),
            Ok(r) => Err(r.error()),
            Err(e) => Err(e),
        };
        self.inner.borrow_mut().saving = false;
        match result {
            Ok(()) => {
                {
                    let mut inner = self.inner.borrow_mut();
                    for item in &save {
                        inner.synced.insert(item.id.clone(), item.clone());
                    }
                    for id in &remove {
                        inner.synced.remove(id);
                    }
                }
                status.set(SyncStatus::Synced);
                let mut error = self.sync_error;
                error.set(String::new());
                let keys = std::mem::take(&mut self.inner.borrow_mut().migration);
                if !keys.is_empty() {
                    if self.changes().0.is_empty() {
                        keys.iter().for_each(|k| local_remove(k));
                    } else {
                        self.inner.borrow_mut().migration = keys;
                    }
                }
            }
            Err(message) => {
                let mut error = self.sync_error;
                status.set(SyncStatus::Error);
                error.set(message);
                let retry = self.clone();
                spawn(async move {
                    sleep(RETRY_MS).await;
                    Box::pin(retry.push()).await;
                });
            }
        }
        let again = std::mem::take(&mut self.inner.borrow_mut().save_again);
        if again {
            Box::pin(self.push()).await;
        }
    }

    pub async fn flush(&self) {
        self.push().await;
    }

    pub async fn refresh_now(&self) {
        self.push().await;
        self.pull().await;
    }

    fn refresh(&self) {
        let visible = document().visibility_state() == web_sys::VisibilityState::Visible;
        if !visible || *self.busy.peek() {
            return;
        }
        let (save, remove) = self.changes();
        let store = self.clone();
        if self.inner.borrow().since.is_none() {
            spawn(async move {
                store.pull().await;
                store.push().await;
            });
        } else if save.is_empty() && remove.is_empty() {
            spawn(async move { store.pull().await });
        }
    }

    fn start_background(&self) {
        let ticker = self.clone();
        spawn(async move {
            let mut ticks = 0;
            loop {
                sleep(SHARED_REFRESH_MS).await;
                ticks += 1;
                let shared = ticker
                    .conversations
                    .peek()
                    .iter()
                    .any(|c| c.shared.is_some());
                if shared || ticks * SHARED_REFRESH_MS >= REFRESH_MS {
                    ticks = 0;
                    ticker.refresh();
                }
            }
        });
        let on_focus = self.clone();
        let refresh = Closure::<dyn FnMut()>::new(move || on_focus.refresh());
        let _ =
            window().add_event_listener_with_callback("focus", refresh.as_ref().unchecked_ref());
        let _ = document()
            .add_event_listener_with_callback("visibilitychange", refresh.as_ref().unchecked_ref());
        refresh.forget();
        let on_leave = self.clone();
        let leave = Closure::<dyn FnMut()>::new(move || {
            let (save, remove) = on_leave.changes();
            let Some(token) = api::token() else { return };
            if save.is_empty() && remove.is_empty() {
                return;
            }
            let body = json!({"save": save, "delete": remove}).to_string();
            if let Ok((request, _)) = api::build_request(
                "POST",
                "/v1/veilgate/conversations/sync",
                Some(&body),
                Some(&token),
                None,
            ) {
                let init = web_sys::RequestInit::new();
                init.set_method("POST");
                let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &true.into());
                let _ = window().fetch_with_request_and_init(&request, &init);
            }
        });
        let _ =
            window().add_event_listener_with_callback("pagehide", leave.as_ref().unchecked_ref());
        leave.forget();
    }
}
