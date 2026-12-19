use super::SweepCondition;
use super::SweepUsage;
use super::SweptFunction;
use super::focus_pack::estimated_tokens;
use super::focus_pack::head;
use super::focus_pack::limited_file;
use super::function_view::FunctionView;
use crate::index::FileOutline;
use crate::index::RepoView;
use crate::index::numbered;
use crate::packer::attr;
use crate::session::Ledger;
use crate::subq::SNAP_MAX_QUESTIONS;
use crate::subq::SnapAnswer;
use crate::subq::SnapClient;
use crate::subq::SnapQuestion;
use crate::subq::SubqError;
use facet_value::VArray;
use facet_value::Value;
use facet_value::value;
use futures_util::StreamExt;
use futures_util::stream;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;
use std::time::Instant;
use teamy_cancellation::CancellationScope;

pub(super) const LOCATE_ASK: &str =
    "Must this file be modified to implement the change request in state.task?";
pub(super) const LOCATE_TRUE: &str = "Yes - this file must be edited as part of the change";
pub(super) const LOCATE_FALSE: &str = "No - unrelated or only tangentially related";
const LENSES: [(&str, &str, &str, &str); 3] = [
    ("must", LOCATE_ASK, LOCATE_TRUE, LOCATE_FALSE),
    (
        "impl",
        "Is behaviour that the change request in state.task alters implemented in this file?",
        "Yes - code in this file implements behaviour the change alters",
        "No - the behaviour lives elsewhere",
    ),
    (
        "diff",
        "Would the pull request that implements the change request in state.task include edits to this file?",
        "Yes - the pull request edits this file",
        "No - the pull request leaves this file untouched",
    ),
];

pub(super) fn batches(
    costs: impl Iterator<Item = usize>,
    max_tokens: usize,
    max_units: usize,
) -> Vec<Range<usize>> {
    let mut jobs = Vec::new();
    let mut used = 0;
    let mut range = 0..0;
    for cost in costs {
        if !range.is_empty() && (range.len() >= max_units || used + cost > max_tokens) {
            let next = range.end;
            jobs.push(range);
            range = next..next;
            used = 0;
        }
        used += cost;
        range.end += 1;
    }
    if !range.is_empty() {
        jobs.push(range);
    }
    jobs
}

pub(super) fn ranked(scores: &BTreeMap<String, f64>) -> Vec<String> {
    let mut result = scores.keys().cloned().collect::<Vec<_>>();
    result.sort_by(|a, b| scores[b].total_cmp(&scores[a]));
    result
}

/// Fuse the original and listwise orderings using weighted reciprocal ranks (k = 10).
#[must_use]
pub fn rrf_fuse(base: &[String], choices: &[String], weight: f64) -> Vec<String> {
    let mut scores = BTreeMap::new();
    for (paths, w) in [(base, 1.0), (choices, weight)] {
        for (rank, path) in (11_u32..).zip(paths) {
            *scores.entry(path.clone()).or_default() += w / f64::from(rank);
        }
    }
    ranked(&scores)
}

#[derive(Debug)]
pub struct SnapSweeper<'a> {
    snap: &'a SnapClient,
    pub max_workers: usize,
}

impl<'a> SnapSweeper<'a> {
    #[must_use]
    pub const fn new(snap: &'a SnapClient) -> Self {
        Self {
            snap,
            max_workers: 16,
        }
    }

