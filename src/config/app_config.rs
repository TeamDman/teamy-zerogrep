use super::AppConfigV1;
use super::AppConfigVersionPreflight;
use super::RedactedAppConfig;
use crate::domain::ModelId;
use crate::domain::TokenBudget;
use crate::paths::AppHome;
use eyre::Context;
use eyre::ensure;
use std::fs;
use std::io::ErrorKind;
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub values: AppConfigV1,
}

impl AppConfig {
    #[must_use]
    pub fn path(home: &AppHome) -> PathBuf {
        home.file_path("config.json")
    }

    /// # Errors
    /// Fails on inaccessible, malformed or unsupported configuration.
    pub fn load(home: &AppHome) -> eyre::Result<Self> {
        Ok(Self::load_with_source(home)?.0)
    }
    pub(crate) fn load_with_source(home: &AppHome) -> eyre::Result<(Self, &'static str)> {
        let path = Self::path(home);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok((Self::default(), "default")),
            Err(e) => return Err(e).wrap_err_with(|| format!("cannot read {}", path.display())),
        };
        let header: AppConfigVersionPreflight =
            facet_json::from_slice(&bytes).wrap_err("invalid config.json schema header")?;
        ensure!(
            header.schema_version == 1,
            "unsupported config.json schema_version {} (expected 1)",
            header.schema_version
        );
        let mut config = Self {
            values: facet_json::from_slice(&bytes).wrap_err("invalid config.json v1")?,
        };
        config.validate()?;
        Ok((config, "file"))
    }

    fn validate(&mut self) -> eyre::Result<()> {
        let v = &mut self.values;
        ensure!(
            v.schema_version == 1,
            "unsupported schema_version {}",
            v.schema_version
        );
        Self::validate_endpoint(&v.subq_base_url)?;
        v.savant_model = ModelId::new(&v.savant_model)
            .wrap_err("invalid savant_model")?
            .as_str()
            .into();
        v.snap_model = ModelId::new(&v.snap_model)
            .wrap_err("invalid snap_model")?
            .as_str()
            .into();
        TokenBudget::new(v.max_context_tokens)?;
        ensure!(
            v.request_timeout_secs > 0,
            "request_timeout_secs must be positive"
        );
        if let Some(first_token_secs) = v.first_token_timeout_secs {
            ensure!(
                first_token_secs > 0,
                "first_token_timeout_secs must be positive"
            );
        }
        ensure!(v.max_input_tpm > 0, "max_input_tpm must be positive");
        for (field, value) in [
            ("broker_account", &mut v.credential.broker_account),
            ("broker_secret_ref", &mut v.credential.broker_secret_ref),
            ("broker_executable", &mut v.credential.broker_executable),
        ] {
            if let Some(raw) = value {
                let trimmed = raw.trim();
                ensure!(
                    !trimmed.is_empty(),
                    "{field} must not be blank (use `config credential clear` to remove it)"
                );
                ensure!(
                    !trimmed.chars().any(char::is_control),
                    "{field} must not contain control characters"
                );
                *raw = trimmed.to_owned();
            }
        }
        if let Some(account) = &v.credential.broker_account {
            ensure!(
                !account.starts_with('-'),
                "broker_account must not start with '-'"
            );
        }
        if let Some(secret_ref) = &v.credential.broker_secret_ref {
            ensure!(
                secret_ref.strip_prefix("op://").is_some_and(|rest| rest
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .count()
                    >= 3),
                "broker_secret_ref must be an explicit op://Vault/Item/Field reference"
            );
        }
        if let Some(path) = &v.credential.broker_executable {
            ensure!(
                Path::new(path).is_absolute(),
                "broker_executable must be an absolute path"
            );
        }
        Ok(())
    }

    pub(crate) fn validate_endpoint(url: &str) -> eyre::Result<()> {
        ensure!(
            !url.chars().any(|c| c.is_whitespace() || c.is_control()) && !url.contains('\\'),
            "invalid endpoint URL"
        );
        let parsed = reqwest::Url::parse(url).wrap_err("invalid endpoint URL")?;
        let host = parsed
            .host_str()
            .ok_or_else(|| eyre::eyre!("endpoint requires a host"))?;
        ensure!(
            url.split_once("://")
                .is_some_and(|(_, rest)| !rest.starts_with('/'))
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "endpoint must be a base URL without credentials, query or fragment"
        );
        // URL host strings retain the brackets around IPv6 literals.
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        ensure!(
            parsed.scheme() == "https" || (parsed.scheme() == "http" && loopback),
            "endpoint requires HTTPS except for HTTP on localhost or a loopback IP"
        );
        Ok(())
    }

    /// # Errors
    /// Fails if validation, encoding, writing or atomic replacement fails.
    pub fn save(&self, home: &AppHome) -> eyre::Result<()> {
        let mut config = self.clone();
        config.validate()?;
        let mut json =
            facet_json::to_string_pretty(&config.values).wrap_err("cannot encode config.json")?;
        json.push('\n');
        home.ensure_dir()?;
        let tmp = home.file_path(&format!("config-{}.tmp", Uuid::new_v4()));
        let mut file = fs::File::create_new(&tmp).wrap_err("cannot create temporary config")?;
        let result = (move || {
            file.write_all(json.as_bytes())?;
            file.sync_all()
        })();
        let result = result.and_then(|()| fs::rename(&tmp, Self::path(home)));
        if result.is_err()
            && let Err(error) = fs::remove_file(&tmp)
        {
            tracing::warn!(%error, path = %tmp.display(), "temporary config cleanup failed");
        }
        result.wrap_err("cannot replace config.json")
    }

    #[must_use]
    pub fn redacted(&self) -> RedactedAppConfig {
        let mut values = self.values.clone();
        for value in [
            &mut values.credential.broker_account,
            &mut values.credential.broker_secret_ref,
        ]
        .into_iter()
        .flatten()
        {
            *value = "[redacted]".into();
        }
        RedactedAppConfig { values }
    }

    /// Resolve the effective first-token / stream-stall timeout in seconds.
    ///
    /// Precedence:
    /// 1. `TEAMY_ZEROGREP_FIRST_TOKEN_TIMEOUT_SECS` environment variable, when set.
    /// 2. `config.json` `first_token_timeout_secs`, when configured.
    /// 3. [`crate::subq::DEFAULT_FIRST_TOKEN_TIMEOUT_SECS`] (300s).
    ///
    /// # Errors
    /// Fails if `TEAMY_ZEROGREP_FIRST_TOKEN_TIMEOUT_SECS` is non-numeric or zero, or if the
    /// configured value is zero.
    pub fn effective_first_token_timeout_secs(&self) -> eyre::Result<u64> {
        if let Some(raw) = std::env::var_os(crate::subq::FIRST_TOKEN_TIMEOUT_ENV_VAR) {
            let text = raw.to_string_lossy();
            let parsed = text.trim().parse::<u64>().wrap_err_with(|| {
                format!(
                    "{} must be a positive integer number of seconds, got {:?}",
                    crate::subq::FIRST_TOKEN_TIMEOUT_ENV_VAR,
                    text.as_ref()
                )
            })?;
            ensure!(
                parsed > 0,
                "{} must be positive",
                crate::subq::FIRST_TOKEN_TIMEOUT_ENV_VAR
            );
            return Ok(parsed);
        }
        let secs = self
            .values
            .first_token_timeout_secs
            .unwrap_or(crate::subq::DEFAULT_FIRST_TOKEN_TIMEOUT_SECS);
        ensure!(secs > 0, "first_token_timeout_secs must be positive");
        Ok(secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_require_https_except_on_loopback() -> eyre::Result<()> {
        let mut config = AppConfig::default();
        for url in [
            "https://api.subq.ai/v1",
            "http://127.0.0.1:8080/v1",
            "http://127.42.0.2/v1",
            "http://localhost:8080/v1",
            "http://LOCALHOST/v1",
            "http://[::1]:8080/v1",
        ] {
            config.values.subq_base_url = url.into();
            config.validate()?;
        }
        for url in [
            "http://api.subq.ai/v1",
            "http://10.0.0.5/v1",
            "http://localhost.example/v1",
            "http://[::2]/v1",
            "ftp://localhost/v1",
            "https://user:pass@api.subq.ai/v1",
            "https://user@api.subq.ai/v1",
            "https://api.subq.ai/v1?x=1",
            "https://api.subq.ai/v1#fragment",
            "https://api.subq.ai/v 1",
            "https://api.subq.ai/v\u{7f}1",
            "https://api.subq.ai\\v1",
            "https:///v1",
        ] {
            config.values.subq_base_url = url.into();
            let _ = config.validate().expect_err(url);
        }
        Ok(())
    }

    #[test]
    fn isolated_replacement() -> eyre::Result<()> {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let first = AppHome(a.path().into());
        let second = AppHome(b.path().into());
        let mut cfg = AppConfig::load(&first)?;
        cfg.save(&first)?;
        cfg.values.snap_model = "custom".into();
        cfg.save(&second)?;
        cfg.values.snap_model = "other".into();
        cfg.save(&first)?;
        assert_eq!(AppConfig::load(&first)?, cfg);
        assert_eq!(AppConfig::load(&second)?.values.snap_model, "custom");
        assert_eq!(fs::read_dir(a.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn failed_replacement_removes_temporary_file() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = AppHome(dir.path().into());
        fs::create_dir(AppConfig::path(&home))?;
        let error = AppConfig::default().save(&home).unwrap_err();
        assert!(error.to_string().contains("replace config.json"));
        assert!(AppConfig::path(&home).is_dir());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn broker_executable_requires_an_absolute_path_before_writing() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = AppHome(dir.path().into());
        let mut config = AppConfig::default();
        config.values.credential.broker_executable = Some("teamy-broker.exe".into());
        let error = config.save(&home).unwrap_err();
        assert_eq!(
            error.to_string(),
            "broker_executable must be an absolute path"
        );
        assert!(!AppConfig::path(&home).exists());

        let path = dir.path().join("teamy-broker.exe");
        config.values.credential.broker_executable = Some(path.display().to_string());
        config.save(&home)?;
        assert_eq!(AppConfig::load(&home)?, config);
        Ok(())
    }

    #[test]
    fn invalid_limits_are_rejected_before_writing() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = AppHome(dir.path().into());
        for (timeout, tpm, tokens) in [
            (0, 1, 1),
            (1, 0, 1),
            (1, 1, 0),
            (1, 1, TokenBudget::MAX + 1),
        ] {
            let mut cfg = AppConfig::default();
            cfg.values.request_timeout_secs = timeout;
            cfg.values.max_input_tpm = tpm;
            cfg.values.max_context_tokens = tokens;
            let _ = cfg.save(&home).unwrap_err();
            assert!(!AppConfig::path(&home).exists());
        }
        Ok(())
    }

    #[test]
    fn preflight() -> eyre::Result<()> {
        let d = tempfile::tempdir()?;
        let home = AppHome(d.path().into());
        fs::write(AppConfig::path(&home), r#"{"schema_version":99}"#)?;
        assert!(
            AppConfig::load(&home)
                .unwrap_err()
                .to_string()
                .contains("unsupported config.json schema_version 99")
        );
        fs::write(AppConfig::path(&home), "{")?;
        let _ = AppConfig::load(&home).unwrap_err();
        Ok(())
    }
}
