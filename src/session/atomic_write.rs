use std::fs;
use std::io::Write;
use std::path::Path;
use uuid::Uuid;

pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> eyre::Result<()> {
    let temp = path.with_file_name(format!(".{}.tmp", Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp)?;
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if let Err(error) = result {
        if let Err(cleanup_error) = fs::remove_file(&temp) {
            tracing::warn!(
                %cleanup_error,
                path = %temp.display(),
                "temporary file cleanup failed after atomic write error"
            );
        }
        return Err(error.into());
    }
    Ok(())
}
