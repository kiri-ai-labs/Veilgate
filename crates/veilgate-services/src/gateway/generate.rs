use std::sync::Arc;
use std::time::Duration;

use async_stream::try_stream;
use futures_util::{Stream, StreamExt};
use serde_json::{Map, Value, json};
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::usage::TokenUsage;
use veilgate_privacy::redaction::StreamRestorer;
use veilgate_privacy::thinking::{ThinkingFilter, split_thinking};
use veilgate_providers::provider::{reasoning_text, token_usage};
use veilgate_providers::{ChatCompletion, ChatRequest as ProviderRequest, ProviderError};
use veilgate_store::repo::api_keys::Principal;

use crate::health::gateway_error;

use super::{
    ChatRequest, GatewayEvent, GatewayService, MAX_TOOL_CALLS, SharedGuard, SharedVault,
    TOOL_PREVIEW_CHARS, locked, prepared::PreparedChat,
};

pub(super) struct Generated {
    pub content: String,
    pub model: String,
    pub usage: Option<TokenUsage>,
    pub finish_reason: Option<String>,
    pub reasoning: String,
}

pub(super) enum Item {
    Event(GatewayEvent),
    Done(Generated),
}

#[derive(Clone, Copy)]
pub(super) struct GenerationParameters<'a> {
    pub options: &'a Map<String, Value>,
    pub hurry: Option<Duration>,
    pub principal: &'a Principal,
    pub request_id: &'a str,
}

fn provider_failure(error: &ProviderError) -> GatewayError {
    gateway_error(format!("Model provider request failed: {error}"), error)
}

fn thought(
    text: &str,
    show: bool,
    vault: &SharedVault,
    thoughts: &mut Vec<String>,
) -> Option<GatewayEvent> {
    if text.is_empty() || !show {
        return None;
    }
    let text = locked(vault).restore(text);
    thoughts.push(text.clone());
    Some(GatewayEvent::new(
        "thinking_delta",
        json!({"content": text}),
    ))
}

fn with_options(base: &Map<String, Value>, extra: Option<(&str, Value)>) -> Map<String, Value> {
    let mut options = base.clone();
    if let Some((key, value)) = extra {
        options.insert(key.into(), value);
    }
    options
}

