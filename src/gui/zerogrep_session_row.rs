use crate::daemon::DaemonSessionOverview;
use chrono::DateTime;
use chrono::Utc;
use facet::Facet;

/// Flattened, Facet-reflected table row for the `Sessions` inventory view.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct ZeroGrepSessionRow {
    pub session_id: String,
    pub cache_state: String,
    pub health: String,
    pub roots: String,
    pub root_count: usize,
    pub base_tokens: usize,
    pub delta_tokens: usize,
    pub delta_count: usize,
    pub active_queries: usize,
    pub calls: usize,
    pub cost_usd: String,
    pub last_used_at: Option<DateTime<Utc>>,
}

impl ZeroGrepSessionRow {
    #[must_use]
    pub fn from_overview(session: &DaemonSessionOverview) -> Self {
        let cache_state = if session.warmed {
            "Warm".to_owned()
        } else {
            "Cold".to_owned()
        };
        let health = if !session.prompt_version_matches {
            "Prompt mismatch".to_owned()
        } else if session.needs_compaction {
            "Needs compaction".to_owned()
        } else {
            "Healthy".to_owned()
        };
        let roots = if session.roots.is_empty() {
            "—".to_owned()
        } else {
            session
                .roots
                .iter()
                .map(|root| root.alias.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let last_used_at = session
            .last_used_unix_ms
            .and_then(|unix_ms| i64::try_from(unix_ms).ok())
            .and_then(DateTime::from_timestamp_millis);
        Self {
            session_id: session.session_id.as_str().to_owned(),
            cache_state,
            health,
            roots,
            root_count: session.roots.len(),
            base_tokens: session.base_tokens,
            delta_tokens: session.delta_tokens,
            delta_count: session.delta_count,
            active_queries: session.active_query_count,
            calls: session.calls,
            cost_usd: format!("${:.4}", session.cost_usd),
            last_used_at,
        }
    }
}
