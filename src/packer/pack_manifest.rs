use super::ScanReport;
use std::collections::BTreeMap;

#[derive(Clone, Debug, facet::Facet)]
pub struct PackManifest {
    pub repo_name: String,
    pub sha256: String,
    pub est_tokens: usize,
    pub raw_tokens: usize,
    pub multiplier: f64,
    pub max_tokens: u32,
    pub tiers: BTreeMap<String, usize>,
    pub dropped: Vec<String>,
    pub scan: BTreeMap<String, ScanReport>,
    pub excluded_paths: Vec<String>,
}
