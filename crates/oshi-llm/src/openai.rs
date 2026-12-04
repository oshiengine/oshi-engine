//! Client for any server that speaks the OpenAI chat completions API.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::{Event, EventStreamError, Eventsource};
use futures::StreamExt;
use futures::stream::BoxStream;
use oshi_core::config::{ProviderConfig, ProviderKind};
use oshi_core::tool::ToolSpec;
use oshi_core::{Error, ErrorKind, Result};
use reqwest::header::{ACCEPT, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::provider::{ChatProvider, ChatStream, EmbeddingProvider, TranscriptionProvider};
use crate::types::{
    ChatMessage, ChatRequest, ChatResponse, ChatRole, FinishReason, RawToolCall, StreamEvent, Usage,
};

/// Retries after the first attempt for connect errors and 429/502/503/504.
const MAX_RETRIES: u32 = 2;
/// Longest `Retry-After` the client will honour.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);
const ERROR_EXCERPT_CHARS: usize = 300;
/// Prefix of backend errors caused by a prompt that does not fit the model.
const CONTEXT_OVERFLOW: &str = "context overflow";

/// OpenAI-compatible provider: llama.cpp server, Ollama, vLLM, LM Studio,
/// OpenRouter, OpenAI and similar.
pub struct OpenAiCompatible {
    name: String,
    base_url: String,
    client: reqwest::Client,
    api_key: Option<String>,
    headers: HeaderMap,
    timeout: Duration,
    limit: Arc<Semaphore>,
    official_openai: bool,
    /// OpenRouter: requests with tools go only to hosts that support them.
    openrouter: bool,
}

impl fmt::Debug for OpenAiCompatible {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatible")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("timeout", &self.timeout)
            .field("max_concurrency", &self.limit.available_permits())
            .finish()
    }
}

impl OpenAiCompatible {
    /// Builds a client from one `llm.providers.<name>` entry. `api_key_env`
    /// is looked up in the process environment.
    pub fn new(name: &str, cfg: &ProviderConfig) -> Result<Self> {
        Self::with_api_key(name, cfg, cfg.resolve_api_key())
    }

    /// Builds a client with a key that was already resolved.
    pub fn with_api_key(name: &str, cfg: &ProviderConfig, api_key: Option<String>) -> Result<Self> {
        if cfg.kind != ProviderKind::OpenaiCompatible {
            return Err(Error::config(format!(
                "llm.providers.{name}: kind `{}` is not openai-compatible",
                kind_name(cfg.kind)
            )));
        }
        let base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(Error::config(format!(
                "llm.providers.{name}.base_url is empty"
            )));
        }
        let parsed = reqwest::Url::parse(&base_url).map_err(|e| {
            Error::config(format!("llm.providers.{name}.base_url `{base_url}`: {e}"))
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(Error::config(format!(
                "llm.providers.{name}.base_url `{base_url}` must use http or https"
            )));
        }
        let official_openai = parsed.host_str() == Some("api.openai.com");
        let openrouter = parsed.host_str() == Some("openrouter.ai");

        let mut headers = HeaderMap::new();
        for (k, v) in &cfg.headers {
            let key = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| Error::config(format!("llm.providers.{name}.headers `{k}`: {e}")))?;
            let value = HeaderValue::from_str(v)
                .map_err(|e| Error::config(format!("llm.providers.{name}.headers `{k}`: {e}")))?;
            headers.insert(key, value);
        }

        let timeout = Duration::from_secs(cfg.timeout_secs.max(1));
        let client = reqwest::Client::builder()
            .connect_timeout(timeout.min(Duration::from_secs(15)))
            .build()
            .map_err(|e| Error::config(format!("llm.providers.{name}: http client: {e}")))?;

