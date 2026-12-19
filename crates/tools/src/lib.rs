//! Host function implementations for `RegicideOS` Code.

use async_trait::async_trait;
use regicideos_runtime::{HostError, HostFns};
use serde_json::Value;

/// A Phase 1 host boundary with no registered primitives.
#[derive(Debug)]
pub struct NoopHost;

#[async_trait]
impl HostFns for NoopHost {
    async fn call(&self, name: &str, _arguments: Value) -> Result<Value, HostError> {
        Err(HostError::Unsupported {
            name: name.to_owned(),
        })
    }
}
