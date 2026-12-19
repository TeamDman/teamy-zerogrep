/// Fixed wire errors avoid disclosing parser diagnostics or request contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct JsonRpcError {
    pub code: i32,
    pub message: &'static str,
}

impl JsonRpcError {
    pub const PARSE: Self = Self {
        code: -32700,
        message: "Parse error",
    };
    pub const INVALID_REQUEST: Self = Self {
        code: -32600,
        message: "Invalid Request",
    };
    pub const METHOD_NOT_FOUND: Self = Self {
        code: -32601,
        message: "Method not found",
    };
    pub const INVALID_PARAMS: Self = Self {
        code: -32602,
        message: "Invalid params",
    };
    pub const INTERNAL: Self = Self {
        code: -32603,
        message: "Internal error",
    };
    pub const RESOURCE_NOT_FOUND: Self = Self {
        code: -32002,
        message: "Resource not found",
    };
}
