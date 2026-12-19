use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, facet::Facet)]
pub struct ScanReport {
    pub included: Vec<String>,
    pub skipped: BTreeMap<String, usize>,
    pub redactions: BTreeMap<String, usize>,
}
