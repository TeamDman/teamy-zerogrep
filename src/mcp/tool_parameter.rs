use facet_value::VArray;
use facet_value::Value;
use facet_value::value;

/// Shared parameter types for discovery and the untrusted tool-call boundary.
#[derive(Clone, Copy, Debug)]
pub(super) enum ToolParameter {
    Text,
    Boolean,
    Count,
    Roots,
    Choice(&'static [&'static str]),
}

impl ToolParameter {
    pub fn named(name: &str) -> Self {
        match name {
            "dep_roots" | "roots" => Self::Roots,
            "role" => Self::Choice(&["peer", "dependency"]),
            "effort" => Self::Choice(&["low", "high", "max"]),
            "max_files" | "max_tokens" => Self::Count,
            "no_git_history" | "repack" | "deep" | "precise" | "hydrate" | "confirm" => {
                Self::Boolean
            }
            _ => Self::Text,
        }
    }

    pub fn schema(self, name: &str) -> Value {
        match self {
            Self::Text if name == "session_id" => value!({
                "type":"string",
                "description":"Saved session ID. For analysis tools, provide either session_id or roots (not both)."
            }),
            Self::Text => value!({"type":"string"}),
            Self::Boolean => value!({"type":"boolean"}),
            Self::Count => value!({"type":"integer","minimum":0}),
            Self::Roots => value!({
                "type":"array", "items":{"type":"string","minLength":1},
                "minItems":(usize::from(name == "roots")),
                "description":"Absolute checkout paths or ALIAS=absolute_path. For analysis tools, provide either roots or session_id (not both)."
            }),
            Self::Choice(items) => value!({"type":"string","enum":(VArray::from(items))}),
        }
    }

    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Text => value.is_string(),
            Self::Boolean => value.as_bool().is_some(),
            Self::Count => value
                .as_number()
                .is_some_and(|n| n.is_integer() && n.to_u64().is_some()),
            Self::Roots => value.as_array().is_some_and(|items| {
                items.iter().all(|item| {
                    item.as_string()
                        .is_some_and(|s| !s.as_str().trim().is_empty())
                })
            }),
            Self::Choice(items) => value
                .as_string()
                .is_some_and(|s| items.contains(&s.as_str())),
        }
    }
}
