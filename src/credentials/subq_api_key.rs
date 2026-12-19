use super::CredentialError;
use std::fmt;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct SubqApiKey(Zeroizing<String>);

impl SubqApiKey {
    /// # Errors
    /// Rejects blank keys.
    pub fn new(value: impl Into<String>) -> Result<Self, CredentialError> {
        let key = Zeroizing::new(value.into());
        if key.trim().is_empty() {
            return Err(CredentialError::InvalidKey);
        }
        Ok(Self(key))
    }

    pub fn expose<T>(&self, f: impl FnOnce(&str) -> T) -> T {
        f(&self.0)
    }
}

impl fmt::Debug for SubqApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SubqApiKey([redacted])")
    }
}

#[test]
fn hidden() {
    assert_eq!(
        format!("{:?}", SubqApiKey::new("secret-value").unwrap()),
        "SubqApiKey([redacted])"
    );
    SubqApiKey::new(" ").unwrap_err();
}
