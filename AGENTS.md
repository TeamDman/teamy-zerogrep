# `teamy-zerogrep` Agent & Contributor Guidelines

- Follow TeamyStyle (`teamy-docs/src/teamystyle.md`) and `clippy.toml`.
- Each CLI subcommand must have its own directory module.
- Each subcommand implementation must live in a `{prefix}_{subcommand}_cli.rs` file re-exported by `mod.rs` so fuzzy finders locate it directly.
- Use one file per domain, request, report, and wire type (snake_case matching the type name) with inherent methods and focused unit tests beside it.
- Preserve the `CLI -> typed Request -> Operation -> typed Report` boundary: library operations must not depend on CLI arg structs, acquire stdout, or implicitly read process CWD.
- Use `teamy-facet` / `teamy-facet-json` / `teamy-figue`; do not introduce `serde` into first-party code.
- Never use `print!`, `println!`, `eprint!`, or `eprintln!` (`clippy::disallowed_macros = "deny"`). Render command output through `CliOutput::emit_to`, diagnostics through `tracing`, and MCP stdio frames through a caller-supplied writer.
- Authentication is explicit (`auth login` / `zerogrep_login`); commands requiring SubQ credentials must fail fast with actionable guidance rather than silently prompting or persisting resolved secrets.
- Repository and session targeting is always explicit (`session_id` or explicit `root` + optional `extra_repos`), never implicit CWD.
- Run `./check-all.ps1` before finishing any milestone.
