use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

#[derive(Debug)]
pub struct Ledger(PathBuf);
impl Ledger {
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self(dir.join("ledger.jsonl"))
    }
    /// # Errors
    /// Reports serialization, locking or append errors.
    pub fn record<T: facet::Facet<'static>>(&self, entry: &T) -> eyre::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&self.0)?;
        file.lock()?;
        let mut line = facet_json::to_string(entry)?;
        line.push('\n');
        file.write_all(line.as_bytes())?;
        Ok(())
    }
}
