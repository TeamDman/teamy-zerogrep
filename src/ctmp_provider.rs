//! CTMP v3 manifest export, tool provider, and chat model backend over Vox RPC.

use crate::activity::ActivitySnapshot;
use crate::activity::ActivitySource;
use crate::activity::ActivityStore;
use crate::activity::RequestActivityHandle;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::cli::Cli;
use crate::cli::activity::ActivityArgs;
use crate::cli::analysis_args;
use crate::cli::archaeology::ArchaeologyArgs;
use crate::cli::ask::AskArgs;
use crate::cli::auth::login::AuthLoginArgs;
use crate::cli::auth::logout::AuthLogoutArgs;
use crate::cli::auth::status::AuthStatusArgs;
use crate::cli::blast::BlastArgs;
use crate::cli::brief::BriefArgs;
use crate::cli::cache::clean::CacheCleanArgs;
use crate::cli::cache::show::CacheShowArgs;
use crate::cli::cache::show::CacheShowReport;
use crate::cli::calibrate::CalibrateArgs;
use crate::cli::config::show::ConfigShowArgs;
use crate::cli::config::validate::ConfigValidateArgs;
use crate::cli::daemon::status::DaemonStatusArgs;
use crate::cli::daemon::stop::DaemonStopArgs;
use crate::cli::doctor::DoctorArgs;
use crate::cli::home::show::HomeShowArgs;
use crate::cli::home::show::HomeShowReport;
use crate::cli::invariants::InvariantsArgs;
use crate::cli::locate::LocateArgs;
use crate::cli::pack::PackArgs;
use crate::cli::roots;
use crate::cli::route::RouteArgs;
use crate::cli::session::compact::SessionCompactArgs;
use crate::cli::session::create::SessionCreateArgs;
use crate::cli::session::delete::SessionDeleteArgs;
use crate::cli::session::list::SessionListArgs;
use crate::cli::session::root::add::SessionRootAddArgs;
use crate::cli::session::root::remove::SessionRootRemoveArgs;
use crate::cli::session::status::SessionStatusArgs;
use crate::cli::sweep::SweepArgs;
use crate::cli::verify::VerifyArgs;
use crate::cli::warm::WarmArgs;
use crate::config::AppConfig;
use crate::config::ConfigShowReport;
use crate::config::ConfigValidateReport;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::daemon::DaemonClient;
use crate::daemon::DaemonStatusReport;
use crate::daemon::DaemonStopReport;
use crate::domain::NamedRoot;
use crate::domain::ReasoningEffort;
use crate::domain::RootAlias;
use crate::domain::SessionId;
use crate::domain::TokenBudget;
use crate::operations::ArchaeologyRequest;
use crate::operations::AskReport;
use crate::operations::AskRequest;
use crate::operations::AuthLoginRequest;
use crate::operations::AuthLogoutRequest;
use crate::operations::AuthStatusRequest;
use crate::operations::BlastRequest;
use crate::operations::BriefRequest;
use crate::operations::CalibrateReport;
use crate::operations::CalibrateRequest;
use crate::operations::CallUsage;
use crate::operations::ConfigShowRequest;
use crate::operations::ConfigValidateRequest;
use crate::operations::DoctorReport;
use crate::operations::DoctorRequest;
use crate::operations::InvariantsRequest;
use crate::operations::LocateReport;
use crate::operations::LocateRequest;
use crate::operations::OmniscientBrief;
use crate::operations::PackReport;
use crate::operations::PackRequest;
use crate::operations::RouteReport;
use crate::operations::RouteRequest;
use crate::operations::SessionReport;
use crate::operations::SessionRequest;
use crate::operations::SweepReport;
use crate::operations::SweepRequest;
use crate::operations::VerifiedFinding;
use crate::operations::VerifyRequest;
use crate::operations::WarmReport;
use crate::operations::WarmRequest;
use crate::operations::archaeology;
use crate::operations::ask;
use crate::operations::auth_login;
use crate::operations::auth_login_with_config;
use crate::operations::auth_logout;
use crate::operations::auth_status;
use crate::operations::blast;
use crate::operations::brief;
use crate::operations::calibrate;
use crate::operations::config_show;
use crate::operations::config_validate;
use crate::operations::doctor;
use crate::operations::invariants;
use crate::operations::locate;
use crate::operations::route;
use crate::operations::run_pack;
use crate::operations::run_session;
use crate::operations::sweep;
use crate::operations::verify_change;
use crate::operations::warm;
use crate::paths::ActivityHome;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::paths::CleanResult;
use crate::paths::clean_cache;
use crate::session::SessionStore;
use crate::subq::SNAP_MAX_CONTEXT_TOKENS;
use crate::subq::SubqRuntime;
use crate::subq::with_subq_progress_observer;
use crate::verify::Adjudication;
use crate::verify::GroundingStats;
use crate::verify::LocalMatch;
use crate::verify::RouteInfo;
use crate::verify::VerifiedCitation;
use cloud_terrastodon_ctmp::Command as CtmpCommand;
use cloud_terrastodon_ctmp::Contract;
use cloud_terrastodon_ctmp::CtmpCallRequest;
use cloud_terrastodon_ctmp::CtmpControlMessage;
use cloud_terrastodon_ctmp::CtmpStreamEvent;
use cloud_terrastodon_ctmp::Manifest;
use cloud_terrastodon_ctmp::ModDescriptor;
use cloud_terrastodon_ctmp::ModelBackendChatFrame;
use cloud_terrastodon_ctmp::ModelBackendChatRequest;
use cloud_terrastodon_ctmp::ModelBackendInfo;
use cloud_terrastodon_ctmp::ModelBackendListResponse;
use cloud_terrastodon_ctmp::Output;
use cloud_terrastodon_ctmp::PROTOCOL;
use cloud_terrastodon_ctmp::TypeGraph;
use cloud_terrastodon_ctmp_vox::CtmpService;
use cloud_terrastodon_ctmp_vox::CtmpServiceDispatcher;
use cloud_terrastodon_ctmp_vox::Rx;
use cloud_terrastodon_ctmp_vox::StreamLink;
use cloud_terrastodon_ctmp_vox::Tx;
use cloud_terrastodon_ctmp_vox::acceptor_on;
use cloud_terrastodon_ctmp_vox::dispatch;
use cloud_terrastodon_registry::Effect;
use eyre::Result;
use eyre::eyre;
use facet::Facet;
use facet::Shape;
use facet_value::Value;
use std::collections::BTreeMap;
use std::env;
use std::future::ready;
use std::io::Write;
use std::io::stderr;
use std::io::stdout;
use std::path::Path;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use tokio::runtime::Builder;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;
use tokio::task::spawn_blocking;