        Ok(Self {
            name: name.to_string(),
            base_url,
            client,
            api_key,
            headers,
            timeout,
            limit: Arc::new(Semaphore::new(cfg.max_concurrency.max(1))),
            official_openai,
            openrouter,
        })
    }

    /// Base URL without the trailing slash.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn permit(&self) -> Result<OwnedSemaphorePermit> {
        self.limit
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::unavailable(format!("{}: provider is shutting down", self.name)))
    }

    /// Sends a request, retrying connect errors and 429/502/503/504 with
    /// backoff. Returns once response headers arrive with a 2xx status.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        stream: bool,
    ) -> Result<reqwest::Response> {
        self.send_with(method, path, stream, |rb| {
            Ok(match body {
                Some(body) => rb.json(body),
                None => rb,
            })
        })
        .await
    }

    /// Like [`Self::send`]; `body` adds the payload to each attempt, so
    /// bodies that cannot be cloned (multipart forms) are rebuilt.
    async fn send_with(
        &self,
        method: Method,
        path: &str,
        stream: bool,
        body: impl Fn(reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder>,
    ) -> Result<reqwest::Response> {
        let url = format!("{}/{}", self.base_url, path);
        let mut attempt = 0u32;
        loop {
            let mut rb = self
                .client
                .request(method.clone(), &url)
                .headers(self.headers.clone());
            if let Some(key) = &self.api_key {
                rb = rb.bearer_auth(key);
            }
            rb = body(rb)?;
            if stream {
                rb = rb.header(ACCEPT, "text/event-stream");
            } else {
                rb = rb.timeout(self.timeout);
            }
            let wait = match tokio::time::timeout(self.timeout, rb.send()).await {
                Err(_) => return Err(self.timeout_error("no response")),
                Ok(Err(e)) if e.is_timeout() => return Err(self.timeout_error("request timed out")),
                Ok(Err(e)) if e.is_connect() && attempt < MAX_RETRIES => {
                    tracing::debug!(provider = %self.name, attempt, error = %e, "connect failed, retrying");
                    self.note_retry(path, attempt, &error_chain(&e), backoff(attempt));
                    backoff(attempt)
                }
                Ok(Err(e)) => {
                    let kind = if e.is_connect() {
                        ErrorKind::Unavailable
                    } else {
                        ErrorKind::Backend
                    };
                    return Err(Error::new(
                        kind,
                        format!("{}: {}", self.name, error_chain(&e)),
                    ));
                }
                Ok(Ok(resp)) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(resp);
                    }
                    if is_retryable(status) && attempt < MAX_RETRIES {
                        let wait = retry_after(resp.headers()).unwrap_or_else(|| backoff(attempt));
                        tracing::debug!(provider = %self.name, attempt, %status, "retryable status, retrying");
                        self.note_retry(path, attempt, &format!("HTTP {status}"), wait);
                        wait
                    } else {
                        let text = tokio::time::timeout(Duration::from_secs(10), resp.text())
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .unwrap_or_default();
                        return Err(status_error(&self.name, status, &text));
                    }
                }
            };
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }

    /// A retry, for debug mode when the running work has a debug scope.
    fn note_retry(&self, path: &str, attempt: u32, why: &str, wait: Duration) {
        if let Some(log) = oshi_core::debug::here() {
            log.record(
                oshi_core::debug::kind::LLM_RETRY,
                None,
                None,
                format!(
                    "{} {path}: {why}, try {} in {} ms",
                    self.name,
                    attempt + 2,
                    wait.as_millis()
                ),
                json!({ "provider": self.name, "path": path, "attempt": attempt + 1,
                        "error": why, "wait_ms": wait.as_millis() as u64 }),
            );
        }
    }

    async fn read_json(&self, resp: reqwest::Response) -> Result<Value> {
        let text = resp.text().await.map_err(|e| {
            if e.is_timeout() {
                self.timeout_error("reading response timed out")
            } else {
                Error::backend(format!(
                    "{}: reading response: {}",
                    self.name,
                    error_chain(&e)
                ))
            }
        })?;
        serde_json::from_str(&text).map_err(|e| {
            Error::backend(format!(
                "{}: invalid JSON from provider ({e}): {}",
                self.name,
                excerpt(&text, ERROR_EXCERPT_CHARS)
            ))
        })
    }

    fn timeout_error(&self, what: &str) -> Error {
        Error::timeout(format!(
            "{}: {what} after {}s",
            self.name,
            self.timeout.as_secs()
        ))
    }

    /// Request body for `/chat/completions`.
    pub fn chat_body(&self, req: &ChatRequest, stream: bool) -> Value {
        let mut body = Map::new();
        body.insert("model".into(), Value::String(req.model.clone()));
        body.insert(
            "messages".into(),
            Value::Array(req.messages.iter().map(message_json).collect()),
        );
        if !req.tools.is_empty() {
            body.insert(
                "tools".into(),
                Value::Array(req.tools.iter().map(tool_json).collect()),
            );
        }
        if let Some(t) = req.temperature {
            body.insert("temperature".into(), json!(round_f32(t)));
        }
        if let Some(n) = req.max_tokens {
            body.insert("max_tokens".into(), json!(n));
        }
        if !req.stop.is_empty() {
            body.insert("stop".into(), json!(req.stop));
        }
        if req.json_mode {
            body.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        if stream {
            body.insert("stream".into(), Value::Bool(true));
            body.insert("stream_options".into(), json!({ "include_usage": true }));
        }
        for (k, v) in &req.extra {
            if v.is_null() {
                body.remove(k);
            } else {
                body.insert(k.clone(), v.clone());
            }
        }
        if body.contains_key("max_completion_tokens") {
            body.remove("max_tokens");
        }
        if self.official_openai {
            adapt_for_openai(&mut body, &req.model);
        }
        // Some OpenRouter hosts of a model drop the tools silently: the
        // model then says it did something it could not do.
        if self.openrouter && !req.tools.is_empty() && !body.contains_key("provider") {
            body.insert("provider".into(), json!({ "require_parameters": true }));
        }
        Value::Object(body)
    }
}

