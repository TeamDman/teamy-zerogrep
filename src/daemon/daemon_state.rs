use super::DAEMON_PROTOCOL_VERSION;
use super::DaemonActiveQuery;
use super::DaemonActivityTracker;
use super::DaemonAuthPolicy;
use super::DaemonCompletedQuery;
use super::DaemonLogEvent;
use super::DaemonObservabilitySnapshot;
use super::DaemonOperation;
use super::DaemonReply;
use super::DaemonSessionOverview;
use super::DaemonSessionSummary;
use super::DaemonShowReport;
use super::DaemonStatusReport;
use super::DaemonUiHost;
use super::DaemonWorkspaceRootRef;
use super::DaemonWorkspaceSummary;
use crate::activity::ActivitySnapshot;
use crate::activity::ActivitySource;
use crate::activity::ActivityStore;
use crate::activity::MAX_RECENT_ACTIVITY_RECORDS;
use crate::activity::ObservedActiveRequest;
use crate::activity::ProcessLiveness;
use crate::activity::RequestActivityRecord;
use crate::activity::RequestPhase;
use crate::build_version_info::BuildVersionInfo;
use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::operations;
use crate::operations::SessionRequest;
use crate::packer::Calibration;
use crate::paths::ActivityHome;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::session::SessionStatus;
use crate::session::SessionStore;
use crate::subq::SubqRuntime;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::env;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::PoisonError;
use std::sync::RwLock as SyncRwLock;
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
    pub(crate) endpoint: SyncRwLock<Option<String>>,
    pub(crate) in_flight: AtomicUsize,
    pub(crate) activity: Arc<DaemonActivityTracker>,
    pub(crate) activity_store: Arc<ActivityStore>,
    ui_host: SyncRwLock<Option<Arc<dyn DaemonUiHost>>>,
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
        let activity_store = Arc::new(ActivityStore::new(ActivityHome::for_app_home(&app_home)));
        Ok(Self {
            config: config.clone(),
            app_home,
            cache_home,
            default_state_dir,
            runtime,
            instance_id,
            started_at_unix_ms: AuthSessionStore::now_unix_ms(),
            endpoint: SyncRwLock::new(None),
            in_flight: AtomicUsize::new(0),
            activity: Arc::new(DaemonActivityTracker::new()),
            activity_store,
            ui_host: SyncRwLock::new(None),
            explicitly_logged_out: AtomicBool::new(false),
            sessions: RwLock::default(),
        })
    }

    pub(crate) fn set_endpoint(&self, endpoint: String) {
        *self
            .endpoint
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(endpoint);
    }

    /// Current bound loopback TCP endpoint, if already bound.
    #[must_use]
    pub fn endpoint(&self) -> Option<String> {
        self.endpoint
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Access the live in-process activity tracker for active and recent daemon queries.
    #[must_use]
    pub fn activity(&self) -> &Arc<DaemonActivityTracker> {
        &self.activity
    }

    /// Access the cross-process disk-backed activity telemetry store.
    #[must_use]
    pub fn activity_store(&self) -> &Arc<ActivityStore> {
        &self.activity_store
    }

    /// Remove stale active telemetry records whose owning OS processes have exited.
    #[must_use]
    pub fn prune_stale_activity(&self) -> usize {
        self.activity_store.prune_stale_active()
    }

    /// Access the daemon's shared in-memory credential store.
    #[must_use]
    pub fn auth(&self) -> &Arc<AuthSessionStore> {
        &self.runtime.auth
    }

    /// Attach or replace the optional desktop UI / tray controller.
    pub fn set_ui_host(&self, host: Option<Arc<dyn DaemonUiHost>>) {
        *self.ui_host.write().unwrap_or_else(PoisonError::into_inner) = host;
    }

    /// Forward a `daemon show` request to the attached desktop UI host, if any.
    ///
    /// # Errors
    /// Propagates window launch errors from the attached host.
    pub fn show_window(&self, route: Option<String>) -> eyre::Result<DaemonShowReport> {
        let host = self
            .ui_host
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(host) = host {
            host.show_window(route)
        } else {
            Ok(DaemonShowReport {
                shown: false,
                launched_window: false,
                route,
                pid: Some(std::process::id()),
                endpoint: self.endpoint(),
                note: "Daemon is running without an attached desktop UI controller.".to_owned(),
            })
        }
    }

    /// Cooperatively cancel an active daemon query by its activity ID.
    #[must_use]
    pub fn cancel_active_query(&self, id: u64) -> bool {
        self.activity.cancel(id, "cancelled from daemon UI")
    }

    /// Build a point-in-time read-only observability snapshot without blocking on async locks.
    ///
    /// Suitable for calling from the UI background worker or unit tests.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "Assembles all four observability sections (daemon metadata, queries, sessions, workspaces) in one pass"
    )]
    pub fn observability_snapshot_sync(&self) -> DaemonObservabilitySnapshot {
        let now_ms = AuthSessionStore::now_unix_ms();
        let (active_queries, recent_queries) = self.activity.snapshot();
        let live_activity = merge_live_activity(
            self.activity_store.read_snapshot(),
            &active_queries,
            &recent_queries,
            now_ms,
        );

        let mut active_by_session: HashMap<SessionId, usize> = HashMap::new();
        for entry in &live_activity.active {
            if entry.liveness == ProcessLiveness::Alive
                && let Some(session_id) = &entry.record.session_id
            {
                *active_by_session.entry(session_id.clone()).or_insert(0) += 1;
            }
        }

        let mut memory_sessions: HashMap<SessionId, DaemonSessionSummary> = HashMap::new();
        if let Ok(map) = self.sessions.try_read() {
            for handle in map.values() {
                if let Ok(guard) = handle.try_lock() {
                    let summary = guard.summary();
                    memory_sessions.insert(summary.session_id.clone(), summary);
                }
            }
        }

        let mut sessions = Vec::new();
        let mut workspace_map: BTreeMap<PathBuf, DaemonWorkspaceSummary> = BTreeMap::new();
        if let Ok(store) = SessionStore::new(&self.cache_home, self.default_state_dir.as_deref())
            && let Ok(ids) = store.list()
        {
            for id in ids {
                let Ok(meta) = store.load_metadata(&id) else {
                    continue;
                };
                let memory = memory_sessions.remove(&id);
                let active_query_count = active_by_session.get(&id).copied().unwrap_or(0);
                let mut root_refs = Vec::with_capacity(meta.status.roots.as_slice().len());
                for root in meta.status.roots.as_slice() {
                    let path = root.path.as_path().to_path_buf();
                    let exists = path.exists();
                    root_refs.push(DaemonWorkspaceRootRef {
                        alias: root.alias.as_str().to_owned(),
                        role: root.role,
                        path: path.clone(),
                        exists_on_disk: exists,
                    });
                    let entry = workspace_map.entry(path.clone()).or_insert_with(|| {
                        DaemonWorkspaceSummary {
                            path,
                            aliases: Vec::new(),
                            session_ids: Vec::new(),
                            exists_on_disk: exists,
                            total_base_tokens: 0,
                        }
                    });
                    let alias = root.alias.as_str().to_owned();
                    if !entry.aliases.contains(&alias) {
                        entry.aliases.push(alias);
                    }
                    if !entry.session_ids.contains(&id) {
                        entry.session_ids.push(id.clone());
                        entry.total_base_tokens = entry
                            .total_base_tokens
                            .saturating_add(meta.status.base_tokens);
                    }
                }
                let last_used_unix_ms = memory
                    .as_ref()
                    .map(|m| m.last_used_unix_ms)
                    .or(meta.modified_unix_ms);
                sessions.push(DaemonSessionOverview {
                    session_id: id,
                    state_dir: self.default_state_dir.clone(),
                    roots: root_refs,
                    warmed: meta.status.warmed,
                    in_memory_warm: memory.as_ref().is_some_and(|m| m.warmed),
                    prompt_version_matches: meta.status.prompt_version_matches,
                    needs_compaction: meta.status.needs_compaction,
                    base_tokens: meta.status.base_tokens,
                    delta_tokens: meta.status.delta_tokens,
                    delta_count: meta.status.delta_count,
                    max_tokens: meta.max_tokens,
                    calls: meta.status.calls,
                    prompt_tokens: meta.stats.prompt_tokens,
                    cached_tokens: meta.stats.cached_tokens,
                    completion_tokens: meta.stats.completion_tokens,
                    cost_usd: meta.stats.cost_usd,
                    prefix_sha256: Some(meta.status.prefix_sha256.as_str().to_owned()),
                    prompt_cache_key: Some(meta.status.prompt_cache_key),
                    last_used_unix_ms,
                    active_query_count,
                });
            }
        }
        // Include any in-memory tracked sessions living under an overridden `--state-dir`.
        for (id, memory) in memory_sessions {
            let active_query_count = active_by_session.get(&id).copied().unwrap_or(0);
            sessions.push(DaemonSessionOverview {
                session_id: id,
                state_dir: memory.state_dir,
                roots: Vec::new(),
                warmed: memory.warmed,
                in_memory_warm: memory.warmed,
                prompt_version_matches: true,
                needs_compaction: false,
                base_tokens: 0,
                delta_tokens: 0,
                delta_count: memory.delta_count,
                max_tokens: u64::from(self.runtime.max_context_tokens.get()),
                calls: memory.calls,
                prompt_tokens: 0,
                cached_tokens: 0,
                completion_tokens: 0,
                cost_usd: 0.0,
                prefix_sha256: memory.prefix_sha256,
                prompt_cache_key: memory.prompt_cache_key,
                last_used_unix_ms: Some(memory.last_used_unix_ms),
                active_query_count,
            });
        }
        sessions.sort_by(|left, right| {
            right
                .last_used_unix_ms
                .cmp(&left.last_used_unix_ms)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });

        let workspaces = workspace_map.into_values().collect();
        let calibration = Calibration::load(&self.cache_home).unwrap_or_default();
        let (window_visible, tray_active) = self
            .ui_host
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or((false, false), |host| {
                (host.window_visible(), host.tray_active())
            });
        let logged_in = self.runtime.auth.try_logged_in(now_ms).unwrap_or(false);

        DaemonObservabilitySnapshot {
            instance_id: self.instance_id.clone(),
            pid: std::process::id(),
            endpoint: self.endpoint(),
            started_at_unix_ms: self.started_at_unix_ms,
            uptime_ms: now_ms.saturating_sub(self.started_at_unix_ms),
            captured_at_unix_ms: now_ms,
            app_home: self.app_home.0.clone(),
            cache_dir: self.cache_home.0.clone(),
            default_state_dir: self.default_state_dir.clone(),
            version: BuildVersionInfo::current(),
            logged_in,
            credential_provider: self.config.values.credential.provider,
            savant_model: self.config.values.savant_model.clone(),
            snap_model: self.config.values.snap_model.clone(),
            max_context_tokens: u64::from(self.runtime.max_context_tokens.get()),
            max_input_tpm: self.config.values.max_input_tpm,
            first_token_timeout_secs: self.runtime.first_token_timeout_secs,
            calibration_multiplier: calibration.multiplier,
            calibration_source: calibration.source,
            window_visible,
            tray_active,
            active_queries,
            recent_queries,
            live_activity,
            sessions,
            workspaces,
        }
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
        let endpoint = self.endpoint();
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
            DaemonOperation::Snapshot => {
                let logged_in = self
                    .runtime
                    .auth
                    .status(AuthSessionStore::now_unix_ms())
                    .await
                    .logged_in;
                let mut snapshot = self.observability_snapshot_sync();
                snapshot.logged_in = logged_in;
                Ok(DaemonReply::Snapshot(Box::new(snapshot)))
            }
            DaemonOperation::ShowWindow { route } => {
                Ok(DaemonReply::Show(self.show_window(route)?))
            }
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

fn merge_live_activity(
    mut disk: ActivitySnapshot,
    active_queries: &[DaemonActiveQuery],
    recent_queries: &[DaemonCompletedQuery],
    now_ms: u64,
) -> ActivitySnapshot {
    let current_pid = std::process::id();

    for query in active_queries {
        merge_daemon_active(&mut disk.active, query, current_pid, now_ms);
    }
    for query in recent_queries {
        merge_daemon_completed(&mut disk.recent, query, current_pid);
    }

    disk.captured_at_unix_ms = now_ms;
    disk.active.sort_by(|left, right| {
        left.liveness
            .is_stale()
            .cmp(&right.liveness.is_stale())
            .then_with(|| {
                right
                    .record
                    .started_at_unix_ms
                    .cmp(&left.record.started_at_unix_ms)
            })
            .then_with(|| left.record.request_id.cmp(&right.record.request_id))
    });
    disk.recent.sort_by(|left, right| {
        right
            .recency_unix_ms()
            .cmp(&left.recency_unix_ms())
            .then_with(|| right.started_at_unix_ms.cmp(&left.started_at_unix_ms))
            .then_with(|| right.request_id.cmp(&left.request_id))
    });
    disk.recent.truncate(MAX_RECENT_ACTIVITY_RECORDS);
    disk
}

fn merge_daemon_active(
    active: &mut Vec<ObservedActiveRequest>,
    query: &DaemonActiveQuery,
    current_pid: u32,
    now_ms: u64,
) {
    let matched = active.iter_mut().find(|entry| {
        query
            .request_id
            .as_deref()
            .is_some_and(|id| entry.record.request_id == id)
            || (entry.record.daemon_query_id == Some(query.id) && entry.record.pid == current_pid)
    });
    if let Some(entry) = matched {
        entry.cancellable_in_daemon = true;
        entry.liveness = ProcessLiveness::Alive;
        entry.record.daemon_query_id = Some(query.id);
        entry.record.cancelling = query.cancelling;
        entry.record.elapsed_ms = entry.record.elapsed_ms.max(query.elapsed_ms);
        entry.live_elapsed_ms = entry.live_elapsed_ms.max(query.elapsed_ms);
        entry.record.chunks_received = entry.record.chunks_received.max(query.chunks_received);
        entry.record.bytes_received = entry.record.bytes_received.max(query.bytes_received);
        entry.record.reasoning_chars = entry.record.reasoning_chars.max(query.reasoning_chars);
        entry.record.content_chars = entry.record.content_chars.max(query.content_chars);
        if query.ttft_ms.is_some() {
            entry.record.ttft_ms = query.ttft_ms;
        }
        if query.stall_remaining_ms.is_some() {
            entry.record.stall_remaining_ms = query.stall_remaining_ms;
        }
        if let Some(sse_ms) = query.last_sse_activity_unix_ms {
            let latest = entry
                .record
                .last_sse_activity_unix_ms
                .map_or(sse_ms, |prev| prev.max(sse_ms));
            entry.record.last_sse_activity_unix_ms = Some(latest);
            entry.last_sse_age_ms = Some(now_ms.saturating_sub(latest));
        }
        let latest_hb = entry
            .record
            .last_heartbeat_unix_ms
            .max(query.last_progress_unix_ms);
        entry.record.last_heartbeat_unix_ms = latest_hb;
        entry.heartbeat_age_ms = now_ms.saturating_sub(latest_hb);
    } else {
        let mut record = RequestActivityRecord::new_active(
            query
                .request_id
                .clone()
                .unwrap_or_else(|| format!("daemon-{}", query.id)),
            ActivitySource::Daemon,
            query.operation.clone(),
            query.session_id.clone(),
            query.target_summary.clone(),
            query.started_at_unix_ms,
        );
        record.daemon_query_id = Some(query.id);
        record.pid = current_pid;
        record.route.clone_from(&query.route);
        record.model.clone_from(&query.model);
        record.endpoint.clone_from(&query.endpoint);
        record.phase = RequestPhase::from_subq_phase(&query.phase);
        record.phase_detail.clone_from(&query.phase_detail);
        record.attempt = query.attempt;
        record.elapsed_ms = query.elapsed_ms;
        record.last_heartbeat_unix_ms = query.last_progress_unix_ms;
        record.last_sse_activity_unix_ms = query.last_sse_activity_unix_ms;
        record.est_input_tokens = query.est_input_tokens;
        record.chunks_received = query.chunks_received;
        record.bytes_received = query.bytes_received;
        record.reasoning_chars = query.reasoning_chars;
        record.content_chars = query.content_chars;
        record.ttft_ms = query.ttft_ms;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped nonnegative stall deadline seconds converted to milliseconds"
        )]
        if let Some(deadline_s) = query.stall_deadline_s
            && deadline_s > 0.0
        {
            let ms = (deadline_s.max(0.0) * 1000.0).round() as u64;
            record.stall_deadline_ms = Some(ms);
            if record.ttft_ms.is_none() {
                record.first_token_timeout_ms = Some(ms);
            }
        }
        record.stall_remaining_ms = query.stall_remaining_ms;
        record.cancelling = query.cancelling;

        let mut observed = ObservedActiveRequest::observe(record, now_ms, |_, _| true);
        observed.cancellable_in_daemon = true;
        active.push(observed);
    }
}

