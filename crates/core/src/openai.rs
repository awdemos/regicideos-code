//! `OpenAI`-compatible streaming `Chat Completions` client.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use async_stream::try_stream;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::TransportError;
use crate::{
    Event, EventStream, Message, ModelClient, ModelError, Role, ToolCall, ToolDefinition, Usage,
};

const DEFAULT_MAX_EVENT_BYTES: usize = 1_048_576;
const DEFAULT_MAX_RESPONSE_BYTES: usize = 8_388_608;
const DEFAULT_MAX_ERROR_BYTES: usize = 65_536;
const MAX_TOOL_CALLS: usize = 16;
const MAX_ARGUMENT_BYTES: usize = 262_144;

/// Network and response budgets for the provider client.
#[derive(Clone, Debug)]
pub struct TransportLimits {
    /// Deadline for establishing a connection.
    pub connect_timeout: Duration,
    /// Maximum idle time between response bytes.
    pub read_timeout: Duration,
    /// Deadline for an entire completion.
    pub total_timeout: Duration,
    /// Maximum bytes in one SSE event.
    pub max_event_bytes: usize,
    /// Maximum bytes in a successful streamed response.
    pub max_response_bytes: usize,
    /// Maximum bytes retained from an error response.
    pub max_error_bytes: usize,
}

impl Default for TransportLimits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(30),
            total_timeout: Duration::from_secs(300),
            max_event_bytes: DEFAULT_MAX_EVENT_BYTES,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_error_bytes: DEFAULT_MAX_ERROR_BYTES,
        }
    }
}

/// HTTP client for an `OpenAI`-compatible `Chat Completions` endpoint.
#[derive(Clone)]
pub struct OpenAIClient {
    http: reqwest::Client,
    base_url: reqwest::Url,
    endpoint: reqwest::Url,
    api_key: String,
    model: String,
    limits: TransportLimits,
}

impl std::fmt::Debug for OpenAIClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut redacted = self.base_url.clone();
        redacted.set_username("").ok();
        redacted.set_password(None).ok();
        redacted.set_query(None);
        formatter
            .debug_struct("OpenAIClient")
            .field("base_url", &redacted)
            .field("api_key", &"[redacted]")
            .field("model", &self.model)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl OpenAIClient {
    /// Creates a client with explicit provider configuration and default budgets.
    ///
    /// # Errors
    ///
    /// Returns a configuration error for empty credentials, an invalid URL, or client construction failure.
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, ModelError> {
        Self::with_limits(base_url, api_key, model, TransportLimits::default())
    }

    /// Creates a client with explicit network and response budgets.
    ///
    /// # Errors
    ///
    /// Returns a configuration error for empty credentials, an invalid URL, or client construction failure.
    pub fn with_limits(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
        limits: TransportLimits,
    ) -> Result<Self, ModelError> {
        let base_url = base_url.into();
        let api_key = api_key.into();
        let model = model.into();
        if api_key.trim().is_empty() || model.trim().is_empty() {
            return Err(configuration("API key and model must be nonempty"));
        }
        let base_url: reqwest::Url = base_url
            .parse()
            .map_err(|error| configuration(format!("invalid OPENAI_BASE_URL: {error}")))?;
        let secure = base_url.scheme() == "https";
        let local_http = base_url.scheme() == "http"
            && matches!(base_url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
        if !secure && !local_http {
            return Err(configuration(
                "provider URL must use HTTPS except on localhost",
            ));
        }
        if !base_url.username().is_empty() || base_url.password().is_some() {
            return Err(configuration("provider URL must not contain userinfo"));
        }
        if base_url.fragment().is_some() {
            return Err(configuration("provider URL must not contain a fragment"));
        }
        let mut endpoint = base_url.clone();
        endpoint
            .path_segments_mut()
            .map_err(|()| configuration("provider URL cannot be a base"))?
            .pop_if_empty()
            .push("chat")
            .push("completions");
        let http = reqwest::Client::builder()
            .connect_timeout(limits.connect_timeout)
            .read_timeout(limits.read_timeout)
            .timeout(limits.total_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| configuration(format!("failed to build HTTP client: {error}")))?;
        Ok(Self {
            http,
            base_url,
            endpoint,
            api_key,
            model,
            limits,
        })
    }

    /// Reads `OPENAI_BASE_URL`, `OPENAI_API_KEY`, and `OPENAI_MODEL`.
    ///
    /// # Errors
    ///
    /// Returns a configuration error for missing, empty, non-Unicode, or invalid settings.
    pub fn from_env() -> Result<Self, ModelError> {
        let base_url = match std::env::var("OPENAI_BASE_URL") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => "https://api.openai.com/v1".to_owned(),
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(configuration("OPENAI_BASE_URL is not valid Unicode"));
            }
        };
        let api_key = required_env("OPENAI_API_KEY")?;
        let model = required_env("OPENAI_MODEL")?;
        Self::new(base_url, api_key, model)
    }
}

