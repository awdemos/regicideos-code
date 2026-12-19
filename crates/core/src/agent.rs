use std::{num::NonZeroUsize, sync::Arc};
use tokio::task::JoinHandle;

use futures_util::StreamExt;
use regicideos_runtime::{CodeRuntime, HostError, HostFns, RuntimeError};
use serde::Deserialize;
use thiserror::Error;
use tracing::{debug, instrument};

use crate::{
    CacheStats, Event, Message, ModelClient, ModelError, RUN_CODE_TOOL_NAME, SkillStore, ToolCall,
    run_code_tool,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunCodeArguments {
    code: String,
}

#[derive(Debug)]
struct PreparedCall {
    id: String,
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
    /// A host function failed.
    #[error(transparent)]
    Host(#[from] HostError),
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
    /// The provider returned no text and no tool calls.
    #[error("model returned an empty response")]
    EmptyResponse,
    /// Tool-call IDs must be nonempty and unique within a response.
    #[error("invalid tool-call correlation: {message}")]
    InvalidToolCallId {
        /// Validation failure detail.
        message: String,
    },
    /// A response exceeded a configured safety budget.
    #[error("model response exceeded the {resource} limit of {limit} bytes")]
    ResponseLimit {
        /// Bounded response component.
        resource: &'static str,
        /// Configured byte limit.
        limit: usize,
    },
    /// A response requested too many runtime executions.
    #[error("model requested {actual} tool calls; the limit is {limit}")]
    ToolCallLimit {
        /// Calls requested by the model.
        actual: usize,
        /// Configured call limit.
        limit: usize,
    },
}

/// A completed session borrowing its full append-only transcript.
pub struct Session<'a> {
    messages: &'a [Message],
    final_response: String,
}

impl std::fmt::Debug for Session<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Session")
            .field("message_count", &self.messages.len())
            .field("response_bytes", &self.final_response.len())
            .finish()
    }
}

impl<'a> Session<'a> {
    pub(crate) fn new(messages: &'a [Message], final_response: String) -> Self {
        Self {
            messages,
            final_response,
        }
    }

    /// Borrows every message in append order.
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        self.messages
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
    tool_output_limit: usize,
    stats: CacheStats,
    compaction_threshold: usize,
    compaction: Option<CompactionTask>,
    compaction_completed: bool,
}

