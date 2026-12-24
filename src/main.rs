#[cfg(windows)]
use std::env;
#[cfg(windows)]
use teamy_zerogrep::windows_startup::detach_standalone_console;

fn main() -> eyre::Result<()> {
    #[cfg(windows)]
    if env::args_os().nth(1).is_none() {
        let _ = detach_standalone_console();
    }
    teamy_zerogrep::main()
}