/// OpenAI's own API wants `max_completion_tokens`, and its reasoning
/// models reject sampling parameters.
fn adapt_for_openai(body: &mut Map<String, Value>, model: &str) {
    if let Some(n) = body.remove("max_tokens") {
        body.entry("max_completion_tokens").or_insert(n);
    }
    let m = model.to_ascii_lowercase();
    let reasoning =
        ["o1", "o3", "o4", "gpt-5"].iter().any(|p| m.starts_with(p)) && !m.contains("chat");
    if reasoning {
        body.remove("temperature");
        body.remove("top_p");
        body.remove("presence_penalty");
        body.remove("frequency_penalty");
    }
}

fn kind_name(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::OpenaiCompatible => "openai-compatible",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Google => "google",
    }
}

/// Avoids sending `0.800000011920929` for an `f32` 0.8.
fn round_f32(v: f32) -> f64 {
    ((v as f64) * 10_000.0).round() / 10_000.0
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * 3u64.pow(attempt.min(4)))
}

fn is_retryable(status: StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 502 | 503 | 504)
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let secs: u64 = headers
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(secs).min(MAX_RETRY_AFTER))
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut msg = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let part = s.to_string();
        if !msg.contains(&part) {
            msg.push_str(": ");
            msg.push_str(&part);
        }
        source = s.source();
    }
    msg
}

fn excerpt(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    oshi_core::text::truncate_chars(&collapsed, max)
}

/// Pulls the human-readable message out of an error body.
fn error_detail(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let candidates = [
            v.pointer("/error/message"),
            v.get("message"),
            v.get("detail"),
            v.get("error"),
        ];
        for c in candidates.into_iter().flatten() {
            if let Some(s) = c.as_str() {
                return excerpt(s, ERROR_EXCERPT_CHARS);
            }
        }
    }
    if body.trim().is_empty() {
        return "empty response body".into();
    }
    excerpt(body, ERROR_EXCERPT_CHARS)
}

fn looks_like_context_overflow(detail: &str) -> bool {
    let d = detail.to_ascii_lowercase();
    [
        "context length",
        "context_length",
        "context size",
        "context window",
        "maximum context",
        "too many tokens",
        "prompt is too long",
        "exceeds the available context",
        "input is too long",
    ]
    .iter()
    .any(|p| d.contains(p))
}

fn status_error(provider: &str, status: StatusCode, body: &str) -> Error {
    let detail = error_detail(body);
    let msg = format!("{provider}: HTTP {}: {detail}", status.as_u16());
    match status.as_u16() {
        401 | 403 => Error::new(ErrorKind::Unauthorized, msg),
        429 | 503 => Error::unavailable(msg),
        504 => Error::timeout(msg),
        _ if looks_like_context_overflow(&detail) => {
            Error::backend(format!("{CONTEXT_OVERFLOW}: {msg}"))
        }
        _ => Error::backend(msg),
    }
}

/// True for provider errors caused by a prompt larger than the model's context.
pub fn is_context_overflow(err: &Error) -> bool {
    err.kind == ErrorKind::Backend
        && (err.message.starts_with(CONTEXT_OVERFLOW) || looks_like_context_overflow(&err.message))
}

