use eyre::Context;
use std::process;
use windows::Win32::Globalization::GetACP;
use windows::Win32::System::Console::CONSOLE_MODE;
use windows::Win32::System::Console::ENABLE_VIRTUAL_TERMINAL_PROCESSING;
use windows::Win32::System::Console::FreeConsole;
use windows::Win32::System::Console::GetConsoleMode;
use windows::Win32::System::Console::GetConsoleProcessList;
use windows::Win32::System::Console::GetStdHandle;
use windows::Win32::System::Console::STD_OUTPUT_HANDLE;
use windows::Win32::System::Console::SetConsoleMode;

const UTF8_CODEPAGE: u32 = 65_001;

#[must_use]
pub fn should_detach_console(
    process_count: u32,
    first_process_id: Option<u32>,
    current_process_id: u32,
) -> bool {
    process_count == 1 && first_process_id == Some(current_process_id)
}

/// Detach the console window when launched standalone (e.g. double-clicked from Explorer).
#[must_use]
pub fn detach_standalone_console() -> bool {
    let mut processes = [0u32; 2];
    // SAFETY: The slice holds two writable IDs; larger lists return the required size.
    let count = unsafe { GetConsoleProcessList(&mut processes) };
    if !should_detach_console(count, processes.first().copied(), process::id()) {
        return false;
    }
    // SAFETY: Only the current process detaches after confirming it owns the console alone.
    unsafe { FreeConsole() }.is_ok()
}

/// Enable ANSI virtual terminal escape processing on the stdout console handle.
///
/// # Errors
/// Returns an error if stdout is unavailable or its console mode cannot be changed.
pub fn enable_ansi_support() -> eyre::Result<()> {
    // SAFETY: GetStdHandle reads the process standard output handle and does not dereference app memory.
    let handle =
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.wrap_err("failed to get stdout handle")?;
    if handle.is_invalid() {
        eyre::bail!("STD_OUTPUT_HANDLE is invalid");
    }

    let mut mode = CONSOLE_MODE::default();
    // SAFETY: `handle` was validated above, and `mode` is a valid out-parameter for the duration of the call.
    unsafe { GetConsoleMode(handle, &raw mut mode) }.wrap_err("failed to get console mode")?;
    // SAFETY: `handle` was validated above, and the new mode is the existing mode with one documented flag added.
    unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) }
        .wrap_err("failed to set console mode")?;

    Ok(())
}

fn is_system_utf8() -> bool {
    // SAFETY: GetACP reads process-global Windows codepage state and takes no pointers.
    unsafe { GetACP() == UTF8_CODEPAGE }
}

pub fn warn_if_utf8_not_enabled() {
    if !is_system_utf8() {
        tracing::warn!(
            "The current system codepage is not UTF-8. This may cause replacement-character problems."
        );
        tracing::warn!(
            "See https://github.com/Azure/azure-cli/issues/22616#issuecomment-1147061949"
        );
        tracing::warn!(
            "Control panel -> Clock and Region -> Region -> Administrative -> Change system locale -> Check Beta: Use Unicode UTF-8 for worldwide language support."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::should_detach_console;

    #[test]
    fn only_detach_when_we_are_the_sole_console_process() {
        assert!(!should_detach_console(0, Some(42), 42));
        assert!(should_detach_console(1, Some(42), 42));
        assert!(!should_detach_console(1, Some(7), 42));
        assert!(!should_detach_console(1, None, 42));
        assert!(!should_detach_console(2, Some(42), 42));
        assert!(!should_detach_console(3, Some(42), 42));
    }
}
