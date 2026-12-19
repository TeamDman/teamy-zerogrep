use super::LocatedFile;
use super::SnapSweeper;
use super::SweepUsage;
use super::locate_read::LocateRead;
use super::snap_sweeper::ranked;
use super::snap_sweeper::rrf_fuse;
use crate::index::RepoView;
use crate::index::defining_files;
use crate::index::expand_graph_neighbors;
use crate::index::mentioned_files;
use crate::session::Ledger;
use crate::subq::SubqError;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use teamy_cancellation::CancellationScope;

/// Keep a single order beside the evidence for each file, including files recovered
/// by a local signal and files promoted by a later listwise choice.
#[derive(Debug, Default)]
pub(super) struct LocateRanking {
    pub order: Vec<String>,
    pub files: BTreeMap<String, LocatedFile>,
    pub skeleton: Vec<String>,
}

impl LocateRanking {
    pub fn nominate(
        view: &RepoView,
        task: &str,
        scores: BTreeMap<String, f64>,
        c: &CancellationScope,
    ) -> eyre::Result<Self> {
        let skeleton = ranked(&scores);
        let mut result = Self {
            skeleton,
            ..Self::default()
        };
        for (path, score) in scores {
            result.files.insert(
                path.clone(),
                LocatedFile {
                    path,
                    skeleton_score: score,
                    score,
                    ..LocatedFile::default()
                },
            );
        }
        let leaders = result.skeleton.iter().take(16).cloned().collect::<Vec<_>>();
        result.include("skeleton", leaders, 16);
        let mut code = view.outline_texts();
        code.retain(|p, _| !matches!(view.outlines[p].language.as_str(), "prose" | "other"));
        if code.is_empty() {
            code = view.outline_texts();
        }
        let mentions = mentioned_files(task, &view.files.keys().cloned().collect::<Vec<_>>());
        let symbols = defining_files(task, &code);
        let lexical = view
            .lexical(c)?
            .rank(task, 24)
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| code.contains_key(p))
            .collect();
        let mut seen = BTreeSet::new();
        let seeds = [&mentions, &symbols, &result.order]
            .into_iter()
            .flat_map(|group| group.iter().take(4))
            .filter(|p| seen.insert(*p))
            .cloned()
            .collect::<Vec<_>>();
        c.bail_if_cancelled()?;
        let graph = expand_graph_neighbors(&seeds, &view.files, &view.outline_texts(), task, 12, 6)
            .into_iter()
            .map(|(p, _, _)| p)
            .filter(|p| code.contains_key(p))
            .collect();
        result.include("mention", mentions, 4);
        result.include("symbol", symbols, 4);
        result.include("lexical", lexical, 6);
        result.include("graph", graph, 6);
        Ok(result)
    }

    fn include(&mut self, signal: &str, paths: Vec<String>, mut cap: usize) {
        for path in paths {
            let file = self
                .files
                .entry(path.clone())
                .or_insert_with(|| LocatedFile {
                    path: path.clone(),
                    ..LocatedFile::default()
                });
            if file.nominated_by.is_empty() {
                if cap == 0 {
                    continue;
                }
                cap -= 1;
                self.order.push(path);
            }
            file.nominated_by.push(signal.into());
        }
    }

    pub fn focus_order(&self) -> Vec<String> {
        let mut paths = self
            .order
            .iter()
            .filter(|p| {
                self.files[*p]
                    .nominated_by
                    .iter()
                    .any(|s| s == "mention" || s == "symbol")
            })
            .take(8)
            .cloned()
            .collect::<Vec<_>>();
        let rest = self
            .skeleton
            .iter()
            .filter(|p| !paths.contains(p))
            .cloned()
            .collect::<Vec<_>>();
        paths.extend(rest);
        paths
    }

    pub fn judge(&mut self, lenses: BTreeMap<String, BTreeMap<String, f64>>) {
        if lenses.is_empty() {
            // A purely local nomination has no probability. If every lens failed,
            // only keep files that have actual skeleton scores to fall back on.
            let scored = self.skeleton.iter().collect::<BTreeSet<_>>();
            self.order.retain(|p| scored.contains(p));
            self.order.sort_by(|a, b| {
                self.files[b]
                    .skeleton_score
                    .total_cmp(&self.files[a].skeleton_score)
                    .then_with(|| a.cmp(b))
            });
            return;
        }
        self.order.retain(|p| lenses.contains_key(p));
        for (path, values) in lenses {
            let Some(file) = self.files.get_mut(&path) else {
                continue;
            };
            file.score = values
                .values()
                .copied()
                .reduce(f64::max)
                .unwrap_or(file.skeleton_score);
            file.lenses = values;
        }
        let mean = |f: &LocatedFile| {
            f.lenses.values().sum::<f64>()
                / f64::from(u32::try_from(f.lenses.len()).unwrap_or(1).max(1))
        };
        self.order.sort_by(|a, b| {
            let (left, right) = (&self.files[a], &self.files[b]);
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| mean(right).total_cmp(&mean(left)))
                .then_with(|| right.skeleton_score.total_cmp(&left.skeleton_score))
                .then_with(|| a.cmp(b))
        });
    }

    pub async fn rerank(
        &mut self,
        sweeper: &SnapSweeper<'_>,
        task: &str,
        view: &RepoView,
        ledger: &Ledger,
        c: &CancellationScope,
    ) -> Result<SweepUsage, SubqError> {
        let mut usage = SweepUsage::default();
        if self.order.len() >= 4 {
            let pool = self
                .order
                .iter()
                .chain(self.skeleton.iter().filter(|p| !self.order.contains(p)))
                .take(60)
                .cloned()
                .collect::<Vec<_>>();
            let (choices, stats) = sweeper
                .choice_rerank(
                    task,
                    &pool,
                    &view.outlines,
                    "locate:choice",
                    Some(ledger),
                    c,
                )
                .await?;
            usage.merge(stats);
            if !choices.is_empty() {
                self.order = rrf_fuse(&pool, &choices, 0.5);
            }
        }
        let (choices, stats) = sweeper
            .fulltext_choice_rerank(
                task,
                &self.order,
                &view.files,
                "locate:ft_choice",
                Some(ledger),
                c,
            )
            .await?;
        usage.merge(stats);
        if !choices.is_empty() {
            let (base, rest): (Vec<_>, Vec<_>) =
                self.order.drain(..).partition(|p| choices.contains(p));
            self.order = rrf_fuse(&base, &choices, 0.75);
            self.order.extend(rest);
        }
        Ok(usage)
    }

    pub fn select(&mut self, read: &LocateRead, precise: bool) -> Vec<LocatedFile> {
        let mut by_score = self.order.clone();
        by_score.sort_by(|a, b| {
            self.files[b]
                .score
                .total_cmp(&self.files[a].score)
                .then_with(|| a.cmp(b))
        });
        let mut selected = BTreeSet::new();
        for (i, path) in by_score.iter().enumerate() {
            let score = self.files[path].score;
            if i == 0 || score >= 0.20 || (i < 4 && score >= 0.02) {
                selected.insert(path.clone());
            }
        }
        selected.extend(self.order.first().cloned());
        let mut why = read
            .choices
            .iter()
            .map(|v| (v.file.clone(), v.why.clone()))
            .collect::<BTreeMap<_, _>>();
        let mut paths = self.order.clone();
        if precise && !why.is_empty() {
            paths = read.choices.iter().map(|v| v.file.clone()).collect();
            self.order.retain(|p| !why.contains_key(p));
            self.order.splice(0..0, paths.clone());
        } else {
            paths.retain(|p| selected.contains(p) || why.contains_key(p));
            paths.sort_by_key(|p| !(selected.contains(p) && why.contains_key(p)));
            paths.extend(why.keys().filter(|p| !self.order.contains(p)).cloned());
        }
        paths
            .into_iter()
            .map(|path| {
                let mut file = self.files.get(&path).cloned().unwrap_or_default();
                file.source = match why.remove(&path) {
                    Some(reason) => {
                        file.why = reason;
                        if selected.contains(&path) || precise {
                            "snap+savant"
                        } else {
                            "savant"
                        }
                    }
                    None => "snap",
                }
                .into();
                file.path = path;
                file
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_lenses_require_real_skeleton_scores() {
        let mut ranking = LocateRanking::default();
        ranking.include("mention", vec!["script.py".into()], 4);
        ranking.judge(BTreeMap::new());
        assert_eq!(ranking.select(&LocateRead::default(), false).len(), 0);
    }
}
