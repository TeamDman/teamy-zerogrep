use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, facet::Facet)]
pub struct ScanReport {
    pub included: Vec<String>,
    pub skipped: BTreeMap<String, usize>,
    pub redactions: BTreeMap<String, usize>,
    /// Snapshot paths, including the root prefix. Unreadable directories end in a slash.
    #[facet(default)]
    pub unreadable_paths: Vec<String>,
    #[facet(default)]
    pub history_error: Option<String>,
}

impl ScanReport {
    pub(super) fn skip(&mut self, reason: &str) {
        *self.skipped.entry(reason.to_owned()).or_default() += 1;
    }
}

#[test]
fn legacy_scan_reports_default_to_no_failures() -> eyre::Result<()> {
    let report: ScanReport =
        facet_json::from_str(r#"{"included":[],"skipped":{},"redactions":{}}"#)?;
    assert!(report.unreadable_paths.is_empty(), "{report:?}");
    assert!(report.history_error.is_none());
    Ok(())
}
