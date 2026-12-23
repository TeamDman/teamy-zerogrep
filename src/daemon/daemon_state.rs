use super::DAEMON_PROTOCOL_VERSION;
use super::DaemonAuthPolicy;
use super::DaemonLogEvent;
use super::DaemonOperation;
use super::DaemonReply;
use super::DaemonSessionSummary;
use super::DaemonStatusReport;
use crate::build_version_info::BuildVersionInfo;
use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::operations;
use crate::operations::SessionRequest;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::session::SessionStatus;
use crate::session::SessionStore;
use crate::subq::SubqRuntime;
use std::collections::HashMap;
use std::env;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use teamy_cancellation::CancellationScope;
use tokio::sync::Mutex;
use tokio::sync::OwnedMutexGuard;
use tokio::sync::RwLock;
use tokio::sync::mpsc;
use tokio::task::spawn_blocking;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    state_dir: Option<PathBuf>,
    session_id: SessionId,
}

#[derive(Debug)]
struct DaemonSessionEntry {
    session_id: SessionId,
    state_dir: Option<PathBuf>,
    status: Option<SessionStatus>,
    last_used_unix_ms: u64,
}

impl DaemonSessionEntry {
    fn new(session_id: SessionId, state_dir: Option<PathBuf>) -> Self {
        Self {
            session_id,
            state_dir,
            status: None,
            last_used_unix_ms: AuthSessionStore::now_unix_ms(),
        }
    }

    fn record_status(&mut self, status: SessionStatus) {
        self.status = Some(status);
        self.last_used_unix_ms = AuthSessionStore::now_unix_ms();
    }

    fn touch(&mut self) {
        self.last_used_unix_ms = AuthSessionStore::now_unix_ms();
    }

    fn summary(&self) -> DaemonSessionSummary {
        match &self.status {
            Some(status) => DaemonSessionSummary {
                session_id: self.session_id.clone(),
                state_dir: self.state_dir.clone(),
                warmed: status.warmed,
                delta_count: status.delta_count,
                calls: status.calls,
                prefix_sha256: Some(status.prefix_sha256.as_str().to_owned()),
                prompt_cache_key: Some(status.prompt_cache_key.clone()),
                last_used_unix_ms: self.last_used_unix_ms,
            },
            None => DaemonSessionSummary {
                session_id: self.session_id.clone(),
                state_dir: self.state_dir.clone(),
                warmed: false,
                delta_count: 0,
                calls: 0,
                prefix_sha256: None,
                prompt_cache_key: None,
                last_used_unix_ms: self.last_used_unix_ms,
            },
        }
    }
}

/// Long-lived local daemon state holding the shared `SubqRuntime`, broker credentials, and
/// serialized Repo-RAM session coordination across CLI and MCP callers.
pub struct DaemonState {
    pub(crate) config: AppConfig,
    pub(crate) app_home: AppHome,
    pub(crate) cache_home: CacheHome,
    pub(crate) default_state_dir: Option<PathBuf>,
    pub(crate) runtime: Arc<SubqRuntime>,
    pub(crate) instance_id: String,
    pub(crate) started_at_unix_ms: u64,
    pub(crate) endpoint: RwLock<Option<String>>,
    pub(crate) in_flight: AtomicUsize,
    explicitly_logged_out: AtomicBool,
    sessions: RwLock<HashMap<SessionKey, Arc<Mutex<DaemonSessionEntry>>>>,
}

