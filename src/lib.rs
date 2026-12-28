pub mod activity;
pub mod build_version_info;
mod child_process;
pub mod cli;
pub mod config;
pub mod credentials;
mod ctmp_provider;
pub mod daemon;
pub mod domain;
pub mod gui;
pub mod index;
pub mod logging_init;
pub mod mcp;
pub mod operations;
pub mod packer;
pub mod paths;
pub mod session;
pub mod subq;
pub mod verify;
#[cfg(windows)]
pub mod windows_startup;

use crate::build_version_info::BuildVersionInfo;
use crate::cli::Cli;
use std::io::IsTerminal;
use std::io::{self};
use teamy_cancellation::CtrlCHandler;

/// Version string combining package version, git repository metadata, and build time.
fn version() -> String {
    BuildVersionInfo::current().cli_version_string()
}

/// Entrypoint for the program.
///
/// # Errors
///
/// This function will return an error if `color_eyre` installation, CLI parsing, logging initialization, command execution, or command output rendering fails.
///
/// # Panics
///
/// Panics if the CLI schema is invalid (should never happen with correct code).
pub fn main() -> eyre::Result<()> {
    if let Some(flag) = std::env::args_os()
        .nth(1)
        .and_then(|value| value.into_string().ok())
        && matches!(
            flag.as_str(),
            "--ctmp-export" | "--ctmp-serve" | "--ctmp-call"
        )
    {
        return ctmp_provider::run(&flag);
    }
    // Install color_eyre for better error reports
    color_eyre::install()?;
    let cancellation_token = CtrlCHandler::default().install()?;

    #[cfg(windows)]
    {
        // Enable ANSI support on Windows
        // This fails in a pipe scenario, so we ignore the error
        let _ = windows_startup::enable_ansi_support();

        // Warn if UTF-8 is not enabled on Windows
        #[cfg(windows)]
        windows_startup::warn_if_utf8_not_enabled();
    };

    // Parse command line arguments using figue
    // unwrap() is figue's intended CLI entry behavior:
    // it exits with proper codes for --help/--version/completions/parse-errors.
    let version = version();

    let cli: Cli = figue::Driver::new(
        figue::builder::<Cli>()
            .expect("schema should be valid")
            .cli(move |cli| cli.args_os(std::env::args_os().skip(1)).strict())
            .help(move |help| {
                help.version(version)
                    .include_implementation_source_file(true)
                    .include_implementation_github_url(
                        "TeamDman/teamy-zerogrep",
                        env!("GIT_REVISION"),
                    )
            })
            .build(),
    )
    .run()
    .unwrap();

    let _stop_after_duration_thread = cli
        .global_args
        .stop_after
        .start_stop_after_duration_thread(cancellation_token.clone())?;

    // Initialize logging
    logging_init::init_logging(&cli.global_args, cancellation_token.clone())?;

    // Invoke whatever command was requested and render its output once at the top level
    let serving = cli.serves_long_lived();
    let requested_output_format = cli.global_args.output_format;
    cancellation_token.with_scope(|cancellation| {
        let output = cli.invoke(&cancellation)?;
        // A successful server shutdown already drained its requests and output.
        if serving && cancellation.is_cancelled() {
            return Ok(());
        }
        cancellation.bail_if_cancelled()?;
        let stdout = io::stdout();
        let output_is_terminal = stdout.is_terminal();
        output.emit_to(
            &mut stdout.lock(),
            requested_output_format,
            output_is_terminal,
            &cancellation,
        )?;
        cancellation.bail_if_cancelled()?;
        Ok(())
    })
}
