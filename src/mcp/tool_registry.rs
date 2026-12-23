use super::tool_parameter::ToolParameter;
use facet_value::VArray;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;

#[derive(Debug)]
pub(super) struct ToolDefinition {
    pub name: &'static str,
    description: &'static str,
    pub required: &'static [&'static str],
    optional: &'static [&'static str],
    pub analysis: bool,
}

impl ToolDefinition {
    const fn local(
        name: &'static str,
        description: &'static str,
        required: &'static [&'static str],
        optional: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            description,
            required,
            optional,
            analysis: false,
        }
    }

    const fn analysis(
        name: &'static str,
        description: &'static str,
        required: &'static [&'static str],
        optional: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            description,
            required,
            optional,
            analysis: true,
        }
    }

    pub fn parameters(&self) -> impl Iterator<Item = &'static str> {
        let common: &[&str] = if self.analysis {
            &["session_id", "roots", "dep_roots", "effort"]
        } else {
            &[]
        };
        self.required
            .iter()
            .chain(self.optional)
            .chain(common)
            .copied()
    }

    fn describe(&self) -> Value {
        let properties: VObject = self
            .parameters()
            .map(|name| (name, ToolParameter::named(name).schema(name)))
            .collect();
        let mut schema = VObject::new();
        schema.insert("type", "object");
        schema.insert("properties", properties);
        schema.insert("required", VArray::from(self.required));
        schema.insert("additionalProperties", false);
        value!({"name":(self.name), "description":(self.description), "inputSchema":(schema)})
    }
}

const TOOLS: &[ToolDefinition] = &[
    ToolDefinition::local(
        "zerogrep_version",
        "Inspect the running teamy-zerogrep binary version, git revision, build timestamp, PID, and executable path.",
        &[],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_login",
        "Acquire the configured SubQ credential for this process. Takes no secrets as arguments.",
        &[],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_auth_status",
        "Inspect the credential provider and login status without acquiring a credential.",
        &[],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_logout",
        "Forget the current SubQ credential.",
        &[],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_session_create",
        "Save a named snapshot from peer roots and optional dependency roots. Works offline.",
        &["session_id", "roots"],
        &["dep_roots", "max_tokens", "no_git_history"],
    ),
    ToolDefinition::local(
        "zerogrep_session_list",
        "List persisted session IDs offline.",
        &[],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_session_status",
        "Inspect roots, prefix hash, prompt cache key, usage and pending deltas.",
        &["session_id"],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_session_add_root",
        "Add a peer or dependency as ALIAS=absolute_path. Warm sessions append a delta unless repack is true. Use promote_to for automatic sessions.",
        &["session_id", "root"],
        &["role", "repack", "promote_to"],
    ),
    ToolDefinition::local(
        "zerogrep_session_remove_root",
        "Remove a root by alias. Warm sessions append deletion deltas to preserve cache hits (prior content remains in the frozen prefix); set repack=true to rebuild and scrub removed content. Use promote_to to save as a new session.",
        &["session_id", "alias"],
        &["repack", "promote_to"],
    ),
    ToolDefinition::local(
        "zerogrep_session_compact",
        "Rebuild the snapshot and clear deltas. This can change the cache key.",
        &["session_id"],
        &[],
    ),
    ToolDefinition::local(
        "zerogrep_session_delete",
        "Delete a persisted session and forget its task and sweep history.",
        &["session_id"],
        &[],
    ),
    ToolDefinition::analysis(
        "zerogrep_warm",
        "Send the snapshot and current deltas to SubQ to warm the prompt cache.",
        &[],
        &[],
    ),
    ToolDefinition::analysis(
        "zerogrep_smart_query",
        "Ask a repository question. Bare symbols and backticked ast-grep patterns try local search first. Other queries and misses require zerogrep_login.",
        &["task"],
        &[],
    ),
    ToolDefinition::analysis(
        "zerogrep_surgical_brief",
        "Plan a change with grounded source snippets, callers, tests and historical constraints.",
        &["task"],
        &[],
    ),
    ToolDefinition::analysis(
        "zerogrep_verify_change",
        "Review a supplied diff or the working tree. Omit task to reuse this session's latest surgical brief.",
        &[],
        &["task", "diff"],
    ),
    ToolDefinition::analysis(
        "zerogrep_blast_radius",
        "Trace the callers, contracts and tests affected by a plan or the working tree diff.",
        &[],
        &["diff_or_plan"],
    ),
    ToolDefinition::analysis(
        "zerogrep_check_invariants",
        "Find conventions a plan or the working tree diff may violate, with verified examples.",
        &[],
        &["diff_or_plan"],
    ),
    ToolDefinition::analysis(
        "zerogrep_git_archaeology",
        "Explain a symbol or design decision using Git history and current source.",
        &["symbol_or_question"],
        &[],
    ),
    ToolDefinition::analysis(
        "zerogrep_locate",
        "Rank files for a change. Set deep=false to skip the focused read, precise=true to rerank or hydrate=true for source and tests.",
        &["task"],
        &["deep", "precise", "hydrate", "max_files"],
    ),
    ToolDefinition::analysis(
        "zerogrep_sweep",
        "Check every function against a rule, optionally under a path prefix. Set confirm=true to recheck findings. Follow-ups highlight new matches.",
        &["rule"],
        &["under", "confirm"],
    ),
];

pub(super) fn list() -> Value {
    let tools: VArray = TOOLS.iter().map(ToolDefinition::describe).collect();
    value!({"tools":(tools)})
}

pub(super) fn lookup(name: &str) -> eyre::Result<&'static ToolDefinition> {
    TOOLS
        .iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| eyre::eyre!("Unknown tool. Call tools/list for available tools."))
}