    /// Each item has a fixed number of questions. Global question IDs survive shard
    /// splitting, but state indices are always regenerated relative to each half.
    async fn fan_out(
        &self,
        shards: Vec<Range<usize>>,
        width: usize,
        build: impl Fn(Range<usize>) -> (Value, Vec<SnapQuestion>) + Sync,
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(BTreeMap<usize, f64>, SweepUsage), SubqError> {
        c.bail_if_cancelled()?;
        let started = Instant::now();
        let build = &build;
        let mut tasks = stream::iter(shards)
            .map(|range| async move {
                let mut pending = vec![range];
                let mut usage = SweepUsage::default();
                let mut scores = BTreeMap::new();
                while let Some(job) = pending.pop() {
                    c.bail_if_cancelled()?;
                    let (state, questions) = build(job.clone());
                    let ids = (job.start * width)..(job.end * width);
                    let qs = ids
                        .clone()
                        .zip(questions)
                        .map(|(id, q)| (format!("q{id}"), q))
                        .collect();
                    match self.snap.decide(&state, &qs, Some(tag), ledger, c).await {
                        Ok(response) => {
                            usage.record(&response);
                            for id in ids {
                                if let Some(p) = response.noul(&format!("q{id}")) {
                                    scores.insert(id, p);
                                } else {
                                    usage.errors.push(format!(
                                        "Snap returned the wrong answer type for q{id}"
                                    ));
                                }
                            }
                        }
                        Err(SubqError::Http {
                            status: 400 | 413 | 422,
                            ..
                        }) if job.len() > 1 => {
                            let mid = job.start + job.len() / 2;
                            pending.push(mid..job.end);
                            pending.push(job.start..mid);
                        }
                        Err(e @ (SubqError::Auth(_) | SubqError::Cancelled | SubqError::Io(_))) => {
                            return Err(e);
                        }
                        Err(e) => usage.errors.push(format!("{tag} shard {job:?}: {e}")),
                    }
                }
                Ok((scores, usage))
            })
            .buffer_unordered(self.max_workers.max(1));
        let mut scores = BTreeMap::new();
        let mut usage = SweepUsage::default();
        while let Some(result) = tasks.next().await {
            let (part, stats) = result?;
            scores.extend(part);
            usage.merge(stats);
        }
        usage.errors.sort();
        usage.latency_s = started.elapsed().as_secs_f64();
        Ok((scores, usage))
    }

    /// Score every outline for a caller-supplied question.
    ///
    /// # Errors
    /// Propagates missing credentials, cancellation and ledger failures.
    #[expect(
        clippy::too_many_arguments,
        reason = "Callers supply the three independent Snap prompt strings and per-call context"
    )]
    pub async fn rank_files(
        &self,
        task: &str,
        outlines: &BTreeMap<String, FileOutline>,
        ask: &str,
        true_desc: &str,
        false_desc: &str,
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(BTreeMap<String, f64>, SweepUsage), SubqError> {
        let paths = outlines.keys().collect::<Vec<_>>();
        let costs = paths
            .iter()
            .map(|p| estimated_tokens(&outlines[*p].outline) + estimated_tokens(p) + 12);
        let jobs = batches(costs, 150_000, 240.min(SNAP_MAX_QUESTIONS));
        let build = |range: Range<usize>| {
            let mut qs = Vec::new();
            let files = paths[range].iter().enumerate().map(|(i,p)| {
                qs.push(SnapQuestion::noul(format!("Consider state.files[{i}] (id f{i}, path {p}). {ask}"),true_desc,false_desc));
                value!({"id": (format!("f{i}")), "path": (*p), "outline": (&outlines[*p].outline)})
            }).collect::<VArray>();
            (value!({"task": (task), "files": (files)}), qs)
        };
        let (scores, usage) = self.fan_out(jobs, 1, build, tag, ledger, c).await?;
        Ok((
            scores
                .into_iter()
                .map(|(i, s)| (paths[i].clone(), s))
                .collect(),
            usage,
        ))
    }

    /// Score full-source candidates through three separate edit questions.
    ///
    /// # Errors
    /// Propagates missing credentials, cancellation and ledger failures.
    pub async fn judge_lenses(
        &self,
        task: &str,
        view: &RepoView,
        paths: &[String],
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(BTreeMap<String, BTreeMap<String, f64>>, SweepUsage), SubqError> {
        let texts = paths
            .iter()
            .filter_map(|p| view.files.get(p).map(|t| (p, limited_file(t, 40_000))))
            .collect::<Vec<_>>();
        let jobs = batches(
            texts
                .iter()
                .map(|(_, t)| estimated_tokens(t) + 5 * t.lines().count()),
            120_000,
            SNAP_MAX_QUESTIONS / LENSES.len(),
        );
        let build = |range: Range<usize>| {
            let mut qs = Vec::new();
            let files = texts[range]
                .iter()
                .enumerate()
                .map(|(i, (p, text))| {
                    for (_, q, yes, no) in LENSES {
                        qs.push(SnapQuestion::noul(
                            format!("Consider state.files[{i}] (id f{i}, path {p}). {q}"),
                            yes,
                            no,
                        ));
                    }
                    value!({"id": (format!("f{i}")), "path": (*p), "source": (numbered(text))})
                })
                .collect::<VArray>();
            (value!({"task": (task), "files": (files)}), qs)
        };
        let (scores, usage) = self
            .fan_out(jobs, LENSES.len(), build, tag, ledger, c)
            .await?;
        let mut results = BTreeMap::new();
        for (i, score) in scores {
            results
                .entry(texts[i / LENSES.len()].0.clone())
                .or_insert_with(BTreeMap::new)
                .insert(LENSES[i % LENSES.len()].0.to_owned(), score);
        }
        Ok((results, usage))
    }

    /// Score numbered function bodies, optionally requiring all checklist conditions.
    ///
    /// # Errors
    /// Propagates missing credentials, cancellation and ledger failures.
    #[expect(
        clippy::too_many_arguments,
        reason = "The rule, its optional checklist, source and outline maps are distinct inputs"
    )]
    pub async fn sweep_focused(
        &self,
        predicate: &str,
        files: &BTreeMap<String, String>,
        outlines: &BTreeMap<String, FileOutline>,
        conditions: &[SweepCondition],
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(Vec<SweptFunction>, SweepUsage), SubqError> {
        let conditions = &conditions[..conditions.len().min(4)];
        let width = conditions.len() + 1;
        let rule = predicate.to_lowercase();
        let wants_types = ["class", "struct", "interface", "enum", "type "]
            .iter()
            .any(|word| rule.contains(word));
        let mut views = Vec::new();
        for (path, outline) in outlines {
            c.bail_if_cancelled()?;
            let Some(text) = files.get(path) else {
                continue;
            };
            let lines = text.lines().collect::<Vec<_>>();
            for unit in &outline.functions {
                if unit.kind != "type" || wants_types {
                    views.push(FunctionView::new(unit, &lines));
                }
            }
        }
        let (tokens, units) = if tag == "locate:hydrate" {
            (6_000, 16)
        } else {
            (4_000, 12)
        };
        let jobs = batches(views.iter().map(FunctionView::tokens), tokens, units);
        let build = |range: Range<usize>| {
            let mut qs = Vec::new();
            let functions = views[range].iter().enumerate().map(|(i,view)| {
                let who = view.who(i);
                qs.push(SnapQuestion::noul(
                    format!("{who}Does the rule in state.rule flag this function - does its own signature or body contain what the rule describes? Functions nested inside it are judged separately."),
                    "Yes - this function's own code is a clear instance of what the rule flags",
                    "No - it is not an instance, or an exemption stated in the rule applies"));
                for cond in conditions {
                    qs.push(SnapQuestion::noul(
                        format!("{who}{} Judge only this function's own signature and body; functions nested inside it are judged separately.",cond.ask),&cond.yes,&cond.no));
                }
                view.state(i)
            }).collect::<VArray>();
            (value!({"rule": (predicate), "functions": (functions)}), qs)
        };
        let (scores, usage) = self.fan_out(jobs, width, build, tag, ledger, c).await?;
        let verdicts = views
            .iter()
            .enumerate()
            .filter_map(|(i, view)| {
                let first_pass = *scores.get(&(i * width))?;
                let checks = (1..width)
                    .filter_map(|j| scores.get(&(i * width + j)).copied())
                    .collect::<Vec<_>>();
                let score = if checks.len() == conditions.len() {
                    checks
                        .iter()
                        .copied()
                        .reduce(f64::min)
                        .unwrap_or(first_pass)
                } else {
                    first_pass
                };
                Some(SweptFunction {
                    unit: view.unit.clone(),
                    score,
                    first_pass,
                    conditions: checks,
                    confirmed: None,
                    evidence: String::new(),
                })
            })
            .collect();
        Ok((verdicts, usage))
    }

    async fn choice(
        &self,
        state: String,
        pool: &[String],
        prompts: (&str, &str),
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(Vec<String>, SweepUsage), SubqError> {
        let options = pool
            .iter()
            .enumerate()
            .map(|(i, p)| (i.to_string(), p.clone()))
            .collect::<BTreeMap<_, _>>();
        let questions = BTreeMap::from([
            (
                "primary".into(),
                SnapQuestion::choice(prompts.0, options.clone())?,
            ),
            ("context".into(), SnapQuestion::choice(prompts.1, options)?),
        ]);
        let mut usage = SweepUsage::default();
        let response = match self
            .snap
            .decide(&state.into(), &questions, Some(tag), ledger, c)
            .await
        {
            Ok(resp) => resp,
            Err(e @ (SubqError::Auth(_) | SubqError::Cancelled | SubqError::Io(_))) => {
                return Err(e);
            }
            Err(e) => {
                usage.errors.push(format!("{tag}: {e}"));
                return Ok((vec![], usage));
            }
        };
        usage.record(&response);
        let mut scores = vec![0.0; pool.len()];
        for name in ["primary", "context"] {
            let Some(SnapAnswer::Choice { probabilities, .. }) = response.answers.get(name) else {
                return Ok((vec![], usage));
            };
            if probabilities.is_empty() {
                return Ok((vec![], usage));
            }
            for (i, score) in scores.iter_mut().enumerate() {
                *score += probabilities
                    .get(&i.to_string())
                    .copied()
                    .unwrap_or_default();
            }
        }
        let mut indices = (0..pool.len()).collect::<Vec<_>>();
        indices.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
        Ok((
            indices.into_iter().map(|i| pool[i].clone()).collect(),
            usage,
        ))
    }

    /// Rerank up to sixty candidates by outline.
    ///
    /// # Errors
    /// Propagates authentication, cancellation, ledger and invalid question errors.
    pub async fn choice_rerank(
        &self,
        task: &str,
        pool: &[String],
        outlines: &BTreeMap<String, FileOutline>,
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(Vec<String>, SweepUsage), SubqError> {
        if pool.len() < 4 {
            return Ok(Default::default());
        }
        let pool = &pool[..pool.len().min(60)];
        let lines = pool
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let outline = outlines
                    .get(p)
                    .map_or("", |o| head(&o.outline, 500))
                    .replace('\n', " | ");
                format!("[{i}] {p}: {outline}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let state = format!("{task}\n\nCandidate files ({}):\n{lines}", pool.len());
        self.choice(head(&state,280_000).to_owned(),pool,(
            "Which SINGLE candidate file is the primary file that must be edited to solve this task?",
            "Which candidate file contains the most critical definition, bug root cause, or logic relevant to this task?"
        ),tag,ledger,c).await
    }

    /// Rerank the leading sixteen files with up to 920,000 characters of full text.
    ///
    /// # Errors
    /// Propagates authentication, cancellation, ledger and invalid question errors.
    pub async fn fulltext_choice_rerank(
        &self,
        task: &str,
        pool: &[String],
        files: &BTreeMap<String, String>,
        tag: &str,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<(Vec<String>, SweepUsage), SubqError> {
        let mut shown = Vec::new();
        let mut blocks = Vec::new();
        let mut remaining = 920_000_usize;
        for p in pool.iter().take(16) {
            let Some(text) = files.get(p) else { continue };
            let i = shown.len();
            let snippet = head(text, 90_000);
            let mut block = format!("[{i}] <file path=\"{}\">\n{snippet}", attr(p));
            if snippet.len() < text.len() {
                let _ = write!(
                    block,
                    "\n... [truncated {} chars]",
                    text.chars().count() - 90_000
                );
            }
            block.push_str("\n</file>");
            if block.chars().count() > remaining {
                let rem = remaining.saturating_sub(200);
                if rem < 8_000 {
                    break;
                }
                block = format!(
                    "[{i}] <file path=\"{}\">\n{}\n... [truncated]\n</file>",
                    attr(p),
                    head(text, rem)
                );
            }
            remaining = remaining.saturating_sub(block.chars().count());
            shown.push(p.clone());
            blocks.push(block);
        }
        if shown.len() < 2 {
            return Ok(Default::default());
        }
        let index = shown
            .iter()
            .enumerate()
            .map(|(i, p)| format!("[{i}] {p}"))
            .collect::<Vec<_>>()
            .join("\n");
        let state = format!(
            "<issue>\n{}\n</issue>\n\n<candidates>\n{index}\n</candidates>\n\n{}",
            head(task, 16_000),
            blocks.join("\n\n")
        );
        self.choice(state,&shown,(
            "Reading the FULL source code above, which SINGLE file is the primary file that must be edited to fix this issue?",
            "Reading the FULL source code above, which file contains the most critical root-cause definition or logic for this issue?"
        ),tag,ledger,c).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shards_preserve_large_individual_items_and_rank_fusion_breaks_ties_by_path() {
        assert_eq!(
            batches([4, 6, 1, 12, 2, 1, 5].into_iter(), 10, 2),
            [0..2, 2..3, 3..4, 4..6, 6..7]
        );
        let paths = ["b".to_owned(), "a".to_owned()];
        let choices = ["a".to_owned(), "b".to_owned()];
        assert_eq!(rrf_fuse(&paths, &choices, 1.), choices);
        assert_eq!(rrf_fuse(&paths, &choices, 0.5), paths);
    }
}
