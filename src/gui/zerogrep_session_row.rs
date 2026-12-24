use super::zerogrep_shell_views::format_age_ms;
use crate::daemon::DaemonSessionOverview;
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
    pub last_used: String,
}

impl ZeroGrepSessionRow {
    #[must_use]
    pub fn from_overview(session: &DaemonSessionOverview, captured_at_unix_ms: u64) -> Self {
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
        let last_used = session.last_used_unix_ms.map_or_else(
            || "Never".to_owned(),
            |last| format_age_ms(captured_at_unix_ms.saturating_sub(last)),
        );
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
            last_used,
        }
    }
}
