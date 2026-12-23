# teamy-zerogrep

TeamyStyle Rust CLI and stateful multi-repo MCP server for ZeroGrep KV-stable "Repo RAM" (SubQ Savant 1.5), whole-repository calibrated sweeps and localization (SubQ Snap 1.3), and disk-verified grounding.

## Design goals

- **CLI-first, MCP-native parity:** Every operation follows `CLI -> typed Request -> Operation -> typed Report` using `teamy-figue` and `teamy-facet` (no first-party `serde`), and the stdio MCP server delegates directly to the same typed operations.
- **Explicit multi-repo sessions:** Construct durable single- or multi-repo sessions (primary repo + named sibling repos) persisted under `CacheHome` so MCP restarts and binary rebuilds preserve `prefix_sha256` and `prompt_cache_key` without wasting server-side prefix caches.
- **Explicit targeting & authentication:** Every analysis command requires an explicit session or repository root. SubQ credentials live only in the current process. A missing credential produces login guidance.
- **Windows-first reliability:** Native cross-process locking (`windows::core::Owned<HANDLE>`), cooperative cancellation (`teamy-cancellation`), structured stderr/NDJSON tracing (`teamy-tracing`), and strict Clippy output policies.

## Environment variables

- `TEAMY_ZEROGREP_HOME_DIR`: overrides the resolved application home directory (`AppHome`) for configuration.
- `TEAMY_ZEROGREP_CACHE_DIR`: overrides the resolved cache directory (`CacheHome`) for rebuildable snapshots, sessions, and telemetry.
- `SUBQ_API_KEY`: supplies a SubQ API key when using the environment credential provider.
- Set `ZEROGREP_DISABLE_TREESITTER` to any nonempty value, including `0`, to use regex outlines for that process.

## Code outlines

The default `treesitter` feature bundles grammars for Rust, Python, TypeScript/TSX, JavaScript/JSX and Go. Grounding uses the innermost enclosing function, including adjacent attributes and decorators, when it fits the snippet budget. Unsupported languages and files with parse errors use the regex fallback. Build with `cargo build --no-default-features` to omit the parsers.

