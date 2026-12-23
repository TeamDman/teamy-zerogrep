use super::DoctorReport;
use super::DoctorRequest;
use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::domain::RootRole;
use crate::packer::Calibration;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::T5;
use crate::packer::TokenCounter;
use crate::packer::classify;
use crate::packer::render_file;
use crate::packer::scan_repo;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use teamy_cancellation::CancellationScope;

fn broker_executable_available(executable: Option<&str>) -> bool {
    if let Some(path) = executable {
        let path = Path::new(path);
        return path.is_absolute() && path.is_file();
    }
    #[cfg(windows)]
    {
        teamy_broker_sdk::Client::discover_executable().is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// # Errors
/// Reports scan, configuration and session load errors.
pub fn doctor(
    request: DoctorRequest,
    home: &AppHome,
    cache: &CacheHome,
    c: &CancellationScope,
) -> eyre::Result<DoctorReport> {
    c.bail_if_cancelled()?;
    let config = AppConfig::load(home)?.values.credential;
    let (provider_ready, broker_executable_available, provider_note) = match config.provider {
        CredentialProviderKind::Env => (
            std::env::var_os("SUBQ_API_KEY").is_some_and(|v| !v.is_empty()),
            None,
            None,
        ),
        CredentialProviderKind::TeamyBroker => {
            let configured = cfg!(windows)
                && config.broker_account.is_some()
                && config.broker_secret_ref.is_some();
            let available = broker_executable_available(config.broker_executable.as_deref());
            let note = if !cfg!(windows) {
                "Teamy Broker requires Windows. Use `config credential set --provider env` on this platform."
            } else if !configured {
                "Set --broker-account and --broker-secret-ref with `config credential set`."
            } else if !available && config.broker_executable.is_some() {
                "Set --broker-executable to the absolute path of an installed teamy-broker.exe file."
            } else if !available {
                "Install teamy-broker.exe on PATH or set --broker-executable to its absolute path."
            } else {
                "Run `teamy-broker setup` once before the first zerogrep_login. The daemon starts on login or via `teamy-broker start`."
            };
            (
                configured && available,
                Some(available),
                Some(note.to_owned()),
            )
        }
    };
    let tools = ["git", "rg", "ast-grep"]
        .map(|tool| {
            (
                tool.to_owned(),
                Command::new(tool)
                    .arg("--version")
                    .output()
                    .is_ok_and(|o| o.status.success()),
            )
        })
        .into();
    let counter = TokenCounter {
        calibration: Calibration::load(cache)?,
    };
    let mut languages = BTreeMap::new();
    let mut tiers = BTreeMap::new();
    let mut estimated_tokens = 0;
    for root in request.roots.as_slice() {
        for (path, text) in scan_repo(root, DEFAULT_MAX_DATA_FILE_BYTES, c)?.0 {
            let rel = &path[root.snapshot_prefix.len()..];
            let tier = if root.role == RootRole::Dependency {
                T5
            } else {
                classify(rel)
            };
            let ext = Path::new(rel)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("other")
                .to_lowercase();
            let language = match ext.as_str() {
                "rs" => "Rust",
                "py" => "Python",
                "ts" | "tsx" => "TypeScript",
                "js" | "jsx" => "JavaScript",
                "md" => "Markdown",
                other => other,
            };
            *languages.entry(language.to_owned()).or_default() += 1;
            *tiers.entry(tier.to_owned()).or_default() += 1;
            estimated_tokens += counter.count(&render_file(&path, tier, &text));
        }
    }
    let session = if let Some(id) = request.session {
        Some(SessionStore::new(cache, None)?.load(&id)?.status())
    } else {
        None
    };
    Ok(DoctorReport {
        tools,
        config_valid: true,
        provider: config.provider,
        provider_ready,
        broker_executable_available,
        provider_note,
        languages,
        tiers,
        estimated_tokens,
        session,
    })
}
