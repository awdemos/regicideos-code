use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use monty_pool::{Pool, PoolConfig, ReplConfig, ResumeValue, TurnEvent, on_print_sync};
use monty_types::{CallArgs, ExcType, MontyException, MontyObject, PrintStream, ResourceLimits};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::{
    CodeRuntime, ExecutionPolicy, HostError, HostFns, RunOutput, RuntimeError, Workspace,
    convert::{arguments_to_host, json_to_monty, monty_to_json},
};

/// Monty execution using fresh, crash-isolated subprocess workers.
pub struct MontyRuntime {
    pool: Pool,
    workspace: Workspace,
    policy: ExecutionPolicy,
}

impl std::fmt::Debug for MontyRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MontyRuntime")
            .field("workspace", &self.workspace)
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl MontyRuntime {
    /// Creates a runtime that spawns the current executable in worker mode.
    ///
    /// # Errors
    ///
    /// Returns an error when the worker path or pool cannot be created.
    pub async fn new(workspace: Workspace, policy: ExecutionPolicy) -> Result<Self, RuntimeError> {
        let worker = std::env::var_os("REGICIDEOS_MONTY_WORKER")
            .map_or_else(std::env::current_exe, |path| Ok(path.into()))
            .map_err(|error| RuntimeError::Execution {
                message: format!("cannot locate Monty worker: {error}"),
            })?;
        Self::with_worker(workspace, policy, worker).await
    }

    /// Creates a runtime with an explicit worker executable.
    ///
    /// # Errors
    ///
    /// Returns an error when the pool cannot spawn the worker.
    pub async fn with_worker(
        workspace: Workspace,
        policy: ExecutionPolicy,
        worker: impl AsRef<Path>,
    ) -> Result<Self, RuntimeError> {
        let mut config = PoolConfig::subprocess(worker.as_ref().to_path_buf());
        config.request_timeout = Some(policy.timeout);
        config.checkout_timeout = Some(policy.timeout);
        config.max_checkouts_per_worker = Some(1);
        config.min_processes = 0;
        config.max_processes = 2;
        let pool = Pool::new(config).await.map_err(RuntimeError::from)?;
        Ok(Self {
            pool,
            workspace,
            policy,
        })
    }

    fn repl_config(&self) -> ReplConfig {
        ReplConfig {
            script_name: "agent_code.py".to_owned(),
            limits: Some(ResourceLimits {
                max_feed_duration: Some(self.policy.feed_duration),
                max_turn_duration: Some(self.policy.turn_duration),
                max_memory: Some(self.policy.memory_bytes),
                max_suspensions: self.policy.max_host_calls.saturating_mul(4).max(100),
                max_total_sleep: Some(self.policy.timeout),
                ..ResourceLimits::default()
            }),
            print_flush_interval: Some(Duration::ZERO),
            ..ReplConfig::default()
        }
    }

    async fn run_inner(
        &self,
        code: &str,
        host: Arc<dyn HostFns>,
    ) -> Result<RunOutput, RuntimeError> {
        let repl = self.repl_config();
        let mut session = self
            .pool
            .checkout(&repl)
            .await
            .map_err(RuntimeError::from)?;
        let mut inputs = Vec::new();
        for tool in host.list_tools() {
            inputs.push((
                tool.name.clone(),
                MontyObject::async_function(tool.name, Some(tool.description)),
            ));
        }
        let mounts = vec![self.workspace.mount()?];
        let mut stdout = String::new();
        let mut stderr = String::new();
        let mut output_overflow = false;
        let mut on_print = on_print_sync(|stream, text| {
            if stdout
                .len()
                .saturating_add(stderr.len())
                .saturating_add(text.len())
                > 16 * 1024 * 1024
            {
                output_overflow = true;
                return;
            }
            match stream {
                PrintStream::Stdout => stdout.push_str(text),
                PrintStream::Stderr => stderr.push_str(text),
            }
        });
        let mut event = session
            .feed(code, inputs, mounts, false, &mut on_print)
            .await
            .map_err(RuntimeError::from)?;
        let mut drive = HostDrive::new(host, self.policy.max_host_calls);
        loop {
            event = match event {
                TurnEvent::Complete(value) => {
                    drop(on_print);
                    if output_overflow {
                        return Err(RuntimeError::Execution {
                            message: "print output exceeds 16 MiB".to_owned(),
                        });
                    }
                    let value = monty_to_json(value.as_ref())?;
                    session.finish().await.map_err(RuntimeError::from)?;
                    return Ok(RunOutput::new(value).with_streams(stdout, stderr));
                }
                TurnEvent::FunctionCall {
                    function_name,
                    args,
                    call_id,
                    ..
                } => {
                    let value = drive.start_call(function_name, &args, call_id)?;
                    session
                        .resume(value, &mut on_print)
                        .await
                        .map_err(RuntimeError::from)?
                }
                TurnEvent::ResolveFutures {
                    pending_call_ids, ..
                } => {
                    let results = drive.resolve(pending_call_ids).await?;
                    session
                        .resume_futures(results, &mut on_print)
                        .await
                        .map_err(RuntimeError::from)?
                }
                TurnEvent::OsCall { .. } => {
                    if let Some(next) = session
                        .resume_from_mounts(&mut on_print)
                        .await
                        .map_err(RuntimeError::from)?
                    {
                        next
                    } else {
                        session
                            .resume(ResumeValue::NotHandled, &mut on_print)
                            .await
                            .map_err(RuntimeError::from)?
                    }
                }
                TurnEvent::NameLookup { .. } => session
                    .resume_name_lookup(None, &mut on_print)
                    .await
                    .map_err(RuntimeError::from)?,
            };
        }
    }
}

