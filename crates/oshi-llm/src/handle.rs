//! A provider bound to one model and its profile. Applies the profile to
//! requests and cleans up replies.

use std::sync::Arc;

use futures::StreamExt;
use oshi_core::tool::ToolSpec;
use oshi_core::{Error, ErrorKind, Result};
use serde_json::Value;

use crate::json::extract_json;
use crate::openai::is_context_overflow;
use crate::profile::ModelProfile;
use crate::provider::{ChatProvider, ChatStream, EmbeddingProvider, TranscriptionProvider};
use crate::text_tools::{contains_tool_markup, extract_text_tool_calls_for, render_tools_as_text};
use crate::types::{
    ChatMessage, ChatRequest, ChatResponse, ChatRole, FinishReason, StreamEvent, data_url,
};

/// Embedding batch size per request.
const EMBED_BATCH: usize = 32;
/// Background JSON calls never run hotter than this.
const JSON_MAX_TEMPERATURE: f32 = 0.5;
const JSON_RETRY_TEMPERATURE: f32 = 0.2;
/// Background notes. Warmer and 8B models invent facts; repeated lines
/// from colder runs are dropped by the memory sanitizer.
const PLAIN_MAX_TEMPERATURE: f32 = 0.5;
/// Output floor for background JSON, so a small chat reply budget on a
/// shared route does not cut the JSON short.
const JSON_MIN_OUTPUT_TOKENS: u32 = 1024;
const JSON_NUDGE: &str = "Reply with valid JSON only.";
/// Stops a prompt-tooled model from inventing its own tool results.
const TEXT_TOOL_STOP: &str = "[Result of";
/// After a text tool result small models answer the result instead of the
/// person, so the result says what to do next.
const TEXT_TOOL_RESULT_CUE: &str = "(Only you can see this result. Now write your reply to the last chat message, using it if it helps.)";

/// Tags whose content never reaches the user while streaming. `None` as
/// the close tag hides everything to the end of the reply.
const TOOL_TAGS: &[(&str, Option<&str>)] = &[
    ("<tool_call>", Some("</tool_call>")),
    ("<function=", Some("</function>")),
    ("[TOOL_CALLS]", None),
    ("<|python_tag|>", None),
];

/// One chat model with its profile.
#[derive(Clone)]
pub struct ModelHandle {
    pub provider: Arc<dyn ChatProvider>,
    pub provider_name: String,
    pub model: String,
    pub profile: ModelProfile,
}

impl std::fmt::Debug for ModelHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelHandle")
            .field("provider", &self.provider_name)
            .field("model", &self.model)
            .field("profile", &self.profile.id)
            .finish()
    }
}

impl ModelHandle {
    pub fn new(
        provider: Arc<dyn ChatProvider>,
        model: impl Into<String>,
        profile: ModelProfile,
    ) -> Self {
        Self {
            provider_name: provider.name().to_string(),
            provider,
            model: model.into(),
            profile,
        }
    }

    pub fn context_window(&self) -> u32 {
        self.profile.context_window
    }

    pub fn max_output_tokens(&self) -> u32 {
        self.profile.max_output_tokens
    }

    /// A copy allowed to write at least `tokens` tokens. Notes written in
    /// the background need more room than a chat reply.
    pub fn with_min_output_tokens(&self, tokens: u32) -> Self {
        let mut h = self.clone();
        h.profile.max_output_tokens = h.profile.max_output_tokens.max(tokens);
        h
    }

    /// Builds a provider request from engine messages.
    ///
    /// Prepends `profile.system_prompt` to the first system message (or
    /// inserts one). Without `system_role`, system text is folded into the
    /// first user message as `[Instructions]`. Without `native_tools`, the
    /// tools are described in the system text, no tools are sent, tool
    /// results become `[Result of <id>]` user messages and earlier calls
    /// become `<tool_call>` text. Sampling settings come from the profile.
    pub fn build_request(
        &self,
        messages: Vec<ChatMessage>,
        tools: &[ToolSpec],
        json_mode: bool,
    ) -> ChatRequest {
        self.build(messages, tools, json_mode, true)
    }

