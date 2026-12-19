use crate::index::FunctionUnit;
use facet::Facet;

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
    pub fn key(&self) -> String {
        format!(
            "{}::{}@{}",
            self.unit.file, self.unit.qualname, self.unit.start
        )
    }
}
