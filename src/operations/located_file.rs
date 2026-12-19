use super::LocatedSymbol;
use facet::Facet;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Facet)]
pub struct LocatedFile {
    #[facet(rename = "file")]
    pub path: String,
    pub score: f64,
    pub skeleton_score: f64,
    pub lenses: BTreeMap<String, f64>,
    pub source: String,
    pub why: String,
    pub nominated_by: Vec<String>,
    pub symbols: Vec<LocatedSymbol>,
}