fn configuration(message: impl Into<String>) -> ModelError {
    ModelError::Configuration {
        message: message.into(),
    }
}

fn required_env(name: &str) -> Result<String, ModelError> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        Ok(_) => Err(configuration(format!("{name} must be nonempty"))),
        Err(std::env::VarError::NotPresent) => Err(configuration(format!("{name} must be set"))),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(configuration(format!("{name} is not valid Unicode")))
        }
    }
}

fn transport(error: reqwest::Error) -> ModelError {
    TransportError::new(error).into()
}

impl ModelClient for OpenAIClient {
    fn complete<'a>(
        &'a self,
        messages: &'a [Message],
        tools: &'a [ToolDefinition],
    ) -> EventStream<'a> {
        Box::pin(try_stream! {
            let request = ChatCompletionRequest {
                model: &self.model,
                messages: messages.iter().map(WireMessage::from).collect(),
                tools: tools.iter().map(WireTool::from).collect(),
                stream: true,
                stream_options: StreamOptions { include_usage: true },
            };
            let response = self
                .http
                .post(self.endpoint.clone())
                .bearer_auth(&self.api_key)
                .json(&request)
                .send()
                .await
                .map_err(transport)?;
            let status = response.status();
            if status.is_success() {
                let mut decoder = SseDecoder::with_event_limit(self.limits.max_event_bytes);
                let mut body = response.bytes_stream();
                let mut response_bytes = 0_usize;
                let mut finished = false;
                while let Some(chunk) = body.next().await {
                    let chunk = chunk.map_err(transport)?;
                    response_bytes = response_bytes.saturating_add(chunk.len());
                    if response_bytes > self.limits.max_response_bytes {
                        Err(ModelError::Decode {
                            message: format!("streamed response exceeds {} bytes", self.limits.max_response_bytes),
                        })?;
                    }
                    for event in decoder.push(&chunk) {
                        let event = event?;
                        finished = matches!(event, Event::Finished);
                        yield event;
                        if finished {
                            break;
                        }
                    }
                    if finished {
                        break;
                    }
                }
                if !finished {
                    for event in decoder.finish()? {
                        yield event;
                    }
                }
            } else {
                let mut body = response.bytes_stream();
                let mut bytes = Vec::new();
                while let Some(chunk) = body.next().await {
                    let chunk = chunk.map_err(transport)?;
                    if bytes.len().saturating_add(chunk.len()) > self.limits.max_error_bytes {
                        break;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Err(ModelError::Provider {
                    status: status.as_u16(),
                    code: provider_code(&bytes),
                })?;
            }
        })
    }
}

fn provider_code(bytes: &[u8]) -> String {
    let code = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    code.unwrap_or_else(|| "provider rejected the request".to_owned())
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage<'a>>,
    tools: Vec<WireTool<'a>>,
    stream: bool,
    stream_options: StreamOptions,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct WireMessage<'a> {
    role: Role,
    content: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall<'a>>,
}

