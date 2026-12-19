use super::json_rpc;
use super::tool_parameter::ToolParameter;
use super::tool_registry::ToolDefinition;
use facet_value::VObject;
use facet_value::Value;

#[derive(Debug)]
pub(super) struct ToolArguments<'a>(&'a VObject);

impl<'a> ToolArguments<'a> {
    pub fn parse(tool: &ToolDefinition, args: &'a Value) -> eyre::Result<Self> {
        let fields = args
            .as_object()
            .ok_or_else(|| eyre::eyre!("arguments must be an object"))?;
        for (key, value) in fields {
            let name = key.as_str();
            eyre::ensure!(
                tool.parameters().any(|k| k == name),
                "Unexpected argument. Check tools/list for the input schema."
            );
            eyre::ensure!(
                ToolParameter::named(name).accepts(value),
                "Invalid value for {name}"
            );
        }
        for &name in tool.required {
            eyre::ensure!(
                fields
                    .get(name)
                    .is_some_and(|v| v.as_string().is_none_or(|s| !s.as_str().trim().is_empty())),
                "Provide a non-empty {name}"
            );
        }
        Ok(Self(fields))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        json_rpc::string(self.0, key)
    }

    pub fn boolean(&self, key: &str) -> Option<bool> {
        self.0.get(key)?.as_bool()
    }

    pub fn integer(&self, key: &str) -> Option<u64> {
        self.0.get(key)?.as_number()?.to_u64()
    }

    pub fn strings(&self, key: &str) -> Option<Vec<String>> {
        self.0
            .get(key)?
            .as_array()?
            .iter()
            .map(|v| Some(v.as_string()?.as_str().to_owned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tool_registry;
    use facet_value::value;

    #[test]
    fn rejects_malformed_arguments_instead_of_silently_using_defaults() -> eyre::Result<()> {
        let tool = tool_registry::lookup("zerogrep_locate")?;
        for args in [
            value!({"task":" "}),
            value!({"task":"find","extra":true}),
            value!({"task":"find","roots":[null]}),
            value!({"task":"find","deep":"false"}),
            value!({"task":"find","effort":"unknown"}),
            value!({"task":"find","max_files":0.5}),
            value!({"task":"find","max_files":(-1)}),
        ] {
            let _ = ToolArguments::parse(tool, &args).unwrap_err();
        }
        let login = tool_registry::lookup("zerogrep_login")?;
        let args = value!({"api_key":"sensitive"});
        let err = ToolArguments::parse(login, &args).unwrap_err();
        assert!(!err.to_string().contains("sensitive"));
        Ok(())
    }
}
