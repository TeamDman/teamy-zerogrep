use super::SessionRuntime;
use super::ToolArguments;
use crate::activity::ActivityStore;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonClient;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::domain::NamedRoot;
use crate::domain::RootRole;
use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::operations;
use crate::operations::SessionReport;
use crate::operations::SessionRequest;
use crate::paths::ActivityHome;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use crate::subq::SubqRuntime;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;
use tokio::sync::Mutex;
use tokio::sync::OwnedMutexGuard;
use tokio::sync::RwLock;
use tokio::task::spawn_blocking;

pub struct McpState {
    pub(super) config: AppConfig,
    pub(super) app_home: AppHome,
    pub(super) cache_home: CacheHome,
    pub(super) state_dir: Option<PathBuf>,
    pub(super) daemon_routing: DaemonRoutingMode,
    pub(super) runtime: Arc<SubqRuntime>,
    pub(super) activity_store: Arc<ActivityStore>,
    sessions: RwLock<HashMap<SessionId, Arc<Mutex<SessionRuntime>>>>,
}

impl fmt::Debug for McpState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpState")
            .field("config", &self.config.redacted())
            .field("app_home", &self.app_home)
            .field("cache_home", &self.cache_home)
            .field("state_dir", &self.state_dir)
            .field("daemon_routing", &self.daemon_routing)
            .finish_non_exhaustive()
    }
}

impl McpState {
    /// Start logged out even if the environment already contains an API key.
    /// Login and HTTP requests use this configuration until the server restarts.
    ///
    /// # Errors
    /// Reports invalid configuration, calibration or HTTP client setup.
    pub fn new(
        app_home: AppHome,
        cache_home: CacheHome,
        state_dir: Option<PathBuf>,
        config: &AppConfig,
    ) -> eyre::Result<Self> {
        let auth = Arc::new(AuthSessionStore::default());
        let runtime = Arc::new(SubqRuntime::from_config(config, &cache_home, auth)?);
        let activity_store = Arc::new(ActivityStore::new(ActivityHome::for_app_home(&app_home)));
        Ok(Self {
            config: config.clone(),
            app_home,
            cache_home,
            state_dir,
            daemon_routing: DaemonRoutingMode::Auto,
            runtime,
            activity_store,
            sessions: RwLock::default(),
        })
    }

    /// Control whether this MCP server forwards operations to a live local daemon in `AppHome`.
    #[must_use]
    pub fn with_daemon_routing(mut self, routing: DaemonRoutingMode) -> Self {
        self.daemon_routing = routing;
        self
    }

    pub(super) async fn try_daemon(&self) -> eyre::Result<Option<DaemonClient>> {
        if self.daemon_routing == DaemonRoutingMode::Direct {
            return Ok(None);
        }
        DaemonClient::try_connect(&self.app_home, &self.cache_home).await
    }

    pub(super) async fn auth_status(
        &self,
        c: &CancellationScope,
    ) -> eyre::Result<AuthStatusReport> {
        if let Some(client) = self.try_daemon().await? {
            let DaemonReply::Auth(report) = client
                .call(
                    DaemonOperation::AuthStatus,
                    DaemonAuthPolicy::ExistingOnly,
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for auth status");
            };
            return Ok(report);
        }
        operations::auth_status_with_config(&self.config, &self.runtime.auth, c).await
    }

    pub(super) async fn auth_login(&self, c: &CancellationScope) -> eyre::Result<AuthStatusReport> {
        if let Some(client) = self.try_daemon().await? {
            let DaemonReply::Auth(report) = client
                .call(
                    DaemonOperation::AuthLogin,
                    DaemonAuthPolicy::ExistingOnly,
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for auth login");
            };
            return Ok(report);
        }
        operations::auth_login_with_config(&self.config, &self.runtime.auth, c).await
    }

    pub(super) async fn auth_logout(
        &self,
        c: &CancellationScope,
    ) -> eyre::Result<AuthStatusReport> {
        if let Some(client) = self.try_daemon().await? {
            let DaemonReply::Auth(report) = client
                .call(
                    DaemonOperation::AuthLogout,
                    DaemonAuthPolicy::ExistingOnly,
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for auth logout");
            };
            return Ok(report);
        }
        operations::auth_logout_with_config(&self.config, &self.runtime.auth, c).await
    }

