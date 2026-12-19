use std::{collections::VecDeque, pin::Pin, sync::Mutex};

use futures_core::Stream;
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::{Message, ToolCall};

/// A single model-facing tool definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Stable invocation name.
    pub name: String,
    /// Model-facing instructions.
    pub description: String,
    /// Portable `JSON` schema for providers without freeform tool inputs.
    pub parameters: Value,
    /// Whether the provider should enforce the schema strictly.
    pub strict: bool,
}

/// One streamed model event.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An assistant text fragment.
    TextDelta(String),
    /// A complete tool call assembled from provider deltas.
    ToolCall(ToolCall),
    /// The provider finished this response.
    Finished,
}

/// A scripted assistant response used by [`MockModel`].
#[derive(Clone, Debug, PartialEq)]
pub struct ModelResponse {
    /// Assistant text, possibly empty when only calling tools.
    pub content: String,
    /// Complete tool calls requested by this response.
    pub tool_calls: Vec<ToolCall>,
}

impl ModelResponse {
    /// Creates a final text response with no tool calls.
    #[must_use]
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            tool_calls: Vec::new(),
        }
    }

    /// Creates one `run_code` tool-call response.
    #[must_use]
    pub fn run_code(id: impl Into<String>, code: &str) -> Self {
        Self {
            content: String::new(),
            tool_calls: vec![ToolCall::run_code(id, code)],
        }
    }

    fn into_events(self) -> Vec<Event> {
        let mut events = Vec::with_capacity(self.tool_calls.len() + 2);
        if !self.content.is_empty() {
            events.push(Event::TextDelta(self.content));
        }
        events.extend(self.tool_calls.into_iter().map(Event::ToolCall));
        events.push(Event::Finished);
        events
    }
}

/// Sanitized transport failure with a private reqwest source.
#[derive(Debug, Error)]
#[error("model transport failed: {message}")]
pub struct TransportError {
    message: String,
    #[source]
    source: reqwest::Error,
}

impl TransportError {
    pub(crate) fn new(error: reqwest::Error) -> Self {
        let error = error.without_url();
        let message = error.to_string();
        Self {
            message,
            source: error,
        }
    }
}

/// Failures produced by a model provider or scripted model.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ModelError {
    /// The `HTTP` provider request or response stream failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The provider returned malformed streaming data.
    #[error("model response decoding failed: {message}")]
    Decode {
        /// Decoder-provided failure detail.
        message: String,
    },
    /// The provider rejected a request.
    #[error("model provider returned `HTTP` {status}: {code}")]
    Provider {
        /// Numeric `HTTP` status code.
        status: u16,
        /// Bounded provider code or a generic rejection description.
        code: String,
    },
    /// Required provider configuration is absent or invalid.
    #[error("invalid model configuration: {message}")]
    Configuration {
        /// Configuration failure detail.
        message: String,
    },
    /// A scripted model received more requests than it has responses.
    #[error("scripted model has no remaining responses")]
    ScriptExhausted,
}

/// A sendable stream of model events tied to the request lifetime.
pub type EventStream<'a> = Pin<Box<dyn Stream<Item = Result<Event, ModelError>> + Send + 'a>>;

/// Streaming model client used by the agent loop and background deciders.
pub trait ModelClient: Send + Sync {
    /// Starts one streaming completion with a deterministic message and tool slice.
    fn complete<'a>(
        &'a self,
        messages: &'a [Message],
        tools: &'a [ToolDefinition],
    ) -> EventStream<'a>;
}

/// A deterministic model that replays scripted responses.
#[derive(Debug)]
pub struct MockModel {
    responses: Mutex<VecDeque<ModelResponse>>,
}

impl MockModel {
    /// Creates a model that returns responses in insertion order.
    #[must_use]
    pub fn new(responses: impl IntoIterator<Item = ModelResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into_iter().collect()),
        }
    }
}

impl ModelClient for MockModel {
    fn complete<'a>(
        &'a self,
        _messages: &'a [Message],
        _tools: &'a [ToolDefinition],
    ) -> EventStream<'a> {
        let response = self
            .responses
            .lock()
            .expect("mock model response lock poisoned")
            .pop_front();
        let events = match response {
            Some(response) => response
                .into_events()
                .into_iter()
                .map(Ok)
                .collect::<Vec<_>>(),
            None => vec![Err(ModelError::ScriptExhausted)],
        };
        Box::pin(stream::iter(events))
    }
}
