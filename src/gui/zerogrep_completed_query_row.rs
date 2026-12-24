use super::zerogrep_shell_views::format_age_ms;
use crate::daemon::DaemonCompletedQuery;
use facet::Facet;

/// Flattened, Facet-reflected table row for recent completed, cancelled, or failed daemon queries.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct ZeroGrepCompletedQueryRow {
    pub id: u64,
    pub status: String,
    pub operation: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub duration_ms: u64,
    pub age: String,
    pub prompt_tokens: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub target_summary: String,
    pub diagnostic: Option<String>,
}

impl ZeroGrepCompletedQueryRow {
    #[must_use]
    pub fn from_completed(query: &DaemonCompletedQuery, captured_at_unix_ms: u64) -> Self {
        let status = if query.succeeded {
            "OK".to_owned()
        } else if query.cancelled {
            "CANCELLED".to_owned()
        } else {
            "FAILED".to_owned()
        };
        Self {
            id: query.id,
            status,
            operation: query.operation.clone(),
            session_id: query.session_id.as_ref().map(|id| id.as_str().to_owned()),
            model: query.model.clone(),
            duration_ms: query.duration_ms,
            age: format_age_ms(captured_at_unix_ms.saturating_sub(query.finished_at_unix_ms)),
            prompt_tokens: query.prompt_tokens,
            cached_tokens: query.cached_tokens,
            completion_tokens: query.completion_tokens,
            target_summary: query.target_summary.clone(),
            diagnostic: query.diagnostic.clone(),
        }
    }
}