const PROVIDER_ID: &str = "teamy-zerogrep";
const SAVANT_CONTEXT_WINDOW_TOKENS: u64 = TokenBudget::MAX as u64;
const MAX_RECEIVE_FRAME_BYTES: u32 = 16 * 1024 * 1024;

#[derive(Debug, Facet)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
struct EmptyArgs {}

/// Opaque JSON wrapper named `ArbitraryJson` so CTMP `TypeGraph` exports it as `Thing::Opaque`.
#[derive(Debug, Clone, Facet)]
#[facet(transparent)]
struct ArbitraryJson(Value);

/// CTMP wire mirror of [`OmniscientBrief`] using [`ArbitraryJson`] for heterogeneous cache metadata.
#[derive(Debug, Clone, Default, Facet)]
struct CtmpOmniscientBrief {
    primitive: String,
    task: String,
    abstained: bool,
    abstain_reason: String,
    summary: String,
    risk_level: Option<String>,
    verdict: Option<String>,
    findings: Vec<VerifiedFinding>,
    plan_steps: Vec<String>,
    related_tests: Vec<String>,
    quarantined: Vec<VerifiedCitation>,
    grounding: GroundingStats,
    adjudication: Adjudication,
    route: Option<RouteInfo>,
    usage: CallUsage,
    cache: BTreeMap<String, ArbitraryJson>,
    local_matches: Vec<LocalMatch>,
}

impl From<OmniscientBrief> for CtmpOmniscientBrief {
    fn from(brief: OmniscientBrief) -> Self {
        Self {
            primitive: brief.primitive,
            task: brief.task,
            abstained: brief.abstained,
            abstain_reason: brief.abstain_reason,
            summary: brief.summary,
            risk_level: brief.risk_level,
            verdict: brief.verdict,
            findings: brief.findings,
            plan_steps: brief.plan_steps,
            related_tests: brief.related_tests,
            quarantined: brief.quarantined,
            grounding: brief.grounding,
            adjudication: brief.adjudication,
            route: brief.route,
            usage: brief.usage,
            cache: brief
                .cache
                .into_iter()
                .map(|(key, value)| (key, ArbitraryJson(value)))
                .collect(),
            local_matches: brief.local_matches,
        }
    }
}

/// CTMP wire mirror of [`AskReport`] using [`CtmpOmniscientBrief`].
#[derive(Debug, Clone, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
#[expect(
    dead_code,
    reason = "enum variant fields are serialized through Facet reflection for CTMP responses"
)]
enum CtmpAskReport {
    Brief(Box<CtmpOmniscientBrief>),
    Locate {
        task: String,
        route: RouteInfo,
        result: Box<LocateReport>,
    },
    Sweep {
        task: String,
        route: RouteInfo,
        result: Box<SweepReport>,
    },
}

impl From<AskReport> for CtmpAskReport {
    fn from(report: AskReport) -> Self {
        match report {
            AskReport::Brief(brief) => Self::Brief(Box::new((*brief).into())),
            AskReport::Locate {
                task,
                route,
                result,
            } => Self::Locate {
                task,
                route,
                result,
            },
            AskReport::Sweep {
                task,
                route,
                result,
            } => Self::Sweep {
                task,
                route,
                result,
            },
        }
    }
}

fn find_command_mut<'a>(root: &'a mut CtmpCommand, path: &[&str]) -> Result<&'a mut CtmpCommand> {
    let mut node = root;
    for part in path {
        node = node
            .children
            .iter_mut()
            .find(|child| child.name == *part)
            .ok_or_else(|| {
                eyre!(
                    "CTMP command `{}` missing from CLI catalogue",
                    path.join(" ")
                )
            })?;
    }
    Ok(node)
}

fn attach_value_contract(
    root: &mut CtmpCommand,
    types: &mut TypeGraph,
    path: &[&str],
    output_shape: &'static Shape,
    effects: &[Effect],
) -> Result<()> {
    let command = find_command_mut(root, path)?;
    let output_id = types.export(output_shape)?;
    let contract = command
        .contract
        .as_mut()
        .ok_or_else(|| eyre!("CTMP command `{}` has no leaf contract", path.join(" ")))?;
    contract.output = Output::Value(output_id);
    contract.effects = effects.to_vec();
    Ok(())
}

fn mark_sensitive_arguments(command: &mut CtmpCommand) {
    for arg in &mut command.arguments {
        if matches!(
            arg.name.as_str(),
            "broker-account"
                | "broker-secret-ref"
                | "api-key"
                | "access-token"
                | "token"
                | "secret"
                | "password"
        ) {
            arg.sensitive = true;
        }
    }
    for child in &mut command.children {
        mark_sensitive_arguments(child);
    }
}

