//! Standalone synthetic MCP status fixture. Deliberately does not import the
//! ZeroGrep library, use its configuration, or access any OS resources beyond stdio.
//! This example is not an installed command or a network listener.

use facet_json::RawJson;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use std::io::BufRead;
use std::io::Write;
use std::io::{self};

const PROTOCOL_VERSION: &str = "2025-11-25";
const STATUS_TEXT: &str = r#"{"version":"test","status":"ready"}"#;

fn string<'a>(fields: &'a VObject, key: &str) -> Option<&'a str> {
    fields
        .get(key)?
        .as_string()
        .map(facet_value::VString::as_str)
}

fn error(id: Value, code: i32, message: &str) -> Value {
    value!({"jsonrpc":"2.0","id":(id),"error":{"code":(code),"message":(message)}})
}

fn catalogue() -> Value {
    value!({"tools":[{
        "name":"status",
        "description":"Return fixed synthetic test status; not actual application health.",
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false,"idempotentHint":true}
    }]})
}

fn status() -> Value {
    value!({
        "content":[{"type":"text","text":(STATUS_TEXT)}],
        "structuredContent":{"version":"test","status":"ready"},
        "isError":false
    })
}

fn valid_call(params: &Value) -> bool {
    let Some(fields) = params.as_object() else {
        return false;
    };
    // Protocol metadata is not a tool argument and is never interpreted here.
    let expected_fields = 1
        + usize::from(fields.contains_key("arguments"))
        + usize::from(fields.contains_key("_meta"));
    string(fields, "name") == Some("status")
        && fields.len() == expected_fields
        && fields
            .get("_meta")
            .is_none_or(|meta| meta.as_object().is_some())
        && fields.get("arguments").is_none_or(|args| {
            args == &Value::NULL || args.as_object().is_some_and(VObject::is_empty)
        })
}

/// Handle one frame without performing any I/O. Notifications produce no reply.
fn handle_frame(line: &str) -> Option<Value> {
    let Ok(frame) = facet_json::from_slice_borrowed::<RawJson<'_>>(line.as_bytes()) else {
        return Some(error(Value::NULL, -32700, "Parse error"));
    };
    if frame.as_str().len() != line.trim().len() {
        return Some(error(Value::NULL, -32700, "Parse error"));
    }
    let Ok(request) = facet_json::from_str::<Value>(frame.as_str()) else {
        return Some(error(Value::NULL, -32700, "Parse error"));
    };
    let Some(fields) = request.as_object() else {
        return Some(error(Value::NULL, -32600, "Invalid request"));
    };
    let id = fields.get("id").cloned();
    if id.as_ref().is_some_and(|id| {
        !id.is_string() && !id.as_number().is_some_and(facet_value::VNumber::is_integer)
    }) {
        return Some(error(Value::NULL, -32600, "Invalid request"));
    }
    let Some(method) = string(fields, "method") else {
        return Some(error(id.unwrap_or(Value::NULL), -32600, "Invalid request"));
    };
    if string(fields, "jsonrpc") != Some("2.0") {
        return Some(error(id.unwrap_or(Value::NULL), -32600, "Invalid request"));
    }
    let id = id?;
    let empty = value!({});
    let params = fields.get("params").unwrap_or(&empty);
    let result = match method {
        "initialize" => value!({
            "protocolVersion":(PROTOCOL_VERSION),
            "capabilities":{"tools":{"listChanged":false}},
            "serverInfo":{"name":"teamy-zerogrep-status-fixture","version":"test"}
        }),
        "ping" => value!({}),
        "tools/list" => catalogue(),
        "tools/call" if valid_call(params) => status(),
        "tools/call" => return Some(error(id, -32602, "Invalid status tool arguments")),
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(value!({"jsonrpc":"2.0","id":(id),"result":(result)}))
}

fn serve(reader: impl BufRead, mut writer: impl Write) -> eyre::Result<()> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_frame(&line) {
            let serialized = facet_json::to_string(&response)?;
            writer.write_all(serialized.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn main() -> eyre::Result<()> {
    serve(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(request: &str) -> eyre::Result<Value> {
        handle_frame(request).ok_or_else(|| eyre::eyre!("Expected a reply"))
    }

    fn result(response: &Value) -> eyre::Result<&Value> {
        response
            .as_object()
            .and_then(|object| object.get("result"))
            .ok_or_else(|| eyre::eyre!("Expected a result"))
    }

    fn error_code(response: &Value) -> eyre::Result<&Value> {
        response
            .as_object()
            .and_then(|object| object.get("error"))
            .and_then(Value::as_object)
            .and_then(|object| object.get("code"))
            .ok_or_else(|| eyre::eyre!("Expected an error code"))
    }

    #[test]
    fn catalogue_has_exactly_one_no_argument_read_only_tool() -> eyre::Result<()> {
        let reply = response(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)?;
        let expected = catalogue();
        assert_eq!(result(&reply)?, &expected);
        let object = result(&reply)?
            .as_object()
            .ok_or_else(|| eyre::eyre!("Expected catalogue"))?;
        let tools = object
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| eyre::eyre!("Expected tools"))?;
        assert_eq!(tools.len(), 1);
        let tool = tools
            .first()
            .and_then(Value::as_object)
            .ok_or_else(|| eyre::eyre!("Expected tool"))?;
        assert_eq!(string(tool, "name"), Some("status"));
        assert_eq!(
            tool.get("inputSchema"),
            Some(&value!({"type":"object","properties":{},"additionalProperties":false}))
        );
        assert_eq!(
            tool.get("annotations")
                .and_then(Value::as_object)
                .and_then(|a| a.get("readOnlyHint")),
            Some(&value!(true))
        );
        Ok(())
    }

    #[test]
    fn status_is_fixed_with_omitted_null_or_empty_arguments() -> eyre::Result<()> {
        for request in [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":null}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"status","arguments":{},"_meta":{"progressToken":"synthetic"}}}"#,
        ] {
            assert_eq!(
                result(&response(request)?)?,
                &value!({
                    "content":[{"type":"text","text":"{\"version\":\"test\",\"status\":\"ready\"}"}],
                    "structuredContent":{"version":"test","status":"ready"},"isError":false
                })
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_any_argument_or_other_tool() -> eyre::Result<()> {
        for request in [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status","arguments":{"unexpected":true}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status","arguments":true}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":[]}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"status","extra":0}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"other","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"status","arguments":{"_meta":{}},"_meta":{}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"status","arguments":null,"_meta":false}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"status","arguments":null,"extra":0}}"#,
        ] {
            assert_eq!(error_code(&response(request)?)?, &value!(-32602));
        }
        assert_eq!(
            error_code(&response(
                r#"{"jsonrpc":"2.0","id":6,"method":"resources/list"}"#
            )?)?,
            &value!(-32601)
        );
        Ok(())
    }

    #[test]
    fn stdio_loop_uses_synthetic_in_memory_reader_and_writer() -> eyre::Result<()> {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
            "\n",
        );
        let mut bytes = Vec::new();
        serve(io::Cursor::new(input), &mut bytes)?;
        let replies: Vec<Value> = String::from_utf8(bytes)?
            .lines()
            .map(facet_json::from_str)
            .collect::<Result<_, _>>()?;
        assert_eq!(replies.len(), 4);
        assert_eq!(result(&replies[1])?, &catalogue());
        assert_eq!(result(&replies[2])?, &status());
        Ok(())
    }
}
