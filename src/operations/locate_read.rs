use super::CallUsage;
use super::focus_pack::FocusPack;
use super::focus_pack::estimated_tokens;
use super::focus_pack::head;
use super::focus_pack::limited_file;
use super::locate_choice::LocateChoice;
use super::schemas::files_schema;
use super::schemas::narrow_schema;
use crate::domain::ReasoningEffort;
use crate::index::RepoView;
use crate::packer::render_file;
use crate::session::Ledger;
use crate::session::Message;
use crate::subq::SavantClient;
use crate::subq::SavantRequest;
use crate::subq::SavantResult;
use crate::subq::SubqError;
use crate::subq::json_schema_format;
use std::collections::BTreeSet;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::time::timeout;

const LOCATE_INSTRUCTIONS: &str = "Name the files that must be modified to carry out the task below. A change usually spans several files: the module that implements it and every module that has to change with it (callers, re-exports, settings, tests and docs where relevant). List every such file, most important first, each with a one-line reason. Never invent paths.";
const NARROW_SYSTEM: &str = "You are ZeroGrep Narrow, a read-only analysis co-processor for a coding agent.
You are given a task and the full text of the repository files a ranking pass judged most likely to matter,
best first. The ranking favours recall, so some of these files do not belong. Read all of them before deciding.
Answer only from the text you are shown. Never invent paths.

# Pace
Do NOT design or write the patch — only decide which candidate files belong and their roles, ordered most
important first. Keep internal reasoning brief and decisive.";
const NARROW_INSTRUCTIONS: &str = r#"For the task below, decide which of the candidate files belong in the answer.
- role "edit": a correct change must modify code in this file. Keep it only if you can point to what changes.
- role "context": the change edits other files, but it cannot be written correctly without reading this file
  (it defines what the edit must call, extend or stay consistent with).
Leave out every other candidate: files that are merely related, that only call or test the changed code, or that
would be nice to update. Keep as many files as the change really needs and no more. List "edit" files first,
most important first, each with a one-line reason. Use only paths from the candidates."#;

#[derive(Debug, Default)]
pub(super) struct LocateRead {
    pub choices: Vec<LocateChoice>,
    pub usage: Option<CallUsage>,
    pub error: Option<String>,
}

impl LocateRead {
    pub async fn deep(
        view: &RepoView,
        task: &str,
        order: &[String],
        effort: ReasoningEffort,
        savant: &SavantClient,
        ledger: &Ledger,
        c: &CancellationScope,
    ) -> Result<Self, SubqError> {
        let pack = FocusPack::build(view, order);
        let query = format!(
            "<query primitive=\"localize\">\n<instructions>\n{LOCATE_INSTRUCTIONS}\n</instructions>\n<task>\n{task}\n</task>\n</query>"
        );
        let request = SavantRequest {
            messages: pack.messages(&query),
            response_format: Some(json_schema_format("localization", files_schema())?),
            tag: Some("locate:read".into()),
            reasoning_effort: effort,
            ..SavantRequest::default()
        };
        let result = Self::read(savant, ledger, request, 40, c).await;
        Self::parse(result, |path| view.files.contains_key(path), false)
    }

    pub async fn precise(
        view: &RepoView,
        task: &str,
        order: &[String],
        effort: ReasoningEffort,
        savant: &SavantClient,
        ledger: &Ledger,
        c: &CancellationScope,
    ) -> Result<Self, SubqError> {
        let mut shown = BTreeSet::new();
        let mut candidates = String::from("<candidates>\n");
        let mut used = 0;
        for (i, path) in order.iter().take(16).enumerate() {
            let text = limited_file(&view.files[path], 80_000);
            let cost = estimated_tokens(&text) + 5 * text.lines().count();
            if used + cost > 360_000 && !shown.is_empty() {
                continue;
            }
            let file = render_file(path, "focus", &text);
            candidates.push_str(&file.replacen(
                "tier=\"focus\"",
                &format!("rank=\"{}\"", i + 1),
                1,
            ));
            used += cost;
            shown.insert(path.as_str());
        }
        let query = format!(
            "{candidates}</candidates>\n\n<query primitive=\"narrow\">\n<instructions>\n{NARROW_INSTRUCTIONS}\n</instructions>\n<task>\n{task}\n</task>\n</query>"
        );
        let request = SavantRequest {
            messages: vec![
                Message {
                    role: "system".into(),
                    content: NARROW_SYSTEM.into(),
                },
                Message {
                    role: "user".into(),
                    content: query,
                },
            ],
            response_format: Some(json_schema_format("narrow", narrow_schema())?),
            tag: Some("locate:narrow".into()),
            reasoning_effort: effort,
            ..SavantRequest::default()
        };
        let result = Self::read(savant, ledger, request, 260, c).await;
        Self::parse(result, |path| shown.contains(path), true)
    }

    async fn read(
        savant: &SavantClient,
        ledger: &Ledger,
        request: SavantRequest,
        deadline: u64,
        c: &CancellationScope,
    ) -> Result<SavantResult, SubqError> {
        let started = tokio::time::Instant::now();
        for _ in 0..2 {
            if let Ok(result) = timeout(
                Duration::from_secs(deadline),
                savant.complete(request.clone(), Some(ledger), c),
            )
            .await
            {
                return result;
            }
        }
        Err(SubqError::Deadline {
            deadline_s: Duration::from_secs(deadline).as_secs_f64(),
            elapsed_s: started.elapsed().as_secs_f64(),
            received_headers: false,
            reasoning_chars: 0,
            content_chars: 0,
            ttft_s: None,
        })
    }

    fn parse(
        result: Result<SavantResult, SubqError>,
        allowed: impl Fn(&str) -> bool,
        precise: bool,
    ) -> Result<Self, SubqError> {
        let mut read = Self::default();
        let response = match result {
            Ok(r) => r,
            Err(e @ (SubqError::Auth(_) | SubqError::Cancelled | SubqError::Io(_))) => {
                return Err(e);
            }
            Err(e) => {
                read.error = Some(format!(
                    "Savant read failed ({e}). Returning the Snap ranking."
                ));
                return Ok(read);
            }
        };
        read.usage = Some(CallUsage::from(&response));
        let files = response
            .parsed
            .as_ref()
            .and_then(|v| v.as_object())
            .and_then(|o| o.get("files"));
        let Some(rows) = files.and_then(|v| v.as_array()) else {
            read.error = Some("Savant returned no file list. Returning the Snap ranking.".into());
            return Ok(read);
        };
        let mut seen = BTreeSet::new();
        for row in rows {
            let Ok(mut entry) = facet_value::from_value::<LocateChoice>(row.clone()) else {
                continue;
            };
            let path = entry.file.trim().trim_matches('`');
            if path.len() != entry.file.len() {
                entry.file = String::from(path);
            }
            if allowed(&entry.file) && seen.insert(entry.file.clone()) {
                entry.why.truncate(head(&entry.why, 300).len());
                if precise {
                    let role = if entry.role.as_deref() == Some("context") {
                        "context"
                    } else {
                        "edit"
                    };
                    entry.why = format!("[{role}] {}", entry.why);
                }
                read.choices.push(entry);
            }
        }
        if precise {
            read.choices
                .sort_by_key(|v| v.role.as_deref() == Some("context"));
            if read.choices.is_empty() {
                read.error = Some("Savant kept no candidates. Returning the Snap ranking.".into());
            }
        }
        Ok(read)
    }
}
