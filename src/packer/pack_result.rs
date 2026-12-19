use super::Files;
use super::PackManifest;
use crate::domain::SnapshotSha256;

#[derive(Debug)]
pub struct PackResult {
    pub body: String,
    pub base_sha256: SnapshotSha256,
    pub manifest: PackManifest,
    pub files: Files,
    pub excluded_baseline_hashes: Files,
}
