use super::json_rpc::JsonRpcError;
use super::json_rpc::VERSION;
use facet_value::Value;
use facet_value::value;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;

#[derive(Debug)]
pub(super) struct JsonRpcResponse {
    pub id: Value,
    pub result: Result<Value, JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn error(id: Value, error: JsonRpcError) -> Self {
        Self {
            id,
            result: Err(error),
        }
    }

    pub async fn write_to(self, writer: &mut (impl AsyncWrite + Unpin)) -> eyre::Result<()> {
        let frame = match self.result {
            Ok(result) => value!({"jsonrpc": (VERSION), "id": (self.id), "result": (result)}),
            Err(error) => value!({
                "jsonrpc": (VERSION), "id": (self.id),
                "error": {"code": (error.code), "message": (error.message)}
            }),
        };
        let mut line = facet_json::to_string(&frame)?;
        line.push('\n');
        writer.write_all(line.as_bytes()).await?;
        writer.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::json_rpc::JsonRpcRequest;

    #[tokio::test]
    async fn responses_preserve_integer_and_escaped_string_ids_in_one_line() -> eyre::Result<()> {
        for id in [
            value!(-9),
            value!(9_007_199_254_740_993_u64),
            value!("12\n34"),
        ] {
            let line = facet_json::to_string(
                &value!({"jsonrpc":"2.0","id":(id.clone()),"method":"ping"}),
            )?;
            let request = JsonRpcRequest::parse(line.as_bytes()).unwrap();
            let response =
                JsonRpcResponse::error(request.id.unwrap(), JsonRpcError::INVALID_PARAMS);
            let mut bytes = Vec::new();
            response.write_to(&mut bytes).await?;
            let line = String::from_utf8(bytes)?;
            assert_eq!(line.lines().count(), 1);
            assert!(line.ends_with('\n'));
            let response: Value = facet_json::from_str(&line)?;
            let fields = response.as_object().unwrap();
            assert_eq!(fields["id"], id);
            assert_eq!(fields["error"].as_object().unwrap()["code"], value!(-32602));
        }
        Ok(())
    }
}
