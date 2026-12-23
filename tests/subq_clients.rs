#[path = "subq_clients/adjudication.rs"]
mod adjudication;
#[path = "subq_clients/analysis.rs"]
mod analysis;
#[path = "subq_clients/limits.rs"]
mod limits;
#[path = "subq_clients/locate.rs"]
mod locate;
#[path = "subq_clients/operations.rs"]
mod operations;
#[path = "subq_clients/savant.rs"]
mod savant;
#[path = "subq_clients/snap.rs"]
mod snap;

use facet_value::Value;
use facet_value::value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use teamy_cancellation::CancellationScope;
use teamy_zerogrep::config::CredentialCacheMode;
use teamy_zerogrep::credentials::AuthSessionStore;
use teamy_zerogrep::credentials::EnvSubqCredentialProvider;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

async fn logged_in(c: &CancellationScope) -> eyre::Result<Arc<AuthSessionStore>> {
    let auth = Arc::new(AuthSessionStore::default());
    auth.login(
        &EnvSubqCredentialProvider::new(|| Ok("test-key".into())),
        CredentialCacheMode::ProcessSession,
        c,
    )
    .await?;
    Ok(auth)
}

fn ack(prompt_tokens: usize, cached_tokens: usize) -> Reply {
    let body = value!({
        "choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":(prompt_tokens as u64),"prompt_tokens_details":{"cached_tokens":(cached_tokens as u64)},"completion_tokens":10}
    });
    Reply::json(200, facet_json::to_string(&body).unwrap())
}

struct Reply {
    status: u16,
    retry_after: Option<&'static str>,
    chunks: Vec<Vec<u8>>,
    chunk_delay: Option<std::time::Duration>,
    closed: Option<Arc<Notify>>,
}
impl Reply {
    fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            retry_after: None,
            chunks: vec![body.into().into_bytes()],
            chunk_delay: None,
            closed: None,
        }
    }
    fn stream(body: &str) -> Self {
        Self {
            status: 200,
            retry_after: None,
            chunks: body.as_bytes().chunks(13).map(<[u8]>::to_vec).collect(),
            chunk_delay: None,
            closed: None,
        }
    }
    fn stream_chunks(chunks: Vec<&str>, chunk_delay: std::time::Duration) -> Self {
        Self {
            status: 200,
            retry_after: None,
            chunks: chunks.into_iter().map(|s| s.as_bytes().to_vec()).collect(),
            chunk_delay: Some(chunk_delay),
            closed: None,
        }
    }
    fn retry_after(mut self, value: &'static str) -> Self {
        self.retry_after = Some(value);
        self
    }
    fn stall(mut self, closed: &Arc<Notify>) -> Self {
        self.closed = Some(Arc::clone(closed));
        self
    }
    async fn write(self, mut socket: TcpStream, received: Arc<Notify>) -> eyre::Result<()> {
        if self.status == 0 {
            return Ok(());
        }
        let mime = if self.chunks.len() > 1 || self.closed.is_some() || self.chunk_delay.is_some() {
            "text/event-stream"
        } else {
            "application/json"
        };
        let retry_after = self
            .retry_after
            .map_or_else(String::new, |s| format!("Retry-After: {s}\r\n"));
        let headers = format!(
            "HTTP/1.1 {} Mock\r\n{retry_after}Content-Type: {mime}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            self.status
        );
        socket.write_all(headers.as_bytes()).await?;
        received.notify_one();
        for (index, bytes) in self.chunks.into_iter().enumerate() {
            if bytes.is_empty() {
                continue;
            }
            if index > 0
                && let Some(delay) = self.chunk_delay
            {
                tokio::time::sleep(delay).await;
            }
            let write = async {
                socket
                    .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                    .await?;
                socket.write_all(&bytes).await?;
                socket.write_all(b"\r\n").await?;
                socket.flush().await
            }
            .await;
            if let Err(err) = write {
                if let Some(closed) = self.closed {
                    closed.notify_one();
                    return Ok(());
                }
                return Err(err.into());
            }
        }
        if let Some(closed) = self.closed {
            let _ = socket.read(&mut [0u8]).await;
            closed.notify_one();
        } else {
            socket.write_all(b"0\r\n\r\n").await?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Captured {
    received_at: Instant,
    path: String,
    authorization: String,
    body: Value,
}
impl Captured {
    async fn read(socket: &mut TcpStream) -> eyre::Result<Self> {
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        eyre::ensure!(line.starts_with("POST "));
        let path = line.split_ascii_whitespace().nth(1).unwrap().into();
        let mut len = 0;
        let mut authorization = String::new();
        loop {
            line.clear();
            eyre::ensure!(reader.read_line(&mut line).await? > 0);
            if line == "\r\n" {
                break;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            if key.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse()?;
            }
            if key.eq_ignore_ascii_case("authorization") {
                authorization = value.trim().to_owned();
            }
        }
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes).await?;
        Ok(Self {
            received_at: Instant::now(),
            path,
            authorization,
            body: facet_json::from_slice(&bytes)?,
        })
    }
}

struct MockServer {
    received: Arc<Notify>,
    base_url: String,
    requests: Arc<Mutex<Vec<Captured>>>,
    server: JoinHandle<()>,
}
impl MockServer {
    async fn start(replies: Vec<Reply>) -> eyre::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base_url = format!("http://{}/v1", listener.local_addr()?);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let received = Arc::new(Notify::new());
        let announce = Arc::clone(&received);
        let mut replies = VecDeque::from(replies);
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let request = Captured::read(&mut socket).await.unwrap();
                captured.lock().unwrap().push(request);
                let reply = replies
                    .pop_front()
                    .unwrap_or_else(|| Reply::json(400, "unexpected request"));
                tokio::spawn(reply.write(socket, Arc::clone(&announce)));
            }
        });
        Ok(Self {
            received,
            base_url,
            requests,
            server,
        })
    }
    fn requests(&self) -> Vec<Captured> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for MockServer {
    fn drop(&mut self) {
        self.server.abort();
    }
}
