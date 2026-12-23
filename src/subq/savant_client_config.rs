use super::SubqError;
use super::constants::BUSY_LIMIT_MAX_WAIT_S;
use super::constants::CONCURRENT_LIMIT_MAX_WAIT_S;
use super::constants::RETRY_BASE_S;
use super::constants::RETRY_MAX_ATTEMPTS;
use super::constants::RETRY_MAX_S;
use super::constants::SAVANT_MODEL;
use super::constants::SUBQ_BASE_URL;
use crate::config::AppConfig;
use crate::domain::ModelId;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct SavantClientConfig {
    pub base_url: String,
    pub model: String,
    pub retry_base_s: f64,
    pub retry_max_s: f64,
    pub retry_max_attempts: usize,
    pub concurrent_limit_max_wait_s: f64,
    pub busy_limit_max_wait_s: f64,
    pub concurrent_delay_s: f64,
    pub busy_delay_s: f64,
    pub early_close_grace_s: f64,
}

impl Default for SavantClientConfig {
    fn default() -> Self {
        Self {
            base_url: SUBQ_BASE_URL.into(),
            model: SAVANT_MODEL.into(),
            retry_base_s: RETRY_BASE_S,
            retry_max_s: RETRY_MAX_S,
            retry_max_attempts: RETRY_MAX_ATTEMPTS,
            concurrent_limit_max_wait_s: CONCURRENT_LIMIT_MAX_WAIT_S,
            busy_limit_max_wait_s: BUSY_LIMIT_MAX_WAIT_S,
            concurrent_delay_s: 15.,
            busy_delay_s: 5.,
            early_close_grace_s: 2.,
        }
    }
}
impl SavantClientConfig {
    pub(super) fn validate(&mut self) -> Result<(), SubqError> {
        AppConfig::validate_endpoint(&self.base_url)
            .map_err(|e| SubqError::Config(e.to_string()))?;
        self.model = ModelId::new(&self.model)
            .map_err(|error| SubqError::Config(format!("Savant requires a pinned model: {error}")))?
            .as_str()
            .into();
        for seconds in [
            self.retry_base_s,
            self.retry_max_s,
            self.concurrent_limit_max_wait_s,
            self.busy_limit_max_wait_s,
            self.concurrent_delay_s * 2.,
            self.busy_delay_s * 3.,
            self.early_close_grace_s,
        ] {
            if Duration::try_from_secs_f64(seconds).is_err() {
                return Err(SubqError::Config("invalid Savant timing policy".into()));
            }
        }
        Ok(())
    }
}
