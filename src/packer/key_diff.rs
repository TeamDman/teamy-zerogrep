use super::MAX_FILE_BYTES;
use super::PackConfig;
use super::T2;
use super::T3;
use super::classify;
use super::extension;
use super::redact_secrets;
use super::skip_reason;
use globset::GlobSet;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt::Write;
use std::io::BufRead;
use std::io::Read;
use teamy_cancellation::CancellationScope;

const SKIPPED_DIFF_EXTS: &[&str] = &[".md", ".rst", ".txt", ".lock", ".svg", ".json"];

/// One active file for multiline redaction, plus the best lines across this commit.
#[derive(Default)]
pub(super) struct KeyDiff {
    path: Option<String>,
    body: String,
    lines: usize,
    ranked: BTreeMap<(u8, String, usize), String>,
}

impl KeyDiff {
    fn included_path(header: &str, exclude: &GlobSet) -> Option<String> {
        // With --no-renames, the two paths must be identical even if they contain " b/".
        let paths = header.strip_prefix("diff --git a/")?;
        let (path, rest) = paths.split_at_checked(paths.len().checked_sub(3)? / 2)?;
        if rest.strip_prefix(" b/")? != path
            || SKIPPED_DIFF_EXTS.contains(&extension(path).as_str())
            || skip_reason(path).is_some()
            || exclude.is_match(path)
        {
            return None;
        }
        Some(path.to_owned())
    }

    fn finish_file(&mut self, cfg: &PackConfig) {
        if let Some(path) = self.path.take() {
            let priority = match classify(&path) {
                T2 => 0,
                T3 => 1,
                _ => 2,
            };
            for (index, line) in redact_secrets(&self.body).0.lines().enumerate() {
                let mut chars = line.chars();
                let mut text = chars
                    .by_ref()
                    .take(cfg.max_diff_line_chars)
                    .collect::<String>();
                if chars.next().is_some() {
                    text.push('…');
                }
                self.ranked.insert((priority, path.clone(), index), text);
                if self.ranked.len() > cfg.max_diff_lines_per_commit {
                    self.ranked.pop_last();
                }
            }
        }
        self.body.clear();
        self.lines = 0;
    }

    fn finish_commit(&mut self, hash: &str, diffs: &mut HashMap<String, String>) {
        if !self.ranked.is_empty() {
            let mut out = String::new();
            for ((_, path, index), line) in &self.ranked {
                if *index == 0 {
                    writeln!(out, "@ {path}").expect("writing a string");
                }
                writeln!(out, "{line}").expect("writing a string");
            }
            diffs.insert(hash.to_owned(), out);
            self.ranked.clear();
        }
    }