impl GatewayService {
    pub(super) fn generate<'a>(
        &'a self,
        prepared: PreparedChat,
        request: ChatRequest,
        stream: bool,
        guard: Option<SharedGuard>,
        params: GenerationParameters<'a>,
    ) -> impl Stream<Item = Result<Item, GatewayError>> + Send + 'a {
        try_stream! {
            let GenerationParameters { options, hurry, principal, request_id } = params;
            let reasoning = prepared.route.model.reasoning;
            let effort = request.generation_effort();
            let thinking = reasoning.thinking(effort, false);
            let show = self.engine.config().show_thinking;
            let toolset = request.toolset.clone().filter(|t| !t.is_empty());

            if stream && toolset.is_none() {
                let mut restorer = StreamRestorer::new();
                let mut filtered = ThinkingFilter::new(reasoning.thinks(effort));
                let mut parts: Vec<String> = Vec::new();
                let mut thoughts: Vec<String> = Vec::new();
                let mut model = prepared.model().to_string();
                let mut usage: Option<TokenUsage> = None;
                let mut finish_reason: Option<String> = None;

                let mut provider_request = ProviderRequest::new(prepared.model(), prepared.messages.clone());
                provider_request.temperature = request.temperature;
                provider_request.thinking = thinking;
                provider_request.options = options.clone();
                provider_request.hurry = hurry;
                let charge = self.reserve_cloud_charge(&prepared, principal, request_id, &mut provider_request).await?;
                let mut chunks = prepared
                    .provider
                    .stream(provider_request)
                    .await
                    .map_err(|e| provider_failure(&e))?;
                while let Some(chunk) = chunks.next().await {
                    let chunk = chunk.map_err(|e| provider_failure(&e))?;
                    if let Some(m) = chunk.0.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()) {
                        model = m.to_string();
                    }
                    usage = token_usage(chunk.0.get("usage")).or(usage);
                    let choices = chunk.0.get("choices").and_then(Value::as_array).cloned().unwrap_or_default();
                    for choice in &choices {
                        if let Some(f) = choice.get("finish_reason").and_then(Value::as_str).filter(|f| !f.is_empty()) {
                            finish_reason = Some(f.to_string());
                        }
                        let delta = choice.get("delta");
                        if let Some(event) = thought(&reasoning_text(delta), show, &prepared.vault, &mut thoughts) {
                            yield Item::Event(event);
                        }
                        let mut text = delta
                            .and_then(|d| d.get("content"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if !text.is_empty() {
                            text = filtered.feed(&text);
                            if filtered.retracted {
                                filtered.retracted = false;
                                parts.clear();
                                yield Item::Event(GatewayEvent::bare("reset"));
                                let retracted = filtered.retracted_text.clone();
                                if let Some(event) = thought(&retracted, show, &prepared.vault, &mut thoughts) {
                                    yield Item::Event(event);
                                }
                            }
                            let taken = filtered.take_thinking();
                            if let Some(event) = thought(&taken, show, &prepared.vault, &mut thoughts) {
                                yield Item::Event(event);
                            }
                        }
                        if !text.is_empty() {
                            text = restorer.feed(&locked(&prepared.vault), &text);
                        }
                        if !text.is_empty()
                            && let Some(g) = &guard
                        {
                            text = locked(g).feed(&text);
                        }
                        if !text.is_empty() {
                            parts.push(text.clone());
                            yield Item::Event(GatewayEvent::new("delta", json!({"content": text})));
                        }
                    }
                }
                if let Some(charge) = charge {
                    charge.settle(usage).await;
                }
                let tail = filtered.flush();
                let taken = filtered.take_thinking();
                if let Some(event) = thought(&taken, show, &prepared.vault, &mut thoughts) {
                    yield Item::Event(event);
                }
                let mut rest = restorer.flush(&locked(&prepared.vault));
                if !tail.is_empty() {
                    rest = restorer.feed(&locked(&prepared.vault), &tail) + &rest;
                }
                if let Some(g) = &guard {
                    let mut g = locked(g);
                    rest = g.feed(&rest) + &g.flush();
                }
                if !rest.is_empty() {
                    parts.push(rest.clone());
                    yield Item::Event(GatewayEvent::new("delta", json!({"content": rest})));
                }
                yield Item::Done(Generated {
                    content: parts.concat(),
                    model,
                    usage,
                    finish_reason,
                    reasoning: thoughts.concat(),
                });
                return;
            }

            let completion: ChatCompletion;
            if let Some(toolset) = &toolset {
                let mut done: Option<ChatCompletion> = None;
                {
                    let mut looping = Box::pin(self.tool_loop(&prepared, &request, toolset, thinking, params));
                    while let Some(item) = looping.next().await {
                        match item? {
                            ToolItem::Event(event) => yield Item::Event(event),
                            ToolItem::Completion(c) => done = Some(c),
                        }
                    }
                }
                completion = done.ok_or_else(|| GatewayError::Unexpected("The tool loop gave no answer".into()))?;
            } else {
                let mut provider_request = ProviderRequest::new(prepared.model(), prepared.messages.clone());
                provider_request.temperature = request.temperature;
                provider_request.thinking = thinking;
                provider_request.options = options.clone();
                provider_request.hurry = hurry;
                let charge = self.reserve_cloud_charge(&prepared, principal, request_id, &mut provider_request).await?;
                completion = prepared
                    .provider
                    .complete(provider_request)
                    .await
                    .map_err(|e| provider_failure(&e))?;
                if let Some(charge) = charge {
                    charge.settle(completion.usage()).await;
                }
            }

            let Some(message) = completion.message() else {
                Err(GatewayError::Unexpected("Model provider returned no choices".into()))?;
                unreachable!()
            };
            let Some(content) = message.get("content").and_then(Value::as_str) else {
                Err(GatewayError::Unexpected("Model provider returned no text content".into()))?;
                unreachable!()
            };
            let (thoughts_text, content) = split_thinking(content);
            let thoughts_text = format!("{}\n{}", reasoning_text(Some(message)), thoughts_text);
            let thoughts_text = thoughts_text.trim().to_string();
            let (content, thoughts_text) = {
                let vault = locked(&prepared.vault);
                (vault.restore(&content), vault.restore(&thoughts_text))
            };
            let content = match &guard {
                Some(g) => locked(g).check(&content),
                None => content,
            };
            if stream {
                if !thoughts_text.is_empty() && show {
                    yield Item::Event(GatewayEvent::new("thinking_delta", json!({"content": thoughts_text})));
                }
                if !content.is_empty() {
                    yield Item::Event(GatewayEvent::new("delta", json!({"content": content})));
                }
            }
            yield Item::Done(Generated {
                content,
                model: completion.model().unwrap_or("").to_string(),
                usage: completion.usage(),
                finish_reason: completion.finish_reason().map(str::to_string),
                reasoning: if show { thoughts_text } else { String::new() },
            });
        }
    }

    fn tool_loop<'a>(
        &'a self,
        prepared: &'a PreparedChat,
        request: &'a ChatRequest,
        toolset: &'a Arc<veilgate_tools::Toolset>,
        thinking: Option<veilgate_core::model::Thinking>,
        params: GenerationParameters<'a>,
    ) -> impl Stream<Item = Result<ToolItem, GatewayError>> + Send + 'a {
        try_stream! {
            let GenerationParameters { options, hurry, principal, request_id } = params;
            let vault = &prepared.vault;
            let mut messages = prepared.messages.clone();
            let schemas = toolset.schemas();
            let (mut prompt_tokens, mut completion_tokens) = (0u64, 0u64);
            for step in 0..=toolset.max_steps {
                let extra = if step == toolset.max_steps {
                    None
                } else {
                    Some(("tools", Value::Array(schemas.clone())))
                };
                let mut provider_request = ProviderRequest::new(prepared.model(), messages.clone());
                provider_request.temperature = request.temperature;
                provider_request.thinking = thinking;
                provider_request.options = with_options(options, extra);
                // Once a tool ran, no other model can take over.
                provider_request.hurry = hurry.filter(|_| step == 0);
                let charge = self.reserve_cloud_charge(prepared, principal, request_id, &mut provider_request).await?;
                let completion = prepared
                    .provider
                    .complete(provider_request)
                    .await
                    .map_err(|e| provider_failure(&e))?;
                if let Some(charge) = charge {
                    charge.settle(completion.usage()).await;
                }
                if let Some(usage) = completion.usage() {
                    prompt_tokens += usage.prompt_tokens;
                    completion_tokens += usage.completion_tokens;
                }
                let Some(message) = completion.message().cloned() else {
                    Err(GatewayError::Unexpected("Model provider returned no choices".into()))?;
                    unreachable!()
                };
                let calls: Vec<Value> = message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .map(|c| c.iter().take(MAX_TOOL_CALLS).cloned().collect())
                    .unwrap_or_default();
                if calls.is_empty() || step == toolset.max_steps {
                    let mut finished = completion.0.clone();
                    finished["usage"] = json!({
                        "prompt_tokens": prompt_tokens,
                        "completion_tokens": completion_tokens,
                        "total_tokens": prompt_tokens + completion_tokens,
                    });
                    yield ToolItem::Completion(ChatCompletion(finished));
                    return;
                }
                let text = message.get("content").and_then(Value::as_str).unwrap_or("");
                let mut assistant = ChatMessage::text("assistant", &split_thinking(text).1);
                assistant.extra.insert(
                    "tool_calls".into(),
                    Value::Array(
                        calls
                            .iter()
                            .map(|call| {
                                json!({
                                    "id": call.get("id"),
                                    "type": "function",
                                    "function": {
                                        "name": call["function"].get("name"),
                                        "arguments": call["function"]
                                            .get("arguments")
                                            .and_then(Value::as_str)
                                            .filter(|a| !a.is_empty())
                                            .unwrap_or("{}"),
                                    },
                                })
                            })
                            .collect(),
                    ),
                );
                messages.push(assistant);
                for call in &calls {
                    let id = call.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let name = call["function"].get("name").and_then(Value::as_str).unwrap_or("").to_string();
                    let arguments = call["function"]
                        .get("arguments")
                        .and_then(Value::as_str)
                        .filter(|a| !a.is_empty())
                        .unwrap_or("{}")
                        .to_string();
                    let shown = locked(vault).restore(&arguments);
                    yield ToolItem::Event(GatewayEvent::new(
                        "tool_call",
                        json!({"id": id, "name": name, "arguments": shown}),
                    ));
                    let outcome = toolset.call(&name, &arguments).await;
                    let (result, shown_result) = {
                        let mut v = locked(vault);
                        let result = v.redact(&outcome.text, false);
                        let shown = v.restore(&result);
                        (result, shown)
                    };
                    let preview: String = shown_result.chars().take(TOOL_PREVIEW_CHARS).collect();
                    yield ToolItem::Event(GatewayEvent::new(
                        "tool_result",
                        json!({
                            "id": id,
                            "name": name,
                            "ok": outcome.ok,
                            "ms": (outcome.ms * 10.0).round() / 10.0,
                            "content": preview,
                        }),
                    ));
                    let mut tool_message = ChatMessage::text("tool", &result);
                    tool_message.extra.insert("tool_call_id".into(), json!(id));
                    messages.push(tool_message);
                }
            }
        }
    }
}

pub(super) enum ToolItem {
    Event(GatewayEvent),
    Completion(ChatCompletion),
}
