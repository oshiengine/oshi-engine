use serde::{Deserialize, Serialize};

/// Who executes a tool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum ToolOwner {
    /// Implemented inside the engine (memory recall, stance, topic shift...).
    Engine,
    /// Implemented by a module process; the call is forwarded over the event stream.
    Module(String),
}

/// A tool the LLM may call. `parameters` is a JSON Schema object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
    pub owner: ToolOwner,
    /// Feature that must be enabled for the user in the current chat, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
}

/// A tool call after parsing and correction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: String,
    pub ok: bool,
    /// Text handed back to the LLM.
    pub content: String,
}
