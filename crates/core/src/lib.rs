//! Append-only code-mode agent loop and streaming model clients.

mod agent;
mod baseline;
mod decider;
mod message;
mod model;
pub mod openai;
mod skills;

pub use agent::{Agent, AgentError, SYSTEM_PROMPT, Session};
pub use baseline::{BaselineAgent, BaselineError};
pub use decider::ModelDecider;
pub use message::{Message, Role, ToolCall};
pub use model::{
    CacheStats, Event, EventStream, MockModel, ModelClient, ModelError, ModelResponse,
    ToolDefinition, TransportError, Usage,
};
pub use skills::{SkillError, SkillStore};

/// The only tool exposed to the main model in code mode.
pub const RUN_CODE_TOOL_NAME: &str = "run_code";

/// Builds the stable `run_code` function-tool definition.
#[must_use]
pub fn run_code_tool() -> ToolDefinition {
    ToolDefinition {
        name: RUN_CODE_TOOL_NAME.to_owned(),
        description: "Run a short Python program that composes host functions. Return only the value needed for the next model step.".to_owned(),
        strict: true,
        parameters: serde_json::json!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "Python source code to execute"
                }
            },
            "required": ["code"],
            "additionalProperties": false
        }),
    }
}
