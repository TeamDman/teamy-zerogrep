pub mod activity;
pub(crate) mod analysis_args;
pub mod archaeology;
pub mod ask;
pub mod auth;
mod auth_helper;
pub mod blast;
pub mod brief;
pub mod cache;
pub mod calibrate;
pub mod config;
pub mod daemon;
pub mod doctor;
pub mod facet_shape;
pub mod global_args;
pub mod home;
pub mod invariants;
pub mod locate;
pub mod mcp;
pub mod output;
pub mod pack;
pub(crate) mod roots;
pub mod route;
pub mod session;
pub mod sweep;
pub mod verify;
pub mod warm;

use crate::cli::cache::CacheArgs;
use crate::cli::daemon::DaemonArgs;
use crate::cli::daemon::DaemonCommand;
use crate::cli::daemon::serve::DaemonServeArgs;
use crate::cli::global_args::GlobalArgs;
use crate::cli::home::HomeArgs;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonClient;
use crate::daemon::DaemonRoutingMode;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use arbitrary::Unstructured;
use eyre::Context;
use facet::Facet;
use figue::FigueBuiltins;
use figue::{self as args};
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// TeamyStyle Rust CLI and stateful multi-repo MCP server for ZeroGrep Repo-RAM and SubQ sweeps.
///
/// Environment variables:
/// - `TEAMY_ZEROGREP_HOME_DIR` overrides the resolved application home directory.
/// - `TEAMY_ZEROGREP_CACHE_DIR` overrides the resolved cache directory.
/// - `TEAMY_ZEROGREP_ACTIVITY_DIR` overrides the out-of-band live activity telemetry directory.
/// - `TEAMY_ZEROGREP_FIRST_TOKEN_TIMEOUT_SECS` overrides the Savant first-token / stream-stall timeout in seconds (default 300).
/// - `SUBQ_API_KEY` supplies a SubQ API key when using the environment credential provider.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct Cli {
    /// Global arguments (`debug`, `log_filter`, `log_file`, `stop_after`, `output_format`).
    #[facet(flatten)]
    pub global_args: GlobalArgs,

    /// Standard CLI options (help, version, completions).
    #[facet(flatten)]
    #[arbitrary(default)]
    pub builtins: FigueBuiltins,

    /// The command to run; omitted opens the native daemon window (starting the daemon in the tray if needed).
    #[facet(args::subcommand)]
    #[arbitrary(with = arbitrary_command)]
    pub command: Option<Command>,
}

fn arbitrary_command(input: &mut Unstructured<'_>) -> arbitrary::Result<Option<Command>> {
    if input.int_in_range(0..=15_u8)? == 0 {
        Ok(None)
    } else {
        Ok(Some(input.arbitrary()?))
    }
}

impl Cli {
    pub(crate) fn serves_mcp(&self) -> bool {
        matches!(self.command, Some(Command::Mcp(_)))
    }

    pub(crate) fn serves_long_lived(&self) -> bool {
        self.serves_mcp()
            || matches!(
                self.command,
                None | Some(
                    Command::Daemon(DaemonArgs {
                        command: DaemonCommand::Serve(_)
                    }) | Command::Activity(activity::ActivityArgs { watch: true, .. })
                )
            )
    }

    /// # Errors
    ///
    /// This function will return an error if the tokio runtime cannot be built or if the command fails.
    pub fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .wrap_err("Failed to build tokio runtime")?;
        let serving_mcp = self.serves_mcp();
        let serving = self.serves_long_lived();
        let routing = if self.global_args.direct {
            DaemonRoutingMode::Direct
        } else {
            DaemonRoutingMode::Auto
        };
        let invoke = |cancellation| async move {
            match self.command {
                Some(command) => command.invoke(routing, &cancellation).await,
                None => launch_or_focus_daemon_window(&cancellation).await,
            }
        };
        if serving {
            // Let the server finish writing frames/cleanup and join its requests on shutdown.
            let result = runtime.block_on(cancellation.with_async_scope(invoke));
            // Tokio's blocking stdin read can outlive a cancelled MCP serve future indefinitely.
            if serving_mcp && (cancellation.is_cancelled() || result.is_err()) {
                runtime.shutdown_background();
            }
            result
        } else {
            runtime.block_on(cancellation.cancellable_scope(invoke))
        }
    }
}