impl<'a> From<&'a Message> for WireMessage<'a> {
    fn from(message: &'a Message) -> Self {
        Self {
            role: message.role(),
            content: message.content(),
            tool_call_id: message.tool_call_id(),
            tool_calls: message
                .tool_calls()
                .iter()
                .map(WireToolCall::from)
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct WireToolCall<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionCall<'a>,
}

impl<'a> From<&'a ToolCall> for WireToolCall<'a> {
    fn from(call: &'a ToolCall) -> Self {
        Self {
            id: &call.id,
            kind: "function",
            function: WireFunctionCall {
                name: &call.name,
                arguments: &call.arguments,
            },
        }
    }
}

#[derive(Serialize)]
struct WireFunctionCall<'a> {
    name: &'a str,
    arguments: &'a str,
}

#[derive(Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireToolDefinition<'a>,
}

impl<'a> From<&'a ToolDefinition> for WireTool<'a> {
    fn from(tool: &'a ToolDefinition) -> Self {
        Self {
            kind: "function",
            function: WireToolDefinition {
                name: &tool.name,
                description: &tool.description,
                strict: tool.strict,
                parameters: &tool.parameters,
            },
        }
    }
}

#[derive(Serialize)]
struct WireToolDefinition<'a> {
    name: &'a str,
    description: &'a str,
    strict: bool,
    parameters: &'a Value,
}

#[derive(Debug)]
struct SseDecoder {
    buffer: Vec<u8>,
    scan_offset: usize,
    data: String,
    saw_data: bool,
    first_line: bool,
    failed: bool,
    max_event_bytes: usize,
    chunks: ChunkDecoder,
}

impl Default for SseDecoder {
    fn default() -> Self {
        Self::with_event_limit(DEFAULT_MAX_EVENT_BYTES)
    }
}

impl SseDecoder {
    #[cfg(test)]
    fn new() -> Self {
        Self::default()
    }

