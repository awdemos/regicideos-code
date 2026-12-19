use std::time::Duration;
use tokio::time::Instant;

use regicideos_runtime::{HostArguments, HostFns, Workspace};
use regicideos_tools::WorkspaceHost;
use serde_json::Value;

#[tokio::test(start_paused = true)]
async fn twenty_minute_command_polls_at_four_minute_intervals() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let host = WorkspaceHost::new(workspace).expect("workspace host opens");
    let id = host
        .call(
            "exec_start",
            HostArguments::positional([Value::String("sleep 1200".into())]),
        )
        .await
        .expect("command starts")
        .as_str()
        .expect("process id")
        .to_owned();
    let started = Instant::now();
    for _ in 0..5 {
        let result = host
            .call(
                "exec_wait",
                HostArguments::positional([Value::String(id.clone()), Value::from(240)]),
            )
            .await
            .expect("poll succeeds");
        assert_eq!(result["done"], false);
    }
    assert_eq!(started.elapsed(), Duration::from_mins(20));
}
