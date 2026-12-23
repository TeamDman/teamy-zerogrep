use super::DAEMON_PROTOCOL_VERSION;
use crate::build_version_info::BuildVersionInfo;
use crate::paths::AppHome;
use eyre::WrapErr;
use eyre::ensure;
use facet::Facet;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use uuid::Uuid;

/// Filename of the private local-daemon discovery record in `AppHome`.
pub const DAEMON_DISCOVERY_FILE_NAME: &str = "daemon.json";

/// Schema version of `AppHome/daemon.json`.
pub const DAEMON_DISCOVERY_SCHEMA_VERSION: u32 = 1;

/// Discovery metadata published by a running `teamy-zerogrep daemon serve` process in `AppHome`.
///
/// The `auth_nonce` authenticates same-user loopback IPC requests and is always redacted in
/// `Debug` output and excluded from `daemon status` reports.
#[derive(Clone, PartialEq, Eq, Facet)]
pub struct DaemonDiscovery {
    pub schema_version: u32,
    pub protocol_version: u32,
    pub instance_id: String,
    pub pid: u32,
    pub endpoint: String,
    pub auth_nonce: String,
    pub started_at_unix_ms: u64,
    pub cache_dir: PathBuf,
    pub state_dir: Option<PathBuf>,
    pub version: BuildVersionInfo,
}

impl fmt::Debug for DaemonDiscovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonDiscovery")
            .field("schema_version", &self.schema_version)
            .field("protocol_version", &self.protocol_version)
            .field("instance_id", &self.instance_id)
            .field("pid", &self.pid)
            .field("endpoint", &self.endpoint)
            .field("auth_nonce", &"[redacted]")
            .field("started_at_unix_ms", &self.started_at_unix_ms)
            .field("cache_dir", &self.cache_dir)
            .field("state_dir", &self.state_dir)
            .field("version", &self.version)
            .finish()
    }
}

impl DaemonDiscovery {
    #[must_use]
    pub fn path(home: &AppHome) -> PathBuf {
        home.file_path(DAEMON_DISCOVERY_FILE_NAME)
    }

    /// Generate a fresh 256-bit OS-CSPRNG hex nonce using two UUID v4 values.
    #[must_use]
    pub fn generate_auth_nonce() -> String {
        format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
    }

    /// Build a new discovery record for a freshly bound loopback listener.
    ///
    /// # Errors
    /// Rejects non-loopback listener addresses.
    pub fn new(
        instance_id: String,
        endpoint: SocketAddr,
        auth_nonce: String,
        started_at_unix_ms: u64,
        cache_dir: PathBuf,
        state_dir: Option<PathBuf>,
    ) -> eyre::Result<Self> {
        ensure!(
            endpoint.ip().is_loopback(),
            "daemon endpoint must bind strictly to loopback, got {endpoint}"
        );
        let record = Self {
            schema_version: DAEMON_DISCOVERY_SCHEMA_VERSION,
            protocol_version: DAEMON_PROTOCOL_VERSION,
            instance_id,
            pid: std::process::id(),
            endpoint: endpoint.to_string(),
            auth_nonce,
            started_at_unix_ms,
            cache_dir,
            state_dir,
            version: BuildVersionInfo::current(),
        };
        record.validate()?;
        Ok(record)
    }

    /// Validate discovery fields and parse the loopback socket address.
    ///
    /// # Errors
    /// Rejects unsupported schema versions, missing nonces, or non-loopback endpoints.
    pub fn validate(&self) -> eyre::Result<SocketAddr> {
        ensure!(
            self.schema_version == DAEMON_DISCOVERY_SCHEMA_VERSION,
            "unsupported daemon discovery schema_version {} (expected {DAEMON_DISCOVERY_SCHEMA_VERSION})",
            self.schema_version
        );
        ensure!(
            !self.instance_id.trim().is_empty(),
            "daemon discovery instance_id must not be empty"
        );
        ensure!(
            self.auth_nonce.len() >= 32
                && self.auth_nonce.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "daemon discovery auth_nonce is malformed"
        );
        let addr: SocketAddr = self
            .endpoint
            .parse()
            .wrap_err_with(|| format!("invalid daemon endpoint {:?}", self.endpoint))?;
        ensure!(
            addr.ip().is_loopback(),
            "refusing non-loopback daemon endpoint {addr}"
        );
        Ok(addr)
    }

