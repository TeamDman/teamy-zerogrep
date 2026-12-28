use super::BigCallGate;
use super::SavantClient;
use super::SavantClientConfig;
use super::SnapClient;
use super::TpmPacer;
use super::constants::BIG_CALL_TOKENS;
use super::constants::TPM_WINDOW_S;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::domain::TokenBudget;
use crate::packer::Calibration;
use crate::packer::TokenCounter;
use crate::paths::CacheHome;
use reqwest::Client;
use reqwest::redirect::Policy;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct SubqRuntime {
    pub auth: Arc<AuthSessionStore>,
    pub pacer: Arc<TpmPacer>,
    pub gate: Arc<BigCallGate>,
    pub savant: Arc<SavantClient>,
    pub snap: Arc<SnapClient>,
    pub cache_home: CacheHome,
    pub max_context_tokens: TokenBudget,
    pub first_token_timeout_secs: u64,
}
impl SubqRuntime {
    /// # Errors
    /// Rejects invalid configuration, HTTP client setup errors and corrupt calibration.
    pub fn from_config(
        config: &AppConfig,
        cache_home: &CacheHome,
        auth: Arc<AuthSessionStore>,
    ) -> eyre::Result<Self> {
        let v = &config.values;
        AppConfig::validate_endpoint(&v.subq_base_url)?;
        let max_context_tokens = TokenBudget::new(v.max_context_tokens)?;
        let first_token_timeout_secs = config.effective_first_token_timeout_secs()?;
        eyre::ensure!(
            v.max_input_tpm > 0 && v.request_timeout_secs > 0,
            "invalid SubQ limits"
        );
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(v.request_timeout_secs))
            .redirect(Policy::none())
            .build()?;
        let base_url = v.subq_base_url.trim_end_matches('/').to_owned();
        let gate = Arc::new(BigCallGate::new(
            &base_url,
            cache_home.0.join("locks"),
            BIG_CALL_TOKENS,
        ));
        let pacer = Arc::new(TpmPacer::new(
            usize::try_from(v.max_input_tpm)?,
            TPM_WINDOW_S,
        ));
        let policy = SavantClientConfig {
            base_url: base_url.clone(),
            model: v.savant_model.clone(),
            ..Default::default()
        };
        let savant = Arc::new(SavantClient::new(
            http.clone(),
            policy,
            Arc::clone(&auth),
            Arc::clone(&pacer),
            Arc::clone(&gate),
            TokenCounter {
                calibration: Calibration::load(cache_home)?,
            },
        )?);
        let snap = Arc::new(
            SnapClient::new(http, base_url, Arc::clone(&auth))?.with_model(&v.snap_model)?,
        );
        Ok(Self {
            auth,
            pacer,
            gate,
            savant,
            snap,
            cache_home: cache_home.clone(),
            max_context_tokens,
            first_token_timeout_secs,
        })
    }
}

#[test]
fn direct_library_entry_points_reject_plaintext_remote_endpoints() -> eyre::Result<()> {
    use super::SubqError;

    let mut config = AppConfig::default();
    config.values.subq_base_url = "http://api.subq.ai/v1".into();
    let url = &config.values.subq_base_url;
    let auth = Arc::new(AuthSessionStore::default());
    let dir = tempfile::tempdir()?;
    let cache = CacheHome(dir.path().into());
    let error = SubqRuntime::from_config(&config, &cache, Arc::clone(&auth)).unwrap_err();
    assert!(error.to_string().contains("HTTPS"));
    assert!(matches!(
        SnapClient::new(Client::new(), url, auth),
        Err(SubqError::Config(_))
    ));
    let mut policy = SavantClientConfig {
        base_url: url.clone(),
        ..Default::default()
    };
    assert!(matches!(policy.validate(), Err(SubqError::Config(_))));
    Ok(())
}
