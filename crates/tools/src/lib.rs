//! Sandboxed host primitives for `RegicideOS` Code.

mod events;
mod workspace;

use async_trait::async_trait;
use regicideos_runtime::{HostArguments, HostError, HostFns};
use serde_json::Value;

pub use workspace::WorkspaceHost;

/// A host boundary with no registered primitives.
#[derive(Debug)]
pub struct NoopHost;

#[async_trait]
impl HostFns for NoopHost {
    async fn call(&self, name: &str, _arguments: HostArguments) -> Result<Value, HostError> {
        Err(HostError::Unsupported {
            name: name.to_owned(),
        })
    }
}