impl fmt::Debug for DaemonState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonState")
            .field("config", &self.config.redacted())
            .field("app_home", &self.app_home)
            .field("cache_home", &self.cache_home)
            .field("default_state_dir", &self.default_state_dir)
            .field("instance_id", &self.instance_id)
            .field("started_at_unix_ms", &self.started_at_unix_ms)
            .field("in_flight", &self.in_flight.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl DaemonState {
    /// Construct daemon runtime state from startup configuration.
    ///
    /// # Errors
    /// Reports invalid configuration, calibration, or HTTP client setup errors.
    pub fn new(
        app_home: AppHome,
        cache_home: CacheHome,
        default_state_dir: Option<PathBuf>,
        config: &AppConfig,
        instance_id: String,
    ) -> eyre::Result<Self> {
        let auth = Arc::new(AuthSessionStore::default());
        let runtime = Arc::new(SubqRuntime::from_config(config, &cache_home, auth)?);
        Ok(Self {
            config: config.clone(),
            app_home,
            cache_home,
            default_state_dir,
            runtime,
            instance_id,
            started_at_unix_ms: AuthSessionStore::now_unix_ms(),
            endpoint: RwLock::new(None),
            in_flight: AtomicUsize::new(0),
            explicitly_logged_out: AtomicBool::new(false),
            sessions: RwLock::default(),
        })
    }

    pub(crate) async fn set_endpoint(&self, endpoint: String) {
        *self.endpoint.write().await = Some(endpoint);
    }

    /// Authenticate the daemon's shared credential store immediately (e.g. `daemon serve --login`).
    ///
    /// # Errors
    /// Propagates cancellation and credential provider failures.
    pub async fn login_now(
        &self,
        cancellation: &CancellationScope,
    ) -> eyre::Result<crate::credentials::AuthStatusReport> {
        self.explicitly_logged_out.store(false, Ordering::SeqCst);
        operations::auth_login_with_config(&self.config, &self.runtime.auth, cancellation).await
    }

    fn effective_state_dir(&self, override_dir: Option<PathBuf>) -> Option<PathBuf> {
        override_dir.or_else(|| self.default_state_dir.clone())
    }

    async fn session_handle(&self, key: &SessionKey) -> Arc<Mutex<DaemonSessionEntry>> {
        if let Some(handle) = self.sessions.read().await.get(key) {
            return Arc::clone(handle);
        }
        let mut sessions = self.sessions.write().await;
        Arc::clone(sessions.entry(key.clone()).or_insert_with(|| {
            Arc::new(Mutex::new(DaemonSessionEntry::new(
                key.session_id.clone(),
                key.state_dir.clone(),
            )))
        }))
    }

    async fn lock_session(
        &self,
        key: &SessionKey,
        cancellation: &CancellationScope,
    ) -> eyre::Result<OwnedMutexGuard<DaemonSessionEntry>> {
        cancellation
            .cancellable_scope(|_| async {
                loop {
                    let handle = self.session_handle(key).await;
                    let guard = Arc::clone(&handle).lock_owned().await;
                    if self
                        .sessions
                        .read()
                        .await
                        .get(key)
                        .is_some_and(|current| Arc::ptr_eq(&handle, current))
                    {
                        return Ok(guard);
                    }
                }
            })
            .await
    }

    async fn ensure_auth_for_operation(
        &self,
        auth_policy: DaemonAuthPolicy,
        cancellation: &CancellationScope,
    ) -> eyre::Result<()> {
        let status = self
            .runtime
            .auth
            .status(AuthSessionStore::now_unix_ms())
            .await;
        if status.logged_in {
            return Ok(());
        }
        let should_login = match auth_policy {
            DaemonAuthPolicy::ExistingOnly => false,
            DaemonAuthPolicy::LoginIfNeeded => true,
            DaemonAuthPolicy::AllowEnvAutoLogin => {
                !self.explicitly_logged_out.load(Ordering::SeqCst)
                    && self.config.values.credential.provider == CredentialProviderKind::Env
                    && env::var_os("SUBQ_API_KEY").is_some_and(|value| !value.is_empty())
            }
        };
        if should_login {
            self.explicitly_logged_out.store(false, Ordering::SeqCst);
            operations::auth_login_with_config(&self.config, &self.runtime.auth, cancellation)
                .await?;
        }
        Ok(())
    }

    fn target_session_id(target: &SessionTarget) -> SessionId {
        match target {
            SessionTarget::Named(id) => id.clone(),
            SessionTarget::AdHoc(roots) => SessionId::auto_from_roots(roots.as_slice()),
        }
    }

    async fn refresh_tracked_status(
        &self,
        entry: &mut DaemonSessionEntry,
        state_dir: Option<PathBuf>,
        id: SessionId,
    ) {
        let cache = self.cache_home.clone();
        let loaded = spawn_blocking(move || {
            let store = SessionStore::new(&cache, state_dir.as_deref())?;
            store.load(&id).map(|session| session.status())
        })
        .await;
        match loaded {
            Ok(Ok(status)) => entry.record_status(status),
            Ok(Err(_)) | Err(_) => entry.touch(),
        }
    }

    /// Build a live status snapshot for `daemon status` without leaking secrets or nonces.
    ///
    /// # Errors
    /// Propagates cancellation or auth status inspection errors.
    pub async fn status_report(
        &self,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonStatusReport> {
        let auth =
            operations::auth_status_with_config(&self.config, &self.runtime.auth, cancellation)
                .await?;
        let now = AuthSessionStore::now_unix_ms();
        let handles: Vec<Arc<Mutex<DaemonSessionEntry>>> = self
            .sessions
            .read()
            .await
            .values()
            .map(Arc::clone)
            .collect();
        let mut warm_sessions = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Ok(guard) = handle.try_lock() {
                warm_sessions.push(guard.summary());
            }
        }
        warm_sessions.sort_by(|left, right| left.session_id.cmp(&right.session_id));
        let endpoint = self.endpoint.read().await.clone();
        Ok(DaemonStatusReport {
            running: true,
            reachable: true,
            stale_discovery_cleaned: false,
            endpoint,
            pid: Some(std::process::id()),
            instance_id: Some(self.instance_id.clone()),
            protocol_version: Some(DAEMON_PROTOCOL_VERSION),
            started_at_unix_ms: Some(self.started_at_unix_ms),
            uptime_ms: Some(now.saturating_sub(self.started_at_unix_ms)),
            in_flight_requests: self.in_flight.load(Ordering::Relaxed),
            app_home: self.app_home.0.clone(),
            cache_dir: Some(self.cache_home.0.clone()),
            state_dir: self.default_state_dir.clone(),
            version: Some(BuildVersionInfo::current()),
            auth: Some(auth),
            warm_sessions,
            note: "Local teamy-zerogrep daemon is running.".into(),
        })
    }

    async fn run_session(
        &self,
        request: SessionRequest,
        state_dir: Option<PathBuf>,
        cancellation: &CancellationScope,
    ) -> eyre::Result<crate::operations::SessionReport> {
        let effective_dir = self.effective_state_dir(state_dir);
        let mut ids = match &request {
            SessionRequest::List => vec![],
            SessionRequest::Add(id, _, _, Some(dest))
            | SessionRequest::Remove(id, _, _, Some(dest)) => vec![id.clone(), dest.clone()],
            SessionRequest::Add(id, ..)
            | SessionRequest::Remove(id, ..)
            | SessionRequest::Create(id, _)
            | SessionRequest::Status(id)
            | SessionRequest::Compact(id)
            | SessionRequest::Delete(id) => vec![id.clone()],
        };
        ids.sort_unstable();
        ids.dedup();
        let mut guards = Vec::with_capacity(ids.len());
        for id in &ids {
            let key = SessionKey {
                state_dir: effective_dir.clone(),
                session_id: id.clone(),
            };
            guards.push((key.clone(), self.lock_session(&key, cancellation).await?));
        }

        let cache = self.cache_home.clone();
        let dir_for_store = effective_dir.clone();
        let scope = cancellation.clone();
        let report = spawn_blocking(move || {
            let store = SessionStore::new(&cache, dir_for_store.as_deref())?;
            operations::run_session(request, &store, &scope)
        })
        .await??;

        if let Some(status) = &report.status {
            for (key, guard) in &mut guards {
                if key.session_id == status.session_id {
                    guard.record_status(status.clone());
                }
            }
        }
        if let Some(deleted) = &report.deleted {
            let key = SessionKey {
                state_dir: effective_dir,
                session_id: deleted.clone(),
            };
            self.sessions.write().await.remove(&key);
        }
        drop(guards);
        Ok(report)
    }

    /// Execute one authenticated daemon operation using the shared runtime and session locks.
    ///
    /// # Errors
    /// Propagates authentication, validation, cancellation, session, and SubQ operation errors.
    #[expect(
        clippy::too_many_lines,
        reason = "Central dispatch table mapping each typed DaemonOperation variant to its single domain operation"
    )]
    pub async fn execute(
        &self,
        operation: DaemonOperation,
        auth_policy: DaemonAuthPolicy,
        logs: &mpsc::Sender<DaemonLogEvent>,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonReply> {
        let op_label = operation.label();
        let _ = logs
            .send(DaemonLogEvent::new(
                "debug",
                "teamy_zerogrep::daemon",
                format!("daemon executing {op_label}"),
            ))
            .await;

        match operation {
            DaemonOperation::Status => Ok(DaemonReply::Status(Box::new(
                self.status_report(cancellation).await?,
            ))),
            DaemonOperation::Stop => Err(eyre::eyre!(
                "daemon stop must be handled by the server control loop"
            )),
            DaemonOperation::AuthLogin => {
                self.explicitly_logged_out.store(false, Ordering::SeqCst);
                let report = operations::auth_login_with_config(
                    &self.config,
                    &self.runtime.auth,
                    cancellation,
                )
                .await?;
                Ok(DaemonReply::Auth(report))
            }
            DaemonOperation::AuthStatus => {
                let report = operations::auth_status_with_config(
                    &self.config,
                    &self.runtime.auth,
                    cancellation,
                )
                .await?;
                Ok(DaemonReply::Auth(report))
            }
            DaemonOperation::AuthLogout => {
                self.explicitly_logged_out.store(true, Ordering::SeqCst);
                let report = operations::auth_logout_with_config(
                    &self.config,
                    &self.runtime.auth,
                    cancellation,
                )
                .await?;
                Ok(DaemonReply::Auth(report))
            }
            DaemonOperation::Session { request, state_dir } => {
                let report = self.run_session(request, state_dir, cancellation).await?;
                Ok(DaemonReply::Session(report))
            }
            DaemonOperation::Warm(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let report = operations::warm(request, &self.runtime, cancellation).await?;
                guard.record_status(report.status.clone());
                Ok(DaemonReply::Warm(report))
            }
            DaemonOperation::Calibrate(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let report = operations::calibrate(request, &self.runtime, cancellation).await?;
                Ok(DaemonReply::Calibrate(report))
            }
            DaemonOperation::Locate(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let report = operations::locate(request, &self.runtime, cancellation).await?;
                Ok(DaemonReply::Locate(report))
            }
            DaemonOperation::Sweep(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let report = operations::sweep(request, &self.runtime, cancellation).await?;
                Ok(DaemonReply::Sweep(report))
            }
            DaemonOperation::Brief(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let state_dir = request.state_dir.clone();
                let report = operations::brief(request, &self.runtime, cancellation).await?;
                self.refresh_tracked_status(&mut guard, state_dir, key.session_id)
                    .await;
                Ok(DaemonReply::Brief(Box::new(report)))
            }
            DaemonOperation::Verify(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let report =
                    operations::verify_change(request, &self.runtime, cancellation).await?;
                Ok(DaemonReply::Brief(Box::new(report)))
            }
            DaemonOperation::Blast(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let state_dir = request.state_dir.clone();
                let report = operations::blast(request, &self.runtime, cancellation).await?;
                self.refresh_tracked_status(&mut guard, state_dir, key.session_id)
                    .await;
                Ok(DaemonReply::Brief(Box::new(report)))
            }
            DaemonOperation::Invariants(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let state_dir = request.state_dir.clone();
                let report = operations::invariants(request, &self.runtime, cancellation).await?;
                self.refresh_tracked_status(&mut guard, state_dir, key.session_id)
                    .await;
                Ok(DaemonReply::Brief(Box::new(report)))
            }
            DaemonOperation::Archaeology(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let state_dir = request.state_dir.clone();
                let report = operations::archaeology(request, &self.runtime, cancellation).await?;
                self.refresh_tracked_status(&mut guard, state_dir, key.session_id)
                    .await;
                Ok(DaemonReply::Brief(Box::new(report)))
            }
            DaemonOperation::Route(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let report = operations::route(request, &self.runtime, cancellation).await?;
                Ok(DaemonReply::Route(report))
            }
            DaemonOperation::Ask(mut request) => {
                self.ensure_auth_for_operation(auth_policy, cancellation)
                    .await?;
                request.state_dir = self.effective_state_dir(request.state_dir);
                let key = SessionKey {
                    state_dir: request.state_dir.clone(),
                    session_id: Self::target_session_id(&request.target),
                };
                let mut guard = self.lock_session(&key, cancellation).await?;
                let state_dir = request.state_dir.clone();
                let report = operations::ask(request, &self.runtime, cancellation).await?;
                self.refresh_tracked_status(&mut guard, state_dir, key.session_id)
                    .await;
                Ok(DaemonReply::Ask(Box::new(report)))
            }
        }
    }
}
