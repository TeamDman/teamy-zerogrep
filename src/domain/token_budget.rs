#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct TokenBudget(u32);

impl TokenBudget {
    /// Maximum context window supported by SubQ Savant 1.5 (`4 Mi = 4,194,304` tokens).
    ///
    /// [`Default`] intentionally remains lower (`3_200_000`) to reserve headroom for
    /// uncalibrated estimation margin, deltas, queries, reasoning, and output tokens.
    pub const MAX: u32 = 4_194_304;

    /// # Errors
    /// Rejects budgets outside the supported SubQ Savant 1.5 context range (`1..=4_194_304`).
    pub fn new(tokens: u32) -> eyre::Result<Self> {
        eyre::ensure!(
            (1..=Self::MAX).contains(&tokens),
            "max_context_tokens must be in 1..={}",
            Self::MAX
        );
        Ok(Self(tokens))
    }

    #[must_use]
    pub fn get(&self) -> u32 {
        self.0
    }
}

impl Default for TokenBudget {
    fn default() -> Self {
        Self(3_200_000)
    }
}

#[test]
fn accepts_only_supported_context_sizes() -> eyre::Result<()> {
    let _ = TokenBudget::new(0).unwrap_err();
    TokenBudget::new(1)?;
    TokenBudget::new(3_350_000)?;
    TokenBudget::new(4_000_000)?;
    TokenBudget::new(TokenBudget::MAX)?;
    let _ = TokenBudget::new(TokenBudget::MAX + 1).unwrap_err();
    Ok(())
}
