use crate::domain::NamedRoot;
use crate::domain::RootAlias;
use crate::domain::SessionId;
use crate::packer::PackConfig;

#[derive(Debug)]
pub enum SessionRequest {
    Create(SessionId, PackConfig),
    List,
    Status(SessionId),
    Add(SessionId, NamedRoot, bool, Option<SessionId>),
    Remove(SessionId, RootAlias, bool, Option<SessionId>),
    Compact(SessionId),
    Delete(SessionId),
}