    fn with_event_limit(max_event_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            scan_offset: 0,
            data: String::new(),
            saw_data: false,
            first_line: true,
            failed: false,
            max_event_bytes,
            chunks: ChunkDecoder::default(),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<Result<Event, ModelError>> {
        if self.failed || bytes.is_empty() {
            return Vec::new();
        }
        if self.chunks.terminal {
            self.failed = true;
            return vec![Err(ModelError::Decode {
                message: "received bytes after [DONE]".to_owned(),
            })];
        }
        self.buffer.extend_from_slice(bytes);
        let mut events: Vec<Result<Event, ModelError>> = Vec::new();
        let mut consumed = 0;
        let mut index = self.scan_offset;
        while index < self.buffer.len() {
            let byte = self.buffer[index];
            if byte != b'\r' && byte != b'\n' {
                index += 1;
                continue;
            }
            if byte == b'\r' && index + 1 == self.buffer.len() {
                break;
            }
            let terminator = if byte == b'\r' && self.buffer.get(index + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            let line = self.buffer[consumed..index].to_vec();
            match self.process_line(&line) {
                Ok(decoded) => events.extend(decoded.into_iter().map(Ok)),
                Err(error) => {
                    events.push(Err(error));
                    self.failed = true;
                    break;
                }
            }
            consumed = index + terminator;
            index += terminator;
            self.scan_offset = index;
        }
        if consumed > 0 {
            self.buffer.drain(..consumed);
            self.scan_offset = 0;
        } else {
            self.scan_offset = index;
        }
        if self.buffer.len() > self.max_event_bytes || self.data.len() > self.max_event_bytes {
            self.failed = true;
            events.push(Err(ModelError::Decode {
                message: format!("SSE event exceeds {} bytes", self.max_event_bytes),
            }));
        }
        events
    }

    fn finish(&mut self) -> Result<Vec<Event>, ModelError> {
        let mut events = Vec::new();
        if !self.failed && self.buffer.last() == Some(&b'\r') {
            let line = self.buffer[..self.buffer.len() - 1].to_vec();
            events.extend(self.process_line(&line)?);
            self.buffer.clear();
        }
        if self.failed || !self.chunks.terminal {
            return Err(ModelError::Decode {
                message: "SSE stream ended before [DONE]".to_owned(),
            });
        }
        Ok(events)
    }

    fn process_line(&mut self, bytes: &[u8]) -> Result<Vec<Event>, ModelError> {
        let mut line = String::from_utf8_lossy(bytes).into_owned();
        if self.first_line {
            self.first_line = false;
            if line.starts_with('\u{feff}') {
                line.drain(..'\u{feff}'.len_utf8());
            }
        }
        if line.is_empty() {
            return self.dispatch_data();
        }
        if line.starts_with(':') {
            return Ok(Vec::new());
        }
        if let Some(value) = line.strip_prefix("data:") {
            self.append_data(value.strip_prefix(' ').unwrap_or(value));
        } else if line == "data" {
            self.append_data("");
        }
        Ok(Vec::new())
    }

    fn append_data(&mut self, value: &str) {
        self.saw_data = true;
        self.data.push_str(value);
        self.data.push('\n');
    }

    fn dispatch_data(&mut self) -> Result<Vec<Event>, ModelError> {
        if !self.saw_data {
            return Ok(Vec::new());
        }
        self.saw_data = false;
        let mut data = std::mem::take(&mut self.data);
        data.pop();
        self.chunks.decode(&data)
    }
}

#[derive(Debug, Default)]
struct ChunkDecoder {
    pending_calls: BTreeMap<usize, PendingToolCall>,
    terminal: bool,
    finish_reason: Option<String>,
    refusal: String,
}

impl ChunkDecoder {
    fn decode(&mut self, data: &str) -> Result<Vec<Event>, ModelError> {
        if self.terminal {
            return Err(ModelError::Decode {
                message: "received an event after [DONE]".to_owned(),
            });
        }
        if data == "[DONE]" {
            return self.finish();
        }
        let chunk: ChatCompletionChunk =
            serde_json::from_str(data).map_err(|error| ModelError::Decode {
                message: error.to_string(),
            })?;
        if let Some(error) = chunk.error {
            return Err(ModelError::Decode {
                message: format!("provider streamed an error: {}", error.code()),
            });
        }
        if chunk.choices.len() > 1 {
            return Err(ModelError::Decode {
                message: "multiple completion choices are unsupported".to_owned(),
            });
        }
        let mut events = Vec::new();
        if let Some(usage) = chunk.usage {
            events.push(Event::Usage(usage.into()));
        }
        for choice in chunk.choices {
            if choice.index.unwrap_or(0) != 0 {
                return Err(ModelError::Decode {
                    message: "nonzero completion choice is unsupported".to_owned(),
                });
            }
            if let Some(reason) = choice.finish_reason {
                self.finish_reason = Some(reason);
            }
            if let Some(refusal) = choice.delta.refusal {
                self.refusal.push_str(&refusal);
            }
            if let Some(content) = choice.delta.content {
                events.push(Event::TextDelta(content));
            }
            for call in choice.delta.tool_calls.into_iter().flatten() {
                if !self.pending_calls.contains_key(&call.index)
                    && self.pending_calls.len() >= MAX_TOOL_CALLS
                {
                    return Err(ModelError::Decode {
                        message: format!("tool-call count exceeds {MAX_TOOL_CALLS}"),
                    });
                }
                let pending = self.pending_calls.entry(call.index).or_default();
                if let Some(id) = call.id {
                    if pending.id.as_ref().is_some_and(|current| current != &id) {
                        return Err(ModelError::Decode {
                            message: "tool-call id changed within an index".to_owned(),
                        });
                    }
                    pending.id = Some(id);
                }
                if let Some(function) = call.function {
                    if let Some(name) = function.name {
                        if pending
                            .name
                            .as_ref()
                            .is_some_and(|current| current != &name)
                        {
                            return Err(ModelError::Decode {
                                message: "tool-call name changed within an index".to_owned(),
                            });
                        }
                        pending.name = Some(name);
                    }
                    if let Some(arguments) = function.arguments {
                        if pending.arguments.len().saturating_add(arguments.len())
                            > MAX_ARGUMENT_BYTES
                        {
                            return Err(ModelError::Decode {
                                message: format!(
                                    "tool-call arguments exceed {MAX_ARGUMENT_BYTES} bytes"
                                ),
                            });
                        }
                        pending.arguments.push_str(&arguments);
                    }
                }
            }
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Vec<Event>, ModelError> {
        if !self.refusal.is_empty() {
            return Err(ModelError::Decode {
                message: "model refused the request".to_owned(),
            });
        }
        if self
            .finish_reason
            .as_deref()
            .is_some_and(|reason| matches!(reason, "length" | "content_filter" | "error"))
        {
            return Err(ModelError::Decode {
                message: format!(
                    "completion ended unsuccessfully: {}",
                    self.finish_reason.as_deref().unwrap_or("unknown")
                ),
            });
        }
        let mut events = Vec::new();
        let mut ids = BTreeSet::new();
        for (_, pending) in std::mem::take(&mut self.pending_calls) {
            let id = pending.id.ok_or_else(|| ModelError::Decode {
                message: "streamed tool call has no id".to_owned(),
            })?;
            if id.is_empty() || !ids.insert(id.clone()) {
                return Err(ModelError::Decode {
                    message: "tool-call ids must be nonempty and unique".to_owned(),
                });
            }
            let name = pending.name.ok_or_else(|| ModelError::Decode {
                message: "streamed tool call has no function name".to_owned(),
            })?;
            events.push(Event::ToolCall(ToolCall {
                id,
                name,
                arguments: pending.arguments,
            }));
        }
        self.terminal = true;
        events.push(Event::Finished);
        Ok(events)
    }
}

#[derive(Debug, Default)]
struct PendingToolCall {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

#[derive(Deserialize)]
struct ChatCompletionChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    error: Option<StreamError>,
    usage: Option<WireUsage>,
}

#[derive(Deserialize)]
struct WireUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
    prompt_tokens_details: Option<PromptTokenDetails>,
}

impl From<WireUsage> for Usage {
    fn from(usage: WireUsage) -> Self {
        Self {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            cached_input_tokens: usage
                .prompt_tokens_details
                .map_or(0, |details| details.cached_tokens),
        }
    }
}

#[derive(Deserialize)]
struct PromptTokenDetails {
    cached_tokens: u64,
}

#[derive(Deserialize)]
struct StreamError {
    code: Option<Value>,
}

impl StreamError {
    fn code(&self) -> String {
        match &self.code {
            Some(Value::String(code)) => code.clone(),
            Some(Value::Number(code)) => code.to_string(),
            _ => "unknown".to_owned(),
        }
    }
}

#[derive(Deserialize)]
struct StreamChoice {
    index: Option<usize>,
    delta: StreamDelta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
    refusal: Option<String>,
    tool_calls: Option<Vec<StreamToolCall>>,
}

#[derive(Deserialize)]
struct StreamToolCall {
    index: usize,
    id: Option<String>,
    function: Option<StreamFunction>,
}

#[derive(Deserialize)]
struct StreamFunction {
    name: Option<String>,
    arguments: Option<String>,
}

#[cfg(test)]
mod tests {
    use futures_util::TryStreamExt;
    use serde_json::Value;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::{Message, ModelClient, ToolCall, run_code_tool};

    const TEXT_CHUNK: &str = r#"{"choices":[{"delta":{"content":"héllo"}}]}"#;
    const CALL_START: &str = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"run_code","arguments":"{\"co"}}]}}]}"#;
    const CALL_END: &str = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"de\":\"inspect()\"}"}}]}}]}"#;

    fn collect_events(decoder: &mut SseDecoder, bytes: &[u8]) -> Result<Vec<Event>, ModelError> {
        let mut events = Vec::new();
        for event in decoder.push(bytes) {
            events.push(event?);
        }
        Ok(events)
    }

    #[test]
    fn sse_decoder_handles_every_split_and_assembles_tool_calls() {
        let payload = format!(
            "data: {TEXT_CHUNK}\n\ndata: {CALL_START}\n\ndata: {CALL_END}\n\ndata: [DONE]\n\n"
        );
        for split in 0..=payload.len() {
            let mut decoder = SseDecoder::new();
            let mut events = collect_events(&mut decoder, &payload.as_bytes()[..split])
                .expect("first fragment is valid");
            events.extend(
                collect_events(&mut decoder, &payload.as_bytes()[split..])
                    .expect("second fragment is valid"),
            );
            events.extend(decoder.finish().expect("stream ending is valid"));
            assert_eq!(
                events,
                vec![
                    Event::TextDelta("héllo".to_owned()),
                    Event::ToolCall(ToolCall::run_code("call-1", "inspect()")),
                    Event::Finished,
                ],
                "split at byte {split}"
            );
        }
    }

    #[tokio::test]
    async fn client_posts_one_tool_and_streams_response() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("local test listener binds");
        let address = listener.local_addr().expect("listener has an address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let request = read_http_request(&mut socket).await;
            assert!(request.starts_with("POST /chat/completions HTTP/1.1\r\n"));
            assert!(request.contains("authorization: Bearer test-key\r\n"));
            let body = request
                .split_once("\r\n\r\n")
                .expect("request has headers and body")
                .1;
            let json: Value = serde_json::from_str(body).expect("request body is JSON");
            assert_eq!(json["model"], "test-model");
            assert_eq!(json["stream"], true);
            assert_eq!(json["messages"][0]["role"], "user");
            assert_eq!(
                json["tools"].as_array().expect("tools is an array").len(),
                1
            );
            assert_eq!(json["tools"][0]["type"], "function");
            assert_eq!(json["tools"][0]["function"]["name"], "run_code");
            assert_eq!(
                json["tools"][0]["function"]["parameters"]["properties"]["code"]["type"],
                "string"
            );
            let response_body = format!("data: {TEXT_CHUNK}\n\ndata: [DONE]\n\n");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("response writes");
        });
        let client = OpenAIClient::new(format!("http://{address}"), "test-key", "test-model")
            .expect("client builds");
        let messages = [Message::user("Say hello")];
        let tools = [run_code_tool()];
        let events: Vec<Event> = client
            .complete(&messages, &tools)
            .try_collect()
            .await
            .expect("response streams");
        server.await.expect("server task succeeds");
        assert_eq!(
            events,
            vec![Event::TextDelta("héllo".to_owned()), Event::Finished]
        );
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let count = socket.read(&mut chunk).await.expect("request reads");
            assert!(count > 0, "connection closed before request completed");
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let body_start = header_end + 4;
                let headers = String::from_utf8_lossy(&bytes[..body_start]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length: ")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .expect("request has content-length");
                if bytes.len() >= body_start + content_length {
                    break;
                }
            }
        }
        String::from_utf8(bytes).expect("request is UTF-8")
    }
}

