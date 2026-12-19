use arbitrary::Arbitrary;
use facet::Facet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet, Arbitrary)]
#[repr(u8)]
#[facet(rename_all = "kebab-case")]
pub enum ReasoningEffort {
    Low,
    High,
    Max,
}