The [Tree-sitter runtime](https://github.com/tree-sitter/tree-sitter/releases/tag/v0.24.7) and five official grammar crates are pinned together on ABI 14. They compile bundled C sources via `cc` and share one `tree-sitter-language` crate. Check the ABI and build dependencies together on upgrades, particularly for new `serde` edges.

## Usage

```powershell
cargo run -- --help
cargo run -- --version
cargo run -- home show
cargo run -- --output-format json cache show
```

### Local resident daemon

Run a per-user resident daemon to share one in-memory SubQ credential (including Teamy Broker leases), TPM pacer, and warm Repo-RAM session runtime across one-shot CLI calls, `mcp serve`, Dot/Codex, and Pi workers:

```powershell
teamy-zerogrep daemon serve --login
teamy-zerogrep daemon status
teamy-zerogrep daemon stop
```

While the daemon is running, CLI auth, session, and query commands (and `mcp serve`) transparently route through its authenticated loopback IPC endpoint discovered via a private owner-only `daemon.json` file in `AppHome`. When no daemon is running—or when `--direct` (alias `--no-daemon`) is passed—commands fall back seamlessly to direct execution. Stale discovery records from crashed daemons are cleaned automatically via the OS-enforced `daemon.lock`.

### Warm a session or calibrate token estimates

Both commands send repository content to the configured SubQ endpoint and can incur charges. The default environment provider reads a nonempty `SUBQ_API_KEY`. With Teamy Broker, pass `--login` on each invocation that needs credentials. A separate `auth login` process cannot authenticate a later command.

```powershell
cargo run -- warm --root . --dep-root shared=../shared
cargo run -- warm --session my-session --login
cargo run -- calibrate --root . --no-persist
cargo run -- calibrate --session my-session --login
```

`warm` creates or reuses an automatic session for explicit roots, or refreshes an existing named session. Its report includes the session ID and prompt cache key. `calibrate` samples current files for explicit roots or the saved base snapshot for a session. It saves the fitted multiplier to `calibration.json` under the cache directory by default. `--no-persist` still sends both calibration requests.

### Cache

Use `teamy-zerogrep cache show` to check the cache location before running `teamy-zerogrep cache clean`. Cleaning removes only recognized `teamy-zerogrep` artifacts, including saved sessions and calibration data. It refuses filesystem roots, Git checkouts and directories containing unrelated entries.

### Windows Teamy Broker

Run `teamy-broker setup` once before the first login. Configure the account and secret reference, then check readiness without requesting a key.

```powershell
teamy-broker setup
teamy-zerogrep config credential set --provider teamy-broker --broker-account "<account>" --broker-secret-ref "op://<vault>/<item>/<field>"
teamy-zerogrep doctor --root .
```

At login, `teamy-zerogrep` connects to an existing daemon or discovers and starts `teamy-broker.exe` alongside `teamy-zerogrep.exe` or on `PATH`. To override discovery, run `teamy-zerogrep config credential set --broker-executable "C:\Tools\teamy-broker.exe"` with an absolute path. You can also start the daemon yourself with `teamy-broker start`.

Choose a credential lifetime with `teamy-zerogrep config credential set --cache-mode <mode>`.

- `--cache-mode process-session` is the default. The server keeps the key in memory until logout or process exit so you can keep working without another approval every 15 minutes.
- `--cache-mode broker-lease` enforces the broker's 15-minute lease. The key expires when either the wall clock or the monotonic timer reaches the deadline. Call `zerogrep_login` again to resume remote work.

## Antigravity / MCP Server Setup

Put `teamy-zerogrep` on the launcher's `PATH`. Merge the `zerogrep` entry into `~/.gemini/config/mcp_config.json` and restart the server.

```json
{
  "mcpServers": {
    "zerogrep": {
      "command": "teamy-zerogrep",
      "args": ["mcp", "serve"],
      "timeoutSeconds": 600
    }
  }
}
```

Antigravity's default timeout of 180 seconds can expire during a slow broker approval or a Savant or Snap operation on a large repository. The example allows 10 minutes.

For the default environment provider, make `SUBQ_API_KEY` available to the server process. On Windows you can configure [Teamy Broker](#windows-teamy-broker) and omit the environment variable. The server reads configuration once at startup. Restart it to apply changes to the endpoint, provider or cache mode, even if you log out and back in.

Every server starts logged out. Session management, `zerogrep://sessions`, `zerogrep://auth` and local symbol or ast-grep matches work offline. SubQ calls send repository content to the configured endpoint and can incur charges.

1. Call `zerogrep_login` with `{}`. Use `zerogrep_auth_status` to check the process and `zerogrep_logout` to clear its credential. Never pass keys as tool arguments.
2. Call `zerogrep_session_create` with `{"session_id":"project","roots":["docs=<absolute-docs-path>","cli=<absolute-cli-path>"]}`. Replace the placeholders with absolute checkout paths. Use `dep_roots` for dependencies.
3. Call `zerogrep_warm` with `{"session_id":"project"}`. Each analysis call takes either a session ID or a nonempty `roots` array with optional `dep_roots`.
4. Ask `zerogrep_smart_query` or `zerogrep_surgical_brief` with `{"session_id":"project","task":"Where is the CLI help generated?"}`. After a brief, `zerogrep_verify_change` can reuse the task with just that session ID.
5. Add a checkout with `zerogrep_session_add_root` and `{"session_id":"project","root":"shared=<absolute-shared-path>"}`. A warmed session records this addition and later file edits as deltas.

**After a restart**, call `zerogrep_login` again and reuse the same session ID and state directory. The default location is `sessions` under the cache directory. To override it, append `"--state-dir", "<absolute-state-path>"` to `args`. With the same prompt version, the saved base messages, `prefix_sha256` and `prompt_cache_key` stay byte-identical across restarts. Repacking or compacting can change the prefix. Provider-side cache retention is independent. Credentials, the last task and sweep history live only in memory.

### Removing a root

By default, `zerogrep_session_remove_root` and `session root remove` append deletion deltas to a warmed session to preserve prefix cache hits. **Prior content remains in the frozen prefix** and can still be sent with later requests.

For confidential removals, rebuild the prefix from the remaining roots. Pass `{"session_id":"project","alias":"shared","repack":true}` to `zerogrep_session_remove_root` or run `teamy-zerogrep session root remove --id project --alias shared --repack`. Using `promote_to` or `--promote-to` preserves the original session, including its old prefix.

### SubQ data retention

Snap requests to `/systemone` send `"store": false` by default. Your SubQ organization controls Chat Completions retention, including Zero Data Retention (ZDR). Confirm those settings before sending confidential repositories. Repacking a session cannot retract content already sent to SubQ.

## Quality gate

```powershell
./check-all.ps1
```

## Provenance & license

- Scaffolded from [teamy-rust-cli](https://github.com/TeamDman/teamy-rust-cli) (`b8dd9d6` with updated Teamy Facet/Figue rc pins).
- Architecture, prompt structure, schemas, and verification gates inspired by and adapted from [yigitkucuk/zerogrep](https://github.com/yigitkucuk/zerogrep) (MIT License; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)).
- Licensed under [MPL-2.0](LICENSE).
