use std::{num::NonZeroUsize, sync::Arc};

use futures_util::StreamExt;
use regicideos_runtime::{HostArguments, HostError, HostFns};
use thiserror::Error;

use crate::{CacheStats, Event, Message, ModelClient, ModelError, Session, ToolDefinition};

/// Errors from the separate-tool baseline loop.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum BaselineError {
    /// The model provider failed.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// A primitive failed.
    #[error(transparent)]
    Host(#[from] HostError),
    /// A response had no text or tool calls.
    #[error("model returned an empty response")]
    EmptyResponse,
    /// The model requested too many turns.
    #[error("baseline exceeded the {0}-turn limit")]
    MaxTurns(usize),
}

/// Agent loop that exposes every primitive as a separate model tool.
pub struct BaselineAgent {
    model: Arc<dyn ModelClient>,
    host: Arc<dyn HostFns>,
    messages: Vec<Message>,
    max_turns: NonZeroUsize,
    stats: CacheStats,
}

impl std::fmt::Debug for BaselineAgent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BaselineAgent")
            .field("message_count", &self.messages.len())
            .field("max_turns", &self.max_turns)
            .finish_non_exhaustive()
    }
}

impl BaselineAgent {
    /// Creates a separate-tool baseline with the same host and model as code mode.
    #[must_use]
    pub fn new(
        model: Arc<dyn ModelClient>,
        host: Arc<dyn HostFns>,
        max_turns: NonZeroUsize,
    ) -> Self {
        Self {
            model,
            host,
            messages: vec![Message::system(
                "Use the available primitives directly and return only the information needed for the task.",
            )],
            max_turns,
            stats: CacheStats::default(),
        }
    }

    /// Returns token and cache statistics.
    #[must_use]
    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    /// Runs the separate-tool loop.
    ///
    /// # Errors
    ///
    /// Returns provider, primitive, decoding, empty-response, or turn-limit failures.
    pub async fn run(&mut self, prompt: &str) -> Result<Session<'_>, BaselineError> {
        self.messages.push(Message::user(prompt));
        let tools = self
            .host
            .list_tools()
            .into_iter()
            .map(|tool| ToolDefinition {
                name: tool.name,
                description: tool.description,
                parameters: tool.schema,
                strict: false,
            })
            .collect::<Vec<_>>();
        for _ in 0..self.max_turns.get() {
            let mut stream = self.model.complete(&self.messages, &tools);
            let mut content = String::new();
            let mut calls = Vec::new();
            let mut finished = false;
            while let Some(event) = stream.next().await {
                match event? {
                    Event::TextDelta(delta) => content.push_str(&delta),
                    Event::ToolCall(call) => calls.push(call),
                    Event::Usage(usage) => self.stats.record(&usage),
                    Event::Finished => {
                        finished = true;
                        break;
                    }
                }
            }
            if !finished {
                return Err(ModelError::Decode {
                    message: "baseline stream ended early".to_owned(),
                }
                .into());
            }
            drop(stream);
            if content.is_empty() && calls.is_empty() {
                return Err(BaselineError::EmptyResponse);
            }
            self.messages
                .push(Message::assistant(content.clone(), calls.clone()));
            if calls.is_empty() {
                return Ok(Session::new(&self.messages, content));
            }
            for call in calls {
                let arguments =
                    HostArguments::from_json(&serde_json::from_str(&call.arguments).map_err(
                        |error| HostError::InvalidArguments {
                            name: call.name.clone(),
                            message: error.to_string(),
                        },
                    )?)?;
                let output = self.host.call(&call.name, arguments).await?;
                self.messages
                    .push(Message::tool(call.id, output.to_string()));
            }
        }
        Err(BaselineError::MaxTurns(self.max_turns.get()))
    }
}
