use facet::Facet;

#[derive(Debug, Facet)]
pub(super) struct SweepVerdict {
    pub id: String,
    pub evidence: String,
    pub violates: bool,
}
