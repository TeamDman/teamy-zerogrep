use crate::domain::SessionId;
use crate::session::SessionStatus;

#[derive(Debug, Default, facet::Facet)]
pub struct SessionReport {
    pub sessions: Vec<SessionId>,
    pub status: Option<SessionStatus>,
    pub deleted: Option<SessionId>,
}
