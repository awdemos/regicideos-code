use std::path::{Path, PathBuf};

use glob::Pattern;
use regicideos_runtime::HostError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Handler {
    pub(crate) event_pattern: String,
    pub(crate) code: String,
}

#[derive(Clone, Debug)]
pub(crate) struct EventStore {
    path: PathBuf,
    handlers: Vec<Handler>,
}

impl EventStore {
    pub(crate) fn load(path: impl AsRef<Path>) -> Result<Self, HostError> {
        let path = path.as_ref().to_path_buf();
        let handlers = match std::fs::read_to_string(&path) {
            Ok(text) if text.len() <= 1_048_576 => {
                serde_json::from_str(&text).map_err(|error| HostError::Operation {
                    name: "on".to_owned(),
                    message: error.to_string(),
                })?
            }
            Ok(_) => {
                return Err(HostError::Operation {
                    name: "on".to_owned(),
                    message: "handler store exceeds 1 MiB".to_owned(),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(HostError::Operation {
                    name: "on".to_owned(),
                    message: error.to_string(),
                });
            }
        };
        Ok(Self { path, handlers })
    }

    pub(crate) fn register(
        &mut self,
        event_pattern: String,
        code: String,
    ) -> Result<(), HostError> {
        Pattern::new(&event_pattern).map_err(|error| HostError::InvalidArguments {
            name: "on".to_owned(),
            message: error.to_string(),
        })?;
        self.handlers.push(Handler {
            event_pattern,
            code,
        });
        let parent = self.path.parent().ok_or_else(|| HostError::Operation {
            name: "on".to_owned(),
            message: "handler path has no parent".to_owned(),
        })?;
        std::fs::create_dir_all(parent).map_err(|error| HostError::Operation {
            name: "on".to_owned(),
            message: error.to_string(),
        })?;
        let temporary = self.path.with_extension("json.tmp");
        let text =
            serde_json::to_string_pretty(&self.handlers).map_err(|error| HostError::Operation {
                name: "on".to_owned(),
                message: error.to_string(),
            })?;
        std::fs::write(&temporary, text).map_err(|error| HostError::Operation {
            name: "on".to_owned(),
            message: error.to_string(),
        })?;
        std::fs::rename(temporary, &self.path).map_err(|error| HostError::Operation {
            name: "on".to_owned(),
            message: error.to_string(),
        })
    }

    pub(crate) fn matching(&self, event_pattern: &str) -> Vec<Handler> {
        self.handlers
            .iter()
            .filter(|handler| {
                Pattern::new(&handler.event_pattern)
                    .is_ok_and(|pattern| pattern.matches(event_pattern))
            })
            .cloned()
            .collect()
    }
}
