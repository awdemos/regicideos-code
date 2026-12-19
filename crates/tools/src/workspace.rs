use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::events::EventStore;
use async_trait::async_trait;
use cap_std::{ambient_authority, fs::Dir};
use futures_util::{StreamExt, TryFutureExt};
use glob::Pattern;
use regex::Regex;
use regicideos_runtime::{
    CodeRuntime, Decider, HostArguments, HostError, HostFns, SkillLookup, ToolDescriptor, Workspace,
};
use serde_json::{Value, json};
use tokio::{
    process::{Child, Command},
    task::JoinError,
};

const MAX_FETCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROCESS_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 100_000;

/// Process isolation used for command execution.
#[derive(Clone, Copy, Debug)]
pub enum ProcessIsolation {
    /// Current host user for local development.
    Host,
    /// Fresh namespaces, read-only system mounts, and no network.
    Bubblewrap,
}

/// The twelve workspace, process, network, and reflection primitives.
pub struct WorkspaceHost {
    workspace: Workspace,
    dir: Dir,
    processes: Arc<ProcessRegistry>,
    http: reqwest::Client,
    skills: Option<Arc<dyn SkillLookup>>,
    events: Arc<Mutex<EventStore>>,
    decider: Option<Arc<dyn Decider>>,
    runtime: Option<Arc<dyn CodeRuntime>>,
    current_context: Arc<Mutex<Option<Value>>>,
    isolation: ProcessIsolation,
}

