use super::Calibration;

#[derive(Default, Clone, Debug)]
pub struct TokenCounter {
    pub calibration: Calibration,
}

#[must_use]
pub fn raw_token_count(text: &str) -> usize {
    raw_bytes(text.len())
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "Nonnegative byte estimate rounded down by definition"
)]
pub(crate) fn raw_bytes(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (n as f64 / 3.2).floor() as usize + 1
    }
}

impl TokenCounter {
    #[must_use]
    pub fn count(&self, text: &str) -> usize {
        self.from_raw(raw_token_count(text))
    }
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "Token estimates use a positive calibrated floating point ratio"
    )]
    pub fn from_raw(&self, n: usize) -> usize {
        (n as f64 * self.calibration.multiplier).round_ties_even() as usize
    }
}

#[test]
fn raw_estimate_counts_utf8_bytes() {
    assert_eq!(raw_token_count(""), 0);
    assert_eq!(raw_token_count("éé"), 2);
    assert_eq!(raw_token_count("0123456789abcdef"), 6);
}