    fn build(
        &self,
        mut messages: Vec<ChatMessage>,
        tools: &[ToolSpec],
        json_mode: bool,
        with_profile_prompt: bool,
    ) -> ChatRequest {
        let p = &self.profile;
        let text_tools = !p.native_tools;
        if text_tools {
            messages = messages.into_iter().map(tool_turn_as_text).collect();
        }

        let prefix = if with_profile_prompt {
            p.system_prompt.trim()
        } else {
            ""
        };
        let tools_text = if text_tools && !tools.is_empty() {
            render_tools_as_text(tools)
        } else {
            String::new()
        };
        if !prefix.is_empty() || !tools_text.is_empty() {
            let idx = match messages.iter().position(|m| m.role == ChatRole::System) {
                Some(i) => i,
                None => {
                    messages.insert(0, ChatMessage::system(""));
                    0
                }
            };
            let existing = std::mem::take(&mut messages[idx].content);
            // Tools before the engine text, so its closing lines stay last.
            messages[idx].content = join_nonempty(&[prefix, tools_text.trim(), existing.trim()]);
        }

        if !p.system_role {
            messages = fold_system(messages);
        }
        if p.alternate_roles || !p.system_role {
            messages = merge_same_role(messages);
        }

        let mut extra = p.extra.clone();
        if let Some(top_p) = p.top_p {
            extra.insert(
                "top_p".into(),
                serde_json::json!(((top_p as f64) * 10_000.0).round() / 10_000.0),
            );
        }
        let mut stop = p.stop.clone();
        if text_tools && !tools.is_empty() && !stop.iter().any(|s| s == TEXT_TOOL_STOP) {
            stop.push(TEXT_TOOL_STOP.into());
        }

        ChatRequest {
            model: self.model.clone(),
            messages,
            tools: if text_tools {
                Vec::new()
            } else {
                tools.to_vec()
            },
            temperature: Some(p.temperature),
            max_tokens: Some(p.max_output_tokens),
            stop,
            json_mode,
            extra,
        }
    }

    /// Strips thinking blocks (also an unterminated leading one) and trims.
    pub fn postprocess(&self, text: &str) -> String {
        postprocess_text(&self.profile, text)
    }

    /// Non-streaming completion with postprocessing. Tool calls printed as
    /// text are extracted when the provider returned none.
    pub async fn complete(
        &self,
        messages: Vec<ChatMessage>,
        tools: &[ToolSpec],
    ) -> Result<ChatResponse> {
        let req = self.build_request(messages, tools, false);
        let resp = self.provider.complete(req).await?;
        Ok(postprocess_response(
            &self.profile,
            resp,
            &tool_names(tools),
        ))
    }

    /// Plain text for background work (notes, summaries): no chat-style
    /// profile prompt, no tools, a moderate temperature.
    pub async fn complete_plain(&self, messages: Vec<ChatMessage>) -> Result<ChatResponse> {
        let mut req = self.build(messages, &[], false, false);
        req.temperature = Some(self.profile.temperature.min(PLAIN_MAX_TEMPERATURE));
        let resp = self.provider.complete(req).await?;
        Ok(postprocess_response(&self.profile, resp, &[]))
    }

    /// Streaming completion. Text inside thinking tags and tool call
    /// markup is held back; the final `Done` carries the postprocessed
    /// content and tool calls.
    pub async fn stream(
        &self,
        messages: Vec<ChatMessage>,
        tools: &[ToolSpec],
    ) -> Result<ChatStream> {
        let req = self.build_request(messages, tools, false);
        let inner = self.provider.stream(req).await?;
        let profile = self.profile.clone();
        let names = tool_names(tools);
        let mut filter = StreamFilter::new(&profile);
        let stream = inner.flat_map(move |item| {
            let mut out: Vec<Result<StreamEvent>> = Vec::with_capacity(2);
            match item {
                Ok(StreamEvent::Delta(d)) => {
                    let visible = filter.push(&d);
                    if !visible.is_empty() {
                        out.push(Ok(StreamEvent::Delta(visible)));
                    }
                }
                Ok(StreamEvent::Done(resp)) => {
                    let tail = filter.finish();
                    if !tail.is_empty() {
                        out.push(Ok(StreamEvent::Delta(tail)));
                    }
                    out.push(Ok(StreamEvent::Done(postprocess_response(
                        &profile, resp, &names,
                    ))));
                }
                Err(e) => out.push(Err(e)),
            }
            futures::stream::iter(out)
        });
        Ok(stream.boxed())
    }