fn merge_daemon_completed(
    recent: &mut Vec<RequestActivityRecord>,
    query: &DaemonCompletedQuery,
    current_pid: u32,
) {
    let already_present = recent.iter().any(|record| {
        query
            .request_id
            .as_deref()
            .is_some_and(|id| record.request_id == id)
            || (record.daemon_query_id == Some(query.id)
                && record.started_at_unix_ms == query.started_at_unix_ms)
    });
    if already_present {
        return;
    }
    let mut record = RequestActivityRecord::new_active(
        query
            .request_id
            .clone()
            .unwrap_or_else(|| format!("daemon-{}", query.id)),
        ActivitySource::Daemon,
        query.operation.clone(),
        query.session_id.clone(),
        query.target_summary.clone(),
        query.started_at_unix_ms,
    );
    record.daemon_query_id = Some(query.id);
    record.pid = current_pid;
    record.route.clone_from(&query.route);
    record.model.clone_from(&query.model);
    record.phase = if query.succeeded {
        RequestPhase::Completed
    } else if query.timed_out {
        RequestPhase::TimedOut
    } else if query.cancelled {
        RequestPhase::Cancelled
    } else {
        RequestPhase::Failed
    };
    record.finished_at_unix_ms = Some(query.finished_at_unix_ms);
    record.last_heartbeat_unix_ms = query.finished_at_unix_ms;
    record.elapsed_ms = query.duration_ms;
    record.repo_tokens_read = query.prompt_tokens;
    record.cached_tokens = query.cached_tokens;
    record.completion_tokens = query.completion_tokens;
    record.compressed_output_tokens = query.compressed_output_tokens;
    record.cost_usd = query.cost_usd;
    record.error_reason.clone_from(&query.diagnostic);
    record.recompute_ratios();
    recent.push(record);
}
