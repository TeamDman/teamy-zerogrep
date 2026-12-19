use facet::Facet;

/// One independent check in a conjunction of rule conditions.
#[derive(Debug, Clone, Facet)]
pub struct SweepCondition {
    pub ask: String,
    pub yes: String,
    pub no: String,
}
