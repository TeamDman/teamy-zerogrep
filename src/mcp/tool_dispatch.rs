use super::McpState;
use super::ToolArguments;
use super::analysis;
use super::tool_registry::ToolDefinition;
use crate::build_version_info::BuildVersionInfo;
use crate::credentials::AuthSessionStore;
use crate::domain::NamedRoot;
use crate::domain::RootAlias;
use crate::domain::RootRole;
use crate::domain::SessionId;
use crate::domain::TokenBudget;
use crate::operations;
use crate::operations::SessionRequest;
use crate::packer::PackConfig;
use crate::verify::Adjudicator;
use eyre::WrapErr;
use facet_value::Value;
use facet_value::value;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

pub(super) async fn call(
    state: &McpState,
    tool: &ToolDefinition,
    arguments: &Value,
    c: &CancellationScope,
) -> Value {
    let (text, is_error) = match dispatch(state, tool, arguments, c).await {
        Ok(text) => (text, false),
        Err(error) => (error.to_string(), true),
    };
    value!({"content":[{"type":"text","text":(text)}],"isError":(is_error)})
}

async fn dispatch(
    state: &McpState,
    tool: &ToolDefinition,
    arguments: &Value,
    c: &CancellationScope,
) -> eyre::Result<String> {
    c.bail_if_cancelled()?;
    let name = tool.name;
    let args = ToolArguments::parse(tool, arguments)?;
    if tool.analysis {
        let (id, target) = McpState::resolve_target(&args).await?;
        // After logout, reject remote work even if an earlier request still holds
        // this session. Operations check again when they actually use the credential.
        let auth = state
            .runtime
            .auth
            .status(AuthSessionStore::now_unix_ms())
            .await;
        if !auth.logged_in {
            let local = name == "zerogrep_smart_query"
                && Adjudicator::local_route(args.string("task").unwrap_or_default(), true)
                    .await
                    .is_some();
            eyre::ensure!(
                local,
                "Call zerogrep_login before using SubQ in this MCP session."
            );
        }
        let mut session = state.lock_session(&id, c).await?;
        return analysis::analyze(state, &mut session, target, name, &args, c).await;
    }
    let auth = &state.runtime.auth;
    if name == "zerogrep_version" {
        return Ok(facet_json::to_string(&BuildVersionInfo::current())?);
    }
    let status = match name {
        "zerogrep_login" => operations::auth_login_with_config(&state.config, auth, c).await?,
        "zerogrep_logout" => operations::auth_logout_with_config(&state.config, auth, c).await?,
        "zerogrep_auth_status" => {
            operations::auth_status_with_config(&state.config, auth, c).await?
        }
        _ => {
            let request = session_request(name, &args).await?;
            return Ok(facet_json::to_string(
                &state.run_session(request, c).await?,
            )?);
        }
    };
    Ok(facet_json::to_string(&status)?)
}

async fn session_request(name: &str, args: &ToolArguments<'_>) -> eyre::Result<SessionRequest> {
    if name == "zerogrep_session_list" {
        return Ok(SessionRequest::List);
    }
    let id = SessionId::new(args.string("session_id").unwrap_or_default())?;
    let repack = args.boolean("repack").unwrap_or(false);
    let promote = args.string("promote_to").map(SessionId::new).transpose()?;
    Ok(match name {
        "zerogrep_session_create" => {
            let roots = McpState::roots(args).await?;
            let mut cfg = PackConfig::new(roots.as_slice()[0].alias.as_str().into(), roots);
            if let Some(tokens) = args.integer("max_tokens") {
                cfg.max_tokens = TokenBudget::new(u32::try_from(tokens)?)
                    .wrap_err("Invalid value for max_tokens")?;
            }
            cfg.include_git_history = !args.boolean("no_git_history").unwrap_or(false);
            SessionRequest::Create(id, cfg)
        }
        "zerogrep_session_status" => SessionRequest::Status(id),
        "zerogrep_session_add_root" => {
            let spec = args.string("root").unwrap_or_default().to_owned();
            let role = match args.string("role") {
                Some("dependency") => RootRole::Dependency,
                _ => RootRole::Peer,
            };
            let root =
                spawn_blocking(move || NamedRoot::parse_absolute_spec(&spec, role)).await??;
            SessionRequest::Add(id, root, repack, promote)
        }
        "zerogrep_session_remove_root" => {
            let alias = RootAlias::new(args.string("alias").unwrap_or_default())?;
            SessionRequest::Remove(id, alias, repack, promote)
        }
        "zerogrep_session_compact" => SessionRequest::Compact(id),
        "zerogrep_session_delete" => SessionRequest::Delete(id),
        _ => return Err(eyre::eyre!("Unknown session tool")),
    })
}
