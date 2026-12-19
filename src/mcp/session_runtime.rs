use crate::domain::SessionId;
use std::collections::BTreeSet;

/// Conversation state kept only for the lifetime of this MCP process.
#[derive(Debug)]
pub struct SessionRuntime {
    pub session_id: SessionId,
    pub listed_sweeps: BTreeSet<String>,
    pub last_task: Option<String>,
}

impl SessionRuntime {
    #[must_use]
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            listed_sweeps: BTreeSet::new(),
            last_task: None,
        }
    }
}
