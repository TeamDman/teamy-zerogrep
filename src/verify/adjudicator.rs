use super::Adjudication;
use super::AdjudicationOutcome;
use super::RouteInfo;
use super::extract_pattern;
use super::local_search::bare_name;
use super::local_search::executable;
use crate::operations::VerifiedFinding;
use crate::session::Ledger;
use crate::subq::SNAP_MAX_QUESTIONS;
use crate::subq::SnapAnswer;
use crate::subq::SnapClient;
use crate::subq::SnapQuestion;
use crate::subq::SnapResponse;
use crate::subq::SubqError;
use crate::subq::compact_state;
use facet_value::VArray;
use facet_value::Value;
use facet_value::value;
use std::collections::BTreeMap;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

const SEVERITIES: [&str; 4] = ["Low", "Medium", "High", "Critical"];
const ROUTES: [(&str, &str); 4] = [
    (
        "local_rg",
        "A lookup: where one named symbol, file or exact string is defined or used - a plain text search answers it",
    ),
    (
        "locate",
        "A change to make (bug report, feature request, refactor, behaviour change): the need is WHICH FILES have to be edited",
    ),
    (
        "sweep",
        "An audit with no change requested: list EVERY existing function that matches a rule, property or pattern described in words",
    ),
    (
        "savant_ram",
        "A question to explain: why code is the way it is, its git history, the architecture, unwritten invariants, or what else a change would break",
    ),
];
const PRIMITIVES: [(&str, &str); 4] = [
    (
        "surgical_brief",
        "General architecture question or starting a task: minimal edit targets, callers, tests, and plan",
    ),
    (
        "blast_radius",
        "Impact analysis: what callers, contracts, schemas, configs, or tests a diff or refactor will break",
    ),
    (
        "check_invariants",
        "Negative-space convention check: what unwritten repository conventions a change omits or violates",
    ),
    (
        "git_archaeology",
        "History question: why code is written this way, originating commits, or past bug fixes",
    ),
];

#[derive(Debug, Clone)]
pub struct Adjudicator {
    pub relevance_min: f64,
    pub support_min: f64,
    pub sufficient_min: f64,
    pub local_confidence: f64,
}

impl Default for Adjudicator {
    fn default() -> Self {
        Self {
            relevance_min: 0.45,
            support_min: 0.50,
            sufficient_min: 0.40,
            local_confidence: 0.50,
        }
    }
}

fn route_questions() -> Result<BTreeMap<String, SnapQuestion>, SubqError> {
    let options = |pairs: [(&str, &str); 4]| {
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    };
    Ok(BTreeMap::from([
        (
            "route".into(),
            SnapQuestion::choice(
                "Which retrieval strategy should handle this coding-agent query about the repository?",
                options(ROUTES),
            )?,
        ),
        (
            "primitive".into(),
            SnapQuestion::choice(
                "If handled by whole-repository Savant Repo-RAM, which specialized ZeroGrep primitive best fits this task?",
                options(PRIMITIVES),
            )?,
        ),
    ]))
}

fn fallback(probabilities: &BTreeMap<String, f64>) -> &'static str {
    if !ROUTES
        .iter()
        .any(|(key, _)| probabilities.contains_key(*key))
    {
        return "savant_ram";
    }
    // Round into probability bands before comparing. In a tie keep the cheaper route.
    ["locate", "sweep", "savant_ram"]
        .into_iter()
        .min_by(|a, b| {
            let band = |k: &str| {
                (probabilities.get(k).copied().unwrap_or_default() * 10.0).round_ties_even()
            };
            band(b).total_cmp(&band(a))
        })
        .unwrap_or("savant_ram")
}

fn evidence(i: usize, finding: &VerifiedFinding) -> Value {
    let citations = finding
        .citations
        .iter()
        .take(3)
        .map(|c| {
            let snippet = c
                .snippet
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&c.quote);
            value!({
                "location": (format!("{}:{}-{}", c.file, c.start_line, c.end_line)),
                "snippet": (snippet.chars().take(2500).collect::<String>())
            })
        })
        .collect::<VArray>();
    value!({
        "id": (format!("i{i}")),
        "kind": (&finding.kind),
        "claim": (&finding.claim),
        "detail": (finding.detail.chars().take(600).collect::<String>()),
        "commits": (VArray::from_iter(finding.commits.iter().take(5))),
        "evidence": (citations)
    })
}

