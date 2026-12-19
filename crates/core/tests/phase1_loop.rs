use std::{num::NonZeroUsize, sync::Arc};

use regicideos_core::{
    Agent, AgentError, MockModel, ModelResponse, RUN_CODE_TOOL_NAME, run_code_tool,
};
use regicideos_runtime::{MockRuntime, RunOutput};
use regicideos_tools::NoopHost;

fn scripted_responses() -> Vec<ModelResponse> {
    vec![
        ModelResponse::run_code("call-1", "inspect()"),
        ModelResponse::run_code("call-2", "summarize()"),
        ModelResponse::text("Fixed the parser and verified the tests."),
    ]
}

#[tokio::test]
async fn three_turn_session_matches_golden_transcript() {
    let model = Arc::new(MockModel::new(scripted_responses()));
    let runtime = Arc::new(MockRuntime::new([
        RunOutput::string("3 findings"),
        RunOutput::string("summary ready"),
    ]));
    let mut agent = Agent::new(
        model,
        runtime,
        Arc::new(NoopHost),
        NonZeroUsize::new(3).expect("three is nonzero"),
    );

    let session = agent.run("Fix the parser").await.expect("session succeeds");
    let actual = format!(
        "{}\n",
        serde_json::to_string_pretty(session.messages()).expect("transcript serializes")
    );

    assert_eq!(actual, include_str!("golden/three_turn_transcript.json"));
}

#[tokio::test]
async fn model_request_limit_stops_the_loop() {
    let model = Arc::new(MockModel::new(vec![ModelResponse::run_code(
        "call-1",
        "inspect()",
    )]));
    let runtime = Arc::new(MockRuntime::new([RunOutput::string("done")]));
    let mut agent = Agent::new(model, runtime, Arc::new(NoopHost), NonZeroUsize::MIN);

    let error = agent
        .run("This needs another turn")
        .await
        .expect_err("one model request cannot finish after a tool call");

    assert!(matches!(
        error,
        AgentError::MaxTurnsExceeded { max_turns: 1 }
    ));
}

#[test]
fn run_code_is_the_only_model_facing_tool() {
    let tool = run_code_tool();
    let tools = [tool];

    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, RUN_CODE_TOOL_NAME);
    assert_eq!(tools[0].parameters["type"], "object");
    assert_eq!(tools[0].parameters["properties"]["code"]["type"], "string");
    assert_eq!(tools[0].parameters["required"], serde_json::json!(["code"]));
    assert_eq!(tools[0].parameters["additionalProperties"], false);
}
