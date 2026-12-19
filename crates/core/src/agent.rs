use std::{num::NonZeroUsize, sync::Arc};

use futures_util::StreamExt;
use regicideos_runtime::{CodeRuntime, HostFns, RuntimeError};
use serde::Deserialize;
use thiserror::Error;
use tracing::{debug, instrument};

use crate::{Event, Message, ModelClient, ModelError, RUN_CODE_TOOL_NAME, ToolCall, run_code_tool};

#[derive(Deserialize)]
struct RunCodeArguments {
    code: String,
}

/// Fixed instructions at the start of every Phase 1 transcript.
pub const SYSTEM_PROMPT: &str = "You are RegicideOS Code. Use run_code to compose host functions and return only the result needed for the task.";

/// Failures that terminate an agent session.
#[derive(Debug, Error)]
pub enum AgentError {
    /// The model provider failed.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// The code runtime failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// A model called a tool other than `run_code`.
    #[error("model requested unknown tool: {0}")]
    UnknownTool(String),
    /// A `run_code` call did not contain the required string field.
    #[error("invalid run_code arguments")]
    InvalidRunCodeArguments(#[from] serde_json::Error),
    /// The final permitted model response still requested tool execution.
    #[error("agent exceeded the {max_turns}-turn model request limit")]
    MaxTurnsExceeded {
        /// Configured model request limit.
        max_turns: usize,
    },
}

/// A completed session with its full append-only transcript.
#[derive(Debug)]
pub struct Session {
    messages: Vec<Message>,
    final_response: String,
}

impl Session {
    /// Borrows every message in append order.
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Borrows the final assistant text.
    #[must_use]
    pub fn final_response(&self) -> &str {
        &self.final_response
    }
}

/// The minimal code-mode agent loop.
pub struct Agent {
    model: Arc<dyn ModelClient>,
    runtime: Arc<dyn CodeRuntime>,
    host: Arc<dyn HostFns>,
    messages: Vec<Message>,
    max_turns: NonZeroUsize,
}

impl std::fmt::Debug for Agent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Agent")
            .field("messages", &self.messages)
            .field("max_turns", &self.max_turns)
            .finish_non_exhaustive()
    }
}

impl Agent {
    /// Creates an agent with fixed system instructions and an empty conversation.
    #[must_use]
    pub fn new(
        model: Arc<dyn ModelClient>,
        runtime: Arc<dyn CodeRuntime>,
        host: Arc<dyn HostFns>,
        max_turns: NonZeroUsize,
    ) -> Self {
        Self {
            model,
            runtime,
            host,
            messages: vec![Message::system(SYSTEM_PROMPT)],
            max_turns,
        }
    }

    /// Runs until the model answers without a tool call or reaches the turn limit.
    ///
    /// # Errors
    ///
    /// Returns provider, decoding, or runtime failures, an unknown tool error, or
    /// [`AgentError::MaxTurnsExceeded`] when the final permitted response still calls a tool.
    #[instrument(skip(self, prompt))]
    pub async fn run(mut self, prompt: &str) -> Result<Session, AgentError> {
        self.messages.push(Message::user(prompt));

        for turn in 1..=self.max_turns.get() {
            debug!(turn, "requesting model completion");
            let tools = [run_code_tool()];
            let mut stream = self.model.complete(&self.messages, &tools);
            let mut content = String::new();
            let mut tool_calls = Vec::new();

            while let Some(event) = stream.next().await {
                match event? {
                    Event::TextDelta(delta) => content.push_str(&delta),
                    Event::ToolCall(call) => tool_calls.push(call),
                    Event::Finished => {}
                }
            }
            drop(stream);

            let has_tool_calls = !tool_calls.is_empty();
            self.messages
                .push(Message::assistant(content.clone(), tool_calls.clone()));

            if !has_tool_calls {
                return Ok(Session {
                    messages: self.messages,
                    final_response: content,
                });
            }

            for call in tool_calls {
                self.execute_tool(call).await?;
            }
        }

        Err(AgentError::MaxTurnsExceeded {
            max_turns: self.max_turns.get(),
        })
    }

    async fn execute_tool(&mut self, call: ToolCall) -> Result<(), AgentError> {
        if call.name != RUN_CODE_TOOL_NAME {
            return Err(AgentError::UnknownTool(call.name));
        }

        let arguments: RunCodeArguments = serde_json::from_str(&call.arguments)?;
        let output = self.runtime.run(&arguments.code, self.host.clone()).await?;
        self.messages
            .push(Message::tool(call.id, output.context_string()));
        Ok(())
    }
}
