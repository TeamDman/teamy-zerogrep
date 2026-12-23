use super::McpState;
use crate::build_version_info::BuildVersionInfo;
use crate::operations;
use crate::operations::SessionRequest;
use crate::session::SessionStore;
use facet_value::Value;
use facet_value::value;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

pub(super) fn list() -> Value {
    value!({"resources":[
        {"uri":"zerogrep://sessions","name":"Persisted sessions","mimeType":"application/json"},
        {"uri":"zerogrep://auth","name":"SubQ login status","mimeType":"application/json"},
        {"uri":"zerogrep://version","name":"Running binary build and version info","mimeType":"application/json"}
    ]})
}

pub(super) async fn read(
    state: &McpState,
    uri: &str,
    c: &CancellationScope,
) -> eyre::Result<Value> {
    let text = match uri {
        "zerogrep://version" => facet_json::to_string(&BuildVersionInfo::current())?,
        "zerogrep://auth" => {
            let report =
                operations::auth_status_with_config(&state.config, &state.runtime.auth, c).await?;
            facet_json::to_string(&report)?
        }
        "zerogrep://sessions" => {
            let cache = state.cache_home.clone();
            let dir = state.state_dir.clone();
            let scope = c.clone();
            spawn_blocking(move || -> eyre::Result<String> {
                let store = SessionStore::new(&cache, dir.as_deref())?;
                let ids = operations::run_session(SessionRequest::List, &store, &scope)?.sessions;
                let mut sessions = Vec::with_capacity(ids.len());
                for id in ids {
                    scope.bail_if_cancelled()?;
                    match store.load(&id) {
                        Ok(session) => sessions.push(session.status()),
                        Err(error) => {
                            tracing::warn!(session_id = id.as_str(), %error, "skipping unreadable session in zerogrep://sessions");
                        }
                    }
                }
                Ok(facet_json::to_string(&sessions)?)
            })
            .await??
        }
        _ => return Err(eyre::eyre!("Unknown resource")),
    };
    Ok(value!({"contents":[{"uri":(uri),"mimeType":"application/json","text":(text)}]}))
}
