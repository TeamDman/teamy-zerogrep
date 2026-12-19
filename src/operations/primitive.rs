use super::schemas;
use crate::subq::SubqError;
use crate::subq::json_schema_format;
use facet_value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Primitive {
    Brief,
    Blast,
    Invariants,
    Archaeology,
    Verify,
}

impl Primitive {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Brief => "surgical_brief",
            Self::Blast => "blast_radius",
            Self::Invariants => "check_invariants",
            Self::Archaeology => "git_archaeology",
            Self::Verify => "verify_change",
        }
    }
    pub(super) fn format(self) -> Result<Value, SubqError> {
        let schema = match self {
            Self::Brief => schemas::surgical_brief_schema(),
            Self::Blast => schemas::blast_radius_schema(),
            Self::Invariants => schemas::invariants_schema(),
            Self::Archaeology => schemas::archaeology_schema(),
            Self::Verify => schemas::verify_change_schema(),
        };
        json_schema_format(&format!("zerogrep_{}", self.name()), schema)
    }
    pub(super) fn query(self, task: &str) -> String {
        let instructions = match self {
            Self::Brief => {
                r"Compile a SURGICAL BRIEF so a coding agent can apply the exact fix immediately without exploratory grep/read loops.
You MUST include:
1. Every exact edit target (file + exact line range + enclosing symbol + verbatim quote of the lines to modify), checking whether a single upstream choke point or shared helper serves all consumers so the hydrated disk snippets give the agent editable code directly.
2. Every edge case, branching path, sibling code path, and implicit caller/callee that must be handled consistently so no edge-case tests fail.
3. Existing tests and invariants to preserve (and any T4_GIT_HISTORY regression constraints or T5_EXTRA_REPOS dependency contracts). Do NOT invent unrequested changes beyond what `<task>` asks for.
Be surgical and complete on edge cases: always emit 4-10 high-value findings, each with verbatim citations, plus concrete step-by-step plan_steps naming exact edits and edge cases to check."
            }
            Self::Blast => {
                r"Trace the BLAST RADIUS of the proposed change below across the ENTIRE repository (and T5_EXTRA_REPOS).
Find every downstream caller, subclass/override, cross-module or cross-repo contract, serialization schema, config file, CLI/docs mismatch and test that the change affects or will break - especially semantic dependencies that share NO keywords with the change (dynamic dispatch, registries, decorators, string-keyed lookups, re-exports, duck-typed protocols).
Mark likely_breaks=true only where behaviour actually changes for that site. Set risk_level for the change as a whole."
            }
            Self::Invariants => {
                r"Perform a NEGATIVE-SPACE invariant check of the proposed change below.
Discover the unwritten conventions the rest of the codebase consistently obeys in comparable code (auth/permission guards, error wrapping and status codes, validation, header/telemetry propagation, locking, naming, registration, deprecation, migration rules, docs/tests that always accompany such code) and report which ones the change OMITS or VIOLATES.
For every invariant cite at least 2 verified exemplar locations where the codebase obeys it, plus the violating site when it exists in the current tree. Use status violated/omitted/satisfied."
            }
            Self::Archaeology => {
                r"Perform GIT ARCHAEOLOGY for the question below by joining T4_GIT_HISTORY with the live source (T2) and tests (T3).
Reconstruct why the code is written the way it is: which commits introduced it, which bug fixes or workarounds shaped it, and which historical regression would recur if it were naively refactored. Put commit hashes exactly as they appear in T4_GIT_HISTORY in `commits`, and cite the current code those commits shaped. If the history window does not cover the origin, say so rather than guessing."
            }
            Self::Verify => {
                r#"You are ZeroGrep Verify, a fast pre-finish diff reviewer inspecting the live unified `git diff` against `<task>` and the modified files + related tests.
Check for three general failure modes and cite exact lines from the current files:
1. `overreach`: Did the diff alter ANY existing behaviour, control-flow guard, or error/lifecycle path that `<task>` did NOT ask to change?
2. `parity_gap`: Does the diff leave any sibling code path, dynamic delegation, wrapper, subclass, sync/async mirror, or comparable API in the same module inconsistent?
3. `missing_test`: Which existing test files / test functions in the repository pin the touched area and must be run?

Set `verdict` to `"revise"` ONLY if there is a concrete, verifiable `overreach` or `parity_gap` defect in the diff; otherwise set `verdict` to `"pass"`. Keep reasoning brief and decisive."#
            }
        };
        let name = self.name();
        let task = task.trim();
        format!(
            "<query primitive=\"{name}\">\n<instructions>\n{instructions}\n</instructions>\n<task>\n{task}\n</task>\n</query>"
        )
    }
}
