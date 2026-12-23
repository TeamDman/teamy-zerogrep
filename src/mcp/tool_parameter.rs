use crate::domain::TokenBudget;
use facet_value::VArray;
use facet_value::VNumber;
use facet_value::Value;
use facet_value::value;

/// Shared parameter types for discovery and the untrusted tool-call boundary.
#[derive(Clone, Copy, Debug)]
pub(super) enum ToolParameter {
    Text,
    Boolean,
    Count,
    TokenBudget,
    Roots,
    Choice(&'static [&'static str]),
}

impl ToolParameter {
    pub fn named(name: &str) -> Self {
        match name {
            "dep_roots" | "roots" => Self::Roots,
            "role" => Self::Choice(&["peer", "dependency"]),
            "effort" => Self::Choice(&["low", "high", "max"]),
            "max_files" => Self::Count,
            "max_tokens" => Self::TokenBudget,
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
            Self::TokenBudget => {
                value!({"type":"integer","minimum":1,"maximum":(TokenBudget::MAX)})
            }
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
            Self::TokenBudget => value
                .as_number()
                .filter(|n| n.is_integer())
                .and_then(VNumber::to_u64)
                .is_some_and(|n| (1..=u64::from(TokenBudget::MAX)).contains(&n)),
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

#[test]
fn max_tokens_accepts_only_integers_within_the_context_budget() {
    let budget = ToolParameter::named("max_tokens");
    for valid in [value!(1), value!(3_350_000), value!(TokenBudget::MAX)] {
        assert!(budget.accepts(&valid));
    }
    for invalid in [
        value!(0),
        value!(-1),
        value!(1.5),
        value!(TokenBudget::MAX + 1),
        value!("1"),
    ] {
        assert!(!budget.accepts(&invalid));
    }
}
