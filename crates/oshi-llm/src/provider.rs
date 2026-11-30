//! Provider traits. Every backend (OpenAI-compatible, Anthropic, Google,
//! subscription logins) implements these, and nothing else in the engine
//! talks HTTP to a model directly.

use async_trait::async_trait;
use futures::stream::BoxStream;
use oshi_core::Result;

use crate::types::{ChatRequest, ChatResponse, StreamEvent};

pub type ChatStream = BoxStream<'static, Result<StreamEvent>>;

#[async_trait]
pub trait ChatProvider: Send + Sync {
    /// Provider name from config, used in logs.
    fn name(&self) -> &str;

    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse>;

    /// Streams text deltas, then a final [`StreamEvent::Done`] with the full
    /// response. Dropping the stream cancels the request.
    async fn stream(&self, req: ChatRequest) -> Result<ChatStream>;

    /// Model ids the backend reports, for `oshi doctor` and the settings UI.
    async fn list_models(&self) -> Result<Vec<String>>;
}

#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn name(&self) -> &str;

    /// One vector per input, in input order.
    async fn embed(&self, model: &str, inputs: Vec<String>) -> Result<Vec<Vec<f32>>>;
}

#[async_trait]
pub trait TranscriptionProvider: Send + Sync {
    fn name(&self) -> &str;

    /// Speech to text. `file_name` should end in the audio format's
    /// extension; some servers pick the decoder from it.
    async fn transcribe(
        &self,
        model: &str,
        audio: Vec<u8>,
        mime: &str,
        file_name: &str,
        language: Option<&str>,
    ) -> Result<String>;
}