impl std::fmt::Debug for WorkspaceHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WorkspaceHost")
            .field("workspace", &self.workspace)
            .field("has_skills", &self.skills.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct ProcessRegistry {
    next_id: AtomicU64,
    children: Mutex<BTreeMap<u64, Arc<tokio::sync::Mutex<Child>>>>,
}

impl ProcessRegistry {
    fn insert(&self, child: Child) -> String {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        self.children
            .lock()
            .expect("process registry lock poisoned")
            .insert(id, Arc::new(tokio::sync::Mutex::new(child)));
        id.to_string()
    }

    fn get(&self, id: u64) -> Option<Arc<tokio::sync::Mutex<Child>>> {
        self.children
            .lock()
            .expect("process registry lock poisoned")
            .get(&id)
            .cloned()
    }

    fn remove(&self, id: u64) {
        self.children
            .lock()
            .expect("process registry lock poisoned")
            .remove(&id);
    }
}

impl Drop for ProcessRegistry {
    fn drop(&mut self) {
        for (_, child) in std::mem::take(
            self.children
                .get_mut()
                .expect("process registry lock poisoned"),
        ) {
            if let Ok(mut child) = child.try_lock() {
                let _ = child.start_kill();
            }
        }
    }
}

impl WorkspaceHost {
    /// Opens the workspace and builds an HTTP client with explicit network policy.
    ///
    /// # Errors
    ///
    /// Returns an error when the workspace or HTTP client cannot be created.
    pub fn new(workspace: Workspace) -> Result<Self, HostError> {
        let dir =
            Dir::open_ambient_dir(workspace.root(), ambient_authority()).map_err(|error| {
                HostError::Operation {
                    name: "workspace".to_owned(),
                    message: error.to_string(),
                }
            })?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| HostError::Operation {
                name: "fetch".to_owned(),
                message: error.to_string(),
            })?;
        let events = EventStore::load(workspace.root().join(".regicideos/handlers.json"))?;
        Ok(Self {
            workspace,
            dir,
            processes: Arc::new(ProcessRegistry::default()),
            http,
            skills: None,
            events: Arc::new(Mutex::new(events)),
            decider: None,
            runtime: None,
            current_context: Arc::new(Mutex::new(None)),
            isolation: ProcessIsolation::Host,
        })
    }

    /// Uses Bubblewrap namespaces for every spawned command.
    #[must_use]
    pub fn with_bubblewrap(mut self) -> Self {
        self.isolation = ProcessIsolation::Bubblewrap;
        self
    }

    /// Adds the runtime used to execute persisted handlers.
    #[must_use]
    pub fn with_event_runtime(mut self, runtime: Arc<dyn CodeRuntime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// Adds a separately configured model for handler decisions.
    #[must_use]
    pub fn with_decider(mut self, decider: Arc<dyn Decider>) -> Self {
        self.decider = Some(decider);
        self
    }

    /// Adds hierarchical skill lookup to `describe`.
    #[must_use]
    pub fn with_skills(mut self, skills: Arc<dyn SkillLookup>) -> Self {
        self.skills = Some(skills);
        self
    }

    fn path(&self, value: &str, primitive: &str) -> Result<PathBuf, HostError> {
        self.workspace.relative_path(value, primitive)
    }

    fn dir(&self) -> Result<Dir, HostError> {
        self.dir.try_clone().map_err(|error| HostError::Operation {
            name: "workspace".to_owned(),
            message: error.to_string(),
        })
    }

    async fn bash(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let command = arguments.string(0, "bash")?.to_owned();
        let timeout = arguments.duration(1, Duration::from_secs(30), "bash")?;
        let mut child = self
            .command(&command)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| HostError::Operation {
                name: "bash".to_owned(),
                message: error.to_string(),
            })?;
        let output = tokio::time::timeout(timeout, Box::pin(capture_child(&mut child, "bash")))
            .await
            .map_err(|_| HostError::Timeout {
                name: "bash".to_owned(),
                message: format!("command exceeded {timeout:?}"),
            })?
            .map_err(|error| HostError::Operation {
                name: "bash".to_owned(),
                message: error.to_string(),
            })?;
        Ok(process_output(&output))
    }

    fn command(&self, command: &str) -> Command {
        match self.isolation {
            ProcessIsolation::Host => {
                let mut process = Command::new("/bin/sh");
                process
                    .arg("-c")
                    .arg(command)
                    .current_dir(self.workspace.root())
                    .env_clear()
                    .env("PATH", "/usr/bin:/bin")
                    .kill_on_drop(true);
                process
            }
            ProcessIsolation::Bubblewrap => {
                let mut process = Command::new("bwrap");
                process
                    .args([
                        "--unshare-all",
                        "--die-with-parent",
                        "--new-session",
                        "--ro-bind",
                        "/usr",
                        "/usr",
                        "--ro-bind",
                        "/bin",
                        "/bin",
                        "--ro-bind",
                        "/lib",
                        "/lib",
                        "--ro-bind",
                        "/lib64",
                        "/lib64",
                        "--bind",
                    ])
                    .arg(self.workspace.root())
                    .arg("/workspace")
                    .args([
                        "--chdir",
                        "/workspace",
                        "--clearenv",
                        "--setenv",
                        "PATH",
                        "/usr/bin:/bin",
                        "/bin/sh",
                        "-c",
                    ])
                    .arg(command)
                    .kill_on_drop(true);
                process
            }
        }
    }

    async fn read(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let path = self.path(arguments.string(0, "read")?, "read")?;
        let offset = optional_usize(&arguments, 1, 0, "read")?;
        let limit = optional_usize(&arguments, 2, usize::MAX, "read")?;
        let dir = self.dir()?;
        let text = spawn_io(move || dir.read_to_string(path), "read").await?;
        Ok(Value::String(
            text.lines()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>()
                .join("\n"),
        ))
    }

    async fn write(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let path = self.path(arguments.string(0, "write")?, "write")?;
        let content = arguments.string(1, "write")?.to_owned();
        let bytes = content.len();
        let dir = self.dir()?;
        spawn_io(move || dir.write(path, content), "write").await?;
        Ok(json!({"bytes_written": bytes}))
    }

    async fn edit(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let path = self.path(arguments.string(0, "edit")?, "edit")?;
        let old = arguments.string(1, "edit")?.to_owned();
        let new = arguments.string(2, "edit")?.to_owned();
        let dir = self.dir()?;
        spawn_io(
            move || {
                let content = dir.read_to_string(&path)?;
                let replacements = content.matches(&old).count();
                if replacements != 1 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("expected exactly one match, found {replacements}"),
                    ));
                }
                dir.write(path, content.replacen(&old, &new, 1))
            },
            "edit",
        )
        .await?;
        Ok(json!({"edited": true}))
    }

    async fn glob(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let pattern = arguments.string(0, "glob")?.to_owned();
        let glob_pattern = Pattern::new(&pattern).map_err(|error| HostError::InvalidArguments {
            name: "glob".to_owned(),
            message: error.to_string(),
        })?;
        self.path(&pattern, "glob")?;
        let dir = self.dir()?;
        let matching_paths = spawn_io(
            move || {
                let mut matches = Vec::new();
                walk(&dir, Path::new(""), &mut |relative, is_dir| {
                    if !is_dir && glob_pattern.matches_path(relative) {
                        matches.push(relative.to_string_lossy().into_owned());
                    }
                    Ok(())
                })?;
                matches.sort();
                Ok(matches)
            },
            "glob",
        )
        .await?;
        Ok(json!(matching_paths))
    }

    async fn grep(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let pattern = arguments.string(0, "grep")?.to_owned();
        let regex = Regex::new(&pattern).map_err(|error| HostError::InvalidArguments {
            name: "grep".to_owned(),
            message: error.to_string(),
        })?;
        let path = arguments
            .positional
            .get(1)
            .and_then(Value::as_str)
            .unwrap_or(".");
        let path = self.path(path, "grep")?;
        let dir = self.dir()?;
        spawn_io(
            move || {
                let mut matches = Vec::new();
                let mut search_file = |relative: &Path| {
                    if let Ok(text) = dir.read_to_string(relative) {
                        for (index, line) in text.lines().enumerate() {
                            if regex.is_match(line) {
                                matches.push(format!(
                                    "{}:{}:{line}",
                                    relative.display(),
                                    index + 1
                                ));
                            }
                        }
                    }
                };
                if dir.is_file(&path) {
                    search_file(&path);
                } else {
                    walk(&dir, &path, &mut |relative, is_dir| {
                        if !is_dir {
                            search_file(relative);
                        }
                        Ok(())
                    })?;
                }
                Ok(Value::String(matches.join("\n")))
            },
            "grep",
        )
        .await
    }

    async fn fetch(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let url = arguments.string(0, "fetch")?;
        let response = self
            .http
            .get(validated_url(url, "fetch")?)
            .send()
            .await
            .map_err(|error| HostError::Operation {
                name: "fetch".to_owned(),
                message: error.without_url().to_string(),
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(HostError::Operation {
                name: "fetch".to_owned(),
                message: format!("HTTP {}", status.as_u16()),
            });
        }
        let mut body = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|error| HostError::Operation {
                name: "fetch".to_owned(),
                message: error.without_url().to_string(),
            })?;
            if bytes.len().saturating_add(chunk.len()) > MAX_FETCH_BYTES {
                return Err(HostError::Operation {
                    name: "fetch".to_owned(),
                    message: format!("response exceeds {MAX_FETCH_BYTES} bytes"),
                });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    }

    async fn search(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let query = arguments.string(0, "search")?;
        let response = self
            .http
            .get("https://en.wikipedia.org/w/api.php")
            .query(&[
                ("action", "query"),
                ("list", "search"),
                ("srsearch", query),
                ("format", "json"),
                ("utf8", "1"),
            ])
            .send()
            .await
            .map_err(|error| HostError::Operation {
                name: "search".to_owned(),
                message: error.without_url().to_string(),
            })?;
        if !response.status().is_success() {
            return Err(HostError::Operation {
                name: "search".to_owned(),
                message: format!("HTTP {}", response.status().as_u16()),
            });
        }
        let body: Value = response
            .json()
            .await
            .map_err(|error| HostError::Operation {
                name: "search".to_owned(),
                message: error.without_url().to_string(),
            })?;
        let results = body
            .pointer("/query/search")
            .and_then(Value::as_array)
            .map_or_default(|items| items.iter().map(|item| json!({
                "title": item["title"],
                "snippet": item["snippet"],
                "url": format!("https://en.wikipedia.org/wiki/{}", item["title"].as_str().unwrap_or_default().replace(' ', "_")),
            })).collect::<Vec<_>>());
        Ok(json!({"query": query, "results": results}))
    }

    fn on(
        &self,
        arguments: &HostArguments,
    ) -> impl std::future::Future<Output = Result<Value, HostError>> {
        let result = (|| {
            let pattern = arguments.string(0, "on")?.to_owned();
            let code = arguments.string(1, "on")?.to_owned();
            self.events
                .lock()
                .expect("event store lock poisoned")
                .register(pattern, code)?;
            Ok(json!({"registered": true}))
        })();
        std::future::ready(result)
    }

    async fn decide(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let decider = self
            .decider
            .as_ref()
            .ok_or_else(|| HostError::Unsupported {
                name: "decide".to_owned(),
            })?;
        let question = arguments.string(0, "decide")?;
        let context = arguments.positional.get(1).cloned().unwrap_or(Value::Null);
        decider.decide(question, context).await
    }

    async fn emit_handlers(
        &self,
        event_pattern: &str,
        context: Value,
    ) -> Result<Vec<String>, HostError> {
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| HostError::Unsupported {
                name: "on".to_owned(),
            })?;
        let handlers = self
            .events
            .lock()
            .expect("event store lock poisoned")
            .matching(event_pattern);
        let mut outcomes = Vec::new();
        for handler in handlers {
            *self.current_context.lock().expect("event context lock") = Some(context.clone());
            let output = runtime
                .run(&handler.code, Arc::new(self.clone_for_handlers()?))
                .await
                .map_err(|error| HostError::Operation {
                    name: "on".to_owned(),
                    message: error.to_string(),
                })?;
            if let Some(outcome) = output.value().as_str() {
                outcomes.push(outcome.to_owned());
            }
        }
        Ok(outcomes)
    }

    fn clone_for_handlers(&self) -> Result<Self, HostError> {
        Ok(Self {
            workspace: self.workspace.clone(),
            dir: self.dir()?,
            processes: self.processes.clone(),
            http: self.http.clone(),
            skills: self.skills.clone(),
            events: self.events.clone(),
            decider: self.decider.clone(),
            runtime: self.runtime.clone(),
            current_context: self.current_context.clone(),
            isolation: self.isolation,
        })
    }

    fn exec_start(
        &self,
        arguments: &HostArguments,
    ) -> impl std::future::Future<Output = Result<Value, HostError>> {
        let result = (|| {
            let command = arguments.string(0, "exec_start")?;
            let child = self
                .command(command)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|error| HostError::Operation {
                    name: "exec_start".to_owned(),
                    message: error.to_string(),
                })?;
            Ok(Value::String(self.processes.insert(child)))
        })();
        std::future::ready(result)
    }

    async fn exec_wait(&self, arguments: HostArguments) -> Result<Value, HostError> {
        let id = arguments
            .string(0, "exec_wait")?
            .parse::<u64>()
            .map_err(|error| HostError::InvalidArguments {
                name: "exec_wait".to_owned(),
                message: error.to_string(),
            })?;
        let poll = arguments.duration(1, Duration::from_secs(240), "exec_wait")?;
        let child = self
            .processes
            .get(id)
            .ok_or_else(|| HostError::InvalidArguments {
                name: "exec_wait".to_owned(),
                message: format!("unknown process id: {id}"),
            })?;
        let registry = self.processes.clone();
        let wait = async move {
            let mut child = child.lock().await;
            loop {
                if child
                    .try_wait()
                    .map_err(|error| HostError::Operation {
                        name: "exec_wait".to_owned(),
                        message: error.to_string(),
                    })?
                    .is_some()
                {
                    let output = Box::pin(capture_child(&mut child, "exec_wait")).await?;
                    registry.remove(id);
                    return Ok(process_output(&output));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        match tokio::time::timeout(poll, Box::pin(wait)).await {
            Ok(output) => Ok(json!({"done": true, "output": output?})),
            Err(_) => Ok(json!({"done": false, "output": ""})),
        }
    }
}

#[async_trait]
impl HostFns for WorkspaceHost {
    async fn call(&self, name: &str, arguments: HostArguments) -> Result<Value, HostError> {
        match name {
            "bash" => Box::pin(self.bash(arguments)).await,
            "read" => self.read(arguments).await,
            "write" => self.write(arguments).await,
            "edit" => self.edit(arguments).await,
            "glob" => self.glob(arguments).await,
            "grep" => self.grep(arguments).await,
            "fetch" => self.fetch(arguments).await,
            "search" => self.search(arguments).await,
            "exec_start" => self.exec_start(&arguments).await,
            "exec_wait" => Box::pin(self.exec_wait(arguments)).await,
            "on" => self.on(&arguments).await,
            "decide" => self.decide(arguments).await,
            "event_context" => Ok(self
                .current_context
                .lock()
                .expect("event context lock")
                .clone()
                .unwrap_or(Value::Null)),
            "describe" => {
                let name = arguments.string(0, "describe")?;
                if let Some(skills) = &self.skills
                    && let Ok(document) = skills.describe(name)
                {
                    return Ok(Value::String(document));
                }
                let descriptor = descriptors()
                    .into_iter()
                    .find(|descriptor| descriptor.name == name)
                    .ok_or_else(|| HostError::Unsupported {
                        name: name.to_owned(),
                    })?;
                Ok(
                    serde_json::to_value(descriptor).map_err(|error| HostError::Operation {
                        name: "describe".to_owned(),
                        message: error.to_string(),
                    })?,
                )
            }
            "list_tools" => {
                Ok(
                    serde_json::to_value(descriptors()).map_err(|error| HostError::Operation {
                        name: "list_tools".to_owned(),
                        message: error.to_string(),
                    })?,
                )
            }
            _ => Err(HostError::Unsupported {
                name: name.to_owned(),
            }),
        }
    }

    fn list_tools(&self) -> Vec<ToolDescriptor> {
        descriptors()
    }

    async fn emit(&self, event_pattern: &str, context: Value) -> Result<Vec<String>, HostError> {
        self.emit_handlers(event_pattern, context).await
    }
}

fn descriptors() -> Vec<ToolDescriptor> {
    [
        ("bash", "Run a shell command with a timeout."),
        ("read", "Read a workspace file with optional line bounds."),
        ("write", "Write a workspace file."),
        ("edit", "Replace exactly one workspace text match."),
        ("glob", "List workspace paths matching a glob."),
        ("grep", "Search workspace text with a Rust regex."),
        ("fetch", "Fetch an HTTPS URL with bounded output."),
        ("search", "Search Wikipedia for a query."),
        ("exec_start", "Start a command and return its process id."),
        ("exec_wait", "Poll a process and return output when done."),
        ("describe", "Describe one primitive by name."),
        ("list_tools", "List every available primitive."),
        ("on", "Register a persisted event handler."),
        ("decide", "Ask the cheaper decider model."),
        ("event_context", "Read the current event context."),
    ]
    .into_iter()
    .map(|(name, description)| ToolDescriptor {
        name: name.to_owned(),
        description: description.to_owned(),
        schema: json!({"type": "object", "additionalProperties": false}),
    })
    .collect()
}

fn optional_usize(
    arguments: &HostArguments,
    index: usize,
    default: usize,
    name: &str,
) -> Result<usize, HostError> {
    match arguments.positional.get(index) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| HostError::InvalidArguments {
                name: name.to_owned(),
                message: format!("argument {index} must be a nonnegative integer"),
            }),
    }
}