/// OpenAI only accepts `[a-zA-Z0-9_-]{1,64}` as a speaker name.
fn sanitize_name(name: &str) -> Option<String> {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let s = s.trim_matches('_').to_string();
    (!s.is_empty()).then_some(s)
}

fn message_json(m: &ChatMessage) -> Value {
    let role = match m.role {
        ChatRole::System => "system",
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
        ChatRole::Tool => "tool",
    };
    let mut o = Map::new();
    o.insert("role".into(), Value::String(role.into()));
    match m.role {
        ChatRole::Assistant if !m.tool_calls.is_empty() => {
            let content = if m.content.is_empty() {
                Value::Null
            } else {
                Value::String(m.content.clone())
            };
            o.insert("content".into(), content);
            let calls: Vec<Value> = m
                .tool_calls
                .iter()
                .map(|c| {
                    let args = if c.arguments.trim().is_empty() {
                        "{}"
                    } else {
                        c.arguments.as_str()
                    };
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.name, "arguments": args },
                    })
                })
                .collect();
            o.insert("tool_calls".into(), Value::Array(calls));
        }
        ChatRole::Tool => {
            o.insert("content".into(), Value::String(m.content.clone()));
            if let Some(id) = &m.tool_call_id {
                o.insert("tool_call_id".into(), Value::String(id.clone()));
            }
        }
        _ if !m.images.is_empty() => {
            // Vision models take the text and the images as content parts.
            let mut parts = vec![json!({ "type": "text", "text": m.content })];
            for url in &m.images {
                parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
            }
            o.insert("content".into(), Value::Array(parts));
        }
        _ => {
            o.insert("content".into(), Value::String(m.content.clone()));
        }
    }
    if m.role != ChatRole::Tool
        && let Some(name) = m.name.as_deref().and_then(sanitize_name)
    {
        o.insert("name".into(), Value::String(name));
    }
    Value::Object(o)
}

fn tool_json(t: &ToolSpec) -> Value {
    let parameters = if t.parameters.is_object() {
        t.parameters.clone()
    } else {
        json!({ "type": "object", "properties": {} })
    };
    json!({
        "type": "function",
        "function": { "name": t.name, "description": t.description, "parameters": parameters },
    })
}

/// Message content as text. Accepts a string, null, or an array of parts.
fn content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p {
                Value::String(s) => Some(s.as_str()),
                Value::Object(_)
                    if p.get("type")
                        .and_then(Value::as_str)
                        .is_none_or(|t| t == "text") =>
                {
                    p.get("text").and_then(Value::as_str)
                }
                _ => None,
            })
            .collect(),
        _ => String::new(),
    }
}

/// Tool call arguments as a raw string. Some servers send an object.
fn arguments_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn map_finish(reason: Option<&str>) -> Option<FinishReason> {
    Some(match reason? {
        "stop" | "end_turn" | "eos" | "stop_sequence" => FinishReason::Stop,
        "length" | "max_tokens" => FinishReason::Length,
        "tool_calls" | "function_call" | "tool_use" => FinishReason::ToolCalls,
        "content_filter" => FinishReason::ContentFilter,
        _ => FinishReason::Other,
    })
}

fn parse_usage(v: Option<&Value>) -> Option<Usage> {
    let v = v?;
    if !v.is_object() {
        return None;
    }
    let get = |k: &str| {
        v.get(k)
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32)
    };
    Some(Usage {
        prompt_tokens: get("prompt_tokens")
            .or_else(|| get("input_tokens"))
            .unwrap_or(0),
        completion_tokens: get("completion_tokens")
            .or_else(|| get("output_tokens"))
            .unwrap_or(0),
    })
}

fn body_error(provider: &str, v: &Value) -> Option<Error> {
    let err = v.get("error")?;
    if err.is_null() {
        return None;
    }
    let detail = match err {
        Value::String(s) => s.clone(),
        other => other
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| other.to_string()),
    };
    let detail = excerpt(&detail, ERROR_EXCERPT_CHARS);
    Some(if looks_like_context_overflow(&detail) {
        Error::backend(format!("{CONTEXT_OVERFLOW}: {provider}: {detail}"))
    } else {
        Error::backend(format!("{provider}: {detail}"))
    })
}

