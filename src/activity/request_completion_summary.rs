use crate::daemon::DaemonReply;
use crate::operations::AskReport;
use crate::operations::CalibrateReport;
use crate::operations::LocateReport;
use crate::operations::OmniscientBrief;
use crate::operations::RouteReport;
use crate::operations::SweepReport;
use crate::operations::WarmReport;
use facet_value::Value;
use std::collections::BTreeSet;

/// Final token, route, compression, and cost metrics attached when a tracked request completes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequestCompletionSummary {
    pub route: Option<String>,
    pub repo_tokens_read: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub compressed_output_tokens: Option<usize>,
    pub cost_usd: Option<f64>,
}

impl RequestCompletionSummary {
    /// Extract telemetry metrics from a [`WarmReport`].
    #[must_use]
    pub fn from_warm(report: &WarmReport) -> Self {
        let prompt = report.usage.prompt_tokens;
        Self {
            route: Some("savant_ram".to_owned()),
            repo_tokens_read: (prompt > 0).then_some(prompt),
            cached_tokens: (prompt > 0).then_some(report.usage.cached_tokens),
            completion_tokens: (report.usage.completion_tokens > 0)
                .then_some(report.usage.completion_tokens),
            compressed_output_tokens: (prompt > 0).then_some(report.usage.completion_tokens.max(1)),
            cost_usd: Some(report.cost_usd),
        }
    }

    /// Extract telemetry metrics from an [`OmniscientBrief`].
    #[must_use]
    pub fn from_brief(report: &OmniscientBrief) -> Self {
        let read = report.usage.prompt_tokens;
        let out_tokens =
            (read > 0).then(|| (report.to_markdown(32_000).chars().count() / 4).max(1));
        let route = report
            .route
            .as_ref()
            .map(|r| r.route.clone())
            .or_else(|| {
                report
                    .cache
                    .get("mode")
                    .and_then(Value::as_string)
                    .map(|mode| mode.as_str().to_owned())
            })
            .or_else(|| Some("savant_ram".to_owned()));
        Self {
            route,
            repo_tokens_read: (read > 0).then_some(read),
            cached_tokens: (read > 0).then_some(report.usage.cached_tokens),
            completion_tokens: (report.usage.completion_tokens > 0)
                .then_some(report.usage.completion_tokens),
            compressed_output_tokens: out_tokens,
            cost_usd: (report.usage.cost_usd > 0.0 || read > 0).then_some(report.usage.cost_usd),
        }
    }

    /// Extract telemetry metrics from a [`LocateReport`].
    #[must_use]
    pub fn from_locate(report: &LocateReport) -> Self {
        let (savant_read, savant_cached, savant_comp) =
            report.savant.as_ref().map_or((0, 0, 0), |usage| {
                (
                    usage.prompt_tokens,
                    usage.cached_tokens,
                    usage.completion_tokens,
                )
            });
        let read = report.snap.input_tokens.saturating_add(savant_read);
        let out_tokens = (read > 0).then(|| (report.to_markdown().chars().count() / 4).max(1));
        let route = if report.savant.is_some() {
            "snap+savant"
        } else {
            "snap"
        };
        Self {
            route: Some(route.to_owned()),
            repo_tokens_read: (read > 0).then_some(read),
            cached_tokens: (read > 0).then_some(savant_cached),
            completion_tokens: (savant_comp > 0).then_some(savant_comp),
            compressed_output_tokens: out_tokens,
            cost_usd: (report.cost_usd > 0.0 || read > 0).then_some(report.cost_usd),
        }
    }

    /// Extract telemetry metrics from a [`SweepReport`].
    #[must_use]
    pub fn from_sweep(report: &SweepReport) -> Self {
        let read = report
            .snap
            .input_tokens
            .saturating_add(report.confirm_tokens);
        let out_tokens = (read > 0).then(|| {
            (report
                .to_markdown(&report.rule, &BTreeSet::new())
                .chars()
                .count()
                / 4)
            .max(1)
        });
        let route = if report.mode.is_empty() {
            "snap".to_owned()
        } else {
            report.mode.clone()
        };
        Self {
            route: Some(route),
            repo_tokens_read: (read > 0).then_some(read),
            cached_tokens: (read > 0).then_some(0),
            completion_tokens: None,
            compressed_output_tokens: out_tokens,
            cost_usd: (report.cost_usd > 0.0 || read > 0).then_some(report.cost_usd),
        }
    }

    /// Extract telemetry metrics from an [`AskReport`].
    #[must_use]
    pub fn from_ask(report: &AskReport) -> Self {
        match report {
            AskReport::Brief(brief) => Self::from_brief(brief),
            AskReport::Locate { route, result, .. } => {
                let mut summary = Self::from_locate(result);
                if !route.route.is_empty() {
                    summary.route = Some(route.route.clone());
                }
                summary
            }
            AskReport::Sweep { route, result, .. } => {
                let mut summary = Self::from_sweep(result);
                if !route.route.is_empty() {
                    summary.route = Some(route.route.clone());
                }
                summary
            }
        }
    }

    /// Extract telemetry metrics from a [`RouteReport`].
    #[must_use]
    pub fn from_route(report: &RouteReport) -> Self {
        Self {
            route: Some(report.route.route.clone()),
            ..Self::default()
        }
    }

    /// Extract telemetry metrics from a [`CalibrateReport`].
    #[must_use]
    pub fn from_calibrate(_report: &CalibrateReport) -> Self {
        Self {
            route: Some("savant_ram".to_owned()),
            ..Self::default()
        }
    }

    /// Extract telemetry metrics from any [`DaemonReply`].
    #[must_use]
    pub fn from_daemon_reply(reply: &DaemonReply) -> Self {
        match reply {
            DaemonReply::Warm(report) => Self::from_warm(report),
            DaemonReply::Ask(report) => Self::from_ask(report),
            DaemonReply::Locate(report) => Self::from_locate(report),
            DaemonReply::Sweep(report) => Self::from_sweep(report),
            DaemonReply::Brief(report) => Self::from_brief(report),
            DaemonReply::Route(report) => Self::from_route(report),
            DaemonReply::Calibrate(report) => Self::from_calibrate(report),
            _ => Self::default(),
        }
    }
}