fn validated_url(value: &str, primitive: &str) -> Result<reqwest::Url, HostError> {
    let url = reqwest::Url::parse(value).map_err(|error| HostError::InvalidArguments {
        name: primitive.to_owned(),
        message: error.to_string(),
    })?;
    let local =
        url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    if url.scheme() != "https" && !local {
        return Err(HostError::PermissionDenied {
            name: primitive.to_owned(),
            message: "URL must use HTTPS except on localhost".to_owned(),
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HostError::PermissionDenied {
            name: primitive.to_owned(),
            message: "URL userinfo is forbidden".to_owned(),
        });
    }
    Ok(url)
}

async fn capture_child(
    child: &mut Child,
    primitive: &str,
) -> Result<std::process::Output, HostError> {
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let result: Result<(Vec<u8>, Vec<u8>, std::process::ExitStatus), HostError> = Box::pin(async {
        let stdout = async {
            match stdout.take() {
                Some(pipe) => read_capped(pipe, primitive).await,
                None => Ok(Vec::new()),
            }
        };
        let stderr = async {
            match stderr.take() {
                Some(pipe) => read_capped(pipe, primitive).await,
                None => Ok(Vec::new()),
            }
        };
        let wait = child.wait().map_err(|error| HostError::Operation {
            name: primitive.to_owned(),
            message: error.to_string(),
        });
        let (stdout, stderr, status) =
            tokio::try_join!(stdout, stderr, wait).map_err(|error| HostError::Operation {
                name: primitive.to_owned(),
                message: error.to_string(),
            })?;
        Ok((stdout, stderr, status))
    })
    .await;
    match result {
        Ok((stdout, stderr, status)) => Ok(std::process::Output {
            status,
            stdout,
            stderr,
        }),
        Err(error) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(error)
        }
    }
}