/// Top-level `teamy-zerogrep` command surface.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum Command {
    /// Find the files a change requires and optionally hydrate their source.
    Locate(locate::LocateArgs),
    /// Check every function under a path against a rule.
    Sweep(sweep::SweepArgs),
    /// Compile a grounded edit plan with source snippets and related tests.
    Brief(brief::BriefArgs),
    /// Review a supplied diff or live changes against a task.
    Verify(verify::VerifyArgs),
    /// Trace the downstream impact of a plan or live changes.
    Blast(blast::BlastArgs),
    /// Check a plan or live changes against repository conventions.
    Invariants(invariants::InvariantsArgs),
    /// Explain why code exists using repository history and current source.
    Archaeology(archaeology::ArchaeologyArgs),
    /// Select a local or SubQ tool for a query.
    Route(route::RouteArgs),
    /// Route a query and run the selected tool.
    Ask(ask::AskArgs),
    /// Build an offline canonical snapshot.
    Pack(pack::PackArgs),
    /// Send a repository snapshot and current deltas to Savant to warm the prompt cache.
    Warm(warm::WarmArgs),
    /// Send two repository samples to Savant to calibrate local token estimates.
    Calibrate(calibrate::CalibrateArgs),
    /// Check tools, provider configuration and repository size offline.
    Doctor(doctor::DoctorArgs),
    /// Manage persisted Repo-RAM sessions.
    Session(session::SessionArgs),
    /// Serve the Model Context Protocol.
    Mcp(mcp::McpArgs),
    /// Manage the local resident daemon holding credentials and warm sessions.
    Daemon(daemon::DaemonArgs),
    /// Inspect live in-flight and recent ZeroGrep requests across MCP, CLI, and daemon processes.
    Activity(activity::ActivityArgs),
    /// Configure SubQ offline.
    Config(config::ConfigArgs),
    /// Manage process-local or daemon-held credentials.
    Auth(auth::AuthArgs),
    /// Cache-related commands.
    Cache(CacheArgs),
    /// Home-related commands.
    Home(HomeArgs),
}

impl Command {
    /// # Errors
    ///
    /// This function will return an error if the subcommand fails.
    pub async fn invoke(
        self,
        routing: DaemonRoutingMode,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self {
            Self::Locate(a) => a.invoke(routing, cancellation).await,
            Self::Sweep(a) => a.invoke(routing, cancellation).await,
            Self::Brief(a) => a.invoke(routing, cancellation).await,
            Self::Verify(a) => a.invoke(routing, cancellation).await,
            Self::Blast(a) => a.invoke(routing, cancellation).await,
            Self::Invariants(a) => a.invoke(routing, cancellation).await,
            Self::Archaeology(a) => a.invoke(routing, cancellation).await,
            Self::Route(a) => a.invoke(routing, cancellation).await,
            Self::Ask(a) => a.invoke(routing, cancellation).await,
            Self::Pack(a) => a.invoke(cancellation),
            Self::Warm(a) => a.invoke(routing, cancellation).await,
            Self::Calibrate(a) => a.invoke(routing, cancellation).await,
            Self::Doctor(a) => a.invoke(cancellation),
            Self::Session(a) => a.invoke(routing, cancellation).await,
            Self::Mcp(a) => a.invoke(routing, cancellation).await,
            Self::Daemon(a) => a.invoke(cancellation).await,
            Self::Activity(a) => a.invoke(cancellation).await,
            Command::Config(args) => args.invoke(&AppHome::resolve()?, cancellation),
            Command::Auth(args) => {
                args.invoke(&AppHome::resolve()?, routing, cancellation)
                    .await
            }
            Command::Cache(args) => args.invoke(),
            Command::Home(args) => args.invoke(),
        }
    }
}

async fn launch_or_focus_daemon_window(
    cancellation: &CancellationScope,
) -> eyre::Result<CliOutput> {
    let home = spawn_blocking(AppHome::resolve).await??;
    if let Some(report) = DaemonClient::try_show(&home, None, cancellation).await? {
        tracing::info!(
            pid = report.pid,
            launched_window = report.launched_window,
            "focused existing ZeroGrep daemon window"
        );
        return Ok(CliOutput::none());
    }
    DaemonServeArgs {
        state_dir: None,
        login: false,
        show: true,
        no_tray: false,
    }
    .invoke(cancellation)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_args_parses_as_default_window_launch() {
        let cli = figue::from_slice::<Cli>(&[]).unwrap();
        assert!(cli.command.is_none());
        assert!(cli.serves_long_lived());
        assert!(!cli.serves_mcp());
    }
}
