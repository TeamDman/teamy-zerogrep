use crate::index::FunctionUnit;
use facet::Facet;
use sha2::Digest;
use sha2::Sha256;

#[derive(Debug, Clone, Facet)]
pub struct SweptFunction {
    pub unit: FunctionUnit,
    pub score: f64,
    pub first_pass: f64,
    pub conditions: Vec<f64>,
    pub confirmed: Option<bool>,
    pub evidence: String,
}

impl SweptFunction {
    #[must_use]
    pub fn key_for_rule(&self, rule: &str) -> String {
        let digest = format!("{:x}", Sha256::digest(rule.trim()));
        format!(
            "{}:{}::{}@{}-{}",
            &digest[..16],
            self.unit.file,
            self.unit.qualname,
            self.unit.start,
            self.unit.end
        )
    }
}
