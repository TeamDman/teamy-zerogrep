use super::RETRYABLE_STATUS;
use super::SavantClientConfig;
use super::SubqError;
use super::backoff_delay;
use std::time::Duration;

/// Busy and in-flight token responses consume separate wait budgets.
#[derive(Debug, Default)]
pub(super) struct SavantRetry {
    retries: usize,
    concurrent_s: f64,
    busy_s: f64,
    rng: fastrand::Rng,
}
impl SavantRetry {
    pub fn delay(&mut self, err: &SubqError, config: &SavantClientConfig) -> Option<Duration> {
        let special = if err.is_concurrent_input_limit() {
            Some((
                &mut self.concurrent_s,
                config.concurrent_limit_max_wait_s,
                config.concurrent_delay_s * (1. + self.rng.f64()),
            ))
        } else if err.is_model_busy_limit() {
            Some((
                &mut self.busy_s,
                config.busy_limit_max_wait_s,
                config.busy_delay_s * (1. + 2. * self.rng.f64()),
            ))
        } else {
            None
        };
        if let Some((waited, limit, delay)) = special
            && *waited < limit
            && delay > 0.
        {
            let seconds = delay.min(limit - *waited).max(err.retry_after_s());
            *waited += seconds;
            return Some(Duration::from_secs_f64(seconds));
        }
        let retryable = match err {
            SubqError::Http { status, .. } => RETRYABLE_STATUS.contains(status),
            SubqError::Transport(e) => !e.is_builder(),
            SubqError::StreamIncomplete => true,
            _ => false,
        };
        if !retryable || self.retries + 1 >= config.retry_max_attempts {
            return None;
        }
        let delay = backoff_delay(
            self.retries,
            config.retry_base_s,
            config.retry_max_s,
            &mut self.rng,
        );
        self.retries += 1;
        Some(Duration::from_secs_f64(delay.max(err.retry_after_s())))
    }
}
