//! Debug mode for model calls. A route's provider is wrapped so every
//! request goes to the debug log with the prompt as the server got it,
//! the tools, the sampling settings, the answer before any clean-up, the
//! time it took and the token counts. While debug mode is off the wrapper
//! passes calls through and copies nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use oshi_core::debug::{self, DebugLog, kind};
use oshi_core::ids::{ChatId, UserId};
use oshi_core::{Error, Result};
use serde_json::{Value, json};

use crate::provider::{ChatProvider, ChatStream, TranscriptionProvider};
use crate::types::{ChatMessage, ChatRequest, ChatResponse, ChatRole, StreamEvent};

/// A chat provider that writes each request to the debug log.
pub(crate) struct Traced {
    pub inner: Arc<dyn ChatProvider>,
    pub route: &'static str,
    pub log: DebugLog,
}

fn role(r: ChatRole) -> &'static str {
    match r {
        ChatRole::System => "system",
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
        ChatRole::Tool => "tool",
    }
}

/// A message for the log. Images are named, not copied: a photo would be
/// a megabyte of base64.
fn message_json(m: &ChatMessage) -> Value {
    let mut o = json!({ "role": role(m.role), "content": m.content });
    if let Some(n) = &m.name {
        o["name"] = json!(n);
    }
    if !m.tool_calls.is_empty() {
        o["tool_calls"] = json!(
            m.tool_calls
                .iter()
                .map(|c| json!({ "id": c.id, "name": c.name, "arguments": c.arguments }))
                .collect::<Vec<_>>()
        );
    }
    if let Some(id) = &m.tool_call_id {
        o["tool_call_id"] = json!(id);
    }
    if !m.images.is_empty() {
        o["images"] = json!(
            m.images
                .iter()
                .map(|u| {
                    let mime = u
                        .strip_prefix("data:")
                        .and_then(|r| r.split(';').next())
                        .unwrap_or("image");
                    format!("{mime}, {} KB", u.len() * 3 / 4 / 1024)
                })
                .collect::<Vec<_>>()
        );
    }
    o
}

fn request_json(route: &str, provider: &str, req: &ChatRequest, stream: bool) -> Value {
    json!({
        "route": route,
        "provider": provider,
        "model": req.model,
        "stream": stream,
        "messages": req.messages.iter().map(message_json).collect::<Vec<_>>(),
        "tools": req.tools.iter().map(|t| json!({
            "name": t.name, "description": t.description, "parameters": t.parameters,
        })).collect::<Vec<_>>(),
        "params": {
            "temperature": req.temperature.map(|t| ((t as f64) * 1000.0).round() / 1000.0),
            "max_tokens": req.max_tokens,
            "stop": req.stop,
            "json_mode": req.json_mode,
            "extra": req.extra,
        },
    })
}

fn answer_json(resp: &ChatResponse) -> Value {
    json!({
        "content": resp.content,
        "tool_calls": resp.tool_calls.iter()
            .map(|c| json!({ "id": c.id, "name": c.name, "arguments": c.arguments }))
            .collect::<Vec<_>>(),
        "finish_reason": resp.finish_reason,
    })
}

fn ms(d: Duration) -> u64 {
    d.as_millis().min(u64::MAX as u128) as u64
}

/// One request on its way: written once it ends, fails, or is dropped
/// part way (the watcher stopped a loop).
struct Recorder {
    log: DebugLog,
    route: &'static str,
    model: String,
    body: Value,
    user: Option<UserId>,
    chat: Option<ChatId>,
    job: Option<String>,
    started: Instant,
    first: Option<Duration>,
    streamed: String,
    done: bool,
}

impl Recorder {
    fn new(log: &DebugLog, route: &'static str, model: &str, body: Value) -> Self {
        let s = debug::scope();
        Self {
            log: log.clone(),
            route,
            model: model.to_string(),
            body,
            user: s.user_id,
            chat: s.chat_id,
            job: s.job,
            started: Instant::now(),
            first: None,
            streamed: String::new(),
            done: false,
        }
    }

    fn observe(&mut self, ev: &Result<StreamEvent>) {
        match ev {
            Ok(StreamEvent::Delta(d)) => {
                if self.first.is_none() {
                    self.first = Some(self.started.elapsed());
                }
                self.streamed.push_str(d);
            }
            Ok(StreamEvent::Done(resp)) => self.finish(Some(resp), None),
            Err(e) => self.finish(None, Some(e)),
        }
    }

