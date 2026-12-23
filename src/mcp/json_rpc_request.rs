use super::json_rpc;
use super::json_rpc::JsonRpcError;
use super::json_rpc::JsonRpcResponse;
use facet_json::RawJson;
use facet_value::Value;
use facet_value::value;

#[derive(Debug)]
pub(super) struct JsonRpcRequest {
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

impl JsonRpcRequest {
    pub fn parse(line: &[u8]) -> Result<Self, JsonRpcResponse> {
        // Facet can deserialize just the first value in a stream. Require the
        // whole line to be one frame before dispatching any side effects.
        let parse_error = || JsonRpcResponse::error(Value::NULL, JsonRpcError::PARSE);
        let frame: RawJson<'_> =
            facet_json::from_slice_borrowed(line).map_err(|_error| parse_error())?;
        if frame.as_str().len() != line.trim_ascii().len() || has_trailing_comma(frame.as_str()) {
            return Err(parse_error());
        }
        let mut request: Value =
            facet_json::from_str(frame.as_str()).map_err(|_error| parse_error())?;
        let invalid = || JsonRpcResponse::error(Value::NULL, JsonRpcError::INVALID_REQUEST);
        let fields = request.as_object_mut().ok_or_else(invalid)?;
        let id = fields.remove("id");
        if id.as_ref().is_some_and(|id| !json_rpc::valid_id(id)) {
            return Err(invalid());
        }
        let bad_envelope = || {
            JsonRpcResponse::error(
                id.clone().unwrap_or(Value::NULL),
                JsonRpcError::INVALID_REQUEST,
            )
        };
        if json_rpc::string(fields, "jsonrpc") != Some(json_rpc::VERSION) {
            return Err(bad_envelope());
        }
        let method = json_rpc::string(fields, "method")
            .ok_or_else(bad_envelope)?
            .to_owned();
        let params = fields
            .remove("params")
            .filter(|value| !value.is_null())
            .unwrap_or_else(|| value!({}));
        Ok(Self { id, method, params })
    }
}

// Facet accepts trailing commas even in plain JSON. Ignore commas inside
// strings, including after escaped quotes, when checking the wire syntax.
fn has_trailing_comma(frame: &str) -> bool {
    let mut bytes = frame.bytes();
    let mut in_string = false;
    let mut comma = false;
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' if in_string => {
                bytes.next();
            }
            b'"' => in_string = !in_string,
            _ if in_string || byte.is_ascii_whitespace() => continue,
            b'}' | b']' if comma => return true,
            _ => {}
        }
        comma = byte == b',';
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_bad_json_from_invalid_envelopes() {
        for line in [
            b"{".as_slice(),
            b"\xff",
            b"not json",
            b"{}{}",
            b"{} garbage",
            br#"{"jsonrpc":"2.0","method":"ping", }"#,
            br#"{"params":{"list":[1, ]}}"#,
        ] {
            let error = JsonRpcRequest::parse(line).unwrap_err();
            assert!(error.id.is_null());
            assert_eq!(error.result.unwrap_err(), JsonRpcError::PARSE);
        }
        for line in [
            "[]",
            r#"{"jsonrpc":"2.0","method":42}"#,
            r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
        ] {
            let error = JsonRpcRequest::parse(line.as_bytes()).unwrap_err();
            assert!(error.id.is_null());
            assert_eq!(error.result.unwrap_err(), JsonRpcError::INVALID_REQUEST);
        }
    }

    #[test]
    fn delimiters_in_a_string_are_data() {
        let line = br#"  {"jsonrpc":"2.0","id":"x\",} ,]","method":"ping"}  "#;
        assert_eq!(
            JsonRpcRequest::parse(line).unwrap().id,
            Some(value!("x\",} ,]"))
        );
    }
}
