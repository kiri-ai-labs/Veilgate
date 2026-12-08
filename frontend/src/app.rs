use std::{cell::RefCell, rc::Rc};

use dioxus::prelude::*;
use serde_json::{json, Value};
use wasm_bindgen::{closure::Closure, JsCast};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, ReadableStreamDefaultReader};

use crate::api::{self, User};
use crate::common::{Footer, Icon, Modal};
use crate::export::download_conversation;
use crate::flow::{ModelsStatus, RequestFlow};
use crate::memory::{request_messages, size, turn_messages, turns_to_remember, FOLD_CHUNK};
use crate::monitor::MonitorPanel;
use crate::prompt::{ConversationPromptDialog, PromptPanel};
use crate::request_log::{
    apply_event, fail_entry, finish_entry, new_entry, text_of, LogEntry, MAX_LOG_ENTRIES,
};
use crate::response::ResponsePanel;
use crate::settings::SettingsDialog;
use crate::share::ShareDialog;
use crate::shared::IMPORT_STORAGE;
use crate::sidebar::Sidebar;
use crate::store::{forget_local_history, use_store, Store};
use crate::types::{
    ChatResult, Conversation, ConversationMemory, ConversationTurn, Phase, PiiState, Provider,
    Routing, SettingsPage, SyncStatus, ToolCall, ToolOption,
};
use crate::util::{
    local_get, local_set, now_ms, random_hex, session_get, session_remove, sleep, window,
};

const PROVIDER_SELECTION_KEY: &str = "veilgate-provider-selection";
const THINKING_KEY: &str = "veilgate-thinking";
const AGENT_KEY: &str = "veilgate-agent";
const TOOLS_KEY: &str = "veilgate-tools";
const STREAM_FRAME_MS: u32 = 50;

#[derive(Clone, PartialEq)]
enum DeleteAction {
    Conversation(String),
    Turn(String, String),
    All,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Chat,
    Monitor,
}

#[derive(Clone, PartialEq)]
pub struct Notice {
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Copy)]
struct Ui {
    active_id: Signal<Option<String>>,
    prompt: Signal<String>,
    phase: Signal<Phase>,
    provider: Signal<Option<Provider>>,
    model: Signal<String>,
    streaming_text: Signal<String>,
    streaming_thinking: Signal<String>,
    streaming_tools: Signal<Vec<ToolCall>>,
    stats_version: Signal<u32>,
    pii: Signal<Option<PiiState>>,
    analysis_source: Signal<Option<String>>,
    fallback_from: Signal<Option<Provider>>,
    injection_signals: Signal<Vec<String>>,
    error: Signal<String>,
    view: Signal<View>,
    drawer_open: Signal<bool>,
    provider_selection: Signal<String>,
    thinking: Signal<String>,
    agent: Signal<String>,
    agents: Signal<Vec<(String, String)>>,
    request_log: Signal<Vec<LogEntry>>,
    draft_prompt: Signal<String>,
    memory_busy: Signal<bool>,
}

type AbortSlot = Rc<RefCell<Option<AbortController>>>;

