#[must_use]
pub fn backoff_delay(attempt: usize, base_s: f64, cap_s: f64, rng: &mut fastrand::Rng) -> f64 {
    let exponent = i32::try_from(attempt).unwrap_or(i32::MAX);
    cap_s.min(base_s * 2.0_f64.powi(exponent)) * (0.5 + rng.f64() * 0.5)
}

#[test]
fn jitter_applies_after_cap() {
    let mut rng = fastrand::Rng::with_seed(5);
    for (attempt, min, max) in [(0, 2., 4.), (1, 4., 8.), (10, 45., 90.)] {
        assert!((min..=max).contains(&backoff_delay(attempt, 4., 90., &mut rng)));
    }
}
