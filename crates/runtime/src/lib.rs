//! Code execution contracts and the Monty subprocess runtime.

mod cloud;
mod convert;
mod monty;

use std::{
    collections::{BTreeMap, VecDeque},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use monty_pool::{MountSpec, MountSpecMode, PoolError};
use monty_types::ExcType;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub use cloud::CloudRuntime;
pub use monty::MontyRuntime;

/// Typed positional and keyword arguments for one host primitive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostArguments {
    /// Ordered positional values.
    pub positional: Vec<Value>,
    /// Ordered keyword values.
    pub keyword: BTreeMap<String, Value>,
}

impl HostArguments {
    /// Decodes the shared positional/keyword JSON envelope used by baseline tools.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::InvalidArguments`] for an invalid envelope.
    pub fn from_json(value: &Value) -> Result<Self, HostError> {
        let object = value
            .as_object()
            .ok_or_else(|| HostError::InvalidArguments {
                name: "baseline".to_owned(),
                message: "arguments must be an object".to_owned(),
            })?;
        if object
            .keys()
            .any(|key| key != "positional" && key != "keyword")
        {
            return Err(HostError::InvalidArguments {
                name: "baseline".to_owned(),
                message: "only positional and keyword fields are allowed".to_owned(),
            });
        }
        let positional = match object.get("positional") {
            Some(Value::Array(values)) => values.clone(),
            Some(_) => {
                return Err(HostError::InvalidArguments {
                    name: "baseline".to_owned(),
                    message: "positional must be an array".to_owned(),
                });
            }
            None => Vec::new(),
        };
        let keyword = object
            .get("keyword")
            .and_then(Value::as_object)
            .map_or_default(|values| {
                values
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            });
        Ok(Self {
            positional,
            keyword,
        })
    }

    /// Creates arguments with only positional values.
    #[must_use]
    pub fn positional(values: impl IntoIterator<Item = Value>) -> Self {
        Self {
            positional: values.into_iter().collect(),
            keyword: BTreeMap::new(),
        }
    }

    /// Returns one required string argument.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::InvalidArguments`] when the argument is absent or not a string.
    pub fn string(&self, index: usize, name: &str) -> Result<&str, HostError> {
        self.positional
            .get(index)
            .and_then(Value::as_str)
            .ok_or_else(|| HostError::InvalidArguments {
                name: name.to_owned(),
                message: format!("argument {index} must be a string"),
            })
    }

    /// Returns an optional duration in seconds with a default.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::InvalidArguments`] for a negative or non-finite duration.
    pub fn duration(
        &self,
        index: usize,
        default: Duration,
        name: &str,
    ) -> Result<Duration, HostError> {
        match self.positional.get(index) {
            None | Some(Value::Null) => Ok(default),
            Some(value) => value
                .as_f64()
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .map(Duration::from_secs_f64)
                .ok_or_else(|| HostError::InvalidArguments {
                    name: name.to_owned(),
                    message: format!("argument {index} must be a nonnegative finite duration"),
                }),
        }
    }
}

/// Model-loadable description of one host primitive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    /// Stable primitive name.
    pub name: String,
    /// Short usage description.
    pub description: String,
    /// JSON argument schema.
    pub schema: Value,
}

/// Errors produced while running model-written code.
#[derive(Debug, Error)]
#[non_exhaustive]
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
    /// The whole-run deadline elapsed.
    #[error("code execution exceeded the {0:?} deadline")]
    Timeout(Duration),
    /// The worker exceeded its memory budget.
    #[error("code execution exceeded its memory budget")]
    MemoryLimit,
    /// A program exceeded its host-call budget.
    #[error("code execution exceeded the {0}-call host budget")]
    HostCallLimit(usize),
    /// A value cannot cross the JSON/Monty boundary faithfully.
    #[error("value conversion failed: {message}")]
    Conversion {
        /// Conversion failure detail.
        message: String,
    },
    /// The worker or its protocol failed.
    #[error("Monty worker failed: {0}")]
    Pool(String),
}

impl From<PoolError> for RuntimeError {
    fn from(error: PoolError) -> Self {
        match error {
            PoolError::Timeout { timeout } => Self::Timeout(timeout),
            PoolError::Runtime(exception) if exception.exc_type() == ExcType::MemoryError => {
                Self::MemoryLimit
            }
            other => Self::Pool(other.to_string()),
        }
    }
}

/// Errors produced by a host function call.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HostError {
    /// No host function is registered under the requested name.
    #[error("unsupported host function: {name}")]
    Unsupported {
        /// Requested function name.
        name: String,
    },
    /// Arguments do not match the primitive contract.
    #[error("invalid arguments for {name}: {message}")]
    InvalidArguments {
        /// Primitive name.
        name: String,
        /// Validation detail.
        message: String,
    },
    /// The requested path or operation is outside its capability.
    #[error("permission denied for {name}: {message}")]
    PermissionDenied {
        /// Primitive name.
        name: String,
        /// Denial detail.
        message: String,
    },
    /// A host operation failed.
    #[error("host operation failed for {name}: {message}")]
    Operation {
        /// Primitive name.
        name: String,
        /// Operation detail.
        message: String,
    },
    /// A host operation exceeded its deadline.
    #[error("host operation timed out for {name}: {message}")]
    Timeout {
        /// Primitive name.
        name: String,
        /// Timeout detail.
        message: String,
    },
}