fn read_json_list(key: &str) -> Vec<String> {
    local_get(key)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn provider_from(value: &Value, key: &str) -> Provider {
    Provider::from_name(value.get(key).and_then(Value::as_str).unwrap_or(""))
}

impl Ui {
    fn show_result(mut self, latest: Option<&ChatResult>) {
        self.phase.set(if latest.is_some() {
            Phase::Complete
        } else {
            Phase::Idle
        });
        self.provider.set(latest.map(|r| r.provider()));
        self.model
            .set(latest.map(|r| r.model.clone()).unwrap_or_default());
        self.pii.set(latest.map(PiiState::from_result));
        self.analysis_source
            .set(latest.and_then(|r| r.routing.analysis_source.clone()));
        self.fallback_from.set(
            latest
                .and_then(|r| r.routing.fallback_from.as_deref())
                .map(Provider::from_name),
        );
        self.injection_signals.set(
            latest
                .and_then(|r| r.routing.injection_signals.clone())
                .unwrap_or_default(),
        );
    }

    fn open_conversation(mut self, conversation: Option<&Conversation>) {
        self.active_id.set(conversation.map(|c| c.id.clone()));
        self.prompt.set(String::new());
        self.error.set(String::new());
        self.show_result(conversation.and_then(Conversation::latest_result));
    }

    fn log_update(mut self, id: &str, change: impl FnOnce(LogEntry) -> LogEntry) {
        let mut log = self.request_log.write();
        if let Some(slot) = log.iter_mut().find(|e| e.id == id) {
            *slot = change(slot.clone());
        }
    }
}

fn save_conversation(store: &Store, next: Conversation) {
    let mut list = store.conversations;
    let mut items = list.write();
    items.retain(|c| c.id != next.id);
    items.insert(
        0,
        Conversation {
            updated_at: now_ms(),
            ..next
        },
    );
}

fn update_turn(store: &Store, conversation_id: &str, turn_id: &str, result: Option<ChatResult>) {
    let mut list = store.conversations;
    let mut items = list.write();
    if let Some(conversation) = items.iter_mut().find(|c| c.id == conversation_id) {
        conversation.updated_at = now_ms();
        if let (Some(result), Some(turn)) = (
            result,
            conversation.turns.iter_mut().find(|t| t.id == turn_id),
        ) {
            turn.result = Some(result);
        }
    }
}

struct StreamState {
    streamed: String,
    thought: String,
    tools: Vec<ToolCall>,
    model: String,
    provider: Provider,
    timer_pending: bool,
    result: Option<ChatResult>,
    error: String,
}

fn handle_event(ui: Ui, state: &Rc<RefCell<StreamState>>, event: &Value) {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    let mut ui = ui;
    let mut s = state.borrow_mut();
    match kind {
        "analysis_started" => ui.phase.set(Phase::Analyzing),
        "analysis_completed" => {
            ui.phase.set(Phase::Analyzed);
            let source = event
                .get("source")
                .and_then(Value::as_str)
                .filter(|s| matches!(*s, "llm" | "rules" | "cache"))
                .map(String::from);
            ui.analysis_source.set(source);
            ui.pii.set(Some(PiiState {
                found: event
                    .get("contains_personal_data")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                types: event
                    .get("personal_data_types")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(text_of).collect())
                    .unwrap_or_default(),
                redacted: 0,
            }));
        }
        "routed" => {
            s.provider = provider_from(event, "provider");
            ui.provider.set(Some(s.provider));
            ui.phase.set(Phase::Routing);
            let redacted = event
                .get("redacted_values")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if let Some(p) = ui.pii.write().as_mut() {
                p.redacted = redacted;
            }
        }
        "guard" if event.get("kind").and_then(Value::as_str) == Some("injection") => {
            ui.injection_signals.set(
                event
                    .get("signals")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(text_of).collect())
                    .unwrap_or_default(),
            );
        }
        "fallback" => {
            ui.fallback_from.set(Some(provider_from(event, "from")));
            s.provider = provider_from(event, "to");
            ui.provider.set(Some(s.provider));
        }
        "generation_started" => {
            s.provider = provider_from(event, "provider");
            s.model = event.get("model").map(text_of).unwrap_or_default();
            ui.provider.set(Some(s.provider));
            ui.model.set(s.model.clone());
            ui.phase.set(Phase::Generating);
        }
        "reset" => {
            s.streamed.clear();
            s.thought.clear();
            ui.streaming_text.set(String::new());
            ui.streaming_thinking.set(String::new());
        }
        "thinking_delta" => {
            s.thought
                .push_str(&event.get("content").map(text_of).unwrap_or_default());
            ui.streaming_thinking.set(s.thought.clone());
        }
        "tool_call" => {
            s.tools.push(ToolCall {
                id: event.get("id").map(text_of).unwrap_or_default(),
                name: event.get("name").map(text_of).unwrap_or_default(),
                arguments: event.get("arguments").map(text_of).unwrap_or_default(),
                ..Default::default()
            });
            ui.streaming_tools.set(s.tools.clone());
        }
        "tool_result" => {
            let id = event.get("id").map(text_of).unwrap_or_default();
            if let Some(call) = s.tools.iter_mut().find(|c| c.id == id) {
                call.ok = Some(event.get("ok").and_then(Value::as_bool).unwrap_or(false));
                call.content = Some(event.get("content").map(text_of).unwrap_or_default());
                ui.streaming_tools.set(s.tools.clone());
            }
        }
        "delta" => {
            s.streamed
                .push_str(&event.get("content").map(text_of).unwrap_or_default());
            if !s.timer_pending {
                s.timer_pending = true;
                let state = state.clone();
                spawn(async move {
                    sleep(STREAM_FRAME_MS).await;
                    let text = {
                        let mut s = state.borrow_mut();
                        s.timer_pending = false;
                        s.streamed.clone()
                    };
                    ui.streaming_text.set(text);
                });
            }
        }
        "result" => {
            s.result = event
                .get("data")
                .and_then(|d| serde_json::from_value(d.clone()).ok())
        }
        "error" => {
            s.error = event
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("The model request failed.")
                .to_string()
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_stream(
    ui: Ui,
    store: &Store,
    controller: &AbortController,
    state: &Rc<RefCell<StreamState>>,
    mut conversation: Conversation,
    kept: &[ConversationTurn],
    turn: &ConversationTurn,
    log_id: &str,
    config: &Value,
) -> Result<ChatResult, String> {
    let signal = controller.signal();
    let with_turn = |c: &Conversation| Conversation {
        turns: kept.iter().cloned().chain([turn.clone()]).collect(),
        ..c.clone()
    };

    if let Some((from, to)) = turns_to_remember(&conversation, turn) {
        let mut busy = ui.memory_busy;
        busy.set(true);
        let mut start = from;
        while start < to {
            let mut end = start + 1;
            let mut chars = size(&conversation.turns[start]);
            while end < to && chars + size(&conversation.turns[end]) <= FOLD_CHUNK {
                chars += size(&conversation.turns[end]);
                end += 1;
            }
            let body = json!({"previous": conversation.memory.as_ref().map(|m| m.text.clone()).unwrap_or_default(), "messages": turn_messages(&conversation.turns[start..end])});
            let response = api::fetch_raw(
                "POST",
                "/v1/veilgate/memory",
                Some(body.to_string()),
                api::token(),
                Some(&signal),
            )
            .await?;
            let reply = api::reply_of(&response).await;
            if !reply.ok() {
                return Err(format!(
                    "Could not update the conversation memory: {}",
                    reply.error()
                ));
            }
            let memory: Value = reply.json()?;
            conversation.memory = Some(ConversationMemory {
                text: memory.get("memory").map(text_of).unwrap_or_default(),
                covered_turns: end,
                updated_at: now_ms(),
            });
            save_conversation(store, with_turn(&conversation));
            start = end;
        }
        busy.set(false);
    }

    let mut turns = kept.to_vec();
    turns.push(turn.clone());
    let mut body = json!({
        "messages": request_messages(&conversation, &turns),
        "provider_selection": (ui.provider_selection)(),
        "temperature": 0.2,
        "conversation_prompt": conversation.prompt.clone().unwrap_or_default(),
    });
    let thinking = (ui.thinking)();
    if thinking != "default" {
        body["thinking"] = json!(thinking);
    }
    let agent = (ui.agent)();
    if !agent.is_empty() && (ui.agents)().iter().any(|(id, _)| *id == agent) {
        body["agent"] = json!(agent);
    }
    let tools = config.get("tools").cloned().unwrap_or(Value::Null);
    if tools.as_array().is_some_and(|t| !t.is_empty()) {
        body["tools"] = tools;
    }

    let response = api::fetch_raw(
        "POST",
        "/v1/veilgate/chat/stream",
        Some(body.to_string()),
        api::token(),
        Some(&signal),
    )
    .await?;
    if !response.ok() {
        let reply = api::reply_of(&response).await;
        return Err(if reply.status == 401 {
            "Your session has ended. Sign in again.".to_string()
        } else {
            reply.error()
        });
    }
    let stream = response
        .body()
        .ok_or("The server did not return a progress stream.")?;
    let reader: ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    let mut buffer: Vec<u8> = Vec::new();
    let dispatch = |line: &[u8]| {
        let text = String::from_utf8_lossy(line);
        if text.trim().is_empty() {
            return;
        }
        if let Ok(event) = serde_json::from_str::<Value>(&text) {
            ui.log_update(log_id, |entry| apply_event(entry, &event));
            handle_event(ui, state, &event);
        }
    };
    loop {
        let chunk = JsFuture::from(reader.read())
            .await
            .map_err(|_| "Cannot reach the gateway.".to_string())?;
        let done = js_sys::Reflect::get(&chunk, &"done".into())
            .ok()
            .and_then(|d| d.as_bool())
            .unwrap_or(true);
        if let Ok(value) = js_sys::Reflect::get(&chunk, &"value".into()) {
            if !value.is_undefined() {
                buffer.extend(js_sys::Uint8Array::new(&value).to_vec());
            }
        }
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();
            dispatch(&line);
        }
        if done {
            break;
        }
    }
    dispatch(&buffer);
    let (error, result) = {
        let mut s = state.borrow_mut();
        (std::mem::take(&mut s.error), s.result.take())
    };
    if !error.is_empty() {
        return Err(error);
    }
    result.ok_or_else(|| "The gateway closed the connection without a model response.".to_string())
}

async fn send_turn(
    mut ui: Ui,
    store: Store,
    abort: AbortSlot,
    user: Option<User>,
    tools: Vec<String>,
    text: String,
    replace_from: Option<usize>,
) {
    let user_text = text.trim().to_string();
    if user_text.is_empty() || (ui.phase)().busy() {
        return;
    }
    let active = (ui.active_id)();
    let existing = store
        .conversations
        .peek()
        .iter()
        .find(|c| Some(&c.id) == active.as_ref())
        .cloned();
    let conversation_id = existing
        .as_ref()
        .map_or_else(|| random_hex(16), |c| c.id.clone());
    let turn_id = random_hex(16);
    let draft = (ui.draft_prompt)();
    let base = existing.clone().unwrap_or_else(|| Conversation {
        id: conversation_id.clone(),
        title: user_text.chars().take(36).collect(),
        updated_at: now_ms(),
        prompt: (!draft.is_empty()).then(|| draft.clone()),
        ..Default::default()
    });
    if existing.is_none() {
        ui.draft_prompt.set(String::new());
    }
    let kept: Vec<ConversationTurn> = match replace_from {
        None => base.turns.clone(),
        Some(i) => base.turns[..i.min(base.turns.len())].to_vec(),
    };
    let memory = base
        .memory
        .clone()
        .filter(|m| m.covered_turns <= kept.len());
    let conversation = Conversation {
        turns: kept.clone(),
        memory,
        ..base.clone()
    };
    let turn = ConversationTurn {
        id: turn_id.clone(),
        user: user_text.clone(),
        author: base
            .shared
            .as_ref()
            .and(user.as_ref())
            .map(|u| u.username.clone()),
        ..Default::default()
    };

    save_conversation(
        &store,
        Conversation {
            turns: kept.iter().cloned().chain([turn.clone()]).collect(),
            ..conversation.clone()
        },
    );
    ui.active_id.set(Some(conversation_id.clone()));
    ui.prompt.set(String::new());
    ui.streaming_text.set(String::new());
    ui.streaming_thinking.set(String::new());
    ui.streaming_tools.set(Vec::new());
    ui.phase.set(Phase::Sending);
    ui.provider.set(None);
    ui.model.set(String::new());
    ui.pii.set(None);
    ui.analysis_source.set(None);
    ui.fallback_from.set(None);
    ui.injection_signals.set(Vec::new());
    ui.error.set(String::new());

    let Ok(controller) = AbortController::new() else {
        return;
    };
    *abort.borrow_mut() = Some(controller.clone());
    let log_id = random_hex(16);
    {
        let mut log = ui.request_log.write();
        log.insert(
            0,
            new_entry(log_id.clone(), &user_text, &(ui.provider_selection)()),
        );
        log.truncate(MAX_LOG_ENTRIES);
    }
    let state = Rc::new(RefCell::new(StreamState {
        streamed: String::new(),
        thought: String::new(),
        tools: Vec::new(),
        model: String::new(),
        provider: Provider::Local,
        timer_pending: false,
        result: None,
        error: String::new(),
    }));

    let config = json!({"tools": tools});
    let outcome = run_stream(
        ui,
        &store,
        &controller,
        &state,
        conversation,
        &kept,
        &turn,
        &log_id,
        &config,
    )
    .await;
    let aborted = controller.signal().aborted();
    *abort.borrow_mut() = None;
    ui.memory_busy.set(false);
    ui.streaming_text.set(String::new());
    ui.streaming_thinking.set(String::new());
    ui.streaming_tools.set(Vec::new());
    ui.stats_version.set((ui.stats_version)() + 1);

    match outcome {
        Ok(result) => {
            ui.log_update(&log_id, |entry| finish_entry(entry, &result));
            let tools = std::mem::take(&mut state.borrow_mut().tools);
            let mut saved = result.clone();
            saved.routing.redactions = None;
            if !tools.is_empty() {
                saved.tools = Some(tools);
            }
            update_turn(&store, &conversation_id, &turn_id, Some(saved));
            ui.provider.set(Some(result.provider()));
            ui.model.set(result.model.clone());
            ui.pii.set(Some(PiiState::from_result(&result)));
            ui.analysis_source
                .set(result.routing.analysis_source.clone());
            ui.fallback_from.set(
                result
                    .routing
                    .fallback_from
                    .as_deref()
                    .map(Provider::from_name),
            );
            ui.phase.set(Phase::Complete);
        }
        Err(message) => {
            let message = if aborted {
                "stopped by the user".to_string()
            } else {
                message
            };
            ui.log_update(&log_id, |entry| fail_entry(entry, &message, aborted));
            let (streamed, model, provider) = {
                let s = state.borrow();
                (s.streamed.clone(), s.model.clone(), s.provider)
            };
            if !streamed.is_empty() {
                update_turn(
                    &store,
                    &conversation_id,
                    &turn_id,
                    Some(ChatResult {
                        content: streamed,
                        model,
                        provider: provider.name().into(),
                        stopped: Some(true),
                        routing: Routing::default(),
                        ..Default::default()
                    }),
                );
                if aborted {
                    ui.phase.set(Phase::Complete);
                } else {
                    ui.error
                        .set(format!("{message} The answer above is incomplete."));
                    ui.phase.set(Phase::Failed);
                }
                return;
            }
            {
                let mut list = store.conversations;
                for item in list.write().iter_mut().filter(|c| c.id == conversation_id) {
                    match replace_from {
                        None => item.turns.retain(|t| t.id != turn_id),
                        Some(_) => {
                            item.turns = base.turns.clone();
                            item.memory = base.memory.clone();
                        }
                    }
                }
            }
            ui.prompt.set(user_text);
            if aborted {
                ui.phase.set(Phase::Idle);
            } else {
                ui.error.set(message);
                ui.phase.set(Phase::Failed);
            }
        }
    }
}

#[component]
pub fn App(
    user: Option<User>,
    on_sign_out: EventHandler<()>,
    on_account_deleted: EventHandler<()>,
    on_user_change: EventHandler<User>,
    notice: Option<Notice>,
    on_dismiss_notice: EventHandler<()>,
) -> Element {
    let ui = Ui {
        active_id: use_signal(|| None),
        prompt: use_signal(String::new),
        phase: use_signal(|| Phase::Idle),
        provider: use_signal(|| None),
        model: use_signal(String::new),
        streaming_text: use_signal(String::new),
        streaming_thinking: use_signal(String::new),
        streaming_tools: use_signal(Vec::new),
        stats_version: use_signal(|| 0),
        pii: use_signal(|| None),
        analysis_source: use_signal(|| None),
        fallback_from: use_signal(|| None),
        injection_signals: use_signal(Vec::new),
        error: use_signal(String::new),
        view: use_signal(|| View::Chat),
        drawer_open: use_signal(|| false),
        provider_selection: use_signal(|| {
            local_get(PROVIDER_SELECTION_KEY)
                .filter(|v| v == "local" || v == "cloud")
                .unwrap_or_else(|| "auto".into())
        }),
        thinking: use_signal(|| {
            local_get(THINKING_KEY)
                .filter(|v| matches!(v.as_str(), "off" | "low" | "medium" | "high"))
                .unwrap_or_else(|| "default".into())
        }),
        agent: use_signal(|| local_get(AGENT_KEY).unwrap_or_default()),
        agents: use_signal(Vec::new),
        request_log: use_signal(Vec::new),
        draft_prompt: use_signal(String::new),
        memory_busy: use_signal(|| false),
    };
    let mut ui_mut = ui;
    let mut configured = use_signal(|| (String::new(), String::new()));
    let mut models_ready = use_signal(|| true);
    let mut models_status = use_signal(|| ModelsStatus::Loading);
    let mut delete_action = use_signal(|| None::<DeleteAction>);
    let mut tool_options = use_signal(|| None::<Vec<ToolOption>>);
    let mut enabled_tools = use_signal(|| read_json_list(TOOLS_KEY));
    let mut share_open = use_signal(|| false);
    let mut prompt_open = use_signal(|| false);
    let mut settings_page = use_signal(|| None::<SettingsPage>);
    let mut models_version = use_signal(|| 0u32);
    let mut copy_notice = use_signal(|| None::<String>);
    let abort: AbortSlot = use_hook(|| Rc::new(RefCell::new(None)));

    let busy = use_memo(move || (ui.phase)().busy());
    let store = use_store(user.clone(), busy);
    use_context_provider(|| store.clone());

    use_effect(move || {
        local_set(
            TOOLS_KEY,
            &serde_json::to_string(&enabled_tools()).unwrap_or_default(),
        )
    });
    use_effect(move || local_set(AGENT_KEY, &(ui.agent)()));
    use_effect(move || local_set(THINKING_KEY, &(ui.thinking)()));
    use_effect(move || local_set(PROVIDER_SELECTION_KEY, &(ui.provider_selection)()));

    let settings_open = settings_page().is_some();
    let user_id = user.as_ref().map(|u| u.id.clone());
    use_effect(use_reactive!(|(settings_open, user_id)| {
        let _ = &user_id;
        if settings_open {
            return;
        }
        spawn(async move {
            let Ok(body) = api::load::<Value>("/v1/veilgate/tools").await else {
                return;
            };
            let pairs = |key: &str| -> Vec<(String, String)> {
                body.get(key)
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|t| (text_of(&t["name"]), text_of(&t["description"])))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            ui_mut.agents.set(
                body.get("agents")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|t| (text_of(&t["id"]), text_of(&t["name"])))
                            .collect()
                    })
                    .unwrap_or_default(),
            );
            let mut options: Vec<ToolOption> = Vec::new();
            if body.get("enabled").and_then(Value::as_bool) != Some(false) {
                options.extend(pairs("builtin").into_iter().map(|(name, description)| {
                    ToolOption {
                        name,
                        description,
                        group: "builtin",
                    }
                }));
                options.extend(
                    pairs("tools")
                        .into_iter()
                        .map(|(name, description)| ToolOption {
                            name,
                            description,
                            group: "tool",
                        }),
                );
                for server in body
                    .get("mcp")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    let count = server
                        .get("tools")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    let extra = server
                        .get("description")
                        .and_then(Value::as_str)
                        .filter(|d| !d.is_empty())
                        .map(|d| format!(" · {d}"))
                        .unwrap_or_default();
                    options.push(ToolOption {
                        name: text_of(&server["name"]),
                        description: format!(
                            "{count} tool{}{extra}",
                            if count == 1 { "" } else { "s" }
                        ),
                        group: "mcp",
                    });
                }
            }
            let current = enabled_tools.peek().clone();
            if current
                .iter()
                .any(|n| !options.iter().any(|o| &o.name == n))
            {
                enabled_tools.set(
                    current
                        .into_iter()
                        .filter(|n| options.iter().any(|o| &o.name == n))
                        .collect(),
                );
            }
            tool_options.set(Some(options));
        });
    }));

    use_effect(use_reactive!(|models_version| {
        let _ = models_version;
        spawn(async move {
            match api::load::<Value>("/v1/veilgate/config").await {
                Ok(data)
                    if data.get("local_model").is_some_and(Value::is_string)
                        && data.get("cloud_model").is_some_and(Value::is_string) =>
                {
                    models_ready
                        .set(data.get("configured").and_then(Value::as_bool) != Some(false));
                    configured.set((
                        text_of(&data["local_model"]).trim().to_string(),
                        text_of(&data["cloud_model"]).trim().to_string(),
                    ));
                    models_status.set(ModelsStatus::Loaded);
                }
                _ => models_status.set(ModelsStatus::Error),
            }
        });
    }));

    let pending_copy = use_hook(|| {
        let stored = session_get(IMPORT_STORAGE);
        session_remove(IMPORT_STORAGE);
        stored
            .and_then(|s| serde_json::from_str::<Conversation>(&s).ok())
            .filter(|c| !c.id.is_empty())
    });
    let copy_handled = use_hook(|| Rc::new(RefCell::new(false)));
    {
        let store = store.clone();
        use_effect(move || {
            let status = (store.status)();
            let list = (store.conversations)();
            let Some(copy) = pending_copy.clone() else {
                return;
            };
            if *copy_handled.borrow() || status == SyncStatus::Loading {
                return;
            }
            *copy_handled.borrow_mut() = true;
            let owner = copy.shared_from.as_ref().map(|s| s.owner.clone());
            let earlier = list
                .iter()
                .find(|c| {
                    c.shared_from.is_some()
                        && c.shared_from.as_ref().map(|s| &s.id)
                            == copy.shared_from.as_ref().map(|s| &s.id)
                })
                .cloned();
            if let Some(earlier) = earlier {
                ui_mut.open_conversation(Some(&earlier));
                copy_notice.set(Some(
                    "You already have a copy of this conversation; it is open below.".into(),
                ));
                return;
            }
            let mut conversations = store.conversations;
            conversations.write().insert(0, copy.clone());
            ui_mut.open_conversation(Some(&copy));
            let name = owner
                .clone()
                .map(|o| format!("{o}’s"))
                .unwrap_or_else(|| "a shared".into());
            copy_notice.set(Some(format!("This is your own copy of {name} conversation. Continue it below; {} will not see what you add.", owner.unwrap_or_else(|| "they".into()))));
        });
    }

    let select_conversation = {
        let store = store.clone();
        move |id: String| {
            if busy() {
                return;
            }
            let selected = store
                .conversations
                .peek()
                .iter()
                .find(|c| c.id == id)
                .cloned();
            ui_mut.open_conversation(selected.as_ref());
            ui_mut.view.set(View::Chat);
            ui_mut.drawer_open.set(false);
        }
    };
    let new_conversation = Callback::new(move |()| {
        if busy() {
            return;
        }
        ui_mut.open_conversation(None);
        ui_mut.view.set(View::Chat);
        ui_mut.drawer_open.set(false);
    });
    use_hook(move || {
        let handler = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |event: web_sys::KeyboardEvent| {
                if (event.meta_key() || event.ctrl_key()) && event.key().to_lowercase() == "k" {
                    event.prevent_default();
                    new_conversation.call(());
                }
                if event.key() == "Escape" {
                    delete_action.set(None);
                    ui_mut.drawer_open.set(false);
                    settings_page.set(None);
                }
            },
        );
        let _ =
            window().add_event_listener_with_callback("keydown", handler.as_ref().unchecked_ref());
        handler.forget();
    });

    let active_conversation = {
        let active = (ui.active_id)();
        store
            .conversations
            .read()
            .iter()
            .find(|c| Some(&c.id) == active.as_ref())
            .cloned()
    };
    let turns = active_conversation
        .as_ref()
        .map(|c| c.turns.clone())
        .unwrap_or_default();
    let conversation_prompt = active_conversation.as_ref().map_or_else(
        || (ui.draft_prompt)(),
        |c| c.prompt.clone().unwrap_or_default(),
    );

    let perform_delete = {
        let store = store.clone();
        move |_| {
            let Some(action) = delete_action() else {
                return;
            };
            if busy() {
                return;
            }
            let mut conversations = store.conversations;
            let active = (ui.active_id)();
            let current = conversations.peek().clone();
            let restore = |list: &[Conversation]| ui_mut.open_conversation(list.first());
            match action {
                DeleteAction::All => {
                    let kept: Vec<Conversation> =
                        current.into_iter().filter(|c| c.shared.is_some()).collect();
                    conversations.set(kept.clone());
                    restore(&kept);
                }
                DeleteAction::Conversation(id) => {
                    let remaining: Vec<Conversation> =
                        current.into_iter().filter(|c| c.id != id).collect();
                    conversations.set(remaining.clone());
                    if active.as_deref() == Some(id.as_str()) {
                        restore(&remaining);
                    }
                }
                DeleteAction::Turn(id, turn_id) => {
                    if let Some(target) = current.iter().find(|c| c.id == id).cloned() {
                        let left: Vec<ConversationTurn> = target
                            .turns
                            .iter()
                            .filter(|t| t.id != turn_id)
                            .cloned()
                            .collect();
                        if !left.is_empty() || target.shared.is_some() {
                            let updated = Conversation {
                                turns: left,
                                updated_at: now_ms(),
                                ..target.clone()
                            };
                            for item in conversations.write().iter_mut().filter(|c| c.id == id) {
                                *item = updated.clone();
                            }
                            if active.as_deref() == Some(id.as_str()) {
                                ui_mut.open_conversation(Some(&updated));
                            }
                        } else {
                            let remaining: Vec<Conversation> =
                                current.into_iter().filter(|c| c.id != id).collect();
                            conversations.set(remaining.clone());
                            if active.as_deref() == Some(id.as_str()) {
                                restore(&remaining);
                            }
                        }
                    }
                }
            }
            delete_action.set(None);
        }
    };

    let send_feedback = {
        let store = store.clone();
        move |(turn_id, rating): (String, i8)| {
            let Some(conversation_id) = (ui.active_id)() else {
                return;
            };
            let request_id = store
                .conversations
                .peek()
                .iter()
                .find(|c| c.id == conversation_id)
                .and_then(|c| c.turns.iter().find(|t| t.id == turn_id))
                .and_then(|t| t.result.as_ref())
                .and_then(|r| r.id.clone());
            let Some(request_id) = request_id else { return };
            let mut conversations = store.conversations;
            for turn in conversations
                .write()
                .iter_mut()
                .filter(|c| c.id == conversation_id)
                .flat_map(|c| c.turns.iter_mut())
                .filter(|t| t.id == turn_id)
            {
                turn.feedback = Some(rating);
            }
            spawn(async move {
                let _ = api::call(
                    "POST",
                    "/v1/veilgate/feedback",
                    Some(json!({"request_id": request_id, "rating": rating})),
                )
                .await;
                ui_mut.stats_version.set((ui_mut.stats_version)() + 1);
            });
        }
    };

    let start_send = {
        let store = store.clone();
        let abort = abort.clone();
        let user = user.clone();
        move |text: String, replace_from: Option<usize>| {
            let (store, abort, user) = (store.clone(), abort.clone(), user.clone());
            let tools = enabled_tools.peek().clone();
            spawn(send_turn(ui, store, abort, user, tools, text, replace_from));
        }
    };
    let on_submit = {
        let start_send = start_send.clone();
        move |_| start_send((ui.prompt)(), None)
    };
    let on_regenerate = {
        let (start_send, turns) = (start_send.clone(), turns.clone());
        move |turn_id: String| {
            if let Some(index) = turns.iter().position(|t| t.id == turn_id) {
                start_send(turns[index].user.clone(), Some(index));
            }
        }
    };
    let on_edit = {
        let (start_send, turns) = (start_send.clone(), turns.clone());
        move |(turn_id, text): (String, String)| {
            if let Some(index) = turns.iter().position(|t| t.id == turn_id) {
                start_send(text, Some(index));
            }
        }
    };
    let on_stop = {
        let abort = abort.clone();
        move |_| {
            if let Some(controller) = abort.borrow().as_ref() {
                controller.abort();
            }
        }
    };

    let phase = (ui.phase)();
    let is_busy = busy();
    let view = (ui.view)();
    let flow_status = if is_busy {
        "active"
    } else if phase == Phase::Failed {
        "failed"
    } else if phase == Phase::Complete {
        "complete"
    } else {
        ""
    };
    let layout_class = format!(
        "app-layout view-{} {}",
        if view == View::Chat {
            "chat"
        } else {
            "monitor"
        },
        if (ui.drawer_open)() {
            "drawer-open"
        } else {
            ""
        }
    );
    let conversations = (store.conversations)();
    let (local_model, cloud_model) = configured();
    let status = models_status();
    let setup = if models_ready() {
        None
    } else if user.as_ref().is_some_and(|u| !u.is_admin) {
        Some("member")
    } else {
        Some("admin")
    };
    let deleting_shared = match delete_action() {
        Some(DeleteAction::Conversation(id)) | Some(DeleteAction::Turn(id, _)) => conversations
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.shared.clone()),
        _ => None,
    };
    let delete_title = match delete_action() {
        Some(DeleteAction::All) => "Clear all conversations?".to_string(),
        Some(DeleteAction::Turn(..)) => "Delete this exchange?".to_string(),
        Some(DeleteAction::Conversation(_)) => match &deleting_shared {
            Some(s) if s.role == "owner" => "Delete this shared chat for everyone?".to_string(),
            Some(_) => "Leave this shared chat?".to_string(),
            None => "Delete this conversation?".to_string(),
        },
        None => String::new(),
    };
    let delete_text = match delete_action() {
        Some(DeleteAction::All) => {
            if user.is_some() {
                "Every conversation in your account will be permanently deleted, on every device. Shared chats are kept.".to_string()
            } else {
                "Every conversation saved on this device will be permanently deleted.".to_string()
            }
        }
        Some(DeleteAction::Conversation(_)) if deleting_shared.is_some() => {
            match &deleting_shared {
                Some(s) if s.role == "owner" => format!(
                    "It is removed for {} other member(s) too.",
                    s.members.len().saturating_sub(1)
                ),
                _ => "It disappears from your list; the others keep it.".to_string(),
            }
        }
        _ => {
            if user.is_some() {
                "This removes it from your history on every device.".to_string()
            } else {
                "This removes it from the history saved on this device.".to_string()
            }
        }
    };
    let turn_count = turns.len();
    let active_id = (ui.active_id)();
    let last_result = active_conversation
        .as_ref()
        .and_then(|c| c.latest_result().cloned());
    let _ = last_result;

    rsx! {
        div { class: "{layout_class}",
            header { class: "mobile-bar",
                button { class: "icon-button menu-button", onclick: move |_| ui_mut.drawer_open.set(true), "aria-label": "Open conversation history", "aria-expanded": "{(ui.drawer_open)()}",
                    Icon { d: "M4 7h16M4 12h16M4 17h10" }
                }
                span { class: "mobile-title", "veilgate" span { class: "brand-dot", "." } small { "AI GATEWAY" } }
                button { class: "icon-button new-chat-mini", onclick: move |_| new_conversation.call(()), disabled: is_busy, "aria-label": "New conversation", title: "New conversation", "+" }
            }
            Sidebar {
                active_id: active_id.clone(),
                busy: is_busy,
                user: user.clone(),
                on_new: move |_| new_conversation.call(()),
                on_select: select_conversation,
                on_delete: move |id| delete_action.set(Some(DeleteAction::Conversation(id))),
                on_clear_all: move |_| delete_action.set(Some(DeleteAction::All)),
                on_close: move |_| ui_mut.drawer_open.set(false),
                on_open_settings: move |page| { settings_page.set(Some(page)); ui_mut.drawer_open.set(false); },
            }
            div { class: "drawer-scrim", onclick: move |_| ui_mut.drawer_open.set(false), "aria-hidden": "true" }
            nav { class: "view-tabs", role: "tablist", "aria-label": "Switch view",
                button { role: "tab", class: if view == View::Chat { "selected" } else { "" }, onclick: move |_| ui_mut.view.set(View::Chat),
                    i { "aria-hidden": "true", "#" } "Chat"
                    if turn_count > 0 { small { "{turn_count}" } }
                }
                button { role: "tab", class: if view == View::Monitor { "selected" } else { "" }, onclick: move |_| ui_mut.view.set(View::Monitor),
                    i { "aria-hidden": "true", "⇄" } "Routing monitor" span { class: "tab-status {flow_status}" }
                }
            }
            main { class: "workspace-area",
                section { class: "workspace-title", "aria-label": "Workspace title",
                    span { class: "eyebrow", "SECURE MODEL ROUTING" }
                    h1 { "Every request, " span { "on the right route." } }
                    p { "Analyzed on this machine first, then handled by the right model." }
                }
                section { class: "workspace-content",
                    RequestFlow {
                        phase,
                        provider: (ui.provider)(),
                        provider_selection: (ui.provider_selection)(),
                        model: (ui.model)(),
                        local_model: local_model.clone(),
                        cloud_model: cloud_model.clone(),
                        models_status: status,
                        pii: (ui.pii)(),
                        analysis_source: (ui.analysis_source)(),
                        fallback_from: (ui.fallback_from)(),
                        injection_signals: (ui.injection_signals)(),
                    }
                    MonitorPanel { conversations: conversations.clone(), phase, refresh_key: (ui.stats_version)(), log: (ui.request_log)(), on_clear_log: move |_| ui_mut.request_log.set(Vec::new()) }
                }
                Footer {}
            }
            section { class: "chat-column",
                ResponsePanel {
                    user: user.clone(),
                    turns: turns.clone(),
                    memory: active_conversation.as_ref().and_then(|c| c.memory.clone()),
                    busy: is_busy,
                    memory_busy: (ui.memory_busy)(),
                    streaming_text: (ui.streaming_text)(),
                    streaming_thinking: (ui.streaming_thinking)(),
                    streaming_tools: (ui.streaming_tools)(),
                    on_feedback: send_feedback,
                    on_delete_turn: move |turn_id| if let Some(id) = (ui.active_id)() { delete_action.set(Some(DeleteAction::Turn(id, turn_id))) },
                    on_regenerate,
                    on_edit,
                    on_export: {
                        let active = active_conversation.clone();
                        move |format| if let Some(c) = &active { download_conversation(c, format) }
                    },
                    setup,
                    on_open_models: move |_| settings_page.set(Some(SettingsPage::Models)),
                    shared: active_conversation.as_ref().and_then(|c| c.shared.clone()),
                    on_share: user.as_ref().map(|_| EventHandler::new(move |_| share_open.set(true))),
                }
                PromptPanel {
                    prompt: (ui.prompt)(),
                    busy: is_busy,
                    error: (ui.error)(),
                    provider_selection: (ui.provider_selection)(),
                    cloud_available: status != ModelsStatus::Loaded || !cloud_model.is_empty(),
                    on_prompt_change: move |v| ui_mut.prompt.set(v),
                    on_provider_change: move |v| ui_mut.provider_selection.set(v),
                    on_submit,
                    on_stop,
                    on_clear: move |_| ui_mut.prompt.set(String::new()),
                    prompt_set: !conversation_prompt.is_empty(),
                    on_open_prompt: user.as_ref().map(|_| EventHandler::new(move |_| prompt_open.set(true))),
                    thinking: (ui.thinking)(),
                    on_thinking_change: move |v| ui_mut.thinking.set(v),
                    agents: (ui.agents)(),
                    agent: (ui.agent)(),
                    on_agent_change: move |v| ui_mut.agent.set(v),
                    tool_options: tool_options(),
                    enabled_tools: enabled_tools(),
                    on_tools_change: move |names| enabled_tools.set(names),
                    on_open_tools: move |_| settings_page.set(Some(SettingsPage::Tools)),
                }
            }
            if prompt_open() {
                ConversationPromptDialog {
                    prompt: conversation_prompt.clone(),
                    on_close: move |_| prompt_open.set(false),
                    on_save: {
                        let store = store.clone();
                        move |next: String| {
                            if let Some(id) = (ui.active_id)() {
                                let mut conversations = store.conversations;
                                for item in conversations.write().iter_mut().filter(|c| c.id == id) {
                                    item.prompt = (!next.is_empty()).then(|| next.clone());
                                }
                            } else {
                                ui_mut.draft_prompt.set(next);
                            }
                            prompt_open.set(false);
                        }
                    },
                }
            }
            if let Some(page) = settings_page() {
                SettingsDialog {
                    user: user.clone(),
                    page,
                    on_page_change: move |p| settings_page.set(Some(p)),
                    on_user_change: move |u| on_user_change.call(u),
                    on_sign_out: {
                        let store = store.clone();
                        move |_| {
                            let store = store.clone();
                            spawn(async move {
                                store.flush().await;
                                on_sign_out.call(());
                            });
                        }
                    },
                    on_close: move |_| settings_page.set(None),
                    on_models_saved: move |_| models_version.set(models_version() + 1),
                    on_account_deleted: {
                        let user = user.clone();
                        move |_| {
                            forget_local_history(user.as_ref());
                            on_account_deleted.call(());
                        }
                    },
                }
            }
            if share_open() {
                if let (Some(conversation), Some(account)) = (active_conversation.clone(), user.clone()) {
                    ShareDialog {
                        conversation: conversation.clone(),
                        user: account,
                        on_close: move |_| share_open.set(false),
                        on_shared_chat: {
                            let store = store.clone();
                            let old_id = conversation.id.clone();
                            move |chat_id: String| {
                                let mut conversations = store.conversations;
                                conversations.write().retain(|c| c.id != old_id);
                                ui_mut.active_id.set(Some(chat_id));
                                share_open.set(false);
                                let store = store.clone();
                                spawn(async move { store.refresh_now().await });
                            }
                        },
                        on_membership_changed: {
                            let store = store.clone();
                            move |_| {
                                let store = store.clone();
                                spawn(async move { store.refresh_now().await });
                            }
                        },
                    }
                }
            }
            if let Some(n) = notice.clone() {
                div { class: if n.ok { "toast ok" } else { "toast error" }, role: "status", span { "{n.message}" } button { class: "icon-button", onclick: move |_| on_dismiss_notice.call(()), "aria-label": "Dismiss", "×" } }
            } else if let Some(message) = copy_notice() {
                div { class: "toast ok", role: "status", span { "{message}" } button { class: "icon-button", onclick: move |_| copy_notice.set(None), "aria-label": "Dismiss", "×" } }
            }
            if delete_action().is_some() {
                Modal { on_close: move |_| delete_action.set(None),
                    section { class: "confirm-modal", role: "alertdialog", "aria-modal": "true", "aria-labelledby": "delete-title", "aria-describedby": "delete-description",
                        span { class: "modal-icon", Icon { d: "M4.5 7h15M9 7V4.8h6V7m2.5 0-.8 12h-9.4l-.8-12m4 3.5v5m3-5v5" } }
                        span { class: "eyebrow", "DELETE CONFIRMATION" }
                        h2 { id: "delete-title", "{delete_title}" }
                        p { id: "delete-description", "{delete_text}" }
                        div { class: "modal-actions",
                            button { class: "cancel-button", onclick: move |_| delete_action.set(None), "Cancel" }
                            button { class: "danger-button", onclick: perform_delete, "Delete" }
                        }
                    }
                }
            }
        }
    }
}