/// Parses a non-streaming `/chat/completions` response.
fn parse_completion(provider: &str, v: &Value) -> Result<ChatResponse> {
    if let Some(e) = body_error(provider, v) {
        return Err(e);
    }
    let choice = v
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| Error::backend(format!("{provider}: response has no choices")))?;
    let msg = choice.get("message").unwrap_or(&Value::Null);
    let content = content_text(msg.get("content").unwrap_or(&Value::Null));
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(Value::as_array) {
        for (i, tc) in arr.iter().enumerate() {
            let f = tc.get("function").unwrap_or(&Value::Null);
            let name = f
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let id = tc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{}", i + 1));
            tool_calls.push(RawToolCall {
                id,
                name,
                arguments: arguments_text(f.get("arguments")),
            });
        }
    } else if let Some(f) = msg.get("function_call").filter(|f| f.is_object())
        && let Some(name) = f.get("name").and_then(Value::as_str)
    {
        tool_calls.push(RawToolCall {
            id: "call_1".into(),
            name: name.to_string(),
            arguments: arguments_text(f.get("arguments")),
        });
    }
    let mut finish_reason = map_finish(choice.get("finish_reason").and_then(Value::as_str))
        .unwrap_or(FinishReason::Stop);
    if !tool_calls.is_empty() && finish_reason == FinishReason::Stop {
        finish_reason = FinishReason::ToolCalls;
    }
    Ok(ChatResponse {
        content,
        tool_calls,
        finish_reason,
        usage: parse_usage(v.get("usage")),
    })
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// Collects streamed chunks into a full response. Tool call fragments are
/// grouped by `index`; servers that omit it get one call per new `id`.
#[derive(Default)]
struct Assembler {
    content: String,
    calls: BTreeMap<u64, PartialCall>,
    last_index: Option<u64>,
    finish: Option<FinishReason>,
    usage: Option<Usage>,
}

impl Assembler {
    /// Applies one chunk and returns its visible text.
    fn apply(&mut self, provider: &str, chunk: &Value) -> Result<String> {
        if let Some(e) = body_error(provider, chunk) {
            return Err(e);
        }
        if let Some(u) = parse_usage(chunk.get("usage")) {
            self.usage = Some(u);
        }
        let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
            return Ok(String::new());
        };
        let delta = choice
            .get("delta")
            .or_else(|| choice.get("message"))
            .unwrap_or(&Value::Null);
        let text = content_text(delta.get("content").unwrap_or(&Value::Null));
        self.content.push_str(&text);
        if let Some(arr) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in arr {
                self.apply_call(tc);
            }
        }
        if let Some(r) = map_finish(choice.get("finish_reason").and_then(Value::as_str)) {
            self.finish = Some(r);
        }
        Ok(text)
    }

    fn apply_call(&mut self, tc: &Value) {
        let id = tc
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let index = match tc.get("index").and_then(Value::as_u64) {
            Some(i) => i,
            None => match (self.last_index, id) {
                (Some(last), Some(id))
                    if self
                        .calls
                        .get(&last)
                        .is_some_and(|c| !c.id.is_empty() && c.id != id) =>
                {
                    last + 1
                }
                (Some(last), _) => last,
                (None, _) => 0,
            },
        };
        self.last_index = Some(index);
        let entry = self.calls.entry(index).or_default();
        if let Some(id) = id {
            entry.id = id.to_string();
        }
        let f = tc.get("function").unwrap_or(&Value::Null);
        if let Some(name) = f.get("name").and_then(Value::as_str)
            && !name.is_empty()
            && entry.name != name
        {
            entry.name.push_str(name);
        }
        match f.get("arguments") {
            Some(Value::String(s)) => entry.arguments.push_str(s),
            Some(Value::Null) | None => {}
            Some(other) => entry.arguments = other.to_string(),
        }
    }

    fn finish(self) -> ChatResponse {
        let tool_calls: Vec<RawToolCall> = self
            .calls
            .into_values()
            .filter(|c| !c.name.is_empty())
            .enumerate()
            .map(|(i, c)| RawToolCall {
                id: if c.id.is_empty() {
                    format!("call_{}", i + 1)
                } else {
                    c.id
                },
                name: c.name,
                arguments: c.arguments,
            })
            .collect();
        let mut finish_reason = self.finish.unwrap_or(FinishReason::Stop);
        if !tool_calls.is_empty() && finish_reason == FinishReason::Stop {
            finish_reason = FinishReason::ToolCalls;
        }
        tracing::trace!(
            content = %self.content,
            calls = ?tool_calls.iter().map(|c| (&c.name, &c.arguments)).collect::<Vec<_>>(),
            "stream finished"
        );
        ChatResponse {
            content: self.content,
            tool_calls,
            finish_reason,
            usage: self.usage,
        }
    }
}