/// Loads hierarchical skill details on demand.
pub trait SkillLookup: Send + Sync {
    /// Returns a nested skill document or group index.
    ///
    /// # Errors
    ///
    /// Returns an error when the skill path does not exist or cannot be read.
    fn describe(&self, name: &str) -> Result<String, HostError>;
}

/// Routes small handler decisions to a separately configured cheaper model.
#[async_trait]
pub trait Decider: Send + Sync {
    /// Returns a boolean or string decision.
    async fn decide(&self, question: &str, context: Value) -> Result<Value, HostError>;
}

/// Async host functions exposed to model-written code.
#[async_trait]
pub trait HostFns: Send + Sync {
    /// Calls a host function by its stable primitive name.
    async fn call(&self, name: &str, arguments: HostArguments) -> Result<Value, HostError>;

    /// Lists primitives available to the current run.
    fn list_tools(&self) -> Vec<ToolDescriptor> {
        Vec::new()
    }

    /// Runs persisted handlers for one event and returns their escalation outcomes.
    async fn emit(&self, _event_pattern: &str, _context: Value) -> Result<Vec<String>, HostError> {
        Ok(Vec::new())
    }
}

/// The full value and print streams returned by a model-written program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunOutput {
    value: Value,
    stdout: String,
    stderr: String,
}

impl RunOutput {
    /// Wraps any JSON-compatible program return value.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self {
            value,
            stdout: String::new(),
            stderr: String::new(),
        }
    }

    /// Wraps a plain string without adding JSON quotes to model context.
    #[must_use]
    pub fn string(value: impl Into<String>) -> Self {
        Self::new(Value::String(value.into()))
    }

    /// Adds captured stdout and stderr without changing the returned value.
    #[must_use]
    pub fn with_streams(mut self, stdout: String, stderr: String) -> Self {
        self.stdout = stdout;
        self.stderr = stderr;
        self
    }

    /// Borrows the full returned value.
    #[must_use]
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// Borrows captured standard output.
    #[must_use]
    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    /// Borrows captured standard error.
    #[must_use]
    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// Formats the full return value for model context.
    #[must_use]
    pub fn context_string(&self) -> String {
        self.context_string_limited(usize::MAX)
    }

    /// Formats only the return value and truncates at the model boundary.
    #[must_use]
    pub fn context_string_limited(&self, limit: usize) -> String {
        let full = match &self.value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if full.len() <= limit {
            return full;
        }
        let mut boundary = limit.min(full.len());
        while !full.is_char_boundary(boundary) {
            boundary -= 1;
        }
        let cut = full.len() - boundary;
        format!(
            "{}\n[... truncated: {cut} bytes cut ...]",
            &full[..boundary]
        )
    }
}

/// Executes model-written code with an explicitly supplied host boundary.
#[async_trait]
pub trait CodeRuntime: Send + Sync {
    /// Runs one program and returns its full final value and output streams.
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

/// A workspace root shared by the runtime and path-aware primitives.
#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Opens an existing workspace directory.
    ///
    /// # Errors
    ///
    /// Returns an error when the root cannot be canonicalized or is not a directory.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, RuntimeError> {
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|error| RuntimeError::Execution {
                message: format!("cannot open workspace: {error}"),
            })?;
        if !root.is_dir() {
            return Err(RuntimeError::Execution {
                message: "workspace root is not a directory".to_owned(),
            });
        }
        Ok(Self { root })
    }

    /// Returns the canonical host root for process execution.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Builds a read-write mount confined to this workspace.
    ///
    /// # Errors
    ///
    /// Returns an error when the workspace cannot be opened as a mount.
    pub fn mount(&self) -> Result<MountSpec, RuntimeError> {
        MountSpec::new("/workspace", &self.root, MountSpecMode::ReadWrite)
            .map_err(RuntimeError::from)
    }

    /// Validates a relative primitive path before capability-relative I/O.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::PermissionDenied`] for absolute paths and parent traversal.
    pub fn relative_path(&self, path: &str, primitive: &str) -> Result<PathBuf, HostError> {
        let candidate = Path::new(path);
        if candidate.is_absolute()
            || candidate.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(HostError::PermissionDenied {
                name: primitive.to_owned(),
                message: format!("path escapes the workspace: {path}"),
            });
        }
        Ok(candidate.to_path_buf())
    }
}

/// Resource policy for each independent program run.
#[derive(Clone, Debug)]
pub struct ExecutionPolicy {
    /// Total wall-clock deadline including host waits.
    pub timeout: Duration,
    /// Maximum interpreter time across one feed.
    pub feed_duration: Duration,
    /// Maximum interpreter time between host round trips.
    pub turn_duration: Duration,
    /// Allocator-backed worker memory budget.
    pub memory_bytes: usize,
    /// Maximum primitive calls per run.
    pub max_host_calls: usize,
}

impl Default for ExecutionPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            feed_duration: Duration::from_secs(10),
            turn_duration: Duration::from_secs(5),
            memory_bytes: 64 * 1024 * 1024,
            max_host_calls: 100,
        }
    }
}
