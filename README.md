# teamy-zerogrep

TeamyStyle Rust CLI and stateful multi-repo MCP server for ZeroGrep KV-stable "Repo RAM" (SubQ Savant 1.4), whole-repository calibrated sweeps and localization (SubQ Snap 1.3), and disk-verified grounding.

## Design goals

- **CLI-first, MCP-native parity:** Every operation follows `CLI -> typed Request -> Operation -> typed Report` using `teamy-figue` and `teamy-facet` (no first-party `serde`), and the stdio MCP server delegates directly to the same typed operations.
- **Explicit multi-repo sessions:** Construct durable single- or multi-repo sessions (primary repo + named sibling repos) persisted under `CacheHome` so MCP restarts and binary rebuilds preserve `prefix_sha256` and `prompt_cache_key` without wasting server-side prefix caches.
- **Explicit targeting & authentication:** Every analysis command requires an explicit session or repository root. SubQ credentials live only in the current process. A missing credential produces login guidance.
- **Windows-first reliability:** Native cross-process locking (`windows::core::Owned<HANDLE>`), cooperative cancellation (`teamy-cancellation`), structured stderr/NDJSON tracing (`teamy-tracing`), and strict Clippy output policies.

## Environment variables

- `TEAMY_ZEROGREP_HOME_DIR`: overrides the resolved application home directory (`AppHome`) for configuration.
- `TEAMY_ZEROGREP_CACHE_DIR`: overrides the resolved cache directory (`CacheHome`) for rebuildable snapshots, sessions, and telemetry.
- `SUBQ_API_KEY`: supplies a SubQ API key when using the environment credential provider.

## Usage

```powershell
cargo run -- --help
cargo run -- --version
cargo run -- home show
cargo run -- --output-format json cache show
cargo run -- cache clean
```

### Warm a session or calibrate token estimates

Both commands send repository content to the configured SubQ endpoint and can incur charges. The default environment provider reads a nonempty `SUBQ_API_KEY`. With Teamy Broker, pass `--login` on each invocation that needs credentials. A separate `auth login` process cannot authenticate a later command.

```powershell
cargo run -- warm --root . --dep-root shared=../shared
cargo run -- warm --session my-session --login
cargo run -- calibrate --root . --no-persist
cargo run -- calibrate --session my-session --login
```

`warm` creates or reuses an automatic session for explicit roots, or refreshes an existing named session. Its report includes the session ID and prompt cache key. `calibrate` samples current files for explicit roots or the saved base snapshot for a session. It saves the fitted multiplier to `calibration.json` under the cache directory by default. `--no-persist` still sends both calibration requests.

## Quality gate

```powershell
./check-all.ps1
```

## Provenance & license

- Scaffolded from [teamy-rust-cli](https://github.com/TeamDman/teamy-rust-cli) (`b8dd9d6` with updated Teamy Facet/Figue rc pins).
- Architecture, prompt structure, and verification gates inspired by and adapted from [yigitkucuk/zerogrep](https://github.com/yigitkucuk/zerogrep) (MIT License, copyright Yigit Kucuk).
- Licensed under [MPL-2.0](LICENSE).