fn build_model_backend_group(types: &mut TypeGraph) -> Result<CtmpCommand> {
    let empty_input = types.export(EmptyArgs::SHAPE)?;
    let list_output = types.export(ModelBackendListResponse::SHAPE)?;
    let chat_input = types.export(ModelBackendChatRequest::SHAPE)?;
    let chat_output = types.export(ModelBackendChatFrame::SHAPE)?;

    let mut models = CtmpCommand::new("models", &[]);
    models.description = Some("List configured SubQ models for CTMP chat.".into());
    models.contract = Some(Contract {
        input: empty_input,
        output: Output::Value(list_output),
        effects: vec![Effect::Read],
    });

    let mut chat = CtmpCommand::new("chat", &[]);
    chat.description = Some("Run one streaming SubQ chat turn over CTMP.".into());
    chat.contract = Some(Contract {
        input: chat_input,
        output: Output::Stream(chat_output),
        effects: vec![Effect::Read],
    });

    let mut llm = CtmpCommand::new("llm", &[]);
    llm.description = Some("SubQ chat model backend for CTMP hosts.".into());
    llm.children = vec![models, chat];
    Ok(llm)
}

fn registration() -> Result<Manifest> {
    let config = figue::builder::<Cli>()?.build();
    let mut types = TypeGraph::new(PROVIDER_ID);
    types.bind_model_backend()?;

    let mut root = CtmpCommand::new(PROVIDER_ID, &["zerogrep"]);
    root.reflect::<Cli>(&config.schema, &mut types)?;
    mark_sensitive_arguments(&mut root);

    let session_status = find_command_mut(&mut root, &["session", "status"])?;
    if !session_status.aliases.iter().any(|alias| alias == "show") {
        session_status.aliases.push("show".into());
    }

    let read_contracts: &[(&[&str], &'static Shape)] = &[
        (&["activity"], ActivitySnapshot::SHAPE),
        (&["doctor"], DoctorReport::SHAPE),
        (&["home", "show"], HomeShowReport::SHAPE),
        (&["cache", "show"], CacheShowReport::SHAPE),
        (&["config", "show"], ConfigShowReport::SHAPE),
        (&["config", "validate"], ConfigValidateReport::SHAPE),
        (&["daemon", "status"], DaemonStatusReport::SHAPE),
        (&["auth", "status"], AuthStatusReport::SHAPE),
        (&["session", "list"], SessionReport::SHAPE),
        (&["session", "status"], SessionReport::SHAPE),
        (&["pack"], PackReport::SHAPE),
        (&["route"], RouteReport::SHAPE),
        (&["locate"], LocateReport::SHAPE),
        (&["sweep"], SweepReport::SHAPE),
        (&["brief"], CtmpOmniscientBrief::SHAPE),
        (&["verify"], CtmpOmniscientBrief::SHAPE),
        (&["blast"], CtmpOmniscientBrief::SHAPE),
        (&["invariants"], CtmpOmniscientBrief::SHAPE),
        (&["archaeology"], CtmpOmniscientBrief::SHAPE),
        (&["ask"], CtmpAskReport::SHAPE),
    ];
    for &(path, shape) in read_contracts {
        attach_value_contract(&mut root, &mut types, path, shape, &[Effect::Read])?;
    }

    let write_contracts: &[(&[&str], &'static Shape)] = &[
        (&["auth", "login"], AuthStatusReport::SHAPE),
        (&["auth", "logout"], AuthStatusReport::SHAPE),
        (&["daemon", "stop"], DaemonStopReport::SHAPE),
        (&["session", "create"], SessionReport::SHAPE),
        (&["session", "root", "add"], SessionReport::SHAPE),
        (&["session", "root", "remove"], SessionReport::SHAPE),
        (&["session", "compact"], SessionReport::SHAPE),
        (&["session", "delete"], SessionReport::SHAPE),
        (&["warm"], WarmReport::SHAPE),
        (&["calibrate"], CalibrateReport::SHAPE),
        (&["cache", "clean"], CleanResult::SHAPE),
    ];
    for &(path, shape) in write_contracts {
        attach_value_contract(&mut root, &mut types, path, shape, &[Effect::Write])?;
    }

    root.children.push(build_model_backend_group(&mut types)?);

    let descriptor = ModDescriptor {
        id: PROVIDER_ID.into(),
        commands: vec![root],
        things: types.finish(),
    };
    Ok(Manifest {
        protocol: PROTOCOL,
        provider: env!("CARGO_PKG_NAME").into(),
        version: env!("CARGO_PKG_VERSION").into(),
        mods: vec![descriptor],
        dependencies: BTreeMap::new(),
    })
}

fn list_models_for_config(config: &AppConfig) -> ModelBackendListResponse {
    let savant_id = config.values.savant_model.clone();
    let savant_display = savant_id.strip_prefix("subq-savant-").map_or_else(
        || format!("SubQ Savant ({savant_id})"),
        |version| format!("SubQ Savant {version}"),
    );
    let configured_context = u64::from(config.values.max_context_tokens);
    let mut models = vec![ModelBackendInfo {
        id: savant_id.clone(),
        display_name: Some(savant_display),
        provider_label: "ZeroGrep".into(),
        context_window_tokens: Some(SAVANT_CONTEXT_WINDOW_TOKENS.max(configured_context)),
        loaded_context_tokens: Some(configured_context),
        supports_tools: true,
        supports_thinking: true,
        supports_vision: false,
        family: Some("subq-savant".into()),
        parameter_size: None,
    }];

    let snap_id = config.values.snap_model.clone();
    if snap_id != savant_id {
        let snap_display = snap_id.strip_prefix("subq-snap-").map_or_else(
            || format!("SubQ Snap ({snap_id})"),
            |version| format!("SubQ Snap {version}"),
        );
        let snap_context = SNAP_MAX_CONTEXT_TOKENS as u64;
        models.push(ModelBackendInfo {
            id: snap_id,
            display_name: Some(snap_display),
            provider_label: "ZeroGrep".into(),
            context_window_tokens: Some(snap_context),
            loaded_context_tokens: Some(snap_context),
            supports_tools: false,
            supports_thinking: false,
            supports_vision: false,
            family: Some("subq-snap".into()),
            parameter_size: None,
        });
    }

    ModelBackendListResponse { models }
}

#[derive(Clone)]
struct Provider {
    manifest: Arc<Manifest>,
    description: String,
    auth: Arc<AuthSessionStore>,
}

struct CancelOnDrop(Option<CancellationToken>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(token) = self.0.take() {
            token.request_cancel("CTMP invocation dropped");
        }
    }
}

fn watch_controls(mut controls: Receiver<CtmpControlMessage>, token: CancellationToken) {
    tokio::spawn(async move {
        while let Some(control) = controls.recv().await {
            if matches!(control, CtmpControlMessage::Cancel { .. }) {
                token.request_cancel("CTMP operation cancelled by caller");
                return;
            }
        }
        token.request_cancel("CTMP control channel closed");
    });
}

async fn emit_value<T: Facet<'static>>(events: &Sender<CtmpStreamEvent>, value: &T) -> Result<()> {
    events
        .send(CtmpStreamEvent::Item(Ok(facet_json::to_string(value)?)))
        .await?;
    Ok(())
}

