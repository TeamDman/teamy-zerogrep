use super::SubqError;
use crate::credentials::AuthSessionStore;
use facet_value::Value;
use reqwest::Client;
use reqwest::Response;
use reqwest::StatusCode;
use reqwest::header::CONTENT_TYPE;

pub(super) async fn post(
    http: &Client,
    url: &str,
    auth: &AuthSessionStore,
    payload: &Value,
    attempts: usize,
) -> Result<Response, SubqError> {
    let body = facet_json::to_string(payload).map_err(|e| SubqError::Config(e.to_string()))?;
    let request = http
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .body(body);
    let request = auth
        .require_api_key(AuthSessionStore::now_unix_ms())
        .await?
        .expose(|s| request.bearer_auth(s));
    let response = request.send().await?;
    if response.status() != StatusCode::OK {
        let status = response.status().as_u16();
        return Err(SubqError::Http {
            status,
            body: response.text().await.unwrap_or_default(),
            attempts,
        });
    }
    Ok(response)
}
