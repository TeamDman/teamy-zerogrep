#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct TokenBudget(u32);

impl TokenBudget {
    pub(crate) const MAX: u32 = 3_350_000;

    /// # Errors
    /// Rejects budgets outside the supported SubQ context range.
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
    let _ = TokenBudget::new(3_350_001).unwrap_err();
    Ok(())
}