#[cfg(test)]
mod adversarial_tests {
    use super::*;

    fn decode(payload: &[u8]) -> Result<Vec<Event>, ModelError> {
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for event in decoder.push(payload) {
            events.push(event?);
        }
        events.extend(decoder.finish()?);
        Ok(events)
    }

    #[test]
    fn eof_without_done_is_an_error() {
        let payload = b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n";
        assert!(decode(payload).is_err());
    }

    #[test]
    fn provider_error_envelope_is_an_error() {
        let payload =
            b"data: {\"error\":{\"code\":429,\"message\":\"limited\"}}\n\ndata: [DONE]\n\n";
        assert!(decode(payload).is_err());
    }

    #[test]
    fn unsuccessful_finish_and_refusal_are_errors() {
        for chunk in [
            "{\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"length\"}]}",
            "{\"choices\":[{\"delta\":{\"refusal\":\"no\"},\"finish_reason\":\"stop\"}]}",
        ] {
            let payload = format!("data: {chunk}\n\ndata: [DONE]\n\n");
            assert!(decode(payload.as_bytes()).is_err());
        }
    }

    #[test]
    fn cr_bom_and_null_tool_calls_conform() {
        let payload = b"\xef\xbb\xbfdata: {\"choices\":[{\"delta\":{\"content\":\"hello\",\"tool_calls\":null}}]}\r\rdata: [DONE]\r\r";
        let events = decode(payload).expect("valid SSE variants decode");
        assert_eq!(
            events,
            vec![Event::TextDelta("hello".into()), Event::Finished]
        );
    }

