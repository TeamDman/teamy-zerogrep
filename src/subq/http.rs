use super::SubqError;
use crate::credentials::AuthSessionStore;
use chrono::DateTime;
use chrono::Utc;
use facet_value::Value;
use reqwest::Client;
use reqwest::Response;
use reqwest::StatusCode;
use reqwest::header::CONTENT_TYPE;
use reqwest::header::RETRY_AFTER;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use tokio::time::Instant;
use tokio::time::sleep_until;

fn retry_after_s(value: &str, now: DateTime<Utc>) -> Option<f64> {
    let value = value.trim();
    let seconds = match value.parse::<f64>() {
        Ok(seconds) if seconds.is_finite() && seconds >= 0.0 => seconds,
        Ok(_) => return None,
        Err(_) => DateTime::parse_from_rfc2822(value)
            .ok()?
            .signed_duration_since(now)
            .as_seconds_f64(),
    };
    Some(seconds.clamp(0.0, 300.0))
}

fn extend_cooldown(cooldown_until: &Mutex<Option<Instant>>, seconds: f64) {
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    let mut current = cooldown_until
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *current = (*current).max(Some(until));
}

// Both clients race the entire POST loop against cancellation. Recheck after
// each sleep because another in-flight response may have extended the wait.
pub(super) async fn wait_for_cooldown(cooldown_until: &Mutex<Option<Instant>>) {
    loop {
        let until = *cooldown_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(until) = until.filter(|&at| at > Instant::now()) else {
            return;
        };
        sleep_until(until).await;
    }
}

pub(super) async fn post(
    http: &Client,
    url: &str,
    auth: &AuthSessionStore,
    payload: &Value,
    attempts: usize,
    cooldown_until: &Mutex<Option<Instant>>,
) -> Result<Response, SubqError> {
    let body = facet_json::to_string(payload).map_err(|e| SubqError::Config(e.to_string()))?;
    let request = http
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .body(body);
    let request = auth
        .require_api_key_for(url, AuthSessionStore::now_unix_ms())
        .await?
        .expose(|s| request.bearer_auth(s));
    let response = request.send().await?;
    if response.status() != StatusCode::OK {
        let status = response.status().as_u16();
        let retry_after_s = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| retry_after_s(value, Utc::now()));
        // Publish the cooldown before reading a potentially slow error body,
        // including when this caller has exhausted its own retry budget.
        if matches!(status, 429 | 503)
            && let Some(seconds) = retry_after_s
        {
            extend_cooldown(cooldown_until, seconds);
        }
        return Err(SubqError::Http {
            status,
            body: response
                .text()
                .await
                .unwrap_or_else(|e| format!("failed to read error body: {}", e.without_url())),
            attempts,
            retry_after_s,
        });
    }
    Ok(response)
}

#[tokio::test]
async fn post_rechecks_the_destination_after_a_login_change() -> eyre::Result<()> {
    use crate::config::CredentialCacheMode;
    use crate::credentials::CredentialError;
    use crate::credentials::EnvSubqCredentialProvider;
    use facet_value::value;
    use teamy_cancellation::CancellationToken;

    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let auth = AuthSessionStore::default();
            let mode = CredentialCacheMode::ProcessSession;
            let provider = || EnvSubqCredentialProvider::new(|| Ok("synthetic".into()));
            let url = "http://127.0.0.1:0/v1/systemone";
            auth.login(
                &provider().with_destination("http://127.0.0.1:0/v1/"),
                mode,
                &scope,
            )
            .await?;
            auth.require_api_key_for(url, 0).await?;
            auth.login(
                &provider().with_destination("http://127.0.0.1:0/v2"),
                mode,
                &scope,
            )
            .await?;
            let http = Client::builder().no_proxy().build()?;
            let err = post(&http, url, &auth, &value!({}), 2, &Mutex::default())
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                SubqError::Auth(CredentialError::DestinationMismatch { .. })
            ));
            eyre::Ok(())
        })
        .await
}

#[tokio::test(start_paused = true)]
async fn overlapping_cooldowns_can_only_extend_an_active_wait() {
    let until = Mutex::default();
    let started = Instant::now();
    extend_cooldown(&until, 5.0);
    tokio::join!(biased;
        wait_for_cooldown(&until),
        async {
            extend_cooldown(&until, 45.0);
            extend_cooldown(&until, 1.0);
        }
    );
    assert!(started.elapsed() >= Duration::from_secs(45));
}

#[test]
fn retry_after_accepts_seconds_and_http_dates_within_bounds() -> eyre::Result<()> {
    let now = DateTime::parse_from_rfc2822("Wed, 21 Oct 2015 07:28:00 GMT")?.to_utc();
    for (value, expected) in [
        ("45", Some(45.0)),
        ("1.5", Some(1.5)),
        ("0", Some(0.0)),
        ("600", Some(300.0)),
        ("Wed, 21 Oct 2015 07:28:09 GMT", Some(9.0)),
        ("Wed, 21 Oct 2015 07:27:00 GMT", Some(0.0)),
        ("Wed, 21 Oct 2015 08:28:00 GMT", Some(300.0)),
        ("-1", None),
        ("NaN", None),
        ("inf", None),
        ("not a date", None),
    ] {
        assert_eq!(retry_after_s(value, now), expected, "{value}");
    }
    Ok(())
}
