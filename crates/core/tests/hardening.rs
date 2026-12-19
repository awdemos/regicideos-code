use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::stream;
use regicideos_core::{
    Agent, AgentError, Event, EventStream, Message, MockModel, ModelClient, ModelError,
    ModelResponse, ToolCall, ToolDefinition,
};
use regicideos_runtime::{CodeRuntime, HostFns, RunOutput, RuntimeError};
use regicideos_tools::NoopHost;

struct EventsModel {
    events: Mutex<Option<Vec<Result<Event, ModelError>>>>,
}

impl EventsModel {
    fn new(events: Vec<Result<Event, ModelError>>) -> Self {
        Self {
            events: Mutex::new(Some(events)),
        }
    }
}

impl ModelClient for EventsModel {
    fn complete<'a>(
        &'a self,
        _messages: &'a [Message],
        _tools: &'a [ToolDefinition],
    ) -> EventStream<'a> {
        let events = self
            .events
            .lock()
            .expect("events lock")
            .take()
            .unwrap_or_default();
        Box::pin(stream::iter(events))
    }
}

#[derive(Default)]
struct RecordingRuntime {
    calls: Mutex<Vec<String>>,
}

impl RecordingRuntime {
    fn count(&self) -> usize {
        self.calls.lock().expect("calls lock").len()
    }
}

#[async_trait]
impl CodeRuntime for RecordingRuntime {
    async fn run(&self, code: &str, _host: Arc<dyn HostFns>) -> Result<RunOutput, RuntimeError> {
        self.calls.lock().expect("calls lock").push(code.to_owned());
        Ok(RunOutput::string("ok"))
    }
}

#[tokio::test]
async fn eof_without_finished_is_an_error() {
    let model = Arc::new(EventsModel::new(vec![Ok(Event::TextDelta(
        "partial".into(),
    ))]));
    let mut agent = Agent::new(
        model,
        Arc::new(RecordingRuntime::default()),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    let result = agent.run("test").await;
    assert!(matches!(
        result,
        Err(AgentError::Model(ModelError::Decode { .. }))
    ));
}

#[tokio::test]
async fn finished_is_terminal_and_post_terminal_calls_do_not_execute() {
    let model = Arc::new(EventsModel::new(vec![
        Ok(Event::TextDelta("done".into())),
        Ok(Event::Finished),
        Ok(Event::ToolCall(ToolCall::run_code("late", "side_effect()"))),
    ]));
    let runtime = Arc::new(RecordingRuntime::default());
    let mut agent = Agent::new(
        model,
        runtime.clone(),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    let session = agent.run("test").await.expect("finished response succeeds");
    assert_eq!(session.final_response(), "done");
    assert_eq!(runtime.count(), 0);
}

#[tokio::test]
async fn invalid_batch_has_zero_side_effects() {
    let mut invalid = ToolCall::run_code("bad", "ignored()");
    invalid.name = "unknown".into();
    let model = Arc::new(MockModel::new([ModelResponse {
        content: String::new(),
        tool_calls: vec![ToolCall::run_code("good", "side_effect()"), invalid],
        usage: None,
    }]));
    let runtime = Arc::new(RecordingRuntime::default());
    let mut agent = Agent::new(
        model,
        runtime.clone(),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    let result = agent.run("test").await;
    assert!(matches!(result, Err(AgentError::UnknownTool(_))));
    assert_eq!(runtime.count(), 0);
}

#[tokio::test]
async fn strict_arguments_and_call_ids_are_prevalidated() {
    for arguments in [
        "{\"code\":\"run()\",\"extra\":true}",
        "{\"code\":\"run()\",\"code\":\"other()\"}",
    ] {
        let call = ToolCall {
            id: "same".into(),
            name: "run_code".into(),
            arguments: arguments.into(),
        };
        let model = Arc::new(MockModel::new([ModelResponse {
            content: String::new(),
            tool_calls: vec![call],
            usage: None,
        }]));
        let runtime = Arc::new(RecordingRuntime::default());
        let mut agent = Agent::new(
            model,
            runtime.clone(),
            Arc::new(NoopHost),
            NonZeroUsize::MIN,
        );
        let result = agent.run("test").await;
        assert!(matches!(
            result,
            Err(AgentError::InvalidRunCodeArguments(_))
        ));
        assert_eq!(runtime.count(), 0);
    }

    let calls = vec![
        ToolCall::run_code("same", "one()"),
        ToolCall::run_code("same", "two()"),
    ];
    let model = Arc::new(MockModel::new([ModelResponse {
        content: String::new(),
        tool_calls: calls,
        usage: None,
    }]));
    let runtime = Arc::new(RecordingRuntime::default());
    let mut agent = Agent::new(
        model,
        runtime.clone(),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    assert!(agent.run("test").await.is_err());
    assert_eq!(runtime.count(), 0);
}

#[tokio::test]
async fn fragmented_text_is_concatenated() {
    let model = Arc::new(EventsModel::new(vec![
        Ok(Event::TextDelta("hello".into())),
        Ok(Event::TextDelta(" world".into())),
        Ok(Event::Finished),
    ]));
    let mut agent = Agent::new(
        model,
        Arc::new(RecordingRuntime::default()),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    let session = agent.run("test").await.expect("text response succeeds");
    assert_eq!(session.final_response(), "hello world");
}

#[tokio::test]
async fn partial_transcript_survives_turn_limit() {
    let model = Arc::new(MockModel::new([ModelResponse::run_code(
        "call-1",
        "inspect()",
    )]));
    let mut agent = Agent::new(
        model,
        Arc::new(RecordingRuntime::default()),
        Arc::new(NoopHost),
        NonZeroUsize::MIN,
    );
    let result = agent.run("test").await;
    assert!(matches!(result, Err(AgentError::MaxTurnsExceeded { .. })));
    assert_eq!(agent.messages().len(), 4);
    assert_eq!(agent.messages()[3].content(), "ok");
}