type SseStream = BoxStream<'static, std::result::Result<Event, EventStreamError<reqwest::Error>>>;

struct StreamState {
    provider: String,
    events: SseStream,
    asm: Assembler,
    idle: Duration,
    /// Held until the stream ends, fails or is dropped.
    permit: Option<OwnedSemaphorePermit>,
    finished: bool,
}

impl StreamState {
    fn done(&mut self) -> Result<StreamEvent> {
        self.finished = true;
        self.permit = None;
        Ok(StreamEvent::Done(std::mem::take(&mut self.asm).finish()))
    }

    fn fail(&mut self, e: Error) -> Result<StreamEvent> {
        self.finished = true;
        self.permit = None;
        Err(e)
    }

    async fn next_event(&mut self) -> Option<Result<StreamEvent>> {
        if self.finished {
            return None;
        }
        loop {
            let next = match tokio::time::timeout(self.idle, self.events.next()).await {
                Ok(n) => n,
                Err(_) => {
                    let e = Error::timeout(format!(
                        "{}: no stream data for {}s",
                        self.provider,
                        self.idle.as_secs()
                    ));
                    return Some(self.fail(e));
                }
            };
            let ev = match next {
                None => return Some(self.done()),
                Some(Err(e)) => {
                    let err = match e {
                        EventStreamError::Transport(t) if t.is_timeout() => {
                            Error::timeout(format!("{}: stream timed out", self.provider))
                        }
                        EventStreamError::Transport(t) => Error::backend(format!(
                            "{}: stream interrupted: {}",
                            self.provider,
                            error_chain(&t)
                        )),
                        other => {
                            Error::backend(format!("{}: bad event stream: {other}", self.provider))
                        }
                    };
                    return Some(self.fail(err));
                }
                Some(Ok(ev)) => ev,
            };
            let data = ev.data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                return Some(self.done());
            }
            let chunk: Value = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) if ev.event == "error" => {
                    let e = Error::backend(format!(
                        "{}: {}",
                        self.provider,
                        excerpt(data, ERROR_EXCERPT_CHARS)
                    ));
                    return Some(self.fail(e));
                }
                Err(e) => {
                    tracing::debug!(provider = %self.provider, error = %e, "skipping unparseable stream chunk");
                    continue;
                }
            };
            let provider = self.provider.clone();
            match self.asm.apply(&provider, &chunk) {
                Err(e) => return Some(self.fail(e)),
                Ok(text) if !text.is_empty() => return Some(Ok(StreamEvent::Delta(text))),
                Ok(_) => continue,
            }
        }
    }
}

#[async_trait]
impl ChatProvider for OpenAiCompatible {
    fn name(&self) -> &str {
        &self.name
    }

    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse> {
        let body = self.chat_body(&req, false);
        tracing::trace!(provider = %self.name, %body, "chat request");
        let _permit = self.permit().await?;
        let resp = self
            .send(Method::POST, "chat/completions", Some(&body), false)
            .await?;
        let v = self.read_json(resp).await?;
        tracing::trace!(provider = %self.name, response = %v, "chat response");
        parse_completion(&self.name, &v)
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream> {
        let mut body = self.chat_body(&req, true);
        tracing::trace!(provider = %self.name, %body, "chat request");
        let permit = self.permit().await?;
        let resp = match self
            .send(Method::POST, "chat/completions", Some(&body), true)
            .await
        {
            Ok(r) => r,
            // Some strict servers reject `stream_options`; usage is optional.
            Err(e) if e.kind == ErrorKind::Backend && e.message.contains("stream_options") => {
                if let Some(o) = body.as_object_mut() {
                    o.remove("stream_options");
                }
                self.send(Method::POST, "chat/completions", Some(&body), true)
                    .await?
            }
            Err(e) => return Err(e),
        };
        let state = StreamState {
            provider: self.name.clone(),
            events: resp.bytes_stream().eventsource().boxed(),
            asm: Assembler::default(),
            idle: self.timeout,
            permit: Some(permit),
            finished: false,
        };
        let stream = futures::stream::unfold(state, |mut st| async move {
            let item = st.next_event().await?;
            Some((item, st))
        });
        Ok(stream.boxed())
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let resp = self.send(Method::GET, "models", None, false).await?;
        let v = self.read_json(resp).await?;
        if let Some(e) = body_error(&self.name, &v) {
            return Err(e);
        }
        let list = v
            .get("data")
            .or_else(|| v.get("models"))
            .and_then(Value::as_array)
            .ok_or_else(|| {
                Error::backend(format!("{}: /models returned no model list", self.name))
            })?;
        Ok(list
            .iter()
            .filter_map(|m| {
                ["id", "name", "model"]
                    .iter()
                    .find_map(|k| m.get(*k).and_then(Value::as_str))
                    .map(str::to_string)
            })
            .collect())
    }
}

#[async_trait]
impl EmbeddingProvider for OpenAiCompatible {
    fn name(&self) -> &str {
        &self.name
    }

