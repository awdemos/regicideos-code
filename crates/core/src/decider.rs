use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use regicideos_runtime::{Decider, HostError};
use serde_json::Value;

use crate::{Event, ModelClient};

/// Decider backed by a separately configured model client.
pub struct ModelDecider {
    model: Arc<dyn ModelClient>,
}

impl std::fmt::Debug for ModelDecider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModelDecider")
            .finish_non_exhaustive()
    }
}

impl ModelDecider {
    /// Creates a decider using the supplied cheaper model.
    #[must_use]
    pub fn new(model: Arc<dyn ModelClient>) -> Self {
        Self { model }
    }
}

#[async_trait]
impl Decider for ModelDecider {
    async fn decide(&self, question: &str, context: Value) -> Result<Value, HostError> {
        let messages = [
            crate::Message::system(
                "Answer the event question with only true, false, keep, or escalate.",
            ),
            crate::Message::user(format!("Question: {question}\nContext: {context}")),
        ];
        let mut stream = self.model.complete(&messages, &[]);
        let mut answer_text = String::new();
        let mut finished = false;
        while let Some(event) = stream.next().await {
            match event.map_err(|error| HostError::Operation {
                name: "decide".to_owned(),
                message: error.to_string(),
            })? {
                Event::TextDelta(delta) => answer_text.push_str(&delta),
                Event::Finished => {
                    finished = true;
                    break;
                }
                Event::ToolCall(call) => {
                    return Err(HostError::Operation {
                        name: "decide".to_owned(),
                        message: format!("decider unexpectedly called {}", call.name),
                    });
                }
                Event::Usage(_) => {}
            }
        }
        if !finished {
            return Err(HostError::Operation {
                name: "decide".to_owned(),
                message: "decider stream ended early".to_owned(),
            });
        }
        let answer = answer_text.trim();
        match answer {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Ok(Value::String(answer.to_owned())),
        }
    }
}
