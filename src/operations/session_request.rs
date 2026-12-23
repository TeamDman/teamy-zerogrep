use crate::domain::NamedRoot;
use crate::domain::RootAlias;
use crate::domain::SessionId;
use crate::packer::PackConfig;
use facet::Facet;

#[derive(Debug, Clone, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum SessionRequest {
    Create(SessionId, PackConfig),
    List,
    Status(SessionId),
    Add(SessionId, NamedRoot, bool, Option<SessionId>),
    Remove(SessionId, RootAlias, bool, Option<SessionId>),
    Compact(SessionId),
    Delete(SessionId),
}
