use super::CallUsage;
use super::WarmReport;
use super::WarmRequest;
use crate::credentials::AuthSessionStore;
use crate::domain::CommandBudget;
use crate::session::SessionStore;
use crate::subq::SavantRequest;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::ack_format;
use crate::subq::constants::MIN_MAX_TOKENS;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use facet_value::Value;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Warm the session's immutable prefix and persist usage for the acknowledged call.
///
/// # Errors
/// Propagates authentication, cancellation, session, transport and acknowledgement errors.
pub async fn warm(
    request: WarmRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<WarmReport> {
    c.bail_if_cancelled()?;
    runtime
        .auth
        .require_api_key(AuthSessionStore::now_unix_ms())
        .await
        .map_err(SubqError::from)?;
    let timer = CommandBudget::new("warm", Duration::from_secs(60));
    let cache = runtime.cache_home.clone();
    let max_tokens = runtime.max_context_tokens.clone();
    let scope = c.clone();
    let state_dir = request.state_dir;
    let effort = request.effort;
    let target = request.target;
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some("savant_ram"),
            Some("hashing snapshot & delta"),
        ));
    }
    let (store, session, ledger) = spawn_blocking(move || -> eyre::Result<_> {
        let store = SessionStore::new(&cache, state_dir.as_deref())?;
        let session = store.resolve_current(target, max_tokens, &scope)?;
        let ledger = store.ledger(&session.state.session_id);
        Ok((store, session, ledger))
    })
    .await??;
    let savant_request = SavantRequest {
        messages: session.build_messages(r#"<query>Acknowledge receipt with {"ok":true}.</query>"#),
        prompt_cache_key: Some(session.prompt_cache_key().as_str().to_owned()),
        response_format: Some(ack_format("warm_ack")?),
        reasoning_effort: effort,
        max_tokens: MIN_MAX_TOKENS,
        stream: false,
        tag: Some("warm".into()),
        ..SavantRequest::default()
    };
    let result = runtime
        .savant
        .complete(savant_request, Some(&ledger), c)
        .await?;
    let acknowledged = result
        .parsed
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|object| object.get("ok"))
        .and_then(Value::as_bool);
    eyre::ensure!(
        acknowledged == Some(true),
        "Savant did not acknowledge the snapshot"
    );

    let delta = (&CallUsage::from(&result)).into();
    let id = session.state.session_id;
    let prefix = session.state.prefix_sha256;
    let session_status =
        spawn_blocking(move || store.record_usage(&id, &delta, Some(&prefix))).await??;
    timer.finish();
    Ok(WarmReport {
        status: session_status,
        usage: result.usage,
        cost_usd: result.cost_usd,
        latency_s: result.latency_s,
    })
}
