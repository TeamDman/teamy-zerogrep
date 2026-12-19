use std::fmt;

#[derive(Debug)]
pub struct PackBudgetError {
    pub required: usize,
    pub max_tokens: u32,
}

impl std::error::Error for PackBudgetError {}
impl fmt::Display for PackBudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "snapshot requires {} tokens, exceeding max_tokens={}",
            self.required, self.max_tokens
        )
    }
}