    async fn session_handle(&self, id: &SessionId) -> Arc<Mutex<SessionRuntime>> {
        if let Some(handle) = self.sessions.read().await.get(id) {
            return Arc::clone(handle);
        }
        let mut sessions = self.sessions.write().await;
        Arc::clone(
            sessions
                .entry(id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(SessionRuntime::new(id.clone())))),
        )
    }

    pub(super) async fn lock_session(
        &self,
        id: &SessionId,
        c: &CancellationScope,
    ) -> eyre::Result<OwnedMutexGuard<SessionRuntime>> {
        // Never hold the map lock while waiting on a project. A deletion may evict
        // the old handle while we wait, so recheck its identity after acquiring it.
        c.cancellable_scope(|_| async {
            loop {
                let handle = self.session_handle(id).await;
                let guard = Arc::clone(&handle).lock_owned().await;
                if self
                    .sessions
                    .read()
                    .await
                    .get(id)
                    .is_some_and(|h| Arc::ptr_eq(&handle, h))
                {
                    return Ok(guard);
                }
            }
        })
        .await
    }

    pub(super) async fn roots(args: &ToolArguments<'_>) -> eyre::Result<RootSet> {
        let peers = args.strings("roots").unwrap_or_default();
        eyre::ensure!(!peers.is_empty(), "Provide at least one peer in roots");
        let deps = args.strings("dep_roots").unwrap_or_default();
        spawn_blocking(move || {
            let mut roots = Vec::new();
            for (specs, role) in [(peers, RootRole::Peer), (deps, RootRole::Dependency)] {
                for spec in specs {
                    roots.push(NamedRoot::parse_absolute_spec(&spec, role)?);
                }
            }
            if roots.len() == 1 {
                roots[0].snapshot_prefix.clear();
            }
            RootSet::new(roots)
        })
        .await?
    }

    pub(super) async fn resolve_target(
        args: &ToolArguments<'_>,
    ) -> eyre::Result<(SessionId, SessionTarget)> {
        if let Some(name) = args.string("session_id") {
            eyre::ensure!(
                !args.contains("roots") && !args.contains("dep_roots"),
                "Choose either session_id or roots with optional dep_roots"
            );
            let id = SessionId::new(name)?;
            return Ok((id.clone(), SessionTarget::Named(id)));
        }
        eyre::ensure!(args.contains("roots"), "Provide session_id or roots");
        let roots = Self::roots(args).await?;
        Ok((
            SessionId::auto_from_roots(roots.as_slice()),
            SessionTarget::AdHoc(roots),
        ))
    }

    pub(super) async fn run_session(
        &self,
        request: SessionRequest,
        c: &CancellationScope,
    ) -> eyre::Result<SessionReport> {
        // A promotion also writes to its destination. Acquire both in a stable order.
        let mut ids = match &request {
            SessionRequest::List => vec![],
            SessionRequest::Add(id, _, _, Some(dest))
            | SessionRequest::Remove(id, _, _, Some(dest)) => vec![id, dest],
            SessionRequest::Add(id, ..)
            | SessionRequest::Remove(id, ..)
            | SessionRequest::Create(id, _)
            | SessionRequest::Status(id)
            | SessionRequest::Compact(id)
            | SessionRequest::Delete(id) => vec![id],
        };
        ids.sort_unstable();
        ids.dedup();
        let mut guards = Vec::with_capacity(ids.len());
        for id in ids {
            guards.push(self.lock_session(id, c).await?);
        }
        let report = if let Some(client) = self.try_daemon().await? {
            let DaemonReply::Session(report) = client
                .call(
                    DaemonOperation::Session {
                        request,
                        state_dir: self.state_dir.clone(),
                    },
                    DaemonAuthPolicy::ExistingOnly,
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for session operation");
            };
            report
        } else {
            let cache = self.cache_home.clone();
            let state_dir = self.state_dir.clone();
            let scope = c.clone();
            spawn_blocking(move || {
                let store = SessionStore::new(&cache, state_dir.as_deref())?;
                operations::run_session(request, &store, &scope)
            })
            .await??
        };
        if let Some(id) = &report.deleted {
            self.sessions.write().await.remove(id);
        }
        drop(guards);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tool_registry;
    use crate::packer::PackConfig;
    use facet_value::value;
    use teamy_cancellation::CancellationToken;
    use tempfile::tempdir;

    #[tokio::test]
    async fn requires_an_unambiguous_target_and_absolute_roots() -> eyre::Result<()> {
        let tool = tool_registry::lookup("zerogrep_warm")?;
        for value in [
            value!({}),
            value!({"session_id":"a","roots":[]}),
            value!({"session_id":"a","dep_roots":[]}),
            value!({"dep_roots":["dep=."]}),
            value!({"session_id":"../other"}),
            value!({"roots":[]}),
            value!({"roots":["."]}),
            value!({"roots":["alias=."]}),
        ] {
            let args = ToolArguments::parse(tool, &value)?;
            let _ = McpState::resolve_target(&args).await.unwrap_err();
        }

        let peer = tempdir()?;
        let dep = tempdir()?;
        let value = value!({
            "roots":[(format!("app={}", peer.path().display()))],
            "dep_roots":[(format!("lib={}", dep.path().display()))]
        });
        let args = ToolArguments::parse(tool, &value)?;
        let (id, target) = McpState::resolve_target(&args).await?;
        let SessionTarget::AdHoc(roots) = target else {
            panic!("expected explicit roots");
        };
        let roots = roots.as_slice();
        assert_eq!(roots[0].role, RootRole::Peer);
        assert_eq!(roots[1].role, RootRole::Dependency);
        assert_eq!(id, SessionId::auto_from_roots(roots));
        Ok(())
    }

    #[tokio::test]
    async fn queued_request_cannot_reuse_deleted_session_memory() -> eyre::Result<()> {
        let temp = tempdir()?;
        let repo = tempdir()?;
        let state = McpState::new(
            AppHome(temp.path().join("home")),
            CacheHome(temp.path().join("cache")),
            None,
            &AppConfig::default(),
        )?;
        let id = SessionId::new("project")?;
        let root = NamedRoot::parse_absolute_spec(&repo.path().to_string_lossy(), RootRole::Peer)?;
        let cfg = PackConfig::new("project".into(), RootSet::new(vec![root])?);
        CancellationToken::new()
            .with_async_scope(|c| async move {
                state
                    .run_session(SessionRequest::Create(id.clone(), cfg), &c)
                    .await?;
                let mut old = state.lock_session(&id, &c).await?;
                old.last_task = Some("old task".into());
                old.listed_sweeps.insert("old match".into());
                // Queue deletion and a second waiter on the same mutex before releasing it.
                let (deleted, next, ()) = tokio::join!(biased;
                    state.run_session(SessionRequest::Delete(id.clone()), &c),
                    state.lock_session(&id, &c),
                    async { drop(old); },
                );
                assert_eq!(deleted?.deleted, Some(id));
                let next = next?;
                assert!(next.last_task.is_none());
                assert!(next.listed_sweeps.is_empty());
                eyre::Ok(())
            })
            .await
    }
}
