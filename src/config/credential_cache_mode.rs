use arbitrary::Arbitrary;
use facet::Facet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet, Arbitrary, Default)]
#[repr(u8)]
#[facet(rename_all = "kebab-case")]
pub enum CredentialCacheMode {
    #[default]
    ProcessSession,
    BrokerLease,
}