fn finding_questions(
    indices: std::ops::Range<usize>,
    severity: bool,
) -> Result<BTreeMap<String, SnapQuestion>, SubqError> {
    let mut questions = BTreeMap::new();
    for i in indices {
        questions.insert(format!("rel_{i}"), SnapQuestion::noul(
            format!("Consider item i{i} in state.items. Is it directly required to answer or fix the task?"),
            "Direct dependency, caller, invariant, test or edit target for the task",
            "Tangential, generic or unrelated to the task",
        ));
        questions.insert(format!("sup_{i}"), SnapQuestion::noul(
            format!("Consider item i{i} in state.items. Does its quoted evidence actually support its claim?"),
            "The verbatim evidence substantiates the claim",
            "The evidence is missing, unrelated, or contradicts the claim",
        ));
        if severity {
            questions.insert(format!("sev_{i}"), SnapQuestion::score(
                format!("Consider item i{i} in state.items. How severe is this invariant risk if shipped?"),
                SEVERITIES.map(String::from).into(),
            )?);
        }
    }
    questions.insert(
        "sufficient_evidence".into(),
        SnapQuestion::noul(
            "Taken together, do the verified items provide sufficient evidence to answer the task?",
            "Sufficient grounded evidence to act on",
            "Evidence is insufficient; the repository may not contain what the task asks about",
        ),
    );
    Ok(questions)
}

fn rounded(value: f64) -> f64 {
    (value * 10_000.0).round_ties_even() / 10_000.0
}

impl Adjudicator {
    /// Select exact searches before asking for authentication or loading a session.
    pub async fn local_route(task: &str, patterns: bool) -> Option<RouteInfo> {
        if patterns
            && extract_pattern(task).is_some()
            && spawn_blocking(|| executable("ast-grep").is_some())
                .await
                .unwrap_or(false)
        {
            return Some(RouteInfo {
                route: "ast_grep".into(),
                confidence: Some(1.0),
                reason: "the query carries an ast-grep pattern".into(),
                ..RouteInfo::default()
            });
        }
        bare_name(task).map(|_| RouteInfo {
            route: "local_rg".into(),
            fallback: "locate".into(),
            confidence: Some(1.0),
            reason: "the query is a single name: exact search first".into(),
            ..RouteInfo::default()
        })
    }

