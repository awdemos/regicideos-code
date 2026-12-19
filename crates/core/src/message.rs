use serde::{Deserialize, Serialize};

/// Roles supported by the append-only model transcript.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Fixed instructions supplied by the harness.
    System,
    /// Input supplied by the account user.
    User,
    /// Model output, optionally including tool calls.
    Assistant,
    /// The returned value from one tool invocation.
    Tool,
}

/// A model tool invocation with provider-encoded arguments.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned correlation identifier.
    pub id: String,
    /// Stable tool name.
    pub name: String,
    /// `JSON`-encoded function arguments in Phase 1 compatibility mode.
    pub arguments: String,
}

impl ToolCall {
    /// Creates a `run_code` call using the portable string-field encoding.
    #[must_use]
    pub fn run_code(id: impl Into<String>, code: &str) -> Self {
        Self {
            id: id.into(),
            name: crate::RUN_CODE_TOOL_NAME.to_owned(),
            arguments: serde_json::json!({ "code": code }).to_string(),
        }
    }
}

/// One immutable entry in the append-only conversation log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Author role.
    pub role: Role,
    /// Correlates a tool result with its assistant tool call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Text content, or an empty string for a tool-only assistant response.
    pub content: String,
    /// Tool calls made by an assistant response.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl Message {
    /// Creates fixed system instructions.
    #[must_use]
    pub fn system(content: impl Into<String>) -> Self {
        Self::text(Role::System, content)
    }

    /// Creates a user prompt.
    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self::text(Role::User, content)
    }

    /// Creates an assistant response and preserves every tool call.
    #[must_use]
    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
        }
    }

    /// Creates a tool result message.
    #[must_use]
    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    fn text(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }
}
