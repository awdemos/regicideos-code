//! Sandboxed code execution contracts for `RegicideOS` Code.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Errors produced while running model-written code.
#[derive(Debug, Error)]
pub enum RuntimeError {
    /// The runtime could not execute the supplied program.
    #[error("code execution failed: {message}")]
    Execution {
        /// Runtime-provided failure detail.
        message: String,
    },
    /// A scripted runtime received more calls than it has outputs.
    #[error("scripted runtime has no remaining outputs")]
    ScriptExhausted,
}

/// Errors produced by a host function call.
#[derive(Debug, Error)]
pub enum HostError {
    /// No host function is registered under the requested name.
    #[error("unsupported host function: {name}")]
    Unsupported {
        /// Requested function name.
        name: String,
    },
}

/// Async host functions exposed to model-written code.
#[async_trait]
pub trait HostFns: Send + Sync {
    /// Calls a host function by its stable primitive name.
    async fn call(&self, name: &str, arguments: Value) -> Result<Value, HostError>;
}

/// The single value returned by a model-written program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunOutput {
    value: Value,
}

impl RunOutput {
    /// Wraps any JSON-compatible program return value.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self { value }
    }

    /// Wraps a plain string without adding JSON quotes to model context.
    #[must_use]
    pub fn string(value: impl Into<String>) -> Self {
        Self::new(Value::String(value.into()))
    }

    /// Borrows the full returned value.
    #[must_use]
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// Formats only the program's return value for the tool message.
    #[must_use]
    pub fn context_string(&self) -> String {
        match &self.value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

/// Executes model-written code with an explicitly supplied host boundary.
#[async_trait]
pub trait CodeRuntime: Send + Sync {
    /// Runs one program and returns only its final value.
    async fn run(&self, code: &str, host: Arc<dyn HostFns>) -> Result<RunOutput, RuntimeError>;
}

/// A deterministic runtime that replays queued outputs for tests and demos.
#[derive(Debug)]
pub struct MockRuntime {
    outputs: Mutex<VecDeque<RunOutput>>,
}

impl MockRuntime {
    /// Creates a runtime that returns outputs in insertion order.
    #[must_use]
    pub fn new(outputs: impl IntoIterator<Item = RunOutput>) -> Self {
        Self {
            outputs: Mutex::new(outputs.into_iter().collect()),
        }
    }
}

#[async_trait]
impl CodeRuntime for MockRuntime {
    async fn run(&self, _code: &str, _host: Arc<dyn HostFns>) -> Result<RunOutput, RuntimeError> {
        self.outputs
            .lock()
            .expect("mock runtime output lock poisoned")
            .pop_front()
            .ok_or(RuntimeError::ScriptExhausted)
    }
}
