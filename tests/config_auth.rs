use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Output;
use teamy_zerogrep::config::ConfigShowReport;
use teamy_zerogrep::credentials::AuthStatusReport;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env(APP_HOME_ENV_VAR, home)
        .env("SUBQ_API_KEY", "secret-marker")
        .args(args)
        .output()
        .unwrap()
}
fn success(home: &Path, args: &[&str]) -> String {
    let output = run(home, args);
    assert!(output.status.success(), "{args:?} {output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("secret-marker"));
    text
}
#[test]
fn offline_configuration() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let path = home.join("config.json");
    let validate = ["config", "validate"];
    let show = ["config", "show", "--output-format", "json"];
    success(home, &validate);
    assert_eq!(
        facet_json::from_str::<ConfigShowReport>(&success(home, &show))?.source,
        "default"
    );
    assert!(!path.exists());
    success(
        home,
        &[
            "config",
            "endpoint",
            "set",
            "--url",
            "http://localhost:8888/v1",
        ],
    );
    success(home, &["config", "model", "set", "--snap", "snap-custom"]);
    success(
        home,
        &[
            "config",
            "credential",
            "set",
            "--provider",
            "teamy-broker",
            "--cache-mode",
            "broker-lease",
            "--broker-account",
            "account-marker",
            "--broker-secret-ref",
            "op://SyntheticVault/SubQ/api-key",
        ],
    );
    success(home, &validate);
    let text = success(home, &show);
    assert!(!text.contains("account-marker") && !text.contains("SyntheticVault"));
    assert_eq!(text.matches("[redacted]").count(), 2);
    assert!(text.contains("http://localhost:8888/v1") && text.contains("snap-custom"));
    assert_eq!(
        facet_json::from_str::<ConfigShowReport>(&text)?.source,
        "file"
    );
    let saved = fs::read_to_string(&path)?;
    assert!(!saved.contains("secret-marker"));
    for args in [
        &["config", "model", "set"][..],
        &["config", "model", "set", "--savant", "subq-savant-latest"],
        &["config", "endpoint", "set", "--url", "https://"],
        &["config", "credential", "set", "--broker-account", "   "],
        &[
            "config",
            "credential",
            "set",
            "--broker-secret-ref",
            "not-an-op-ref",
        ],
    ] {
        assert!(!run(home, args).status.success());
        assert_eq!(fs::read_to_string(&path)?, saved);
    }
    success(home, &["config", "credential", "clear"]);
    assert!(!fs::read_to_string(&path)?.contains("account-marker"));
    success(
        home,
        &["config", "credential", "set", "--provider", "teamy-broker"],
    );
    let incomplete = run(home, &["auth", "login"]);
    assert!(!incomplete.status.success());
    let incomplete_stderr = String::from_utf8_lossy(&incomplete.stderr);
    assert!(
        incomplete_stderr.contains("--broker-account")
            || incomplete_stderr.contains("Windows only"),
        "unexpected stderr: {incomplete_stderr}"
    );
    success(home, &["config", "credential", "clear"]);
    fs::write(&path, "{")?;
    assert!(!run(home, &validate).status.success());
    assert_eq!(fs::read_to_string(&path)?, "{");
    Ok(())
}
#[test]
fn login_is_process_local() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    for (action, expected) in [
        ("status", false),
        ("login", true),
        ("status", false),
        ("logout", false),
    ] {
        let text = success(dir.path(), &["auth", action]);
        let report: AuthStatusReport = facet_json::from_str(&text)?;
        assert_eq!(report.logged_in, expected);
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}
