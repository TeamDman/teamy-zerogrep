//! Wire helpers shared by the transport's request and response types.
pub(super) use super::json_rpc_error::JsonRpcError;
pub(super) use super::json_rpc_request::JsonRpcRequest;
pub(super) use super::json_rpc_response::JsonRpcResponse;
use facet_value::VObject;
use facet_value::VString;
use facet_value::Value;

pub(super) const VERSION: &str = "2.0";

pub(super) fn string<'a>(fields: &'a VObject, key: &str) -> Option<&'a str> {
    fields.get(key)?.as_string().map(VString::as_str)
}

pub(super) fn valid_id(id: &Value) -> bool {
    id.is_string() || id.as_number().is_some_and(facet_value::VNumber::is_integer)
}
