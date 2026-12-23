use super::KEY;
use super::WAIT;
use facet_value::Value;
use facet_value::value;
use std::path::Path;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::paths::AppHome;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::time::timeout;

pub(super) async fn loopback(dir: &Path) -> eyre::Result<TcpListener> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = AppConfig::default();
    config.values.subq_base_url = format!("http://{}/v1", listener.local_addr()?);
    config.save(&AppHome(dir.join("home")))?;
    Ok(listener)
}

/// The test owns each socket until it decides to reply. This lets one project
/// stay blocked while the test drives another without relying on sleeps.
pub(super) struct SubqCall {
    pub body: Value,
    pub socket: TcpStream,
}

impl SubqCall {
    pub async fn receive(listener: &TcpListener) -> eyre::Result<Self> {
        timeout(WAIT, Self::read(listener)).await?
    }

    async fn read(listener: &TcpListener) -> eyre::Result<Self> {
        let (socket, _) = listener.accept().await?;
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        assert!(line.starts_with("POST /v1/"), "{line}");
        let mut length = None;
        let mut authorized = false;
        loop {
            line.clear();
            eyre::ensure!(reader.read_line(&mut line).await? > 0);
            if line == "\r\n" {
                break;
            }
            let (key, val) = line.split_once(':').unwrap();
            if key.eq_ignore_ascii_case("content-length") {
                length = Some(val.trim().parse::<usize>()?);
            } else if key.eq_ignore_ascii_case("authorization") {
                authorized = val.trim() == format!("Bearer {KEY}");
            }
        }
        assert!(authorized);
        let mut bytes = vec![0; length.unwrap()];
        reader.read_exact(&mut bytes).await?;
        Ok(Self {
            body: facet_json::from_slice(&bytes)?,
            socket: reader.into_inner(),
        })
    }

    async fn write_response(mut self, mime: &str, body: &str) -> eyre::Result<Value> {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        self.socket.write_all(response.as_bytes()).await?;
        Ok(self.body)
    }

    pub async fn respond(self, reply: Value) -> eyre::Result<Value> {
        self.write_response("application/json", &facet_json::to_string(&reply)?)
            .await
    }

    pub async fn savant(self, answer: Value) -> eyre::Result<Value> {
        let content = facet_json::to_string(&answer)?;
        let usage = value!({"prompt_tokens":1200,"completion_tokens":40,"prompt_tokens_details":{"cached_tokens":900}});
        if self
            .body
            .as_object()
            .unwrap()
            .get("stream")
            .and_then(Value::as_bool)
            == Some(true)
        {
            let chunk = value!({
                "choices":[{"delta":{"content":(content)},"finish_reason":"stop"}],
                "usage":(usage)
            });
            let event = facet_json::to_string(&chunk)?;
            return self
                .write_response(
                    "text/event-stream",
                    &format!("data: {event}\n\ndata: [DONE]\n\n"),
                )
                .await;
        }
        self.respond(value!({
            "choices":[{"message":{"content":(content)},"finish_reason":"stop"}],
            "usage":(usage)
        }))
        .await
    }

    pub async fn acknowledge(self) -> eyre::Result<Value> {
        self.savant(value!({"ok":true})).await
    }
}
