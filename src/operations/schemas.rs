//! Strict SubQ output contracts. Derive required names from the actual properties at every depth.
use facet_value::VArray;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;

fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut properties = VObject::new();
    let mut required = VArray::new();
    for (name, field) in fields {
        properties.insert(name, field);
        required.push(Value::from(name));
    }
    value!({"type":"object","properties":(properties),"required":(required),"additionalProperties":false})
}

fn array(items: Value) -> Value {
    value!({"type":"array","items":(items)})
}
fn string() -> Value {
    value!({"type":"string"})
}
fn described(description: &str) -> Value {
    value!({"type":"string","description":(description)})
}
fn boolean() -> Value {
    value!({"type":"boolean"})
}
fn choices(names: &[&str]) -> Value {
    let mut items = VArray::new();
    for &name in names {
        items.push(Value::from(name));
    }
    value!({"type":"string","enum":(items)})
}

fn citation() -> Value {
    object([
        (
            "file",
            described(
                "Path exactly as shown in <file path=...> (extra repos keep their name prefix).",
            ),
        ),
        (
            "start_line",
            value!({"type":"integer","description":"1-based first line in the CURRENT file."}),
        ),
        (
            "end_line",
            value!({"type":"integer","description":"1-based last line in the CURRENT file."}),
        ),
        (
            "symbol",
            described("Enclosing function/class/constant name, or empty string."),
        ),
        (
            "quote",
            described("One or more lines copied verbatim from the file, WITHOUT the 'N| ' prefix."),
        ),
        ("why", described("One sentence: why this location matters.")),
    ])
}

fn brief(
    kinds: &[&str],
    extra: Vec<(&'static str, Value)>,
    top: Vec<(&'static str, Value)>,
) -> Value {
    let finding = object(
        [
            ("kind", choices(kinds)),
            ("claim", described("Concrete, falsifiable statement.")),
            ("detail", described("Supporting reasoning; may be empty.")),
            (
                "commits",
                array(described("Commit hash from T4_GIT_HISTORY.")),
            ),
            ("citations", array(citation())),
        ]
        .into_iter()
        .chain(extra),
    );
    object(
        [
            ("abstain", boolean()),
            (
                "abstain_reason",
                described("Why the repository lacks sufficient evidence; empty if not abstaining."),
            ),
            (
                "summary",
                described("3-6 sentence answer for a coding agent."),
            ),
            ("findings", array(finding)),
            ("plan_steps", array(string())),
        ]
        .into_iter()
        .chain(top),
    )
}

#[must_use]
pub fn surgical_brief_schema() -> Value {
    brief(
        &[
            "edit_target",
            "preserve",
            "test",
            "caller",
            "callee",
            "invariant",
            "config",
            "doc",
            "history",
        ],
        vec![],
        vec![],
    )
}
#[must_use]
pub fn verify_change_schema() -> Value {
    brief(
        &[
            "overreach",
            "parity_gap",
            "invariant_risk",
            "missing_test",
            "ok",
        ],
        vec![],
        vec![
            ("verdict", choices(&["pass", "revise"])),
            ("recommended_tests", array(string())),
        ],
    )
}
#[must_use]
pub fn blast_radius_schema() -> Value {
    brief(
        &[
            "caller",
            "contract",
            "schema",
            "config",
            "doc",
            "test",
            "cross_repo",
            "other",
        ],
        vec![("likely_breaks", boolean())],
        vec![(
            "risk_level",
            choices(&["low", "medium", "high", "critical"]),
        )],
    )
}
#[must_use]
pub fn invariants_schema() -> Value {
    brief(
        &["invariant"],
        vec![
            (
                "invariant",
                described("The unwritten rule the rest of the codebase obeys."),
            ),
            ("status", choices(&["violated", "omitted", "satisfied"])),
        ],
        vec![],
    )
}
#[must_use]
pub fn archaeology_schema() -> Value {
    brief(
        &[
            "origin",
            "bugfix",
            "workaround",
            "regression_risk",
            "rationale",
        ],
        vec![],
        vec![],
    )
}
#[must_use]
pub fn files_schema() -> Value {
    object([(
        "files",
        array(object([
            ("file", described("Repository-relative path.")),
            ("why", string()),
        ])),
    )])
}
#[must_use]
pub fn narrow_schema() -> Value {
    object([(
        "files",
        array(object([
            ("file", described("A candidate's repository-relative path.")),
            ("role", choices(&["edit", "context"])),
            ("why", string()),
        ])),
    )])
}
#[must_use]
pub fn confirm_schema() -> Value {
    object([(
        "verdicts",
        array(object([
            ("id", string()),
            ("evidence", string()),
            ("violates", boolean()),
        ])),
    )])
}
#[must_use]
pub fn compile_schema() -> Value {
    object([(
        "conditions",
        array(object([
            ("ask", string()),
            ("yes", string()),
            ("no", string()),
        ])),
    )])
}

pub const SURGICAL_BRIEF_SCHEMA: fn() -> Value = surgical_brief_schema;
pub const VERIFY_CHANGE_SCHEMA: fn() -> Value = verify_change_schema;
pub const BLAST_RADIUS_SCHEMA: fn() -> Value = blast_radius_schema;
pub const INVARIANTS_SCHEMA: fn() -> Value = invariants_schema;
pub const ARCHAEOLOGY_SCHEMA: fn() -> Value = archaeology_schema;
pub const FILES_SCHEMA: fn() -> Value = files_schema;
pub const CONFIRM_SCHEMA: fn() -> Value = confirm_schema;
pub const COMPILE_SCHEMA: fn() -> Value = compile_schema;
pub const NARROW_SCHEMA: fn() -> Value = narrow_schema;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subq::assert_strict_schema;
    #[test]
    fn all_contracts_are_strict() -> eyre::Result<()> {
        for schema in [
            SURGICAL_BRIEF_SCHEMA,
            VERIFY_CHANGE_SCHEMA,
            BLAST_RADIUS_SCHEMA,
            INVARIANTS_SCHEMA,
            ARCHAEOLOGY_SCHEMA,
            FILES_SCHEMA,
            CONFIRM_SCHEMA,
            COMPILE_SCHEMA,
            NARROW_SCHEMA,
        ] {
            assert_strict_schema(&schema())?;
        }
        Ok(())
    }
}