async fn load_config_and_cache() -> Result<(AppHome, CacheHome, AppConfig)> {
    spawn_blocking(|| {
        let home = AppHome::resolve()?;
        let cache = CacheHome::resolve()?;
        let config = AppConfig::load(&home)?;
        Ok((home, cache, config))
    })
    .await?
}

async fn build_runtime(
    auth: &Arc<AuthSessionStore>,
    login: bool,
    auto_login_if_logged_out: bool,
    scope: &CancellationScope,
) -> Result<(AppConfig, SubqRuntime)> {
    scope.bail_if_cancelled()?;
    let (_home, cache, config) = load_config_and_cache().await?;
    let logged_in = auth.status(AuthSessionStore::now_unix_ms()).await.logged_in;
    if !logged_in {
        let use_env = config.values.credential.provider == CredentialProviderKind::Env
            && env::var_os("SUBQ_API_KEY").is_some_and(|value| !value.is_empty());
        if auto_login_if_logged_out || login || use_env {
            auth_login_with_config(&config, auth, scope).await?;
        }
    }
    let shared_auth = Arc::clone(auth);
    let runtime_config = config.clone();
    let runtime =
        spawn_blocking(move || SubqRuntime::from_config(&runtime_config, &cache, shared_auth))
            .await??;
    Ok((config, runtime))
}

async fn invoke_chat(
    arguments_json: &str,
    auth: &Arc<AuthSessionStore>,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    let request: ModelBackendChatRequest = facet_json::from_str(arguments_json)?;
    let (config, runtime) = build_runtime(auth, false, true, scope).await?;
    let max_context_tokens = if request.model == config.values.snap_model {
        SNAP_MAX_CONTEXT_TOKENS as u64
    } else {
        SAVANT_CONTEXT_WINDOW_TOKENS.max(u64::from(config.values.max_context_tokens))
    };
    let default_loaded = if request.model == config.values.snap_model {
        SNAP_MAX_CONTEXT_TOKENS as u64
    } else {
        u64::from(config.values.max_context_tokens)
    };
    let loaded_context_tokens = request.context_tokens.or(Some(default_loaded));
    runtime
        .savant
        .chat_stream(
            &request,
            max_context_tokens,
            loaded_context_tokens,
            scope,
            |frame| async move { emit_value(events, &frame).await },
        )
        .await?;
    Ok(())
}

async fn invoke_session_command(
    path: &[&str],
    json: &str,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    let (request, state_dir) = match path {
        ["session", "list"] => {
            let args: SessionListArgs = facet_json::from_str(json)?;
            (SessionRequest::List, args.state_dir)
        }
        ["session", "status"] => {
            let args: SessionStatusArgs = facet_json::from_str(json)?;
            (
                SessionRequest::Status(SessionId::new(args.id)?),
                args.state_dir,
            )
        }
        ["session", "create"] => {
            let args: SessionCreateArgs = facet_json::from_str(json)?;
            let id = SessionId::new(args.id)?;
            let state_dir = args.state_dir;
            let cfg = spawn_blocking(move || {
                roots::config(
                    args.root,
                    args.dep_root,
                    args.max_tokens,
                    args.no_git_history,
                )
            })
            .await??;
            (SessionRequest::Create(id, cfg), state_dir)
        }
        ["session", "root", "add"] => {
            let args: SessionRootAddArgs = facet_json::from_str(json)?;
            let id = SessionId::new(args.id)?;
            let promote = args.promote_to.map(SessionId::new).transpose()?;
            let role = args.role.unwrap_or_default();
            let spec = args.root;
            let named = spawn_blocking(move || NamedRoot::parse_cli_spec(&spec, role)).await??;
            (
                SessionRequest::Add(id, named, args.repack, promote),
                args.state_dir,
            )
        }
        ["session", "root", "remove"] => {
            let args: SessionRootRemoveArgs = facet_json::from_str(json)?;
            (
                SessionRequest::Remove(
                    SessionId::new(args.id)?,
                    RootAlias::new(args.alias)?,
                    args.repack,
                    args.promote_to.map(SessionId::new).transpose()?,
                ),
                args.state_dir,
            )
        }
        ["session", "compact"] => {
            let args: SessionCompactArgs = facet_json::from_str(json)?;
            (
                SessionRequest::Compact(SessionId::new(args.id)?),
                args.state_dir,
            )
        }
        ["session", "delete"] => {
            let args: SessionDeleteArgs = facet_json::from_str(json)?;
            (
                SessionRequest::Delete(SessionId::new(args.id)?),
                args.state_dir,
            )
        }
        _ => return Err(eyre!("unsupported session operation")),
    };
    let scope_clone = scope.clone();
    let report = spawn_blocking(move || {
        let cache = CacheHome::resolve()?;
        let store = SessionStore::new(&cache, state_dir.as_deref().map(Path::new))?;
        run_session(request, &store, &scope_clone)
    })
    .await??;
    emit_value(events, &report).await
}

