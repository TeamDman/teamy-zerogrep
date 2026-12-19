use crate::domain::RootSet;
use crate::domain::SessionId;

#[derive(Debug)]
pub struct DoctorRequest {
    pub roots: RootSet,
    pub session: Option<SessionId>,
}
