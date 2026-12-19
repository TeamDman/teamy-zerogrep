use crate::domain::SnapshotSha256;
use crate::packer::PackManifest;

#[derive(Debug, facet::Facet)]
pub struct PackReport {
    pub base_sha256: SnapshotSha256,
    pub manifest: PackManifest,
}