    /// System + user prompt to a JSON value, for background work.
    ///
    /// Skips the profile's chat-style prompt, caps the temperature, uses
    /// `json_mode` when the profile supports it (dropping it if the server
    /// rejects it), parses leniently and retries once with a nudge.
    pub async fn complete_json(&self, system: &str, user: &str) -> Result<Value> {
        let messages = vec![ChatMessage::system(system), ChatMessage::user(user)];
        let mut req = self.build(messages, &[], self.profile.json_mode, false);
        req.temperature = Some(self.profile.temperature.min(JSON_MAX_TEMPERATURE));
        let budget = self.profile.max_output_tokens.max(JSON_MIN_OUTPUT_TOKENS);
        req.max_tokens = Some(budget);
        let first = match self.provider.complete(req.clone()).await {
            Ok(r) => r,
            Err(e) if req.json_mode && e.kind == ErrorKind::Backend && !is_context_overflow(&e) => {
                tracing::debug!(model = %self.model, error = %e, "json mode rejected, retrying without it");
                req.json_mode = false;
                self.provider.complete(req.clone()).await?
            }
            Err(e) => return Err(e),
        };
        let text = self.postprocess(&first.content);
        if let Some(v) = extract_json(&text) {
            return Ok(v);
        }

        tracing::debug!(model = %self.model, "reply was not JSON, retrying once");
        let nudged = vec![
            ChatMessage::system(format!("{}\n\n{JSON_NUDGE}", system.trim())),
            ChatMessage::user(format!("{}\n\n{JSON_NUDGE}", user.trim())),
        ];
        let mut retry = self.build(nudged, &[], req.json_mode, false);
        retry.temperature = Some(self.profile.temperature.min(JSON_RETRY_TEMPERATURE));
        retry.max_tokens = Some(budget);
        let second = self.provider.complete(retry).await?;
        let text = self.postprocess(&second.content);
        extract_json(&text).ok_or_else(|| {
            Error::backend(format!(
                "{}: model did not return valid JSON: {}",
                self.model,
                oshi_core::text::truncate_chars(text.trim(), 200)
            ))
        })
    }

    /// Plain-text description of an image, for a vision model. `prompt`
    /// is the instruction; the profile's chat-style prompt is skipped.
    pub async fn describe_image(&self, bytes: &[u8], mime: &str, prompt: &str) -> Result<String> {
        let messages = vec![ChatMessage::user_with_images(
            prompt,
            vec![data_url(mime, bytes)],
        )];
        let mut req = self.build(messages, &[], false, false);
        req.temperature = Some(self.profile.temperature.min(DESCRIBE_MAX_TEMPERATURE));
        let resp = self.provider.complete(req).await?;
        let text = self.postprocess(&resp.content);
        if text.is_empty() {
            return Err(Error::backend(format!(
                "{}: empty image description",
                self.model
            )));
        }
        Ok(text)
    }
}

const DESCRIBE_MAX_TEMPERATURE: f32 = 0.3;

/// One speech-to-text model.
#[derive(Clone)]
pub struct TranscriptionHandle {
    pub provider: Arc<dyn TranscriptionProvider>,
    pub provider_name: String,
    pub model: String,
    pub language: Option<String>,
}

impl std::fmt::Debug for TranscriptionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranscriptionHandle")
            .field("provider", &self.provider_name)
            .field("model", &self.model)
            .finish()
    }
}

impl TranscriptionHandle {
    /// Transcribes an audio file. The file name gets an extension that
    /// matches `mime` when it has none.
    pub async fn transcribe(
        &self,
        audio: Vec<u8>,
        mime: &str,
        name: Option<&str>,
    ) -> Result<String> {
        let file_name = audio_file_name(name, mime);
        self.provider
            .transcribe(
                &self.model,
                audio,
                mime,
                &file_name,
                self.language.as_deref(),
            )
            .await
    }
}

