use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_stream::try_stream;
use regicideos_core::{
    Agent, Event, EventStream, Message, ModelClient, ModelResponse, SYSTEM_PROMPT, ToolDefinition,
};
use regicideos_runtime::{MockRuntime, RunOutput};
use regicideos_tools::NoopHost;
use tokio::time::Instant;

struct DelayModel {
    responses: Mutex<VecDeque<ModelResponse>>,
    delay: Duration,
}

impl DelayModel {
    fn new(responses: Vec<ModelResponse>, delay: Duration) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            delay,
        }
    }
}

impl ModelClient for DelayModel {
    fn complete<'a>(
        &'a self,
        messages: &'a [Message],
        _tools: &'a [ToolDefinition],
    ) -> EventStream<'a> {
        let summary = messages.last().is_some_and(|message| {
            message
                .content()
                .starts_with("Summarize the earlier context")
        });
        let response = if summary {
            Some(ModelResponse::text("SUMMARY"))
        } else {
            self.responses.lock().expect("responses lock").pop_front()
        };
        let delay = self.delay;
        Box::pin(try_stream! {
            if summary && !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            if let Some(response) = response {
                if !response.content.is_empty() {
                    yield Event::TextDelta(response.content);
                }
                for call in response.tool_calls {
                    yield Event::ToolCall(call);
                }
                yield Event::Finished;
            }
        })
    }
}

fn responses() -> Vec<ModelResponse> {
    vec![
        ModelResponse::run_code("call-1", "inspect()"),
        ModelResponse::text("done"),
    ]
}

#[tokio::test(start_paused = true)]
async fn main_loop_does_not_wait_for_summary() {
    let model = Arc::new(DelayModel::new(responses(), Duration::from_secs(100)));
    let runtime = Arc::new(MockRuntime::new([RunOutput::string("ok")]));
    let threshold = (SYSTEM_PROMPT.len() + "task".len()) / 4 + 7;
    let mut agent = Agent::new(
        model,
        runtime,
        Arc::new(NoopHost),
        NonZeroUsize::new(2).expect("nonzero"),
    )
    .with_compaction_threshold(threshold);
    let started = Instant::now();
    let session = agent.run("task").await.expect("session completes");
    assert_eq!(session.final_response(), "done");
    assert!(started.elapsed() < Duration::from_secs(100));
}

#[tokio::test]
async fn post_snapshot_messages_survive_summary_swap() {
    let model = Arc::new(DelayModel::new(responses(), Duration::ZERO));
    let runtime = Arc::new(MockRuntime::new([RunOutput::string("ok")]));
    let mut agent = Agent::new(
        model,
        runtime,
        Arc::new(NoopHost),
        NonZeroUsize::new(2).expect("nonzero"),
    )
    .with_compaction_threshold(1);
    agent.run("task").await.expect("session completes");
    let messages = agent.messages();
    assert!(messages[0].content().contains("SUMMARY"));
    assert_eq!(messages[1].tool_calls()[0].id, "call-1");
    assert_eq!(messages[2].content(), "ok");
    assert_eq!(messages[3].content(), "done");
}

#[tokio::test(start_paused = true)]
async fn hard_threshold_waits_for_summary() {
    let model = Arc::new(DelayModel::new(responses(), Duration::from_secs(100)));
    let runtime = Arc::new(MockRuntime::new([RunOutput::string("ok")]));
    let mut agent = Agent::new(
        model,
        runtime,
        Arc::new(NoopHost),
        NonZeroUsize::new(2).expect("nonzero"),
    )
    .with_compaction_threshold(1);
    let started = Instant::now();
    agent.run("task").await.expect("session completes");
    assert_eq!(started.elapsed(), Duration::from_secs(100));
}
