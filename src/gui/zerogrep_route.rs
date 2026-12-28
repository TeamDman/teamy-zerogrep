use cloud_terrastodon_ui_shell::portal_route::PortalRoute;
use cloud_terrastodon_ui_shell::shell_omnibar_resolution::ShellOmnibarResolution;

/// Navigational routes displayed inside the `teamy-zerogrep` daemon shell window.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ZeroGrepRoute {
    Home,
    Activity,
    Sessions,
    Session(String),
    Workspaces,
}

impl PortalRoute for ZeroGrepRoute {
    fn home() -> Self {
        Self::Home
    }
}

impl ZeroGrepRoute {
    /// Short route slug used by CLI flags (`teamy-zerogrep daemon show --route ...`) and tray shortcuts.
    #[must_use]
    pub fn route_slug(&self) -> String {
        match self {
            Self::Home => "home".to_owned(),
            Self::Activity => "activity".to_owned(),
            Self::Sessions => "sessions".to_owned(),
            Self::Session(id) => format!("session/{id}"),
            Self::Workspaces => "workspaces".to_owned(),
        }
    }

    /// CLI-equivalent address shown in the Omnibar for this route.
    #[must_use]
    pub fn cli_address(&self) -> String {
        match self {
            Self::Home => "teamy-zerogrep daemon show --route home".to_owned(),
            Self::Activity => "teamy-zerogrep daemon show --route activity".to_owned(),
            Self::Sessions => "teamy-zerogrep session list".to_owned(),
            Self::Session(id) => format!("teamy-zerogrep session status --id {id}"),
            Self::Workspaces => "teamy-zerogrep daemon show --route workspaces".to_owned(),
        }
    }

    /// Structural hierarchy from Home down to this route (inclusive).
    #[must_use]
    pub fn hierarchy(&self) -> Vec<Self> {
        match self {
            Self::Home => vec![Self::Home],
            Self::Activity => vec![Self::Home, Self::Activity],
            Self::Sessions => vec![Self::Home, Self::Sessions],
            Self::Session(id) => vec![Self::Home, Self::Sessions, Self::Session(id.clone())],
            Self::Workspaces => vec![Self::Home, Self::Workspaces],
        }
    }

    /// Parse a CLI-supplied `--route` value or Omnibar expression into a `ZeroGrepRoute`.
    #[must_use]
    pub fn parse_route(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lowered = trimmed.to_ascii_lowercase();
        let stripped = lowered
            .strip_prefix("teamy-zerogrep ")
            .or_else(|| lowered.strip_prefix("zerogrep "))
            .unwrap_or(&lowered)
            .trim();

        if let Some(rest) = stripped.strip_prefix("daemon show") {
            let rest = rest.trim();
            if rest.is_empty() {
                return Some(Self::Home);
            }
            if let Some(route_arg) = rest
                .strip_prefix("--route ")
                .or_else(|| rest.strip_prefix("--route="))
            {
                return Self::parse_route(route_arg);
            }
            return Self::parse_route(rest);
        }

        if let Some(rest) = stripped.strip_prefix("session status") {
            let rest = rest.trim();
            let id = rest
                .strip_prefix("--id ")
                .or_else(|| rest.strip_prefix("--id="))
                .unwrap_or(rest)
                .trim();
            if !id.is_empty() {
                return Some(Self::Session(preserve_case_tail(trimmed, id.len())));
            }
            return Some(Self::Sessions);
        }
        if stripped == "session list" || stripped == "sessions" {
            return Some(Self::Sessions);
        }

        match stripped {
            "home" | "overview" | "daemon" | "daemon status" | "status" => Some(Self::Home),
            "activity" | "diagnostics" | "live-activity" | "telemetry" | "queries" | "live"
            | "jobs" => Some(Self::Activity),
            "workspaces" | "workspace" | "roots" | "repos" => Some(Self::Workspaces),
            _ => {
                if let Some(id) = stripped
                    .strip_prefix("session/")
                    .or_else(|| stripped.strip_prefix("session "))
                    .or_else(|| stripped.strip_prefix("sessions/"))
                {
                    let id = id.trim();
                    if !id.is_empty() {
                        return Some(Self::Session(preserve_case_tail(trimmed, id.len())));
                    }
                }
                None
            }
        }
    }

    /// Resolve a user-entered Omnibar query against routes and known persisted session IDs.
    #[must_use]
    pub fn resolve_omnibar(query: &str, known_sessions: &[String]) -> ShellOmnibarResolution<Self> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return ShellOmnibarResolution::NoOp;
        }
        if let Some(route) = Self::parse_route(trimmed) {
            return ShellOmnibarResolution::Navigate(route);
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(exact) = known_sessions
            .iter()
            .find(|id| id.eq_ignore_ascii_case(trimmed))
        {
            return ShellOmnibarResolution::Navigate(Self::Session(exact.clone()));
        }
        if let Some(partial) = known_sessions
            .iter()
            .find(|id| id.to_ascii_lowercase().contains(&lower))
        {
            return ShellOmnibarResolution::Navigate(Self::Session(partial.clone()));
        }
        ShellOmnibarResolution::Error(format!(
            "No route or session matched `{trimmed}`. Try: home, activity, sessions, workspaces, or a session ID."
        ))
    }
}

fn preserve_case_tail(original: &str, byte_len: usize) -> String {
    let trimmed = original.trim();
    if trimmed.len() >= byte_len {
        let start = trimmed.len() - byte_len;
        if trimmed.is_char_boundary(start) {
            return trimmed[start..].to_owned();
        }
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_address_and_omnibar_round_trip_all_five_routes() {
        let routes = [
            ZeroGrepRoute::Home,
            ZeroGrepRoute::Activity,
            ZeroGrepRoute::Sessions,
            ZeroGrepRoute::Session("TeamyDocs".to_owned()),
            ZeroGrepRoute::Workspaces,
        ];
        for route in routes {
            let address = route.cli_address();
            assert_eq!(ZeroGrepRoute::parse_route(&address), Some(route.clone()));
            let slug = route.route_slug();
            assert_eq!(ZeroGrepRoute::parse_route(&slug), Some(route));
        }
    }

    #[test]
    fn omnibar_resolves_known_session_id_and_preserves_hierarchy() {
        let sessions = vec!["cloud-terrastodon".to_owned(), "teamy-docs".to_owned()];
        assert_eq!(
            ZeroGrepRoute::resolve_omnibar("teamy-docs", &sessions),
            ShellOmnibarResolution::Navigate(ZeroGrepRoute::Session("teamy-docs".to_owned()))
        );
        assert_eq!(
            ZeroGrepRoute::resolve_omnibar("terrastodon", &sessions),
            ShellOmnibarResolution::Navigate(ZeroGrepRoute::Session(
                "cloud-terrastodon".to_owned()
            ))
        );
        assert_eq!(
            ZeroGrepRoute::Session("teamy-docs".to_owned()).hierarchy(),
            vec![
                ZeroGrepRoute::Home,
                ZeroGrepRoute::Sessions,
                ZeroGrepRoute::Session("teamy-docs".to_owned()),
            ]
        );
    }
}
