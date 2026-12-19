use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use regicideos_runtime::{
    CodeRuntime, ExecutionPolicy, HostArguments, HostError, HostFns, MontyRuntime, RuntimeError,
    ToolDescriptor, Workspace,
};
use regicideos_tools::WorkspaceHost;
use serde_json::Value;
use tokio::sync::Barrier;

fn policy() -> ExecutionPolicy {
    ExecutionPolicy {
        timeout: std::time::Duration::from_secs(5),
        ..ExecutionPolicy::default()
    }
}

async fn make_runtime(workspace: Workspace, policy: ExecutionPolicy) -> MontyRuntime {
    MontyRuntime::with_worker(workspace, policy, env!("CARGO_BIN_EXE_regicideos"))
        .await
        .expect("Monty pool starts")
}

fn workspace_host(workspace: &Workspace) -> Arc<WorkspaceHost> {
    Arc::new(WorkspaceHost::new(workspace.clone()).expect("workspace host opens"))
}

struct GateHost {
    barrier: Barrier,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

impl GateHost {
    fn new() -> Self {
        Self {
            barrier: Barrier::new(3),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl HostFns for GateHost {
    async fn call(&self, _name: &str, _arguments: HostArguments) -> Result<Value, HostError> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        self.barrier.wait().await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(Value::String("row".to_owned()))
    }

    fn list_tools(&self) -> Vec<ToolDescriptor> {
        vec![ToolDescriptor {
            name: "wait".to_owned(),
            description: "Wait for three concurrent calls".to_owned(),
            schema: serde_json::json!({"type": "object"}),
        }]
    }
}

#[tokio::test]
async fn three_parallel_calls_return_only_a_small_summary() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = make_runtime(workspace, policy()).await;
    let host = Arc::new(GateHost::new());
    let output = runtime
        .run(
            r#"
import asyncio
async def main():
    rows = await asyncio.gather(wait("a"), wait("b"), wait("c"))
    return {"summary": f"joined {len(rows)} rows", "raw_bytes": 0}
asyncio.run(main())
"#,
            host.clone(),
        )
        .await
        .expect("parallel program completes");
    assert_eq!(output.value()["summary"], "joined 3 rows");
    assert!(output.context_string().len() < 200);
    assert_eq!(host.max_active.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn path_escape_is_rejected() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = make_runtime(workspace.clone(), policy()).await;
    let result = runtime
        .run(
            r#"
import asyncio
async def main():
    return await read("../outside")
asyncio.run(main())
"#,
            workspace_host(&workspace),
        )
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn infinite_loop_is_killed_by_timeout() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let mut policy = policy();
    policy.timeout = std::time::Duration::from_millis(200);
    let runtime = make_runtime(workspace.clone(), policy).await;
    let result = runtime
        .run("while True:\n    pass", workspace_host(&workspace))
        .await;
    assert!(matches!(result, Err(RuntimeError::Timeout(_))));
}

#[tokio::test]
async fn large_output_is_full_for_program_and_truncated_on_return() {
    let temp = tempfile::tempdir().expect("temp workspace");
    std::fs::write(temp.path().join("big.txt"), "x".repeat(100_000)).expect("big fixture writes");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = make_runtime(workspace.clone(), policy()).await;
    let output = runtime
        .run(
            r#"
import asyncio
async def main():
    data = await read("big.txt")
    assert len(data) == 100000
    return data
asyncio.run(main())
"#,
            workspace_host(&workspace),
        )
        .await
        .expect("large output completes");
    assert_eq!(
        output.value().as_str().expect("string output").len(),
        100_000
    );
    let context = output.context_string_limited(1024);
    assert!(context.len() < 1100);
    assert!(context.contains("98976 bytes cut"));
}

#[tokio::test]
async fn file_edit_grep_and_process_poll_work() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = make_runtime(workspace.clone(), policy()).await;
    let output = runtime
        .run(
            r#"
import asyncio
async def main():
    await write("note.txt", "alpha")
    await edit("note.txt", "alpha", "beta")
    return await grep("beta", "note.txt")
asyncio.run(main())
"#,
            workspace_host(&workspace),
        )
        .await
        .expect("file program completes");
    assert!(
        output
            .value()
            .as_str()
            .expect("grep output")
            .contains("note.txt:1:beta")
    );

    let output = runtime
        .run(
            r#"
import asyncio
async def main():
    process = await exec_start("sleep 0.2; printf done")
    first = await exec_wait(process, 0)
    second = await exec_wait(process, 2)
    return {"first": first, "second": second}
asyncio.run(main())
"#,
            workspace_host(&workspace),
        )
        .await
        .expect("process program completes");
    assert_eq!(output.value()["first"]["done"], false);
    assert_eq!(output.value()["second"]["done"], true);
    assert_eq!(output.value()["second"]["output"]["stdout"], "done");
}

#[tokio::test]
async fn memory_and_host_call_limits_are_enforced() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let mut limited = policy();
    limited.memory_bytes = 8 * 1024 * 1024;
    let runtime = make_runtime(workspace.clone(), limited).await;
    let result = runtime
        .run("data = [0] * 100000000", workspace_host(&workspace))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::MemoryLimit | RuntimeError::Pool(_))
    ));

    let mut limited = policy();
    limited.max_host_calls = 2;
    let runtime = make_runtime(workspace.clone(), limited).await;
    let result = runtime
        .run(
            r#"
import asyncio
async def main():
    return await asyncio.gather(bash("true"), bash("true"), bash("true"))
asyncio.run(main())
"#,
            workspace_host(&workspace),
        )
        .await;
    assert!(matches!(result, Err(RuntimeError::HostCallLimit(2))));
}