/// `voice.ogg` style name; speech servers pick the decoder by extension.
pub fn audio_file_name(name: Option<&str>, mime: &str) -> String {
    let ext = match mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "audio/ogg" | "audio/opus" | "application/ogg" => "ogg",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/webm" | "video/webm" => "webm",
        "audio/flac" | "audio/x-flac" => "flac",
        "video/mp4" => "mp4",
        _ => "ogg",
    };
    let base: String = name
        .unwrap_or("audio")
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("audio")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let has_ext = base
        .rsplit_once('.')
        .is_some_and(|(stem, e)| !stem.is_empty() && (1..=5).contains(&e.len()));
    match (base.is_empty(), has_ext) {
        (true, _) => format!("audio.{ext}"),
        (false, true) => base,
        (false, false) => format!("{base}.{ext}"),
    }
}

fn join_nonempty(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Rewrites tool traffic as plain text for models without native tools.
fn tool_turn_as_text(mut m: ChatMessage) -> ChatMessage {
    match m.role {
        ChatRole::Tool => {
            let id = m.tool_call_id.take().unwrap_or_else(|| "tool".into());
            ChatMessage::user(format!(
                "[Result of {id}]\n{}\n\n{TEXT_TOOL_RESULT_CUE}",
                m.content
            ))
        }
        ChatRole::Assistant if !m.tool_calls.is_empty() => {
            let mut text = m.content.trim().to_string();
            for c in std::mem::take(&mut m.tool_calls) {
                let args = if c.arguments.trim().is_empty() {
                    Value::Object(Default::default())
                } else {
                    serde_json::from_str(&c.arguments).unwrap_or(Value::String(c.arguments.clone()))
                };
                let call = serde_json::json!({ "name": c.name, "arguments": args });
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("<tool_call>{call}</tool_call>"));
            }
            m.content = text;
            m
        }
        _ => m,
    }
}

/// Moves system messages into user turns for templates without a system role.
fn fold_system(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len() + 1);
    let mut pending: Vec<String> = Vec::new();
    let mut seen_user = false;
    for m in messages {
        match m.role {
            ChatRole::System => {
                if !m.content.trim().is_empty() {
                    pending.push(m.content.trim().to_string());
                }
            }
            ChatRole::User if !pending.is_empty() => {
                let mut u = m;
                u.content = format!("[Instructions]\n{}\n\n{}", pending.join("\n\n"), u.content);
                pending.clear();
                seen_user = true;
                out.push(u);
            }
            ChatRole::User => {
                seen_user = true;
                out.push(m);
            }
            _ => {
                if !pending.is_empty() {
                    // The template wants a user turn first.
                    let instr = format!("[Instructions]\n{}", pending.join("\n\n"));
                    pending.clear();
                    out.push(ChatMessage::user(instr));
                    seen_user = true;
                } else if !seen_user && out.is_empty() && m.role == ChatRole::Assistant {
                    out.push(ChatMessage::user(
                        "[Instructions]\nContinue the conversation.",
                    ));
                    seen_user = true;
                }
                out.push(m);
            }
        }
    }
    if !pending.is_empty() {
        out.push(ChatMessage::user(format!(
            "[Instructions]\n{}",
            pending.join("\n\n")
        )));
    }
    out
}

/// Merges consecutive messages with the same role, keeping speaker names.
fn merge_same_role(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    for mut m in messages {
        let mergeable = |a: &ChatMessage, b: &ChatMessage| {
            a.role == b.role
                && matches!(
                    a.role,
                    ChatRole::User | ChatRole::Assistant | ChatRole::System
                )
                && a.tool_calls.is_empty()
                && b.tool_calls.is_empty()
        };
        match out.last_mut() {
            Some(last) if mergeable(last, &m) => {
                last.images.append(&mut m.images);
                if last.name != m.name
                    && let Some(n) = last.name.take()
                {
                    last.content = format!("{n}: {}", last.content);
                }
                let next = match (&m.name, last.name.is_none()) {
                    (Some(n), true) => format!("{n}: {}", m.content),
                    _ => m.content,
                };
                last.content = join_nonempty(&[last.content.trim_end(), next.trim()]);
            }
            _ => out.push(m),
        }
    }
    out
}

/// Removes thinking blocks. Handles a close tag without an opening one
/// (templates that put the open tag in the prompt) and an unterminated
/// block, which hides everything after its open tag.
pub fn strip_thinking(text: &str, tags: &[(String, String)]) -> String {
    let mut s = text.to_string();
    for (open, close) in tags {
        if open.is_empty() || close.is_empty() {
            continue;
        }
        if let Some(ci) = s.find(close.as_str())
            && s.find(open.as_str()).is_none_or(|oi| oi > ci)
        {
            s = s[ci + close.len()..].to_string();
        }
        while let Some(oi) = s.find(open.as_str()) {
            let body = oi + open.len();
            match s[body..].find(close.as_str()) {
                Some(rel) => s.replace_range(oi..body + rel + close.len(), ""),
                None => {
                    s.truncate(oi);
                    break;
                }
            }
        }
    }
    s
}