struct HostDrive {
    host: Arc<dyn HostFns>,
    pending: JoinSet<(u32, Result<Value, HostError>)>,
    calls: usize,
    max_calls: usize,
}

impl HostDrive {
    fn new(host: Arc<dyn HostFns>, max_calls: usize) -> Self {
        Self {
            host,
            pending: JoinSet::new(),
            calls: 0,
            max_calls,
        }
    }

    fn start_call(
        &mut self,
        name: String,
        args: &CallArgs,
        call_id: u32,
    ) -> Result<ResumeValue, RuntimeError> {
        if self.calls >= self.max_calls {
            return Err(RuntimeError::HostCallLimit(self.max_calls));
        }
        self.calls += 1;
        let arguments = arguments_to_host(args)?;
        let host = self.host.clone();
        self.pending.spawn(async move {
            let result = host.call(&name, arguments).await;
            (call_id, result)
        });
        Ok(ResumeValue::Future)
    }

    async fn resolve(
        &mut self,
        pending_call_ids: Vec<u32>,
    ) -> Result<Vec<(u32, ResumeValue)>, RuntimeError> {
        let mut results = Vec::new();
        while results.len() < pending_call_ids.len() {
            let next = if let Some(result) = self.pending.try_join_next() {
                result
            } else {
                self.pending
                    .join_next()
                    .await
                    .ok_or_else(|| RuntimeError::Execution {
                        message: "host future set ended unexpectedly".to_owned(),
                    })?
            };
            let (id, result) = next.map_err(|error| RuntimeError::Execution {
                message: format!("host future panicked: {error}"),
            })?;
            if pending_call_ids.contains(&id) {
                results.push((
                    id,
                    match result {
                        Ok(value) => ResumeValue::Return(json_to_monty(&value)?),
                        Err(error) => ResumeValue::Error(host_exception(error)),
                    },
                ));
            }
        }
        Ok(results)
    }
}

fn host_exception(error: HostError) -> MontyException {
    let (kind, message) = match error {
        HostError::Unsupported { name } => (
            ExcType::NameError,
            format!("unsupported host function: {name}"),
        ),
        HostError::InvalidArguments { message, .. } => (ExcType::ValueError, message),
        HostError::PermissionDenied { message, .. } => (ExcType::PermissionError, message),
        HostError::Timeout { message, .. } => (ExcType::TimeoutError, message),
        HostError::Operation { message, .. } => (ExcType::RuntimeError, message),
    };
    MontyException::new(kind, Some(message))
}

#[async_trait]
impl CodeRuntime for MontyRuntime {
    async fn run(&self, code: &str, host: Arc<dyn HostFns>) -> Result<RunOutput, RuntimeError> {
        tokio::time::timeout(self.policy.timeout, self.run_inner(code, host))
            .await
            .map_err(|_| RuntimeError::Timeout(self.policy.timeout))?
    }
}
