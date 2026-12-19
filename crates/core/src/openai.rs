//! `OpenAI`-compatible streaming `Chat Completions` client.

use std::collections::BTreeMap;

use async_stream::try_stream;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Event, EventStream, Message, ModelClient, ModelError, Role, ToolCall, ToolDefinition};

/// HTTP client for an `OpenAI`-compatible `Chat Completions` endpoint.
#[derive(Clone)]
pub struct OpenAIClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl std::fmt::Debug for OpenAIClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenAIClient")
            .field("base_url", &self.base_url)
            .field("api_key", &"[redacted]")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl OpenAIClient {
    /// Creates a client with explicit provider configuration.
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            api_key: api_key.into(),
            model: model.into(),
        }
    }

    /// Reads `OPENAI_BASE_URL`, `OPENAI_API_KEY`, and `OPENAI_MODEL`.
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::Configuration`] when the key or model variable is unset.
    pub fn from_env() -> Result<Self, ModelError> {
        let base_url = std::env::var("OPENAI_BASE_URL")
            .unwrap_or_else(|_| "https://api.openai.com/v1".to_owned());
        let api_key = required_env("OPENAI_API_KEY")?;
        let model = required_env("OPENAI_MODEL")?;
        Ok(Self::new(base_url, api_key, model))
    }
}

fn required_env(name: &str) -> Result<String, ModelError> {
    std::env::var(name).map_err(|_| ModelError::Configuration {
        message: format!("{name} must be set"),
    })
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
            };
            let response = self
                .http
                .post(format!("{}/chat/completions", self.base_url))
                .bearer_auth(&self.api_key)
                .json(&request)
                .send()
                .await?;
            let status = response.status();
            if status.is_success() {
                let mut decoder = SseDecoder::new();
                let mut body = response.bytes_stream();
                while let Some(chunk) = body.next().await {
                    for event in decoder.push(&chunk?)? {
                        yield event;
                    }
                }
                for event in decoder.finish()? {
                    yield event;
                }
            } else {
                let body = response.text().await?;
                Err(ModelError::Provider { status, body })?;
            }
        })
    }
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage<'a>>,
    tools: Vec<WireTool<'a>>,
    stream: bool,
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
            role: message.role,
            content: &message.content,
            tool_call_id: message.tool_call_id.as_deref(),
            tool_calls: message.tool_calls.iter().map(WireToolCall::from).collect(),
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
                strict: true,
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

#[derive(Debug, Default)]
struct SseDecoder {
    buffer: Vec<u8>,
    data: String,
    chunks: ChunkDecoder,
}

impl SseDecoder {
    fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, bytes: &[u8]) -> Result<Vec<Event>, ModelError> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=newline).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = std::str::from_utf8(&line).map_err(|error| ModelError::Decode {
                message: format!("SSE line is not UTF-8: {error}"),
            })?;
            events.extend(self.process_line(line)?);
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Vec<Event>, ModelError> {
        let remaining = std::mem::take(&mut self.buffer);
        let line = std::str::from_utf8(&remaining).map_err(|error| ModelError::Decode {
            message: format!("final SSE line is not UTF-8: {error}"),
        })?;
        let mut events = self.process_line(line)?;
        events.extend(self.dispatch_data()?);
        Ok(events)
    }

    fn process_line(&mut self, line: &str) -> Result<Vec<Event>, ModelError> {
        if line.is_empty() {
            return self.dispatch_data();
        }
        if let Some(value) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
        Ok(Vec::new())
    }

    fn dispatch_data(&mut self) -> Result<Vec<Event>, ModelError> {
        if self.data.is_empty() {
            return Ok(Vec::new());
        }
        let data = std::mem::take(&mut self.data);
        self.chunks.decode(&data)
    }
}

#[derive(Debug, Default)]
struct ChunkDecoder {
    pending_calls: BTreeMap<usize, PendingToolCall>,
}

impl ChunkDecoder {
    fn decode(&mut self, data: &str) -> Result<Vec<Event>, ModelError> {
        if data == "[DONE]" {
            return self.finish();
        }
        let chunk: ChatCompletionChunk =
            serde_json::from_str(data).map_err(|error| ModelError::Decode {
                message: error.to_string(),
            })?;
        let mut events = Vec::new();
        for choice in chunk.choices {
            if let Some(content) = choice.delta.content {
                events.push(Event::TextDelta(content));
            }
            for call in choice.delta.tool_calls {
                let pending = self.pending_calls.entry(call.index).or_default();
                if let Some(id) = call.id {
                    pending.id = Some(id);
                }
                if let Some(function) = call.function {
                    if let Some(name) = function.name {
                        pending.name = Some(name);
                    }
                    if let Some(arguments) = function.arguments {
                        pending.arguments.push_str(&arguments);
                    }
                }
            }
        }
        Ok(events)
    }

    fn finish(&mut self) -> Result<Vec<Event>, ModelError> {
        let mut events = Vec::new();
        for (_, pending) in std::mem::take(&mut self.pending_calls) {
            let id = pending.id.ok_or_else(|| ModelError::Decode {
                message: "streamed tool call has no id".to_owned(),
            })?;
            let name = pending.name.ok_or_else(|| ModelError::Decode {
                message: "streamed tool call has no function name".to_owned(),
            })?;
            events.push(Event::ToolCall(ToolCall {
                id,
                name,
                arguments: pending.arguments,
            }));
        }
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
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<StreamToolCall>,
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

    #[test]
    fn sse_decoder_handles_every_split_and_assembles_tool_calls() {
        let payload = format!(
            "data: {TEXT_CHUNK}\n\ndata: {CALL_START}\n\ndata: {CALL_END}\n\ndata: [DONE]\n\n"
        );

        for split in 0..=payload.len() {
            let mut decoder = SseDecoder::new();
            let mut events = decoder
                .push(&payload.as_bytes()[..split])
                .expect("first fragment is valid");
            events.extend(
                decoder
                    .push(&payload.as_bytes()[split..])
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

        let client = OpenAIClient::new(format!("http://{address}"), "test-key", "test-model");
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
