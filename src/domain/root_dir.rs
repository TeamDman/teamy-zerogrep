use eyre::Context;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct RootDir(PathBuf);

impl RootDir {
    /// # Errors
    /// Returns an error if the directory cannot be resolved.
    pub fn new(path: impl AsRef<Path>) -> eyre::Result<Self> {
        let path = path.as_ref();
        eyre::ensure!(!path.as_os_str().is_empty(), "root directory is required");
        let resolved = dunce::canonicalize(path).map_err(|e| {
            let msg = if e.kind() == ErrorKind::NotFound {
                "root directory does not exist"
            } else {
                "cannot resolve root directory"
            };
            eyre::Report::new(e).wrap_err(format!("{msg}: {}", path.display()))
        })?;
        eyre::ensure!(
            resolved
                .metadata()
                .wrap_err("cannot inspect root path")?
                .is_dir(),
            "root path must be a directory: {}",
            path.display()
        );
        Ok(Self(resolved))
    }

    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

#[test]
fn requires_existing_directory() -> eyre::Result<()> {
    let d = tempfile::tempdir()?;
    RootDir::new(d.path())?;
    let p = d.path().join("file");
    assert!(
        RootDir::new(&p)
            .unwrap_err()
            .to_string()
            .contains("does not exist")
    );
    std::fs::write(&p, "")?;
    assert!(
        RootDir::new(p)
            .unwrap_err()
            .to_string()
            .contains("must be a directory")
    );
    Ok(())
}