    /// Read `AppHome/daemon.json` if present.
    ///
    /// # Errors
    /// Returns I/O, JSON decode, or validation failures for malformed discovery files.
    pub fn load(home: &AppHome) -> eyre::Result<Option<Self>> {
        let path = Self::path(home);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error)
                    .wrap_err_with(|| format!("cannot read daemon discovery {}", path.display()));
            }
        };
        let record: Self = facet_json::from_slice(&bytes)
            .wrap_err_with(|| format!("invalid daemon discovery JSON at {}", path.display()))?;
        record.validate()?;
        Ok(Some(record))
    }

    /// Atomically persist `AppHome/daemon.json` with owner-only filesystem permissions before
    /// writing the authentication nonce.
    ///
    /// # Errors
    /// Reports validation, permission-hardening, write, or rename failures.
    pub fn save(&self, home: &AppHome) -> eyre::Result<()> {
        self.validate()?;
        home.ensure_dir()?;
        let mut json =
            facet_json::to_string_pretty(self).wrap_err("cannot encode daemon discovery JSON")?;
        json.push('\n');

        let path = Self::path(home);
        let temp = home.file_path(&format!(".daemon-{}.tmp", Uuid::new_v4()));
        let mut file = create_private_temp_file(&temp)?;
        let write_result = (|| -> eyre::Result<()> {
            #[cfg(windows)]
            restrict_windows_file_to_current_user(&temp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &path)
                .wrap_err_with(|| format!("cannot publish daemon discovery {}", path.display()))?;
            Ok(())
        })();
        if let Err(error) = write_result {
            if let Err(cleanup_error) = fs::remove_file(&temp) {
                tracing::warn!(
                    %cleanup_error,
                    path = %temp.display(),
                    "temporary daemon discovery cleanup failed"
                );
            }
            return Err(error);
        }
        Ok(())
    }

    /// Remove `AppHome/daemon.json` if present. Returns `Ok(true)` if a file was removed.
    ///
    /// # Errors
    /// Propagates filesystem errors other than `NotFound`.
    pub fn remove(home: &AppHome) -> eyre::Result<bool> {
        let path = Self::path(home);
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error)
                .wrap_err_with(|| format!("cannot remove daemon discovery {}", path.display())),
        }
    }

    /// Remove `AppHome/daemon.json` only if it still describes this exact daemon instance.
    ///
    /// # Errors
    /// Propagates filesystem read/remove errors other than `NotFound`.
    pub fn remove_if_instance(home: &AppHome, instance_id: &str) -> eyre::Result<bool> {
        match Self::load(home) {
            Ok(Some(existing)) if existing.instance_id == instance_id => Self::remove(home),
            Ok(_) => Ok(false),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "skipping daemon discovery removal because existing file could not be parsed"
                );
                Ok(false)
            }
        }
    }
}

fn create_private_temp_file(path: &Path) -> eyre::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .wrap_err_with(|| format!("cannot create temporary discovery file {}", path.display()))
}

#[cfg(windows)]
use windows::Win32::Foundation::HLOCAL;
#[cfg(windows)]
use windows::Win32::Foundation::LocalFree;

#[cfg(windows)]
struct LocalAllocGuard(HLOCAL);

#[cfg(windows)]
impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was allocated by a Win32 LocalAlloc-backed API and has not been freed.
            let _ = unsafe { LocalFree(Some(self.0)) };
        }
    }
}

#[cfg(windows)]
fn current_user_sid_string() -> eyre::Result<String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::GetTokenInformation;
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::Security::TOKEN_USER;
    use windows::Win32::Security::TokenUser;
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::Win32::System::Threading::OpenProcessToken;
    use windows::core::Owned;
    use windows::core::PWSTR;

    // SAFETY: `GetCurrentProcess` returns the current process pseudo-handle without side effects.
    let process = unsafe { GetCurrentProcess() };
    let mut raw_token = HANDLE::default();
    // SAFETY: `process` is the current process pseudo-handle and `raw_token` is a valid out pointer.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut raw_token) }
        .wrap_err("OpenProcessToken failed")?;
    // SAFETY: `OpenProcessToken` succeeded and transferred one owned token handle.
    let token = unsafe { Owned::new(raw_token) };

    let mut required_len = 0_u32;
    // SAFETY: Querying required buffer length with `None` buffer is documented by Win32.
    let _ = unsafe { GetTokenInformation(*token, TokenUser, None, 0, &raw mut required_len) };
    ensure!(
        required_len > 0,
        "GetTokenInformation returned zero length for TokenUser"
    );

    let mut buffer = vec![0_u8; required_len as usize];
    // SAFETY: `buffer` has length `required_len` and `*token` is an open TOKEN_QUERY handle.
    unsafe {
        GetTokenInformation(
            *token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            required_len,
            &raw mut required_len,
        )
    }
    .wrap_err("GetTokenInformation(TokenUser) failed")?;

    #[expect(
        clippy::cast_ptr_alignment,
        reason = "Win32 GetTokenInformation writes a properly aligned TOKEN_USER at the start of the buffer"
    )]
    // SAFETY: `GetTokenInformation` populated a valid `TOKEN_USER` structure within `buffer`.
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_ptr = PWSTR::null();
    // SAFETY: `token_user.User.Sid` is a valid SID pointer inside `buffer` and `sid_ptr` is an out pointer.
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &raw mut sid_ptr) }
        .wrap_err("ConvertSidToStringSidW failed")?;
    let _sid_guard = LocalAllocGuard(HLOCAL(sid_ptr.0.cast()));
    // SAFETY: `ConvertSidToStringSidW` succeeded and returned a NUL-terminated UTF-16 string.
    let sid = unsafe { sid_ptr.to_string() }.wrap_err("invalid UTF-16 SID string")?;
    Ok(sid)
}

