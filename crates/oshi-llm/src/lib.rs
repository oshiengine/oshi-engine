//! LLM provider abstraction with an OpenAI-compatible client.

pub mod handle;
pub mod json;
pub mod openai;
pub mod profile;
pub mod provider;
pub mod router;
pub mod text_tools;
mod traced;
pub mod types;

pub use handle::{
    EmbeddingHandle, ModelHandle, StreamFilter, TranscriptionHandle, audio_file_name,
    strip_thinking,
};
pub use json::{extract_json, extract_json_object, lenient_number};
pub use openai::{OpenAiCompatible, is_context_overflow};
pub use profile::{ModelProfile, ProfileSet};
pub use provider::{ChatProvider, ChatStream, EmbeddingProvider, TranscriptionProvider};
pub use router::LlmRouter;
pub use text_tools::{
    contains_tool_markup, extract_text_tool_calls, extract_text_tool_calls_for,
    render_tools_as_text,
};
pub use types::*;
