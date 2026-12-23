use super::SubqError;
use facet_value::Value;
use facet_value::value;
use std::collections::BTreeSet;

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}
pub(super) fn string(value: &Value) -> Option<&str> {
    Some(value.as_string()?.as_str())
}
pub(super) fn number(value: &Value) -> Option<usize> {
    usize::try_from(value.as_number()?.to_u64()?).ok()
}

/// # Errors
/// Rejects non-object roots, unsupported date/time formats and open or partially required objects.
pub fn assert_strict_schema(schema: &Value) -> Result<(), SubqError> {
    check(schema, "$")
}

fn check(schema: &Value, path: &str) -> Result<(), SubqError> {
    let invalid = |reason: &str| SubqError::Config(format!("{path}: {reason}"));
    let obj = schema
        .as_object()
        .ok_or_else(|| invalid("expected schema object"))?;
    if path == "$" && obj.get("type").and_then(string) != Some("object") {
        return Err(invalid("root schema must have type object"));
    }
    if matches!(
        obj.get("format").and_then(string),
        Some("date-time" | "date" | "time")
    ) {
        return Err(invalid("native date/time formats are unsupported"));
    }
    let object = obj.get("type").is_some_and(|kind| {
        string(kind) == Some("object")
            || kind
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| string(k) == Some("object")))
    });
    if object || obj.get("properties").is_some() {
        if obj.get("additionalProperties").and_then(Value::as_bool) != Some(false) {
            return Err(invalid("objects must set additionalProperties to false"));
        }
        let props = obj
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("missing properties"))?;
        let required = obj
            .get("required")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("missing required array"))?;
        let names: BTreeSet<_> = required.iter().filter_map(string).collect();
        if names.len() != required.len()
            || names.len() != props.len()
            || props.keys().any(|k| !names.contains(k.as_str()))
        {
            return Err(invalid("required must list every property exactly once"));
        }
        for (key, value) in props {
            check(value, &format!("{path}.{}", key.as_str()))?;
        }
    }
    if let Some(items) = obj.get("items") {
        check(items, &format!("{path}[]"))?;
    }
    for keyword in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = obj.get(keyword) {
            let branches = branches
                .as_array()
                .ok_or_else(|| invalid("expected schema array"))?;
            for (i, item) in branches.iter().enumerate() {
                check(item, &format!("{path}.{keyword}[{i}]"))?;
            }
        }
    }
    Ok(())
}

/// # Errors
/// Returns a configuration error for non-strict schemas.
pub fn json_schema_format(name: &str, schema: Value) -> Result<Value, SubqError> {
    assert_strict_schema(&schema)?;
    Ok(value!({"type":"json_schema","json_schema":{"name":(name),"strict":true,"schema":(schema)}}))
}

/// # Errors
/// Propagates a schema construction error.
pub fn ack_format(name: &str) -> Result<Value, SubqError> {
    json_schema_format(
        name,
        value!({"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],"additionalProperties":false}),
    )
}

/// # Errors
/// Returns a parse error if no JSON object can be recovered.
pub fn parse_json_content(content: &str) -> Result<Value, SubqError> {
    fn object(text: &str) -> Option<Value> {
        facet_json::from_str::<Value>(text.trim())
            .ok()
            .filter(Value::is_object)
    }
    if let Some(value) = object(content) {
        return Ok(value);
    }
    for block in content.split("```").skip(1).step_by(2) {
        if let Some(value) = object(block.strip_prefix("json").unwrap_or(block)) {
            return Ok(value);
        }
    }
    if let (Some(start), Some(end)) = (content.find('{'), content.rfind('}'))
        && start < end
        && let Some(value) = object(&content[start..=end])
    {
        return Ok(value);
    }
    Err(SubqError::Parse("expected a JSON object".into()))
}