    async fn embed(&self, model: &str, inputs: Vec<String>) -> Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let n = inputs.len();
        let body = json!({ "model": model, "input": inputs });
        let _permit = self.permit().await?;
        let resp = self
            .send(Method::POST, "embeddings", Some(&body), false)
            .await?;
        let v = self.read_json(resp).await?;
        if let Some(e) = body_error(&self.name, &v) {
            return Err(e);
        }
        let data = v.get("data").and_then(Value::as_array).ok_or_else(|| {
            Error::backend(format!("{}: embeddings response has no data", self.name))
        })?;
        let mut out: Vec<Option<Vec<f32>>> = vec![None; n];
        for (pos, item) in data.iter().enumerate() {
            let idx = item
                .get("index")
                .and_then(Value::as_u64)
                .map(|i| i as usize)
                .unwrap_or(pos);
            let Some(slot) = out.get_mut(idx) else {
                return Err(Error::backend(format!(
                    "{}: embedding index {idx} out of range for {n} inputs",
                    self.name
                )));
            };
            let vector = item
                .get("embedding")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    Error::backend(format!(
                        "{}: embedding {idx} is not a float array",
                        self.name
                    ))
                })?
                .iter()
                .map(|x| x.as_f64().map(|f| f as f32))
                .collect::<Option<Vec<f32>>>()
                .ok_or_else(|| {
                    Error::backend(format!(
                        "{}: embedding {idx} has non-numeric values",
                        self.name
                    ))
                })?;
            *slot = Some(vector);
        }
        out.into_iter()
            .enumerate()
            .map(|(i, v)| {
                v.ok_or_else(|| {
                    Error::backend(format!(
                        "{}: no embedding returned for input {i}",
                        self.name
                    ))
                })
            })
            .collect()
    }
}

#[async_trait]
impl TranscriptionProvider for OpenAiCompatible {
    fn name(&self) -> &str {
        &self.name
    }

    async fn transcribe(
        &self,
        model: &str,
        audio: Vec<u8>,
        mime: &str,
        file_name: &str,
        language: Option<&str>,
    ) -> Result<String> {
        if audio.is_empty() {
            return Err(Error::invalid("empty audio file"));
        }
        let form = || -> Result<reqwest::multipart::Form> {
            let part = reqwest::multipart::Part::bytes(audio.clone())
                .file_name(file_name.to_string())
                .mime_str(mime)
                .map_err(|e| Error::invalid(format!("audio type `{mime}`: {e}")))?;
            let mut form = reqwest::multipart::Form::new()
                .part("file", part)
                .text("model", model.to_string());
            if let Some(lang) = language.map(str::trim).filter(|l| !l.is_empty()) {
                form = form.text("language", lang.to_string());
            }
            Ok(form)
        };
        let _permit = self.permit().await?;
        let resp = self
            .send_with(Method::POST, "audio/transcriptions", false, |rb| {
                Ok(rb.multipart(form()?))
            })
            .await?;
        let v = self.read_json(resp).await?;
        if let Some(e) = body_error(&self.name, &v) {
            return Err(e);
        }
        v.get("text")
            .and_then(Value::as_str)
            .map(|t| t.trim().to_string())
            .ok_or_else(|| Error::backend(format!("{}: transcription has no text", self.name)))
    }
}