    /// # Errors
    /// Propagates authentication, cancellation and permanent client errors.
    pub async fn route_query(
        &self,
        task: &str,
        repo_summary: &str,
        patterns: bool,
        snap: Option<&SnapClient>,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<RouteInfo, SubqError> {
        c.bail_if_cancelled()?;
        if let Some(local) = Self::local_route(task, patterns).await {
            return Ok(local);
        }
        if let Some(snap) = snap {
            return self.route_snap(task, repo_summary, snap, ledger, c).await;
        }
        Ok(RouteInfo {
            reason: "Snap unavailable; defaulting to warm Repo-RAM".into(),
            ..RouteInfo::default()
        })
    }

    /// Bypass the shape rules when a local search has already come up empty.
    pub(crate) async fn route_snap(
        &self,
        task: &str,
        repo_summary: &str,
        snap: &SnapClient,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<RouteInfo, SubqError> {
        let state = value!({"task": (task), "repository": (repo_summary.chars().take(4000).collect::<String>())});
        let response = match snap
            .decide(&state, &route_questions()?, Some("route"), ledger, c)
            .await
        {
            Ok(response) => response,
            Err(error) if error.is_non_retryable() => return Err(error),
            Err(error) => {
                return Ok(RouteInfo {
                    reason: format!("Snap router error: {error}")
                        .chars()
                        .take(300)
                        .collect(),
                    ..RouteInfo::default()
                });
            }
        };
        Ok(self.pick_route(response))
    }

    fn pick_route(&self, mut response: SnapResponse) -> RouteInfo {
        let mut info = RouteInfo {
            used_snap: true,
            latency_s: rounded(response.latency_s),
            ..RouteInfo::default()
        };
        let Some(SnapAnswer::Choice {
            choice,
            probabilities,
            confidence,
        }) = response.answers.remove("route")
        else {
            info.reason = "Snap router reply carried no route; defaulting to warm Repo-RAM".into();
            return info;
        };
        info.confidence = confidence.or_else(|| probabilities.get(&choice).copied());
        info.reason = "Snap choice".into();
        match choice.as_str() {
            "local_rg" if info.confidence.is_none_or(|v| v < self.local_confidence) => {
                info.route = fallback(&probabilities).into();
                info.reason = format!(
                    "local_rg confidence below {}. Took {}",
                    self.local_confidence, info.route
                );
            }
            "local_rg" => {
                info.route = choice;
                info.fallback = fallback(&probabilities).into();
            }
            "locate" | "sweep" | "savant_ram" => info.route = choice,
            _ => info.reason = format!("unknown route {choice:?}; escalated"),
        }
        info.probabilities = probabilities;
        if info.route == "savant_ram"
            && let Some(SnapAnswer::Choice { choice, .. }) = response.answers.remove("primitive")
            && PRIMITIVES.iter().any(|(name, _)| *name == choice)
        {
            info.primitive = Some(choice);
        }
        info
    }

    /// Ask one sufficiency question per bounded batch, then apply the thresholds globally.
    ///
    /// # Errors
    /// Propagates malformed answers, cancellation, authentication and permanent client errors.
    #[expect(
        clippy::too_many_arguments,
        reason = "the decision includes optional client and ledger plus explicit cancellation"
    )]
    pub async fn adjudicate_findings(
        &self,
        task: &str,
        findings: Vec<VerifiedFinding>,
        primitive: &str,
        score_severity: bool,
        snap: Option<&SnapClient>,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<AdjudicationOutcome, SubqError> {
        c.bail_if_cancelled()?;
        let Some(snap) = snap else {
            return Ok(AdjudicationOutcome::skipped(
                findings,
                "Snap unavailable; Gate 2 skipped".into(),
            ));
        };
        let max_items = (SNAP_MAX_QUESTIONS - 1) / if score_severity { 3 } else { 2 };
        let tag = format!("adjudicate:{primitive}");
        let mut combined = SnapResponse::default();
        // Stable indices let us merge answers without renumbering their keys. Even an
        // empty list receives a sufficiency check, as an explicit abstention signal.
        for start in (0..findings.len().max(1)).step_by(max_items) {
            let indices = start..findings.len().min(start + max_items);
            let items = indices
                .clone()
                .map(|i| evidence(i, &findings[i]))
                .collect::<VArray>();
            let questions = finding_questions(indices, score_severity)?;
            let state = compact_state(
                &value!({"task": (task), "primitive": (primitive), "items": (items)}),
                600_000,
            )?;
            let mut response = match snap.decide(&state, &questions, Some(&tag), ledger, c).await {
                Ok(response) => response,
                // Skipping a malformed decision would keep findings without both scores.
                Err(error @ SubqError::Parse(_)) => return Err(error),
                Err(error) if error.is_non_retryable() => return Err(error),
                Err(error) => {
                    return Ok(AdjudicationOutcome::skipped(
                        findings,
                        format!("Snap error; Gate 2 skipped: {error}")
                            .chars()
                            .take(300)
                            .collect(),
                    ));
                }
            };
            // One sufficient batch supplies enough evidence even if others do not.
            if combined.noul("sufficient_evidence") > response.noul("sufficient_evidence") {
                response.answers.remove("sufficient_evidence");
            }
            combined.answers.append(&mut response.answers);
            combined.latency_s += response.latency_s;
            combined.cost_usd += response.cost_usd;
        }
        Ok(self.filter(findings, &combined))
    }

    fn filter(
        &self,
        findings: Vec<VerifiedFinding>,
        response: &SnapResponse,
    ) -> AdjudicationOutcome {
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        for (i, mut finding) in findings.into_iter().enumerate() {
            let rel = response.noul(&format!("rel_{i}"));
            let sup = response.noul(&format!("sup_{i}"));
            finding.relevance = rel.map(rounded);
            finding.support = sup.map(rounded);
            if let Some(SnapAnswer::Score { score, legend, .. }) =
                response.answers.get(&format!("sev_{i}"))
            {
                let rank = score.round_ties_even();
                let level = if rank < 1.0 {
                    0
                } else if rank < 2.0 {
                    1
                } else if rank < 3.0 {
                    2
                } else {
                    3
                };
                finding.severity_score = Some((score * 1000.0).round_ties_even() / 1000.0);
                finding.severity = Some(
                    legend
                        .get(&rank.to_string())
                        .cloned()
                        .unwrap_or_else(|| SEVERITIES[level].into()),
                );
            }
            if rel.is_some_and(|v| v >= self.relevance_min)
                && sup.is_some_and(|v| v >= self.support_min)
            {
                kept.push(finding);
            } else {
                dropped.push(finding);
            }
        }
        let sufficient = response.noul("sufficient_evidence");
        let max_rel = kept.iter().filter_map(|f| f.relevance).fold(0.0, f64::max);
        let strong = kept
            .iter()
            .filter(|f| {
                f.relevance.is_some_and(|r| r >= 0.60) && f.support.is_some_and(|s| s >= 0.60)
            })
            .count();
        let abstain_reason = if kept.is_empty() {
            "no grounded findings survived Snap 1.3 adjudication".into()
        } else if let Some(prob) = sufficient.filter(|v| *v < self.sufficient_min)
            && max_rel < 0.70
            && strong < 2
        {
            format!(
                "Snap 1.3 sufficient_evidence={prob:.2} < {} (max_rel={max_rel:.2}, strong={strong})",
                self.sufficient_min
            )
        } else {
            String::new()
        };
        AdjudicationOutcome {
            info: Adjudication {
                adjudicated: true,
                sufficient_evidence: sufficient.map(rounded),
                dropped_findings: dropped.len(),
                kept_findings: kept.len(),
                snap_latency_s: rounded(response.latency_s),
                snap_cost_usd: response.cost_usd,
                note: String::new(),
            },
            kept,
            dropped,
            abstain: !abstain_reason.is_empty(),
            abstain_reason,
        }
    }
}

#[test]
fn incomplete_scores_drop_findings() {
    let mut response = SnapResponse::default();
    for key in ["rel_0", "sup_1"] {
        response
            .answers
            .insert(key.into(), SnapAnswer::Noul { noul: 1.0 });
    }
    let outcome = Adjudicator::default().filter(vec![VerifiedFinding::default(); 2], &response);
    assert!(outcome.kept.is_empty());
    assert_eq!(outcome.dropped.len(), 2);
    assert!(outcome.abstain);
}
