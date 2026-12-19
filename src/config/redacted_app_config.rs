use super::AppConfigV1;
use facet::Facet;

#[derive(Debug, Facet)]
pub struct RedactedAppConfig {
    #[facet(flatten)]
    pub(crate) values: AppConfigV1,
}