async fn read_capped(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    primitive: &str,
) -> Result<Vec<u8>, HostError> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader
            .read(&mut buffer)
            .await
            .map_err(|error| HostError::Operation {
                name: primitive.to_owned(),
                message: error.to_string(),
            })?;
        if count == 0 {
            break;
        }
        if bytes.len().saturating_add(count) > MAX_PROCESS_OUTPUT_BYTES {
            return Err(HostError::Operation {
                name: primitive.to_owned(),
                message: format!("process output exceeds {MAX_PROCESS_OUTPUT_BYTES} bytes"),
            });
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    Ok(bytes)
}

fn process_output(output: &std::process::Output) -> Value {
    json!({
        "stdout": String::from_utf8_lossy(&output.stdout),
        "stderr": String::from_utf8_lossy(&output.stderr),
        "exit_code": output.status.code(),
    })
}

async fn spawn_io<T>(
    operation: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    name: &str,
) -> Result<T, HostError>
where
    T: Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| join_error(&error, name))?
        .map_err(|error| HostError::Operation {
            name: name.to_owned(),
            message: error.to_string(),
        })
}

fn join_error(error: &JoinError, name: &str) -> HostError {
    HostError::Operation {
        name: name.to_owned(),
        message: error.to_string(),
    }
}

fn walk(
    dir: &Dir,
    root: &Path,
    visitor: &mut impl FnMut(&Path, bool) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut count = 0;
    walk_inner(dir, root, visitor, &mut count)
}

fn walk_inner(
    dir: &Dir,
    root: &Path,
    visitor: &mut impl FnMut(&Path, bool) -> std::io::Result<()>,
    count: &mut usize,
) -> std::io::Result<()> {
    for entry in dir.read_dir(root)? {
        let entry = entry?;
        *count += 1;
        if *count > MAX_WALK_ENTRIES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "workspace walk entry limit exceeded",
            ));
        }
        let path = root.join(entry.file_name());
        let metadata = entry.metadata()?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let is_dir = metadata.is_dir();
        visitor(&path, is_dir)?;
        if is_dir {
            walk_inner(dir, &path, visitor, count)?;
        }
    }
    Ok(())
}