fn postprocess_text(profile: &ModelProfile, text: &str) -> String {
    let text = if profile.strip_thinking {
        strip_thinking(text, &profile.thinking_tags)
    } else {
        text.to_string()
    };
    text.trim().to_string()
}

/// Cuts a tool tag that was cut off at the end, like `[TOOL_C`. Some
/// providers return that when their own tool parser fails.
fn strip_partial_tool_tag(text: &str) -> &str {
    let t = text.trim_end();
    for (open, _) in TOOL_TAGS {
        for n in (3..open.len()).rev() {
            let part = &open[..n];
            if let Some(head) = t.strip_suffix(part)
                && head.chars().last().is_none_or(char::is_whitespace)
            {
                return head.trim_end();
            }
        }
    }
    text
}

fn tool_names(tools: &[ToolSpec]) -> Vec<String> {
    tools.iter().map(|t| t.name.clone()).collect()
}

fn postprocess_response(
    profile: &ModelProfile,
    mut resp: ChatResponse,
    tools: &[String],
) -> ChatResponse {
    resp.content = strip_partial_tool_tag(&postprocess_text(profile, &resp.content)).to_string();
    if resp.tool_calls.is_empty() && (!tools.is_empty() || contains_tool_markup(&resp.content)) {
        let (rest, calls) = extract_text_tool_calls_for(&resp.content, tools);
        if !calls.is_empty() {
            resp.content = rest;
            resp.tool_calls = calls;
            if matches!(resp.finish_reason, FinishReason::Stop) {
                resp.finish_reason = FinishReason::ToolCalls;
            }
        }
    }
    resp
}

/// Incremental filter for streamed text. Hides thinking blocks and tool
/// call markup even when tags are split across chunks, and drops leading
/// whitespace.
#[derive(Debug, Clone)]
pub struct StreamFilter {
    pairs: Vec<(String, Option<String>)>,
    buf: String,
    /// Close tag of the block being hidden; `Some(None)` hides to the end.
    inside: Option<Option<String>>,
    /// Inside a thinking block opened by the prompt. Hidden text is kept
    /// in `held` in case no close tag ever comes.
    implicit: bool,
    held: String,
    started: bool,
}

impl StreamFilter {
    pub fn new(profile: &ModelProfile) -> Self {
        let mut pairs: Vec<(String, Option<String>)> = Vec::new();
        if profile.strip_thinking {
            for (o, c) in &profile.thinking_tags {
                if !o.is_empty() && !c.is_empty() {
                    pairs.push((o.clone(), Some(c.clone())));
                }
            }
        }
        for (o, c) in TOOL_TAGS {
            pairs.push(((*o).to_string(), c.map(str::to_string)));
        }
        let prefilled_close = profile
            .thinking_tags
            .iter()
            .find(|(o, c)| !o.is_empty() && !c.is_empty())
            .map(|(_, c)| c.clone())
            .filter(|_| profile.strip_thinking && profile.thinking_prefilled);
        Self {
            pairs,
            buf: String::new(),
            implicit: prefilled_close.is_some(),
            inside: prefilled_close.map(Some),
            held: String::new(),
            started: false,
        }
    }

