use std::io::Read;
use std::io::{self};

/// Retain only the first 4 KiB, but keep draining so a full pipe never stalls the child.
pub(crate) fn drain_stderr(mut stderr: impl Read) -> io::Result<String> {
    let mut diagnostic = Vec::new();
    stderr.by_ref().take(4096).read_to_end(&mut diagnostic)?;
    io::copy(&mut stderr, &mut io::sink())?;
    Ok(String::from_utf8_lossy(&diagnostic).into_owned())
}

#[test]
fn diagnostic_is_bounded_and_pipe_drained() -> io::Result<()> {
    let bytes = vec![b'a'; 1 << 20];
    let mut input = bytes.as_slice();
    assert_eq!(drain_stderr(&mut input)?, "a".repeat(4096));
    assert!(input.is_empty(), "expected to drain all diagnostic bytes");
    Ok(())
}