    #[test]
    fn multiple_choices_are_rejected() {
        let payload = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"yes\"}},{\"index\":1,\"delta\":{\"content\":\"no\"}}]}\n\ndata: [DONE]\n\n";
        assert!(decode(payload).is_err());
    }

    #[test]
    fn data_after_done_is_rejected() {
        let payload =
            b"data: [DONE]\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\n";
        assert!(decode(payload).is_err());
    }

    #[test]
    fn event_size_limit_is_enforced() {
        let mut decoder = SseDecoder::with_event_limit(8);
        let events = decoder.push(b"data: too-large\n\n");
        assert!(events.into_iter().any(|event| event.is_err()));
    }

    #[test]
    fn debug_redacts_key_and_url_query() {
        let client = OpenAIClient::new(
            "https://example.com/v1?api_key=canary",
            "secret-key",
            "model",
        )
        .expect("client builds");
        let debug = format!("{client:?}");
        assert!(!debug.contains("secret-key"));
        assert!(!debug.contains("canary"));
    }
}

#[cfg(test)]
mod transport_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use futures_util::{StreamExt, TryStreamExt};
    use tokio::{io::AsyncWriteExt, net::TcpListener, sync::oneshot};

    use super::*;
    use crate::{Message, run_code_tool};

    #[tokio::test]
    async fn stalled_response_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener binds");
        let address = listener.local_addr().expect("listener address");
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.expect("client connects");
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let limits = TransportLimits {
            read_timeout: Duration::from_millis(30),
            total_timeout: Duration::from_millis(100),
            ..TransportLimits::default()
        };
        let client = OpenAIClient::with_limits(format!("http://{address}"), "key", "model", limits)
            .expect("client builds");
        let messages = [Message::user("test")];
        let tools = [run_code_tool()];
        let result: Result<Vec<Event>, ModelError> =
            client.complete(&messages, &tools).try_collect().await;
        assert!(matches!(result, Err(ModelError::Transport(_))));
        server.await.expect("server finishes");
    }

    #[tokio::test]
    async fn redirects_are_not_replayed() {
        let destination = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("destination binds");
        let destination_address = destination.local_addr().expect("destination address");
        let visits = Arc::new(AtomicUsize::new(0));
        let destination_visits = visits.clone();
        let destination_task = tokio::spawn(async move {
            if matches!(
                tokio::time::timeout(Duration::from_millis(100), destination.accept()).await,
                Ok(Ok(_))
            ) {
                destination_visits.fetch_add(1, Ordering::SeqCst);
            }
        });
        let source = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("source binds");
        let source_address = source.local_addr().expect("source address");
        let source_task = tokio::spawn(async move {
            let (mut socket, _) = source.accept().await.expect("source connects");
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{destination_address}/capture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("redirect writes");
        });
        let client = OpenAIClient::new(format!("http://{source_address}"), "key", "model")
            .expect("client builds");
        let messages = [Message::user("secret prompt")];
        let tools = [run_code_tool()];
        let result: Result<Vec<Event>, ModelError> =
            client.complete(&messages, &tools).try_collect().await;
        assert!(matches!(
            result,
            Err(ModelError::Provider { status: 307, .. })
        ));
        source_task.await.expect("source finishes");
        destination_task.await.expect("destination wait finishes");
        assert_eq!(visits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn first_event_arrives_before_response_completion() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener binds");
        let address = listener.local_addr().expect("listener address");
        let (release_tx, release_rx) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let first = "data: {\"choices\":[{\"delta\":{\"content\":\"early\"}}]}\n\n";
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n",
                first.len(),
                first
            );
            socket
                .write_all(headers.as_bytes())
                .await
                .expect("first event writes");
            socket.flush().await.expect("first event flushes");
            release_rx.await.expect("test releases remainder");
            let last = "data: [DONE]\n\n";
            let remainder = format!("{:x}\r\n{}\r\n0\r\n\r\n", last.len(), last);
            socket
                .write_all(remainder.as_bytes())
                .await
                .expect("remainder writes");
        });
        let client =
            OpenAIClient::new(format!("http://{address}"), "key", "model").expect("client builds");
        let messages = [Message::user("test")];
        let tools = [run_code_tool()];
        let mut stream = client.complete(&messages, &tools);
        assert!(matches!(stream.next().await, Some(Ok(Event::TextDelta(text))) if text == "early"));
        release_tx.send(()).expect("server is waiting");
        assert!(matches!(stream.next().await, Some(Ok(Event::Finished))));
        server.await.expect("server finishes");
    }

    #[tokio::test]
    async fn provider_error_body_is_not_exposed() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener binds");
        let address = listener.local_addr().expect("listener address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let body = "provider-secret\x1b[31m";
            let response = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("error writes");
        });
        let client =
            OpenAIClient::new(format!("http://{address}"), "key", "model").expect("client builds");
        let messages = [Message::user("test")];
        let tools = [run_code_tool()];
        let error = client
            .complete(&messages, &tools)
            .try_collect::<Vec<Event>>()
            .await
            .expect_err("401 fails");
        assert!(!format!("{error}").contains("provider-secret"));
        assert!(!format!("{error:?}").contains("provider-secret"));
        server.await.expect("server finishes");
    }
}

