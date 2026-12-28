pub const SUBQ_BASE_URL: &str = "https://api.subq.ai/v1";
pub const SAVANT_MODEL: &str = "subq-savant-1.5";
pub const SNAP_MODEL: &str = "subq-snap-1.3";
pub const SNAP_PATH: &str = "/systemone";
pub const FORBIDDEN_MODEL_ALIASES: &[&str] = &["subq-savant-latest", "subq-snap-latest"];
pub const MIN_MAX_TOKENS: usize = 20_000;
pub const DEFAULT_MAX_TOKENS: usize = 24_000;
pub const MAX_TRUNCATION_RETRY_TOKENS: usize = 96_000;
pub const SAVANT_MAX_N: usize = 8;
pub const PROMPT_CACHE_KEY_MIN_CHARS: usize = 2_048;
pub const FORBIDDEN_SAVANT_PARAMS: &[&str] = &[
    "logprobs",
    "top_logprobs",
    "logit_bias",
    "functions",
    "function_call",
    "web_search_options",
    "max_completion_tokens",
];
pub const SAVANT_MAX_CONCURRENCY: usize = 10;
pub const CLIENT_MAX_INPUT_TPM: usize = 4_200_000;
pub const TPM_WINDOW_S: f64 = 65.0;
pub const SNAP_MAX_CONCURRENCY: usize = 100;
pub const SNAP_MAX_QUESTIONS: usize = 256;
pub const SNAP_MAX_CONTEXT_TOKENS: usize = 384_000;
pub const BIG_CALL_TOKENS: usize = 2_200_000;
pub const CONCURRENT_LIMIT_MAX_WAIT_S: f64 = 1_800.0;
pub const BUSY_LIMIT_MAX_WAIT_S: f64 = 600.0;
pub const RETRYABLE_STATUS: &[u16] = &[429, 500, 502, 503, 504, 529];
pub const NON_RETRYABLE_STATUS: &[u16] = &[400, 401, 403, 404, 422];
pub const RETRY_BASE_S: f64 = 4.0;
pub const RETRY_MAX_S: f64 = 90.0;
pub const RETRY_MAX_ATTEMPTS: usize = 6;
/// Default wait budget for Savant to emit its first token (or resume streaming) on Repo-RAM calls.
/// Large 3M+ token prefills under parallel load routinely exceed 180s before first token.
pub const DEFAULT_FIRST_TOKEN_TIMEOUT_SECS: u64 = 300;
/// Environment variable overriding the Savant first-token / stream-stall timeout in seconds.
pub const FIRST_TOKEN_TIMEOUT_ENV_VAR: &str = "TEAMY_ZEROGREP_FIRST_TOKEN_TIMEOUT_SECS";
pub const CALIBRATION_SMALL_TOKENS: usize = 500;
pub const CALIBRATION_LARGE_TOKENS: usize = 8_000;

pub const SAVANT_PRICE_UNCACHED_INPUT: f64 = 0.10;
pub const SAVANT_PRICE_CACHED_INPUT: f64 = 0.01;
pub const SAVANT_PRICE_OUTPUT: f64 = 0.50;
pub const SNAP_PRICE_INPUT: f64 = 0.04;
pub const SNAP_PRICE_OUTPUT: f64 = 0.0;

#[expect(
    clippy::cast_precision_loss,
    reason = "API token counts fit exactly in the f64 mantissa"
)]
fn cost(tokens: usize, price_per_million: f64) -> f64 {
    tokens as f64 * price_per_million / 1_000_000.0
}

#[must_use]
pub fn savant_cost_usd(
    prompt_tokens: usize,
    cached_tokens: usize,
    completion_tokens: usize,
) -> f64 {
    let cached = cached_tokens.min(prompt_tokens);
    cost(prompt_tokens - cached, SAVANT_PRICE_UNCACHED_INPUT)
        + cost(cached, SAVANT_PRICE_CACHED_INPUT)
        + cost(completion_tokens, SAVANT_PRICE_OUTPUT)
}
#[must_use]
pub fn savant_uncached_equivalent_usd(prompt_tokens: usize, completion_tokens: usize) -> f64 {
    savant_cost_usd(prompt_tokens, 0, completion_tokens)
}
#[must_use]
pub fn snap_cost_usd(input_tokens: usize, output_tokens: usize) -> f64 {
    cost(input_tokens, SNAP_PRICE_INPUT) + cost(output_tokens, SNAP_PRICE_OUTPUT)
}

#[test]
fn list_prices_charge_cached_input_once_and_include_reasoning_in_output() {
    let usage = savant_cost_usd(1_000_000, 500_000, 100_000);
    assert!((usage - 0.105).abs() < f64::EPSILON);
    assert!((savant_cost_usd(1_000_000, 1_500_000, 0) - 0.01).abs() < f64::EPSILON);
    assert!((savant_uncached_equivalent_usd(1_000_000, 100_000) - 0.15).abs() < f64::EPSILON);
    assert!((snap_cost_usd(1_000_000, 500_000) - 0.04).abs() < f64::EPSILON);
}
