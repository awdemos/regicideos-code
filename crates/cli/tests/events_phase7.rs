use std::{num::NonZeroUsize, sync::Arc};

use regicideos_core::{Agent, MockModel, ModelDecider, ModelResponse};
use regicideos_runtime::{ExecutionPolicy, HostArguments, HostFns, MontyRuntime, Workspace};
use regicideos_tools::WorkspaceHost;
use serde_json::{Value, json};

async fn event_runtime(workspace: Workspace) -> Arc<MontyRuntime> {
    Arc::new(
        MontyRuntime::with_worker(
            workspace,
            ExecutionPolicy::default(),
            env!("CARGO_BIN_EXE_regicideos"),
        )
        .await
        .expect("event runtime starts"),
    )
}

#[tokio::test]
async fn one_hundred_events_produce_one_main_model_call_and_handlers_persist() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = event_runtime(workspace.clone()).await;
    let host = Arc::new(
        WorkspaceHost::new(workspace.clone())
            .expect("workspace host opens")
            .with_event_runtime(runtime.clone()),
    );
    for (pattern, code) in [("routine", "\"ok\""), ("urgent", "\"escalate\"")] {
        host.call(
            "on",
            HostArguments::positional([
                Value::String(pattern.to_owned()),
                Value::String(code.to_owned()),
            ]),
        )
        .await
        .expect("handler registers");
    }
    let model = Arc::new(MockModel::new([ModelResponse::text("handled")]));
    let mut agent = Agent::new(
        model.clone(),
        runtime.clone(),
        host.clone(),
        NonZeroUsize::MIN,
    );
    for _ in 0..99 {
        assert!(
            !agent
                .handle_event("routine", json!({"kind": "test"}))
                .await
                .expect("routine event")
        );
    }
    assert!(
        agent
            .handle_event("urgent", json!({"kind": "test"}))
            .await
            .expect("urgent event")
    );
    assert_eq!(model.call_count(), 1);

    let reloaded = WorkspaceHost::new(workspace)
        .expect("reloaded host opens")
        .with_event_runtime(runtime);
    let outcomes = reloaded
        .emit("routine", json!({"kind": "reload"}))
        .await
        .expect("persisted handler runs");
    assert_eq!(outcomes, vec!["ok"]);
}

#[tokio::test]
async fn decider_routes_to_cheaper_model_and_escalates_once() {
    let temp = tempfile::tempdir().expect("temp workspace");
    let workspace = Workspace::new(temp.path()).expect("workspace opens");
    let runtime = event_runtime(workspace.clone()).await;
    let cheap = Arc::new(MockModel::new([ModelResponse::text("escalate")]));
    let host = Arc::new(
        WorkspaceHost::new(workspace.clone())
            .expect("workspace host opens")
            .with_event_runtime(runtime.clone())
            .with_decider(Arc::new(ModelDecider::new(cheap.clone()))),
    );
    host.call(
        "on",
        HostArguments::positional([
            Value::String("needs_review".to_owned()),
            Value::String("import asyncio\nasync def main():\n    return await decide(\"review\", await event_context())\nasyncio.run(main())".to_owned()),
        ]),
    )
    .await
    .expect("decider handler registers");
    let main = Arc::new(MockModel::new([ModelResponse::text("handled")]));
    let mut agent = Agent::new(main.clone(), runtime, host, NonZeroUsize::MIN);
    assert!(
        agent
            .handle_event("needs_review", json!({"id": 1}))
            .await
            .expect("decision completes")
    );
    assert_eq!(cheap.call_count(), 1);
    assert_eq!(main.call_count(), 1);
}
