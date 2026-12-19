use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{CodeRuntime, HostFns, RunOutput, RuntimeError};

/// Remote execution through the `RegicideOS` account API.
#[derive(Clone, Debug)]
pub struct CloudRuntime {
    http: reqwest::Client,
    endpoint: reqwest::Url,
    token: String,
}

impl CloudRuntime {
    /// Creates a cloud runtime from a base website URL and CLI bearer token.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid URL, empty token, or HTTP client failure.
    pub fn new(base_url: impl AsRef<str>, token: impl Into<String>) -> Result<Self, RuntimeError> {
        let base_url: reqwest::Url =
            base_url
                .as_ref()
                .parse()
                .map_err(|error| RuntimeError::Execution {
                    message: format!("invalid cloud URL: {error}"),
                })?;
        let secure = base_url.scheme() == "https";
        let local = base_url.scheme() == "http"
            && matches!(base_url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
        if !secure && !local {
            return Err(RuntimeError::Execution {
                message: "cloud URL must use HTTPS except on localhost".to_owned(),
            });
        }
        let endpoint =
            base_url
                .join("/api/code/execute")
                .map_err(|error| RuntimeError::Execution {
                    message: error.to_string(),
                })?;
        let token = token.into();
        if token.is_empty() {
            return Err(RuntimeError::Execution {
                message: "cloud access token is empty".to_owned(),
            });
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|error| RuntimeError::Execution {
                message: error.to_string(),
            })?;
        Ok(Self {
            http,
            endpoint,
            token,
        })
    }
}

#[async_trait]
impl CodeRuntime for CloudRuntime {
    async fn run(&self, code: &str, _host: Arc<dyn HostFns>) -> Result<RunOutput, RuntimeError> {
        let response = self
            .http
            .post(self.endpoint.clone())
            .bearer_auth(&self.token)
            .json(&json!({"code": code}))
            .send()
            .await
            .map_err(|error| RuntimeError::Execution {
                message: error.without_url().to_string(),
            })?;
        let status = response.status();
        let body: Value = response
            .json()
            .await
            .map_err(|error| RuntimeError::Execution {
                message: error.without_url().to_string(),
            })?;
        if !status.is_success() {
            return Err(RuntimeError::Execution {
                message: format!(
                    "cloud execution failed with HTTP {}: {}",
                    status.as_u16(),
                    body["error"]
                ),
            });
        }
        Ok(RunOutput::new(body["value"].clone()).with_streams(
            body["stdout"].as_str().unwrap_or_default().to_owned(),
            body["stderr"].as_str().unwrap_or_default().to_owned(),
        ))
    }
}
