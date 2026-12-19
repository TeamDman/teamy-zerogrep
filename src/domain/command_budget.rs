use std::time::Duration;
use std::time::Instant;

#[derive(Debug)]
pub struct CommandBudget {
    operation: String,
    budget: Duration,
    start: Instant,
}

impl CommandBudget {
    #[must_use]
    pub fn new(operation: impl Into<String>, budget: Duration) -> Self {
        Self {
            operation: operation.into(),
            budget,
            start: Instant::now(),
        }
    }

    pub fn check_phase(&self, phase: &str) {
        let elapsed = self.start.elapsed();
        if elapsed > self.budget {
            tracing::warn!(operation = %self.operation,
phase,
?elapsed,
budget = ?self.budget,
"command exceeded budget");
        }
    }

    pub fn finish(self) {
        self.check_phase("finish");
    }
}
