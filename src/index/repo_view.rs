use super::FileOutline;
use super::LexicalIndex;
use super::build_skeleton;
use crate::domain::CommandBudget;
use crate::domain::RootSet;
use crate::packer::Files;
use crate::packer::scan_repo;
use std::collections::BTreeMap;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationScope;

/// A consistent working-tree view shared by the local and remote search stages.
#[derive(Debug, Clone)]
pub struct RepoView {
    pub files: Files,
    pub outlines: BTreeMap<String, FileOutline>,
    pub scan_s: f64,
}

impl RepoView {
    /// # Errors
    /// Propagates scan failures, duplicate snapshot paths and cancellation.
    pub fn scan(
        roots: &RootSet,
        max_data_file_bytes: usize,
        c: &CancellationScope,
    ) -> eyre::Result<Self> {
        let start = Instant::now();
        let timer = CommandBudget::new("repository outline", Duration::from_secs(10));
        let mut files = Files::new();
        for root in roots.as_slice() {
            let (scanned, _) = scan_repo(root, max_data_file_bytes, c)?;
            for (path, text) in scanned {
                eyre::ensure!(!files.contains_key(&path), "duplicate snapshot path {path}");
                files.insert(path, text);
            }
        }
        let outlines = build_skeleton(&files, c)?;
        timer.finish();
        Ok(Self {
            files,
            outlines,
            scan_s: start.elapsed().as_secs_f64(),
        })
    }

    /// # Errors
    /// Returns an error on cancellation.
    pub fn lexical(&self, c: &CancellationScope) -> eyre::Result<LexicalIndex> {
        LexicalIndex::build(&self.files, c)
    }

    #[must_use]
    pub fn outline_texts(&self) -> BTreeMap<String, String> {
        self.outlines
            .iter()
            .map(|(path, file)| (path.clone(), file.outline.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::NamedRoot;
    use crate::domain::RootRole;
    use std::fs;
    use teamy_cancellation::CancellationToken;
    use tempfile::tempdir;

    #[test]
    fn scans_peer_and_dependency_with_redaction_and_cancellation() -> eyre::Result<()> {
        let app = tempdir()?;
        let dep = tempdir()?;
        fs::write(app.path().join("lib.rs"), "pub fn service() {}\n")?;
        fs::write(
            dep.path().join("lib.rs"),
            "fn helper() {}\n// sk-subq-0123456789abcdef\n",
        )?;
        fs::write(dep.path().join(".env"), "SECRET=x")?;
        let roots = RootSet::new(vec![
            NamedRoot::parse_cli_spec(&format!("app={}", app.path().display()), RootRole::Peer)?,
            NamedRoot::parse_cli_spec(
                &format!("dep={}", dep.path().display()),
                RootRole::Dependency,
            )?,
        ])?;
        CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
            let view = RepoView::scan(&roots, 0, &c)?;
            assert_eq!(view.files.len(), 2);
            assert!(view.files["dep/lib.rs"].contains("[REDACTED:subq_api_key]"));
            assert!(view.outline_texts()["app/lib.rs"].contains("service"));
            assert_eq!(view.lexical(&c)?.rank("helper", 1)[0].0, "dep/lib.rs");
            c.request_cancel("stop indexing");
            let _ = build_skeleton(&view.files, &c).unwrap_err();
            let _ = view.lexical(&c).unwrap_err();
            let _ = RepoView::scan(&roots, 0, &c).unwrap_err();
            Ok(())
        })
    }
}