#[cfg(test)]
mod prefix_tests {
    use super::*;
    use crate::{Message, run_code_tool};

    #[test]
    fn request_prefix_is_stable_when_messages_are_appended() {
        let first_messages = [Message::system("stable"), Message::user("first")];
        let second_messages = [
            Message::system("stable"),
            Message::user("first"),
            Message::assistant("working", vec![]),
            Message::user("next"),
        ];
        let tools = [run_code_tool()];
        let first = serde_json::to_string(&ChatCompletionRequest {
            model: "model",
            messages: first_messages.iter().map(WireMessage::from).collect(),
            tools: tools.iter().map(WireTool::from).collect(),
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
        })
        .expect("first request serializes");
        let second = serde_json::to_string(&ChatCompletionRequest {
            model: "model",
            messages: second_messages.iter().map(WireMessage::from).collect(),
            tools: tools.iter().map(WireTool::from).collect(),
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
        })
        .expect("second request serializes");
        let tools_offset = first.find("\"tools\":").expect("tools field exists");
        let stable_prefix = format!("{},", &first[..tools_offset - 2]);
        assert!(
            second.starts_with(&stable_prefix),
            "first: {first}\nsecond: {second}"
        );
    }

    #[test]
    fn usage_chunks_update_cache_statistics() {
        let payload = b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":5,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\ndata: [DONE]\n\n";
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for event in decoder.push(payload) {
            events.push(event.expect("usage chunk decodes"));
        }
        assert_eq!(
            events,
            vec![
                Event::Usage(Usage {
                    input_tokens: 100,
                    output_tokens: 5,
                    cached_input_tokens: 80,
                }),
                Event::Finished,
            ]
        );
    }
}
