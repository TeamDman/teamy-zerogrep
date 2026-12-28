use facet::Facet;

/// Liveness classification computed when inspecting an active telemetry record on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum ProcessLiveness {
    Alive,
    StalePidExited,
    StaleHeartbeatExpired,
}

impl ProcessLiveness {
    /// Returns `true` when the owning process is no longer alive or stopped sending heartbeats.
    #[must_use]
    pub const fn is_stale(self) -> bool {
        !matches!(self, Self::Alive)
    }

    /// Short human label describing liveness state.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::StalePidExited => "Stale (PID exited)",
            Self::StaleHeartbeatExpired => "Stale (no heartbeat)",
        }
    }
}

#[cfg(windows)]
use windows::Win32::Foundation::FILETIME;

/// Check whether `pid` currently refers to a live OS process that was not freshly spawned after
/// `started_at_unix_ms`.
#[cfg(windows)]
#[must_use]
pub fn is_pid_alive(pid: u32, started_at_unix_ms: u64) -> bool {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::Foundation::STILL_ACTIVE;
    use windows::Win32::System::Threading::GetExitCodeProcess;
    use windows::Win32::System::Threading::GetProcessTimes;
    use windows::Win32::System::Threading::OpenProcess;
    use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
    use windows::core::Owned;

    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }

    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` performs a read-only lookup
    // for a process handle using a plain integer PID.
    let raw_handle = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(handle) => handle,
        Err(error) => return error.code() == ERROR_ACCESS_DENIED.to_hresult(),
    };
    // SAFETY: `OpenProcess` succeeded and returned an owned Win32 kernel handle.
    let handle = unsafe { Owned::new(raw_handle) };

    let mut exit_code = 0_u32;
    // SAFETY: `*handle` is a live `PROCESS_QUERY_LIMITED_INFORMATION` handle and `exit_code` is a valid out pointer.
    if unsafe { GetExitCodeProcess(*handle, &raw mut exit_code) }.is_err() {
        return false;
    }
    if exit_code != STILL_ACTIVE.0.cast_unsigned() {
        return false;
    }

    if started_at_unix_ms > 0 {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: `*handle` is a valid process handle and all four `FILETIME` out pointers are writable stack locals.
        let times_ok = unsafe {
            GetProcessTimes(
                *handle,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        }
        .is_ok();
        if times_ok
            && let Some(created_ms) = filetime_to_unix_ms(creation)
            && created_ms > started_at_unix_ms.saturating_add(5_000)
        {
            return false;
        }
    }

    true
}

#[cfg(windows)]
fn filetime_to_unix_ms(ft: FILETIME) -> Option<u64> {
    const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    ticks
        .checked_sub(WINDOWS_TO_UNIX_EPOCH_TICKS)
        .map(|delta| delta / 10_000)
}

/// Check whether `pid` currently refers to a live OS process.
#[cfg(not(windows))]
#[must_use]
pub fn is_pid_alive(pid: u32, _started_at_unix_ms: u64) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    let proc_dir = std::path::Path::new("/proc");
    if proc_dir.is_dir() {
        return proc_dir.join(pid.to_string()).exists();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn current_process_is_alive_and_exited_child_is_dead() -> eyre::Result<()> {
        assert!(is_pid_alive(std::process::id(), 0));
        assert!(!is_pid_alive(0, 0));

        #[cfg(windows)]
        let mut child = Command::new("cmd.exe").args(["/C", "exit", "0"]).spawn()?;
        #[cfg(not(windows))]
        let mut child = Command::new("true").spawn()?;

        let child_pid = child.id();
        let status = child.wait()?;
        assert!(status.success());
        assert!(!is_pid_alive(child_pid, 0));
        Ok(())
    }
}
