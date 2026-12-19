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

/// One validated entry in the append-only conversation log.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<ToolCall>,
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

    /// Returns the author role.
    #[must_use]
    pub fn role(&self) -> Role {
        self.role
    }

    /// Returns the text content.
    #[must_use]
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Returns assistant tool calls in response order.
    #[must_use]
    pub fn tool_calls(&self) -> &[ToolCall] {
        &self.tool_calls
    }

    /// Returns the tool correlation ID when this is a tool message.
    #[must_use]
    pub fn tool_call_id(&self) -> Option<&str> {
        self.tool_call_id.as_deref()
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

#[derive(Deserialize)]
struct WireMessage {
    role: Role,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<ToolCall>,
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = WireMessage::deserialize(deserializer)?;
        let valid_correlation = match wire.role {
            Role::Tool => wire.tool_call_id.as_ref().is_some_and(|id| !id.is_empty()),
            Role::System | Role::User | Role::Assistant => wire.tool_call_id.is_none(),
        };
        if !valid_correlation {
            return Err(serde::de::Error::custom(
                "tool_call_id is required for tool messages and forbidden elsewhere",
            ));
        }
        if wire.role != Role::Assistant && !wire.tool_calls.is_empty() {
            return Err(serde::de::Error::custom(
                "only assistant messages may contain tool calls",
            ));
        }
        Ok(Self {
            role: wire.role,
            tool_call_id: wire.tool_call_id,
            content: wire.content,
            tool_calls: wire.tool_calls,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_role_combinations_are_rejected() {
        for json in [
            r#"{"role":"tool","content":"result"}"#,
            r#"{"role":"user","content":"x","tool_call_id":"bad"}"#,
        ] {
            assert!(serde_json::from_str::<Message>(json).is_err(), "{json}");
        }
        let user_call = r#"{"role":"user","content":"x","tool_calls":[{"id":"1","name":"run_code","arguments":"{}"}]}"#;
        assert!(serde_json::from_str::<Message>(user_call).is_err());
    }
}