    pub(super) fn read_stream(
        mut reader: impl BufRead,
        exclude: &GlobSet,
        cfg: &PackConfig,
        c: &CancellationScope,
        diffs: &mut HashMap<String, String>,
    ) -> eyre::Result<()> {
        let mut diff = Self::default();
        let mut hash = String::new();
        let mut line = Vec::new();
        loop {
            c.bail_if_cancelled()?;
            let Some(&first) = reader.fill_buf()?.first() else {
                break;
            };
            let change = matches!(first, b'+' | b'-')
                && diff.path.is_some()
                && diff.lines < cfg.max_diff_lines_per_commit;
            if !change && !matches!(first, b'd' | b'\x1e') {
                reader.skip_until(b'\n')?;
                continue;
            }
            // Never allocate an entire generated line or retain more than a packable file.
            line.clear();
            let remaining = MAX_FILE_BYTES.saturating_sub(diff.body.len());
            let limit = if change { remaining } else { MAX_FILE_BYTES };
            let read = reader
                .by_ref()
                .take(limit as u64 + 1)
                .read_until(b'\n', &mut line)?;
            if read > limit {
                if !line.ends_with(b"\n") {
                    reader.skip_until(b'\n')?;
                }
                tracing::warn!(%hash, path = ?diff.path, "skipping oversized history section");
                diff.path = None;
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\r', '\n']);
            if let Some(next) = text.strip_prefix('\x1e') {
                diff.finish_file(cfg);
                diff.finish_commit(&hash, diffs);
                next.trim().clone_into(&mut hash);
            } else if text.starts_with("diff --git ") {
                diff.finish_file(cfg);
                diff.path = Self::included_path(text, exclude);
            } else if change
                // Deletions can begin with "------BEGIN ...". Keep the marker
                // until the whole retained block has been redacted.
                && !text.starts_with("+++ ")
                && !text.starts_with("--- ")
                && !text[1..].trim().is_empty()
            {
                diff.body.push_str(text);
                diff.body.push('\n');
                diff.lines += 1;
            }
        }
        diff.finish_file(cfg);
        diff.finish_commit(&hash, diffs);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::NamedRoot;
    use crate::domain::RootRole;
    use crate::domain::RootSet;
    use crate::packer::globs;
    use std::io::BufReader;
    use teamy_cancellation::CancellationToken;

    #[test]
    fn deleted_private_key_markers_survive_until_redaction() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let root =
            NamedRoot::parse_cli_spec(&format!("peer={}", dir.path().display()), RootRole::Peer)?;
        let cfg = PackConfig::new("test".into(), RootSet::new(vec![root])?);
        let stream = concat!(
            "\x1efirst\ndiff --git a/source.rs b/source.rs\n",
            "--- a/source.rs\n+++ b/source.rs\n@@ -1,3 +1 @@\n",
            "------BEGIN PRIVATE KEY-----\n-private_material\n------END PRIVATE KEY-----\n",
            "+replacement\n"
        );
        let mut diffs = HashMap::new();
        CancellationToken::new().with_scope(|c| {
            KeyDiff::read_stream(stream.as_bytes(), &GlobSet::empty(), &cfg, &c, &mut diffs)
        })?;
        let excerpt = &diffs["first"];
        assert!(excerpt.contains("[REDACTED:private_key]"));
        assert!(!excerpt.contains("private_material"));
        assert!(excerpt.contains("+replacement"));
        Ok(())
    }

    #[test]
    fn stream_filters_sections_and_applies_budget_to_each_commit_by_priority() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let root =
            NamedRoot::parse_cli_spec(&format!("peer={}", dir.path().display()), RootRole::Peer)?;
        let mut cfg = PackConfig::new("test".into(), RootSet::new(vec![root])?);
        cfg.max_diff_lines_per_commit = 2;
        cfg.max_diff_line_chars = 6;
        let exclude = globs(["private/**"])?;
        let mut stream = String::from("\x1efirst\n");
        for path in [
            "trace.har",
            ".ENV.rs",
            "ignored.json",
            "private/x.rs",
            "bundle.MIN.js",
        ] {
            writeln!(stream, "diff --git a/{path} b/{path}\n+hidden")?;
        }
        stream.push_str("diff --git a/tests/test.rs b/tests/test.rs\n+test\n");
        stream.push_str(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n+one\n-two longer\n",
        );
        stream.push_str(&"+disregard\n".repeat(100_000));
        stream.push_str("\x1esecond\ndiff --git a/huge.rs b/huge.rs\n+");
        stream.push_str(&"z".repeat(MAX_FILE_BYTES + 1));
        stream.push_str("\ndiff --git a/b.rs b/b.rs\n+last\n");
        let mut diffs = HashMap::new();
        CancellationToken::new().with_scope(|c| {
            KeyDiff::read_stream(
                BufReader::new(stream.as_bytes()),
                &exclude,
                &cfg,
                &c,
                &mut diffs,
            )
        })?;
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs["first"], "@ src/a.rs\n+one\n-two l…\n");
        assert_eq!(diffs["second"], "@ b.rs\n+last\n");
        Ok(())
    }
}
