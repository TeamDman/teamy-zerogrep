use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::domain::SessionId;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Inspect tools, configuration and roots offline.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct DoctorArgs {
    /// Peer checkout as PATH or ALIAS=PATH.
    #[facet(args::named, default)]
    pub root: Vec<String>,
    /// Dependency checkout as ALIAS=PATH. Repeat for additional dependencies.
    #[facet(args::named, default)]
    pub dep_root: Vec<String>,
    /// Include status for this session ID.
    #[facet(args::named)]
    pub session: Option<String>,
}

impl DoctorArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        use crate::operations::DoctorRequest;
        use crate::operations::doctor;
        use crate::paths::AppHome;
        let request = DoctorRequest {
            roots: roots::parse(self.root, self.dep_root)?,
            session: self.session.map(SessionId::new).transpose()?,
        };
        Ok(CliOutput::facet(doctor(
            request,
            &AppHome::resolve()?,
            &CacheHome::resolve()?,
            c,
        )?))
    }
}