async fn invoke_auth_command(
    path: &[&str],
    json: &str,
    auth: &Arc<AuthSessionStore>,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    let home = spawn_blocking(AppHome::resolve).await??;
    let report = match path {
        ["auth", "status"] => {
            let _args: AuthStatusArgs = facet_json::from_str(json)?;
            auth_status(AuthStatusRequest, &home, auth, scope).await?
        }
        ["auth", "login"] => {
            let _args: AuthLoginArgs = facet_json::from_str(json)?;
            auth_login(AuthLoginRequest, &home, auth, scope).await?
        }
        ["auth", "logout"] => {
            let _args: AuthLogoutArgs = facet_json::from_str(json)?;
            auth_logout(AuthLogoutRequest, &home, auth, scope).await?
        }
        _ => return Err(eyre!("unsupported auth operation for this CTMP provider")),
    };
    emit_value(events, &report).await
}

async fn invoke_daemon_command(
    path: &[&str],
    json: &str,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    let home = spawn_blocking(AppHome::resolve).await??;
    match path {
        ["daemon", "status"] => {
            let _args: DaemonStatusArgs = facet_json::from_str(json)?;
            let report = DaemonClient::status(&home, scope).await?;
            emit_value(events, &report).await
        }
        ["daemon", "stop"] => {
            let _args: DaemonStopArgs = facet_json::from_str(json)?;
            let report = DaemonClient::stop(&home, scope).await?;
            emit_value(events, &report).await
        }
        _ => Err(eyre!("unsupported daemon operation for this CTMP provider")),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Central dispatch table for local read-only CTMP commands"
)]
async fn invoke_local_command(
    path: &[&str],
    json: &str,
    auth: &Arc<AuthSessionStore>,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    match path {
        ["activity"] => {
            let args: ActivityArgs = facet_json::from_str(json)?;
            let snapshot = spawn_blocking(move || -> Result<ActivitySnapshot> {
                let home = AppHome::resolve()?;
                let store = ActivityStore::new(ActivityHome::for_app_home(&home));
                if args.prune_stale {
                    let _ = store.prune_stale_active();
                }
                Ok(store.read_snapshot())
            })
            .await??;
            emit_value(events, &snapshot).await
        }
        ["llm", "models"] => {
            let _args: EmptyArgs = facet_json::from_str(json)?;
            let (_home, _cache, config) = load_config_and_cache().await?;
            let response = list_models_for_config(&config);
            emit_value(events, &response).await
        }
        ["llm", "chat"] => invoke_chat(json, auth, scope, events).await,
        ["home", "show"] => {
            let _args: HomeShowArgs = facet_json::from_str(json)?;
            let report = spawn_blocking(|| -> Result<HomeShowReport> {
                Ok(HomeShowReport {
                    path: AppHome::resolve()?.display().to_string(),
                })
            })
            .await??;
            emit_value(events, &report).await
        }
        ["cache", "show"] => {
            let _args: CacheShowArgs = facet_json::from_str(json)?;
            let report = spawn_blocking(|| -> Result<CacheShowReport> {
                Ok(CacheShowReport {
                    path: CacheHome::resolve()?.display().to_string(),
                })
            })
            .await??;
            emit_value(events, &report).await
        }
        ["cache", "clean"] => {
            let _args: CacheCleanArgs = facet_json::from_str(json)?;
            let report = spawn_blocking(clean_cache).await??;
            emit_value(events, &report).await
        }
        ["config", "show"] => {
            let _args: ConfigShowArgs = facet_json::from_str(json)?;
            let scope_clone = scope.clone();
            let report = spawn_blocking(move || {
                config_show(ConfigShowRequest, &AppHome::resolve()?, &scope_clone)
            })
            .await??;
            emit_value(events, &report).await
        }
        ["config", "validate"] => {
            let _args: ConfigValidateArgs = facet_json::from_str(json)?;
            let scope_clone = scope.clone();
            let report = spawn_blocking(move || {
                config_validate(ConfigValidateRequest, &AppHome::resolve()?, &scope_clone)
            })
            .await??;
            emit_value(events, &report).await
        }
        ["doctor"] => {
            let args: DoctorArgs = facet_json::from_str(json)?;
            let scope_clone = scope.clone();
            let report = spawn_blocking(move || {
                let request = DoctorRequest {
                    roots: roots::parse(args.root, args.dep_root)?,
                    session: args.session.map(SessionId::new).transpose()?,
                };
                doctor(
                    request,
                    &AppHome::resolve()?,
                    &CacheHome::resolve()?,
                    &scope_clone,
                )
            })
            .await??;
            emit_value(events, &report).await
        }
        ["pack"] => {
            let args: PackArgs = facet_json::from_str(json)?;
            let scope_clone = scope.clone();
            let report = spawn_blocking(move || {
                let request = PackRequest {
                    config: roots::config(
                        args.root,
                        args.dep_root,
                        args.max_tokens,
                        args.no_git_history,
                    )?,
                    output: args.output.map(Into::into),
                };
                run_pack(request, &CacheHome::resolve()?, &scope_clone)
            })
            .await??;
            emit_value(events, &report).await
        }
        _ => Err(eyre!("unsupported operation for this CTMP provider")),
    }
}