#[cfg(windows)]
fn restrict_windows_file_to_current_user(path: &Path) -> eyre::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Security::ACL;
    use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows::Win32::Security::Authorization::SDDL_REVISION_1;
    use windows::Win32::Security::Authorization::SE_FILE_OBJECT;
    use windows::Win32::Security::Authorization::SetNamedSecurityInfoW;
    use windows::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows::Win32::Security::GetSecurityDescriptorDacl;
    use windows::Win32::Security::PROTECTED_DACL_SECURITY_INFORMATION;
    use windows::Win32::Security::PSECURITY_DESCRIPTOR;
    use windows::core::BOOL;
    use windows::core::PCWSTR;
    use windows::core::PWSTR;

    let user_sid = current_user_sid_string()?;
    // Protected DACL granting full access solely to the current user and LocalSystem.
    let sddl = format!("D:P(A;;GA;;;{user_sid})(A;;GA;;;SY)");
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl_wide` is NUL-terminated UTF-16 and `sd` is a valid out pointer.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_wide.as_ptr()),
            SDDL_REVISION_1,
            &raw mut sd,
            None,
        )
    }
    .wrap_err("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;
    let _sd_guard = LocalAllocGuard(HLOCAL(sd.0));

    let mut dacl_present = BOOL::default();
    let mut dacl_defaulted = BOOL::default();
    let mut dacl_ptr: *mut ACL = std::ptr::null_mut();
    // SAFETY: `sd` is a valid security descriptor allocated above; out pointers are valid.
    unsafe {
        GetSecurityDescriptorDacl(
            sd,
            &raw mut dacl_present,
            &raw mut dacl_ptr,
            &raw mut dacl_defaulted,
        )
    }
    .wrap_err("GetSecurityDescriptorDacl failed")?;
    ensure!(
        dacl_present.as_bool() && !dacl_ptr.is_null(),
        "protected DACL was not present in generated security descriptor"
    );

    let mut path_wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `path_wide` is NUL-terminated UTF-16 and `dacl_ptr` borrows from the live `sd` guard.
    let status = unsafe {
        SetNamedSecurityInfoW(
            PWSTR(path_wide.as_mut_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl_ptr),
            None,
        )
    };
    ensure!(
        status == ERROR_SUCCESS,
        "SetNamedSecurityInfoW failed for {}: Win32 error {}",
        path.display(),
        status.0
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn discovery_roundtrips_redacts_nonce_and_rejects_non_loopback() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = AppHome(dir.path().to_path_buf());
        let nonce = DaemonDiscovery::generate_auth_nonce();
        assert_eq!(nonce.len(), 64);

        let endpoint = SocketAddr::from((Ipv4Addr::LOCALHOST, 42424));
        let record = DaemonDiscovery::new(
            Uuid::new_v4().to_string(),
            endpoint,
            nonce.clone(),
            1_700_000_000_000,
            dir.path().join("cache"),
            None,
        )?;
        assert!(!format!("{record:?}").contains(&nonce));
        assert!(format!("{record:?}").contains("[redacted]"));

        record.save(&home)?;
        let loaded = DaemonDiscovery::load(&home)?.expect("discovery file should exist");
        assert_eq!(loaded, record);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(DaemonDiscovery::path(&home))?
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(!DaemonDiscovery::remove_if_instance(
            &home,
            "other-instance"
        )?);
        assert!(DaemonDiscovery::path(&home).exists());
        assert!(DaemonDiscovery::remove_if_instance(
            &home,
            &record.instance_id
        )?);
        assert!(!DaemonDiscovery::path(&home).exists());

        let non_loopback = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 10), 42424));
        let _ = DaemonDiscovery::new(
            Uuid::new_v4().to_string(),
            non_loopback,
            nonce,
            1_700_000_000_000,
            dir.path().join("cache"),
            None,
        )
        .unwrap_err();
        Ok(())
    }
}