    /// Feeds a delta and returns the text that is safe to show now.
    pub fn push(&mut self, delta: &str) -> String {
        self.buf.push_str(delta);
        let mut out = String::new();
        loop {
            match &self.inside {
                Some(None) => {
                    self.buf.clear();
                    break;
                }
                Some(Some(close)) => {
                    if let Some(i) = self.buf.find(close.as_str()) {
                        let len = close.len();
                        self.buf.drain(..i + len);
                        self.inside = None;
                        self.implicit = false;
                        self.held.clear();
                        continue;
                    }
                    let keep = partial_suffix(&self.buf, close);
                    let cut = self.buf.len() - keep;
                    let hidden: String = self.buf.drain(..cut).collect();
                    if self.implicit {
                        self.held.push_str(&hidden);
                    }
                    break;
                }
                None => {
                    let hit = self
                        .pairs
                        .iter()
                        .filter_map(|(o, c)| {
                            self.buf.find(o.as_str()).map(|i| (i, o.len(), c.clone()))
                        })
                        .min_by_key(|(i, _, _)| *i);
                    if let Some((i, olen, close)) = hit {
                        out.push_str(&self.buf[..i]);
                        self.buf.drain(..i + olen);
                        self.inside = Some(close);
                        continue;
                    }
                    let keep = self
                        .pairs
                        .iter()
                        .map(|(o, _)| partial_suffix(&self.buf, o))
                        .max()
                        .unwrap_or(0);
                    let cut = self.buf.len() - keep;
                    out.push_str(&self.buf[..cut]);
                    self.buf.drain(..cut);
                    break;
                }
            }
        }
        self.emit(out)
    }

    /// Flushes held text at the end of the stream. Text inside an
    /// unterminated block is dropped, except for a prefilled thinking block
    /// that never closed: then the server already removed the thinking and
    /// the held text is the reply.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if self.implicit {
            self.implicit = false;
            self.inside = None;
            let mut held = std::mem::take(&mut self.held);
            held.push_str(&std::mem::take(&mut self.buf));
            out = self.push(&held);
        }
        let rest = if self.inside.is_none() {
            let buf = std::mem::take(&mut self.buf);
            strip_partial_tool_tag(&buf).to_string()
        } else {
            self.buf.clear();
            String::new()
        };
        out.push_str(&self.emit(rest));
        out
    }

    fn emit(&mut self, out: String) -> String {
        if self.started {
            return out;
        }
        let t = out.trim_start();
        if t.is_empty() {
            return String::new();
        }
        self.started = true;
        t.to_string()
    }
}

/// Length of the longest suffix of `s` that is a proper prefix of `tag`.
fn partial_suffix(s: &str, tag: &str) -> usize {
    let max = tag.len().saturating_sub(1).min(s.len());
    (1..=max)
        .rev()
        .find(|&len| {
            let start = s.len() - len;
            s.is_char_boundary(start) && tag.starts_with(&s[start..])
        })
        .unwrap_or(0)
}

/// One embedding model.
#[derive(Clone)]
pub struct EmbeddingHandle {
    pub provider: Arc<dyn EmbeddingProvider>,
    pub model: String,
    /// Expected vector size. Longer vectors are truncated and renormalised
    /// (fine for Matryoshka models); shorter ones are an error.
    pub dimensions: Option<usize>,
}

impl std::fmt::Debug for EmbeddingHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddingHandle")
            .field("provider", &self.provider.name())
            .field("model", &self.model)
            .field("dimensions", &self.dimensions)
            .finish()
    }
}

impl EmbeddingHandle {
    /// Name of the vector space: the model, plus the size when it is cut.
    /// Vectors from different spaces must not be compared.
    pub fn space(&self) -> String {
        match self.dimensions {
            Some(d) => format!("{}@{d}", self.model),
            None => self.model.clone(),
        }
    }

    /// Embeds texts in batches of 32, preserving order.
    pub async fn embed(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(EMBED_BATCH) {
            let vectors = self.provider.embed(&self.model, batch.to_vec()).await?;
            if vectors.len() != batch.len() {
                return Err(Error::backend(format!(
                    "{}: {} embeddings for {} inputs",
                    self.provider.name(),
                    vectors.len(),
                    batch.len()
                )));
            }
            for v in vectors {
                out.push(self.fit(v)?);
            }
        }
        Ok(out)
    }

    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(vec![text.to_string()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| {
                Error::backend(format!("{}: no embedding returned", self.provider.name()))
            })
    }

    fn fit(&self, mut v: Vec<f32>) -> Result<Vec<f32>> {
        let Some(dim) = self.dimensions else {
            return Ok(v);
        };
        if v.len() < dim {
            return Err(Error::config(format!(
                "embedding model `{}` returned {} dimensions, config expects {dim}",
                self.model,
                v.len()
            )));
        }
        if v.len() > dim {
            v.truncate(dim);
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                v.iter_mut().for_each(|x| *x /= norm);
            }
        }
        Ok(v)
    }
}