async fn run_ctmp_tracked<T, F, Fut>(
    start: RequestActivityStart,
    scope: &CancellationScope,
    summarize: impl FnOnce(&T) -> RequestCompletionSummary,
    run: F,
) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let store = spawn_blocking(|| {
        AppHome::resolve()
            .ok()
            .map(|home| Arc::new(ActivityStore::new(ActivityHome::for_app_home(&home))))
    })
    .await
    .ok()
    .flatten();
    let Some(store) = store else {
        return run().await;
    };
    let handle = RequestActivityHandle::start(store, start, None);
    let sink = handle.progress_sink();
    let outcome = with_subq_progress_observer(sink, run()).await;
    match outcome {
        Ok(report) => {
            handle.finish_ok(summarize(&report));
            Ok(report)
        }
        Err(error) => {
            handle.finish_err(&error, scope.is_cancelled());
            Err(error)
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Central dispatch table mapping brief-producing CTMP commands onto tracked operations"
)]
async fn invoke_brief_command(
    path: &[&str],
    json: &str,
    auth: &Arc<AuthSessionStore>,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    match path {
        ["brief"] => {
            let args: BriefArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = BriefRequest {
                target,
                state_dir,
                task: analysis_args::input("task", args.task, args.input)?,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "surgical_brief",
                &request.target,
                Some(&request.task),
                Some("savant_ram"),
            );
            let report: CtmpOmniscientBrief =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_brief, || {
                    brief(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        ["verify"] => {
            let args: VerifyArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = VerifyRequest {
                target,
                state_dir,
                task: args.task,
                diff: args.diff,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "verify_change",
                &request.target,
                Some(&request.task),
                Some("savant_ram"),
            );
            let report: CtmpOmniscientBrief =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_brief, || {
                    verify_change(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        ["blast"] => {
            let args: BlastArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = BlastRequest {
                target,
                state_dir,
                diff_or_plan: args.diff_or_plan,
                effort: args.effort.unwrap_or(ReasoningEffort::High),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "blast_radius",
                &request.target,
                Some(&request.diff_or_plan),
                Some("savant_ram"),
            );
            let report: CtmpOmniscientBrief =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_brief, || {
                    blast(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        ["invariants"] => {
            let args: InvariantsArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = InvariantsRequest {
                target,
                state_dir,
                diff_or_plan: args.diff_or_plan,
                effort: args.effort.unwrap_or(ReasoningEffort::High),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "check_invariants",
                &request.target,
                Some(&request.diff_or_plan),
                Some("savant_ram"),
            );
            let report: CtmpOmniscientBrief =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_brief, || {
                    invariants(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        ["archaeology"] => {
            let args: ArchaeologyArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = ArchaeologyRequest {
                target,
                state_dir,
                question: analysis_args::input("question", args.question, args.input)?,
                effort: args.effort.unwrap_or(ReasoningEffort::High),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "git_archaeology",
                &request.target,
                Some(&request.question),
                Some("savant_ram"),
            );
            let report: CtmpOmniscientBrief =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_brief, || {
                    archaeology(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        ["ask"] => {
            let args: AskArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = AskRequest {
                target,
                state_dir,
                task: analysis_args::input("task", args.task, args.input)?,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "smart_query",
                &request.target,
                Some(&request.task),
                None,
            );
            let report: CtmpAskReport =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_ask, || {
                    ask(request, &runtime, scope)
                })
                .await?
                .into();
            emit_value(events, &report).await
        }
        _ => Err(eyre!(
            "unsupported analysis operation for this CTMP provider"
        )),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Central dispatch table mapping SubQ CTMP commands onto tracked operations"
)]
async fn invoke_subq_command(
    path: &[&str],
    json: &str,
    auth: &Arc<AuthSessionStore>,
    scope: &CancellationScope,
    events: &Sender<CtmpStreamEvent>,
) -> Result<()> {
    match path {
        ["route"] => {
            let args: RouteArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = RouteRequest {
                target,
                state_dir,
                task: analysis_args::input("task", args.task, args.input)?,
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "route",
                &request.target,
                Some(&request.task),
                None,
            );
            let report =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_route, || {
                    route(request, &runtime, scope)
                })
                .await?;
            emit_value(events, &report).await
        }
        ["locate"] => {
            let args: LocateArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = LocateRequest {
                target,
                state_dir,
                task: analysis_args::input("task", args.task, args.input)?,
                deep: args.deep,
                precise: args.precise,
                hydrate: args.hydrate,
                max_files: args.max_files,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "locate",
                &request.target,
                Some(&request.task),
                Some("snap"),
            );
            let report =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_locate, || {
                    locate(request, &runtime, scope)
                })
                .await?;
            emit_value(events, &report).await
        }
        ["sweep"] => {
            let args: SweepArgs = facet_json::from_str(json)?;
            let (target, state_dir) = args.target.resolve().await?;
            let request = SweepRequest {
                target,
                state_dir,
                rule: analysis_args::input("rule", args.rule, args.input)?,
                under: args.under,
                confirm: args.confirm,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "sweep",
                &request.target,
                Some(&request.rule),
                Some("snap"),
            );
            let report =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_sweep, || {
                    sweep(request, &runtime, scope)
                })
                .await?;
            emit_value(events, &report).await
        }
        ["warm"] => {
            let args: WarmArgs = facet_json::from_str(json)?;
            let target =
                spawn_blocking(move || roots::target(args.session, args.root, args.dep_root))
                    .await??;
            let request = WarmRequest {
                target,
                state_dir: args.state_dir,
                effort: args.effort.unwrap_or(ReasoningEffort::Low),
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "warm",
                &request.target,
                None,
                Some("savant_ram"),
            );
            let report =
                run_ctmp_tracked(start, scope, RequestCompletionSummary::from_warm, || {
                    warm(request, &runtime, scope)
                })
                .await?;
            emit_value(events, &report).await
        }
        ["calibrate"] => {
            let args: CalibrateArgs = facet_json::from_str(json)?;
            let target =
                spawn_blocking(move || roots::target(args.session, args.root, args.dep_root))
                    .await??;
            let request = CalibrateRequest {
                target,
                state_dir: args.state_dir,
                persist: args.persist,
            };
            let (_config, runtime) = build_runtime(auth, args.login, false, scope).await?;
            let start = RequestActivityStart::for_target(
                ActivitySource::Ctmp,
                "calibrate",
                &request.target,
                None,
                Some("savant_ram"),
            );
            let report = run_ctmp_tracked(
                start,
                scope,
                RequestCompletionSummary::from_calibrate,
                || calibrate(request, &runtime, scope),
            )
            .await?;
            emit_value(events, &report).await
        }
        _ => Err(eyre!("unsupported SubQ operation for this CTMP provider")),
    }
}

async fn invoke(
    request: CtmpCallRequest,
    events: Sender<CtmpStreamEvent>,
    controls: Receiver<CtmpControlMessage>,
    auth: Arc<AuthSessionStore>,
) -> Result<Option<String>> {
    let path: Vec<&str> = request.command_path.iter().map(String::as_str).collect();
    let [PROVIDER_ID, sub @ ..] = path.as_slice() else {
        return Err(eyre!("unsupported operation for this CTMP provider"));
    };
    let token = CancellationToken::new();
    let mut on_disconnect = CancelOnDrop(Some(token.clone()));
    watch_controls(controls, token.clone());
    let json = request.arguments_json.as_str();

    token
        .with_async_scope(async |scope| match sub {
            ["auth", ..] => invoke_auth_command(sub, json, &auth, &scope, &events).await,
            ["daemon", ..] => invoke_daemon_command(sub, json, &scope, &events).await,
            ["session", ..] => invoke_session_command(sub, json, &scope, &events).await,
            ["brief" | "verify" | "blast" | "invariants" | "archaeology" | "ask"] => {
                invoke_brief_command(sub, json, &auth, &scope, &events).await
            }
            ["route" | "locate" | "sweep" | "warm" | "calibrate"] => {
                invoke_subq_command(sub, json, &auth, &scope, &events).await
            }
            _ => invoke_local_command(sub, json, &auth, &scope, &events).await,
        })
        .await?;

    on_disconnect.0 = None;
    Ok(None)
}

impl CtmpService for Provider {
    fn describe(&self) -> impl Future<Output = String> {
        ready(self.description.clone())
    }

    async fn invoke(
        &self,
        request: CtmpCallRequest,
        events: Tx<CtmpStreamEvent>,
        control: Rx<CtmpControlMessage>,
    ) -> bool {
        let Some(root_mod) = self.manifest.mods.first() else {
            tracing::error!("CTMP provider manifest contains no mod descriptor");
            return false;
        };
        let auth = Arc::clone(&self.auth);
        dispatch(
            root_mod,
            request,
            events,
            control,
            move |request, events, controls| invoke(request, events, controls, auth),
        )
        .await
    }
}

pub(crate) fn run(flag: &str) -> Result<()> {
    let manifest = Arc::new(registration()?);
    let description = manifest.encode()?;
    match flag {
        "--ctmp-export" => stdout().lock().write_all(description.as_bytes())?,
        "--ctmp-serve" => {
            let _initialized = tracing_subscriber::fmt()
                .with_writer(stderr)
                .with_ansi(false)
                .try_init();
            let auth = Arc::new(AuthSessionStore::default());
            Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let connection = acceptor_on(
                        StreamLink::stdio().max_receive_frame_bytes(MAX_RECEIVE_FRAME_BYTES),
                    )
                    .on_lane(CtmpServiceDispatcher::new(Provider {
                        manifest,
                        description,
                        auth,
                    }))
                    .establish_connection()
                    .await
                    .map_err(|error| eyre!("CTMP connection failed: {error:?}"))?;
                    connection.closed().await;
                    Ok::<(), eyre::Report>(())
                })?;
        }
        _ => {
            return Err(eyre!(
                "CTMP v3 uses --ctmp-serve; reinstall the mod from this executable"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subq::SAVANT_MODEL;
    use crate::subq::SNAP_MODEL;
    use cloud_terrastodon_ctmp::MODEL_BACKEND_CHAT_FRAME_TYPE_ID;
    use cloud_terrastodon_ctmp::MODEL_BACKEND_CHAT_REQUEST_TYPE_ID;
    use cloud_terrastodon_ctmp::MODEL_BACKEND_LIST_TYPE_ID;
    use cloud_terrastodon_ctmp::ModelBackendMessage;
    use cloud_terrastodon_ctmp::ModelBackendRole;
    use cloud_terrastodon_ctmp::ModelBackendToolCall;
    use cloud_terrastodon_ctmp::ModelBackendToolDefinition;
    use cloud_terrastodon_ctmp::ModelBackendUsage;
    use cloud_terrastodon_ctmp::validate_ctmp_payload;

    #[test]
    fn manifest_roundtrips_exposes_model_backend_routes_and_tool_contracts() -> Result<()> {
        let manifest = registration()?;
        assert_eq!(manifest.protocol, PROTOCOL);
        let decoded = Manifest::decode(manifest.encode()?.as_bytes())?;
        assert_eq!(decoded, manifest);
        let descriptor = &decoded.mods[0];
        let root = &descriptor.commands[0];
        assert_eq!(root.name, "teamy-zerogrep");
        assert_eq!(root.aliases, ["zerogrep"]);

        let routes = descriptor
            .model_backend_routes()
            .expect("model backend routes should be discoverable");
        assert_eq!(
            routes.list_command_path,
            ["teamy-zerogrep", "llm", "models"]
        );
        assert_eq!(routes.chat_command_path, ["teamy-zerogrep", "llm", "chat"]);

        for read_path in [
            "activity",
            "doctor",
            "home show",
            "cache show",
            "config show",
            "config validate",
            "daemon status",
            "auth status",
            "session list",
            "session status",
            "session show",
            "pack",
            "route",
            "locate",
            "sweep",
            "brief",
            "verify",
            "blast",
            "invariants",
            "archaeology",
            "ask",
        ] {
            let node = read_path
                .split_whitespace()
                .try_fold(root, |parent, name| parent.child(name))
                .unwrap_or_else(|| panic!("missing read command `{read_path}`"));
            let contract = node
                .contract
                .as_ref()
                .unwrap_or_else(|| panic!("missing contract on `{read_path}`"));
            assert_eq!(contract.effects, [Effect::Read], "{read_path}");
            assert!(
                matches!(contract.output, Output::Value(_)),
                "expected value output on `{read_path}`"
            );
        }

        for write_path in [
            "auth login",
            "auth logout",
            "daemon stop",
            "session create",
            "session root add",
            "session root remove",
            "session compact",
            "session delete",
            "warm",
            "calibrate",
            "cache clean",
        ] {
            let node = write_path
                .split_whitespace()
                .try_fold(root, |parent, name| parent.child(name))
                .unwrap_or_else(|| panic!("missing write command `{write_path}`"));
            let contract = node
                .contract
                .as_ref()
                .unwrap_or_else(|| panic!("missing contract on `{write_path}`"));
            assert_eq!(contract.effects, [Effect::Write], "{write_path}");
            assert!(
                matches!(contract.output, Output::Value(_)),
                "expected value output on `{write_path}`"
            );
        }

        let cred_set = root
            .child("config")
            .unwrap()
            .child("credential")
            .unwrap()
            .child("set")
            .unwrap();
        for flag in ["broker-account", "broker-secret-ref"] {
            assert!(
                cred_set
                    .arguments
                    .iter()
                    .find(|arg| arg.name == flag)
                    .unwrap_or_else(|| panic!("missing {flag} arg"))
                    .sensitive,
                "{flag} must be marked sensitive"
            );
        }
        Ok(())
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "validates all CTMP v3 model backend payloads against the exported schema in one test"
    )]
    fn payloads_and_defaulted_cli_arguments_validate_against_exported_graph() -> Result<()> {
        let manifest = registration()?;
        let descriptor = &manifest.mods[0];

        let list = list_models_for_config(&AppConfig::default());
        assert_eq!(list.models.len(), 2);
        assert_eq!(list.models[0].id, SAVANT_MODEL);
        assert!(list.models[0].supports_tools);
        assert_eq!(
            list.models[0].context_window_tokens,
            Some(SAVANT_CONTEXT_WINDOW_TOKENS)
        );
        assert_eq!(list.models[1].id, SNAP_MODEL);
        assert_eq!(
            list.models[1].context_window_tokens,
            Some(SNAP_MAX_CONTEXT_TOKENS as u64)
        );
        validate_ctmp_payload(
            descriptor,
            MODEL_BACKEND_LIST_TYPE_ID,
            &facet_json::to_string(&list)?,
        )?;

        let chat_req = ModelBackendChatRequest {
            model: SAVANT_MODEL.into(),
            messages: vec![ModelBackendMessage {
                role: ModelBackendRole::User,
                content: "Find the parser".into(),
                thinking: None,
                tool_calls: vec![],
                tool_call_id: None,
                tool_name: None,
                images_base64: vec![],
            }],
            tools: vec![ModelBackendToolDefinition {
                name: "cloud_terrastodon_shell".into(),
                description: "Run one CT shell command".into(),
                parameters_json: r#"{"type":"object"}"#.into(),
            }],
            context_tokens: Some(4_000_000),
        };
        validate_ctmp_payload(
            descriptor,
            MODEL_BACKEND_CHAT_REQUEST_TYPE_ID,
            &facet_json::to_string(&chat_req)?,
        )?;

        for frame in [
            ModelBackendChatFrame::Delta {
                content: "Working...".into(),
                thinking: Some("inspecting".into()),
            },
            ModelBackendChatFrame::Done {
                message: Box::new(ModelBackendMessage {
                    role: ModelBackendRole::Assistant,
                    content: "Working...".into(),
                    thinking: Some("inspecting".into()),
                    tool_calls: vec![ModelBackendToolCall {
                        id: Some("call_1".into()),
                        name: "cloud_terrastodon_shell".into(),
                        arguments_json: r#"{"command":"help"}"#.into(),
                    }],
                    tool_call_id: None,
                    tool_name: None,
                    images_base64: vec![],
                }),
                done_reason: Some("tool_calls".into()),
                usage: Some(ModelBackendUsage {
                    prompt_tokens: Some(120),
                    generated_tokens: Some(18),
                    eval_nanos: Some(1_000_000),
                    model_maximum_context: Some(4_000_000),
                    loaded_context: Some(3_200_000),
                }),
            },
        ] {
            validate_ctmp_payload(
                descriptor,
                MODEL_BACKEND_CHAT_FRAME_TYPE_ID,
                &facet_json::to_string(&frame)?,
            )?;
        }

        let brief = CtmpOmniscientBrief::from(OmniscientBrief {
            primitive: "brief".into(),
            task: "demo".into(),
            cache: BTreeMap::from([
                ("mode".into(), Value::from("session")),
                ("delta_rev".into(), Value::from(2_u64)),
                ("needs_compaction".into(), Value::from(false)),
            ]),
            ..OmniscientBrief::default()
        });
        let brief_node = descriptor.commands[0].child("brief").unwrap();
        let Output::Value(brief_ty) = &brief_node.contract.as_ref().unwrap().output else {
            panic!("expected value output on brief");
        };
        validate_ctmp_payload(descriptor, brief_ty, &facet_json::to_string(&brief)?)?;

        for (command_path, arguments_json) in [
            (vec!["teamy-zerogrep", "auth", "status"], "{}"),
            (vec!["teamy-zerogrep", "home", "show"], "{}"),
            (vec!["teamy-zerogrep", "llm", "models"], "{}"),
            (
                vec!["teamy-zerogrep", "locate"],
                r#"{"task":"find parser","root":["C:/repo"]}"#,
            ),
            (vec!["teamy-zerogrep", "calibrate"], r#"{"session":"demo"}"#),
        ] {
            let call = CtmpCallRequest {
                command_path: command_path.into_iter().map(str::to_owned).collect(),
                arguments_json: arguments_json.into(),
                pipeline_input_json: None,
                streaming: false,
            };
            call.validate(descriptor)?;
        }

        let locate_args: LocateArgs =
            facet_json::from_str(r#"{"task":"find parser","root":["C:/repo"]}"#)?;
        assert!(locate_args.deep);
        assert!(!locate_args.precise);
        assert_eq!(locate_args.target.root, ["C:/repo"]);

        let calibrate_args: CalibrateArgs = facet_json::from_str(r#"{"session":"demo"}"#)?;
        assert!(calibrate_args.persist);
        assert!(!calibrate_args.login);
        Ok(())
    }
}