struct CompactionTask {
    snapshot_len: usize,
    handle: JoinHandle<Result<String, AgentError>>,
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
            tool_output_limit: 65_536,
            stats: CacheStats::default(),
            compaction_threshold: 100_000,
            compaction: None,
            compaction_completed: false,
        }
    }

    /// Sets the hard token threshold for asynchronous context compaction.
    #[must_use]
    pub fn with_compaction_threshold(mut self, threshold: usize) -> Self {
        self.compaction_threshold = threshold;
        self
    }

    /// Returns running token and cache statistics.
    #[must_use]
    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    /// Adds only the compact top-level skill index to the initial system prompt.
    #[must_use]
    pub fn with_skills(mut self, skills: &SkillStore) -> Self {
        self.messages[0] = Message::system(format!(
            "{SYSTEM_PROMPT}\n\nAvailable skill groups:\n{}",
            skills.starting_context()
        ));
        self
    }

    /// Sets the model-context byte limit without affecting full runtime values.
    #[must_use]
    pub fn with_tool_output_limit(mut self, limit: usize) -> Self {
        self.tool_output_limit = limit;
        self
    }

    /// Borrows the append-only transcript, including after an error.
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Runs until the model answers without a tool call or reaches the turn limit.
    ///
    /// # Errors
    ///
    /// Returns provider, decoding, or runtime failures, an unknown tool error, or
    /// [`AgentError::MaxTurnsExceeded`] when the final permitted response still calls a tool.
    #[instrument(skip(self, prompt))]
    pub async fn run(&mut self, prompt: &str) -> Result<Session<'_>, AgentError> {
        self.compaction_completed = false;
        self.messages.push(Message::user(prompt));

        for turn in 1..=self.max_turns.get() {
            self.prepare_model_call(turn).await?;
            debug!(turn, "requesting model completion");
            let tools = [run_code_tool()];
            let mut stream = self.model.complete(&self.messages, &tools);
            let mut content = String::new();
            let mut tool_calls = Vec::new();
            let mut saw_finished = false;

            while let Some(event) = stream.next().await {
                match event? {
                    Event::TextDelta(delta) => {
                        if content.len().saturating_add(delta.len()) > 1_048_576 {
                            return Err(AgentError::ResponseLimit {
                                resource: "assistant content",
                                limit: 1_048_576,
                            });
                        }
                        content.push_str(&delta);
                    }
                    Event::Usage(usage) => {
                        self.stats.record(&usage);
                        tracing::info!(
                            input_tokens = self.stats.input_tokens,
                            cached_input_tokens = self.stats.cached_input_tokens,
                            cache_hit_rate = self.stats.hit_rate(),
                            "provider cache usage"
                        );
                    }
                    Event::ToolCall(call) => {
                        tool_calls.push(call);
                        if tool_calls.len() > 16 {
                            return Err(AgentError::ToolCallLimit {
                                actual: tool_calls.len(),
                                limit: 16,
                            });
                        }
                    }
                    Event::Finished => {
                        saw_finished = true;
                        break;
                    }
                }
            }
            drop(stream);
            if !saw_finished {
                return Err(ModelError::Decode {
                    message: "model stream ended before its terminal event".to_owned(),
                }
                .into());
            }

            let has_tool_calls = !tool_calls.is_empty();
            if content.is_empty() && !has_tool_calls {
                return Err(AgentError::EmptyResponse);
            }
            self.messages
                .push(Message::assistant(content.clone(), tool_calls.clone()));

            if !has_tool_calls {
                return Ok(Session {
                    messages: &self.messages,
                    final_response: content,
                });
            }

            let prepared = Self::prevalidate(tool_calls)?;
            for call in prepared {
                self.execute_tool(call).await?;
            }
        }

        Err(AgentError::MaxTurnsExceeded {
            max_turns: self.max_turns.get(),
        })
    }

    /// Runs event handlers and wakes the main model only for an exact `escalate` result.
    ///
    /// # Errors
    ///
    /// Returns host, model, runtime, validation, or turn-limit failures from handlers or escalation.
    pub async fn handle_event(
        &mut self,
        event_pattern: &str,
        context: serde_json::Value,
    ) -> Result<bool, AgentError> {
        let outcomes = self.host.emit(event_pattern, context).await?;
        if outcomes.iter().any(|outcome| outcome == "escalate") {
            self.run("An event handler requested main-model review.")
                .await?;
            return Ok(true);
        }
        Ok(false)
    }

    async fn prepare_model_call(&mut self, turn: usize) -> Result<(), AgentError> {
        let hard = self.context_tokens() >= self.compaction_threshold;
        if self
            .compaction
            .as_ref()
            .is_some_and(|task| hard || task.handle.is_finished())
        {
            self.apply_summary(turn).await?;
        }
        if self.compaction.is_none()
            && !self.compaction_completed
            && self.context_tokens() * 100 >= self.compaction_threshold * 70
        {
            self.spawn_summary();
        }
        if hard && self.compaction.is_some() {
            self.apply_summary(turn).await?;
        }
        Ok(())
    }

    fn context_tokens(&self) -> usize {
        self.messages
            .iter()
            .map(|message| {
                message.content().len()
                    + message
                        .tool_calls()
                        .iter()
                        .map(|call| call.arguments.len())
                        .sum::<usize>()
            })
            .sum::<usize>()
            / 4
    }

    fn spawn_summary(&mut self) {
        let snapshot = self.messages.clone();
        let snapshot_len = snapshot.len();
        let model = self.model.clone();
        let handle = tokio::spawn(async move { summarize(model, snapshot).await });
        self.compaction = Some(CompactionTask {
            snapshot_len,
            handle,
        });
    }

    async fn apply_summary(&mut self, _turn: usize) -> Result<(), AgentError> {
        let task = self
            .compaction
            .take()
            .expect("compaction task exists before applying summary");
        let summary = task.handle.await.map_err(|error| ModelError::Decode {
            message: format!("compaction task failed: {error}"),
        })??;
        self.messages.splice(
            ..task.snapshot_len,
            [Message::user(format!(
                "Summary of earlier context:\n{summary}"
            ))],
        );
        self.compaction_completed = true;
        Ok(())
    }

    fn prevalidate(calls: Vec<ToolCall>) -> Result<Vec<PreparedCall>, AgentError> {
        let mut ids = std::collections::BTreeSet::new();
        calls
            .into_iter()
            .map(|call| {
                if call.id.is_empty() {
                    return Err(AgentError::InvalidToolCallId {
                        message: "tool-call id is empty".to_owned(),
                    });
                }
                if !ids.insert(call.id.clone()) {
                    return Err(AgentError::InvalidToolCallId {
                        message: format!("duplicate tool-call id: {}", call.id),
                    });
                }
                if call.name != RUN_CODE_TOOL_NAME {
                    return Err(AgentError::UnknownTool(call.name));
                }
                if call.arguments.len() > 262_144 {
                    return Err(AgentError::ResponseLimit {
                        resource: "run_code arguments",
                        limit: 262_144,
                    });
                }
                let arguments: RunCodeArguments = serde_json::from_str(&call.arguments)?;
                Ok(PreparedCall {
                    id: call.id,
                    code: arguments.code,
                })
            })
            .collect()
    }

    async fn execute_tool(&mut self, call: PreparedCall) -> Result<(), AgentError> {
        let output = self.runtime.run(&call.code, self.host.clone()).await?;
        self.messages.push(Message::tool(
            call.id,
            output.context_string_limited(self.tool_output_limit),
        ));
        Ok(())
    }
}

async fn summarize(
    model: Arc<dyn ModelClient>,
    mut messages: Vec<Message>,
) -> Result<String, AgentError> {
    messages.push(Message::user(
        "Summarize the earlier context for continuation. Preserve decisions, constraints, file paths, unresolved work, and verified evidence. Return only the summary.",
    ));
    let tools = [run_code_tool()];
    let mut stream = model.complete(&messages, &tools);
    let mut content = String::new();
    let mut finished = false;
    while let Some(event) = stream.next().await {
        match event? {
            Event::TextDelta(delta) => content.push_str(&delta),
            Event::Finished => {
                finished = true;
                break;
            }
            Event::ToolCall(call) => {
                return Err(ModelError::Decode {
                    message: format!("compaction unexpectedly requested tool: {}", call.name),
                }
                .into());
            }
            Event::Usage(_) => {}
        }
    }
    if !finished || content.is_empty() {
        return Err(ModelError::Decode {
            message: "compaction summary did not complete".to_owned(),
        }
        .into());
    }
    Ok(content)
}
