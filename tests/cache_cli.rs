use std::fs;
use std::process::Command;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;

#[test]
fn invalid_cache_override_never_uses_the_working_directory() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("calibration.json");
    fs::write(&file, "preserve")?;
    for command in ["show", "clean"] {
        for invalid in ["", "   "] {
            let output = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
                .current_dir(dir.path())
                .args(["cache", command])
                .env(APP_CACHE_ENV_VAR, invalid)
                .output()?;
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains(APP_CACHE_ENV_VAR));
            assert_eq!(fs::read_to_string(&file)?, "preserve");
        }
    }
    Ok(())
}

#[test]
fn subsequent_invocations_append_to_the_same_log() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("events.ndjson");
    let mut previous = String::new();
    for _ in 0..2 {
        let output = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
            .current_dir(dir.path())
            .args(["--debug", "--log-file"])
            .arg(&log)
            .args(["cache", "show"])
            .env(APP_CACHE_ENV_VAR, dir.path().join("cache"))
            .output()?;
        assert!(output.status.success(), "{output:?}");
        let contents = fs::read_to_string(&log)?;
        assert!(contents.starts_with(&previous));
        assert!(contents.len() > previous.len());
        previous = contents;
    }
    Ok(())
}
