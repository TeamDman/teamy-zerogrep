use super::Files;
use super::HeadStatus;
use super::PackBudgetError;
use super::PackConfig;
use super::PackManifest;
use super::PackResult;
use super::ScanReport;
use super::T1;
use super::T2;
use super::T3;
use super::T4;
use super::T5;
use super::TokenCounter;
use super::attr;
use super::history;
use super::raw_bytes;
use super::raw_token_count;
use super::render_tree;
use super::scan_repo;
use super::unit::Unit;
use crate::domain::RootRole;
use crate::domain::SnapshotSha256;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use teamy_cancellation::CancellationScope;

fn assemble(
    cfg: &PackConfig,
    files: &mut Files,
    reports: &mut BTreeMap<String, ScanReport>,
    c: &CancellationScope,
) -> eyre::Result<Vec<Unit>> {
    let mut peers = Vec::new();
    let mut paths = vec![];
    let mut extras = vec![];
    let mut head = None;
    for root in cfg.roots.as_slice() {
        c.bail_if_cancelled()?;
        let alias = root.alias.as_str();
        let extra = root.role == RootRole::Dependency;
        let (scan, mut report) = scan_repo(root, cfg.max_data_file_bytes, c)?;
        let sha = match history::head_status(root) {
            HeadStatus::Commit(sha) => sha,
            HeadStatus::NotGitRepo | HeadStatus::UnbornHead => "unknown".into(),
            HeadStatus::GitError(error) => {
                tracing::warn!(root = alias, %error, "could not inspect git HEAD");
                report.history_error = Some(error);
                "unknown".into()
            }
        };
        let short = sha.chars().take(12).collect::<String>();
        let mut units = Vec::new();
        let mut tree = vec![];
        for (path, text) in scan {
            let rel = &path[root.snapshot_prefix.len()..];
            units.push(Unit::file(&path, rel, &text, extra));
            if extra {
                tree.push(rel.to_owned());
            } else {
                paths.push(path.clone());
            }
            eyre::ensure!(
                files.insert(path.clone(), text).is_none(),
                "ambiguous snapshot path {path}"
            );
        }
        reports.insert(alias.into(), report);
        let commits = history::collect(root, &sha, cfg, c)?;
        if extra {
            extras.push(Unit::frame(format!(
                "<repo name=\"{}\" head=\"{short}\" path_prefix=\"{}\">\n{}",
                attr(alias),
                attr(&root.snapshot_prefix),
                render_tree(&tree)
            )));
            extras.extend(units);
            if !commits.is_empty() {
                extras.push(Unit::frame("<repo_history>\n".into()));
                extras.extend(commits.into_iter().map(|x| Unit::commit(x, true)));
                extras.push(Unit::frame("</repo_history>\n".into()));
            }
            extras.push(Unit::frame("</repo>\n".into()));
        } else {
            head.get_or_insert(short);
            peers.extend(units);
            peers.extend(commits.into_iter().map(|x| Unit::commit(x, false)));
        }
    }
    peers.sort_by(|a, b| (a.tier, a.time, &a.path).cmp(&(b.tier, b.time, &b.path)));
    let mut out = vec![Unit::frame(format!(
        "<repository name=\"{}\" head=\"{}\">\n",
        attr(&cfg.name),
        head.as_deref().unwrap_or("unknown")
    ))];
    let mut peers = peers.into_iter().peekable();
    for tier in [T1, T2, T3, T4] {
        out.push(Unit::frame(format!("<{tier}>\n")));
        if tier == T1 {
            out.push(Unit::frame(render_tree(&paths)));
        }
        while let Some(u) = peers.next_if(|u| u.tier == tier) {
            out.push(u);
        }
        out.push(Unit::frame(format!("</{tier}>\n")));
    }
    if !extras.is_empty() {
        out.push(Unit::frame(format!("<{T5}>\n")));
        out.extend(extras);
        out.push(Unit::frame(format!("</{T5}>\n")));
    }
    out.push(Unit::frame("</repository>\n".into()));
    Ok(out)
}

/// # Errors
/// Reports scan and history failures, cancellation or an insufficient token budget.
pub fn pack(
    cfg: &PackConfig,
    counter: &TokenCounter,
    c: &CancellationScope,
) -> eyre::Result<PackResult> {
    let mut files = Files::new();
    let mut scan = BTreeMap::new();
    let mut units = assemble(cfg, &mut files, &mut scan, c)?;
    let mut bytes: usize = units.iter().map(|u| u.text.len()).sum();
    let mut order = units
        .iter()
        .enumerate()
        .filter_map(|(i, u)| {
            u.bucket.map(|bucket| {
                (
                    u.priority,
                    u.time,
                    Reverse(if u.path.is_empty() { 0 } else { u.text.len() }),
                    u.path.clone(),
                    i,
                    bucket,
                )
            })
        })
        .collect::<Vec<_>>();
    order.sort_unstable();
    let mut dropped = vec![];
    let mut excluded = Files::new();
    let max_tokens = cfg.max_tokens.get();
    for (_, _, _, path, i, bucket) in order {
        if counter.from_raw(raw_bytes(bytes)) <= max_tokens as usize {
            break;
        }
        bytes -= units[i].text.len();
        units[i].text.clear();
        dropped.push(bucket.to_owned());
        if let Some(text) = files.remove(&path) {
            excluded.insert(
                path,
                SnapshotSha256::of_bytes(text.strip_suffix('\n').unwrap_or(&text).as_bytes())
                    .as_str()
                    .into(),
            );
        }
    }
    let required = counter.from_raw(raw_bytes(bytes));
    if required > max_tokens as usize {
        return Err(PackBudgetError {
            required,
            max_tokens,
        }
        .into());
    }
    let mut body = String::with_capacity(bytes);
    let mut tiers = BTreeMap::new();
    for u in units {
        c.bail_if_cancelled()?;
        if !u.tier.is_empty() && !u.text.is_empty() {
            *tiers.entry(u.tier.into()).or_default() += 1;
        }
        body.push_str(&u.text);
    }
    let base_sha256 = SnapshotSha256::of_bytes(body.as_bytes());
    let manifest = PackManifest {
        repo_name: cfg.name.clone(),
        sha256: base_sha256.as_str().into(),
        raw_tokens: raw_token_count(&body),
        est_tokens: required,
        max_tokens,
        multiplier: counter.calibration.multiplier,
        tiers,
        dropped,
        scan,
        excluded_paths: excluded.keys().cloned().collect(),
    };
    Ok(PackResult {
        body,
        base_sha256,
        manifest,
        files,
        excluded_baseline_hashes: excluded,
    })
}