    fn finish(&mut self, resp: Option<&ChatResponse>, error: Option<&Error>) {
        if self.done {
            return;
        }
        self.done = true;
        let took = self.started.elapsed();
        let mut body = std::mem::take(&mut self.body);
        body["duration_ms"] = json!(ms(took));
        if let Some(f) = self.first {
            body["first_token_ms"] = json!(ms(f));
        }
        if let Some(j) = &self.job {
            body["job"] = json!(j);
        }
        let mut tail = String::new();
        match (resp, error) {
            (Some(r), _) => {
                body["answer"] = answer_json(r);
                if let Some(u) = r.usage {
                    body["usage"] = json!({
                        "prompt_tokens": u.prompt_tokens,
                        "completion_tokens": u.completion_tokens,
                    });
                    tail = format!(", {}→{} tokens", u.prompt_tokens, u.completion_tokens);
                }
            }
            (None, Some(e)) => {
                body["error"] = json!(e.to_string());
                if !self.streamed.is_empty() {
                    body["partial"] = json!(self.streamed);
                }
            }
            (None, None) => {
                // Dropped before the end: the watcher cut it off.
                body["stopped"] = json!(true);
                body["partial"] = json!(self.streamed);
            }
        }
        let what = match (resp, error) {
            (Some(r), _) if !r.tool_calls.is_empty() => format!(
                "calls {}",
                r.tool_calls
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            (Some(r), _) => format!("\"{}\"", one_line(&r.content, 80)),
            (None, Some(e)) => format!("failed: {}", one_line(&e.message, 80)),
            (None, None) => format!("stopped: \"{}\"", one_line(&self.streamed, 60)),
        };
        let summary = format!(
            "{} {}: {what} ({:.1} s{tail})",
            self.route,
            self.model,
            took.as_secs_f64()
        );
        self.log
            .record(kind::LLM, self.user, self.chat, summary, body);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish(None, None);
    }
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    oshi_core::text::truncate_chars(&flat, max)
}

#[async_trait]
impl ChatProvider for Traced {
    fn name(&self) -> &str {
        self.inner.name()
    }

    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse> {
        if !self.log.is_on() {
            return self.inner.complete(req).await;
        }
        let body = request_json(self.route, self.inner.name(), &req, false);
        let mut rec = Recorder::new(&self.log, self.route, &req.model, body);
        let res = self.inner.complete(req).await;
        match &res {
            Ok(r) => rec.finish(Some(r), None),
            Err(e) => rec.finish(None, Some(e)),
        }
        res
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream> {
        if !self.log.is_on() {
            return self.inner.stream(req).await;
        }
        let body = request_json(self.route, self.inner.name(), &req, true);
        let mut rec = Recorder::new(&self.log, self.route, &req.model, body);
        match self.inner.stream(req).await {
            Ok(s) => Ok(s
                .map(move |ev| {
                    rec.observe(&ev);
                    ev
                })
                .boxed()),
            Err(e) => {
                rec.finish(None, Some(&e));
                Err(e)
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        self.inner.list_models().await
    }
}

/// A speech-to-text provider that writes each request to the debug log.
pub(crate) struct TracedStt {
    pub inner: Arc<dyn TranscriptionProvider>,
    pub log: DebugLog,
}

#[async_trait]
impl TranscriptionProvider for TracedStt {
    fn name(&self) -> &str {
        self.inner.name()
    }

    async fn transcribe(
        &self,
        model: &str,
        audio: Vec<u8>,
        mime: &str,
        file_name: &str,
        language: Option<&str>,
    ) -> Result<String> {
        if !self.log.is_on() {
            return self
                .inner
                .transcribe(model, audio, mime, file_name, language)
                .await;
        }
        let size = audio.len();
        let started = Instant::now();
        let res = self
            .inner
            .transcribe(model, audio, mime, file_name, language)
            .await;
        let took = started.elapsed();
        let mut body = json!({
            "route": "transcription", "provider": self.inner.name(), "model": model,
            "file": file_name, "mime": mime, "bytes": size, "language": language,
            "duration_ms": ms(took),
        });
        let what = match &res {
            Ok(t) => {
                body["transcript"] = json!(t);
                format!("\"{}\"", one_line(t, 80))
            }
            Err(e) => {
                body["error"] = json!(e.to_string());
                format!("failed: {}", one_line(&e.message, 80))
            }
        };
        self.log.record(
            kind::TRANSCRIBE,
            None,
            None,
            format!(
                "transcription {model}: {what} ({:.1} s)",
                took.as_secs_f64()
            ),
            body,
        );
        res
    }
}
