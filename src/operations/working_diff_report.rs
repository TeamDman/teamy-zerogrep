#[derive(Debug, Default)]
pub(super) struct WorkingDiffReport {
    pub diff: String,
    pub git_roots_checked: usize,
    pub failed_roots: Vec<String>,
    pub skipped_untracked: Vec<String>,
    pub truncated_files: Vec<String>,
    pub filtered_sections: usize,
}

impl WorkingDiffReport {
    pub(super) fn coverage_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if !self.failed_roots.is_empty() {
            warnings.push(format!(
                "Git inspection failed for {}",
                self.failed_roots.join(", ")
            ));
        } else if self.git_roots_checked == 0 {
            warnings.push("No Git working tree was inspected".into());
        }
        if !self.skipped_untracked.is_empty() {
            warnings.push(format!(
                "Skipped untracked files including {}",
                self.skipped_untracked.join(", ")
            ));
        }
        if !self.truncated_files.is_empty() {
            warnings.push(format!(
                "Truncated to 400 lines per file for {}",
                self.truncated_files.join(", ")
            ));
        }
        if self.filtered_sections > 0 {
            warnings.push(format!(
                "Filtered {} excluded or unrecognized file sections",
                self.filtered_sections
            ));
        }
        warnings
    }

    pub(super) fn into_task(self) -> String {
        let warnings = self.coverage_warnings();
        if !warnings.is_empty() {
            format!("{}\n{}", warnings.join("\n"), self.diff)
        } else if self.diff.trim().is_empty() {
            "(no working-tree diff found)".into()
        } else {
            self.diff
        }
    }
}
