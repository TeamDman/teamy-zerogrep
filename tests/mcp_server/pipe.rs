use super::KEY;
use super::WAIT;
use super::field;
use super::string;
use super::subq_call::SubqCall;
use facet_value::Value;
use facet_value::value;
use std::path::Path;
use std::process::Stdio;
use teamy_zerogrep::config::CredentialCacheMode;
use teamy_zerogrep::credentials::AuthStatusReport;
use teamy_zerogrep::operations::SessionReport;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
use teamy_zerogrep::session::SessionStatus;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::process::ChildStdin;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::time::timeout;

pub(super) struct Pipe<'a> {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    listener: &'a TcpListener,
    next_id: u64,
}

impl<'a> Pipe<'a> {
    pub async fn start(dir: &Path, listener: &'a TcpListener) -> eyre::Result<Self> {
        Self::start_with_options(dir, listener, &[]).await
    }

    pub async fn start_with_options(
        dir: &Path,
        listener: &'a TcpListener,
        options: &[&str],
    ) -> eyre::Result<Self> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
            .args(options)
            .current_dir(dir)
            .env(APP_HOME_ENV_VAR, dir.join("home"))
            .env(APP_CACHE_ENV_VAR, dir.join("cache"))
            .env("SUBQ_API_KEY", KEY)
            .env("NO_PROXY", "127.0.0.1")
            .args(["mcp", "serve", "--state-dir"])
            .arg(dir.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut pipe = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            listener,
            next_id: 0,
        };
        pipe.send(value!({
            "jsonrpc":"2.0","id":"open","method":"initialize",
            "params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        })).await?;
        let result = pipe.result(value!("open")).await?;
        assert_eq!(string(&result, "protocolVersion"), "2025-06-18");
        let capabilities = field(&result, "capabilities");
        for key in ["tools", "resources"] {
            assert!(field(capabilities, key).is_object());
        }
        pipe.send(value!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        Ok(pipe)
    }

    pub async fn send(&mut self, message: Value) -> eyre::Result<()> {
        let mut line = facet_json::to_string(&message)?;
        line.push('\n');
        self.input.write_all(line.as_bytes()).await?;
        Ok(())
    }

    pub async fn malformed(&mut self) -> eyre::Result<()> {
        self.input.write_all(b"{broken\n").await?;
        Ok(())
    }

    async fn response(&mut self, id: Value) -> eyre::Result<Value> {
        // A tool expected to be offline must never reach the mock. The test
        // explicitly accepts and answers every permitted connection first.
        let mut line = String::new();
        tokio::select! {
            biased;
            incoming = self.listener.accept() => {
                eyre::bail!("Unexpected SubQ request from {:?}", incoming?.1);
            }
            count = timeout(WAIT, self.output.read_line(&mut line)) => {
                eyre::ensure!(count?? != 0, "EOF waiting for response {id:?}");
            }
        }
        assert!(line.ends_with('\n'));
        assert!(!line.contains(KEY));
        let frame: Value = facet_json::from_str(&line)?;
        assert_eq!(field(&frame, "jsonrpc"), &value!("2.0"));
        assert_eq!(field(&frame, "id"), &id, "{frame:?}");
        let obj = frame.as_object().unwrap();
        assert_ne!(obj.contains_key("result"), obj.contains_key("error"));
        Ok(frame)
    }

    pub async fn result(&mut self, id: Value) -> eyre::Result<Value> {
        let frame = self.response(id).await?;
        Ok(field(&frame, "result").clone())
    }

    pub async fn error(&mut self, id: Value, code: i64) -> eyre::Result<()> {
        let frame = self.response(id).await?;
        let error = field(&frame, "error");
        assert_eq!(field(error, "code"), &Value::from(code));
        assert_ne!(string(error, "message"), "");
        Ok(())
    }

    pub async fn request(&mut self, method: &str, params: Value) -> eyre::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(value!({"jsonrpc":"2.0","id":(id),"method":(method),"params":(params)}))
            .await?;
        Ok(Value::from(id))
    }

    pub async fn rpc(&mut self, method: &str, params: Value) -> eyre::Result<Value> {
        let id = self.request(method, params).await?;
        self.result(id).await
    }

    pub async fn begin(&mut self, name: &str, args: Value) -> eyre::Result<Value> {
        self.request("tools/call", value!({"name":(name),"arguments":(args)}))
            .await
    }

    async fn text(&mut self, id: Value, failed: bool) -> eyre::Result<String> {
        let result = self.result(id).await?;
        let obj = result.as_object().unwrap();
        let content = obj["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(string(&content[0], "type"), "text");
        let text = string(&content[0], "text");
        assert_eq!(
            obj.get("isError").map_or(Some(false), Value::as_bool),
            Some(failed),
            "{text}"
        );
        Ok(text.to_owned())
    }

    pub async fn finish(&mut self, id: Value) -> eyre::Result<String> {
        self.text(id, false).await
    }

    pub async fn call(&mut self, name: &str, args: Value) -> eyre::Result<String> {
        let id = self.begin(name, args).await?;
        self.finish(id).await
    }

    pub async fn failed(&mut self, name: &str, args: Value) -> eyre::Result<String> {
        let id = self.begin(name, args).await?;
        self.text(id, true).await
    }

    pub async fn login(&mut self) -> eyre::Result<()> {
        let text = self.call("zerogrep_login", value!({})).await?;
        let report: AuthStatusReport = facet_json::from_str(&text)?;
        assert!(report.logged_in);
        assert_eq!(report.cache_mode, CredentialCacheMode::ProcessSession);
        Ok(())
    }

    pub async fn status(&mut self, name: &str, args: Value) -> eyre::Result<SessionStatus> {
        let text = self.call(name, args).await?;
        let report: SessionReport = facet_json::from_str(&text)?;
        Ok(report.status.unwrap())
    }

    pub async fn resource(&mut self, uri: &str) -> eyre::Result<String> {
        let result = self.rpc("resources/read", value!({"uri":(uri)})).await?;
        let contents = field(&result, "contents").as_array().unwrap();
        assert_eq!(contents.len(), 1);
        assert_eq!(string(&contents[0], "uri"), uri);
        assert_eq!(string(&contents[0], "mimeType"), "application/json");
        let text = string(&contents[0], "text");
        facet_json::from_str::<Value>(text)?;
        Ok(text.to_owned())
    }

    pub async fn http(&self) -> eyre::Result<SubqCall> {
        SubqCall::receive(self.listener).await
    }

    pub async fn wait_for_shutdown(mut self) -> eyre::Result<()> {
        // Keep the stdin handle alive until after the server has exited.
        timeout(WAIT, self.child.wait()).await??;
        self.close().await
    }

    pub async fn close(mut self) -> eyre::Result<()> {
        drop(self.input);
        let output = timeout(WAIT, self.child.wait_with_output()).await??;
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(!errors.contains(KEY));
        assert!(output.status.success(), "{errors}");
        let mut trailing = Vec::new();
        self.output.read_to_end(&mut trailing).await?;
        assert!(trailing.is_empty(), "unexpected stdout {trailing:?}");
        Ok(())
    }
}
