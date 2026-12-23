use eyre::WrapErr;
use eyre::ensure;
use facet::Facet;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;

/// Wire protocol version negotiated between `teamy-zerogrep` CLI clients and the local daemon.
pub const DAEMON_PROTOCOL_VERSION: u32 = 1;

/// 8-byte connection preface so unrelated local traffic (such as HTTP probes) fails immediately.
pub const DAEMON_FRAME_MAGIC: &[u8; 8] = b"TZGD0001";

/// Upper memory bound for a single framed JSON message (128 MiB accommodates multi-repo payloads).
pub const MAX_DAEMON_FRAME_BYTES: usize = 128 * 1024 * 1024;

/// Constant-time comparison for local daemon authentication nonces.
#[must_use]
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Write the connection protocol magic header.
///
/// # Errors
/// Returns transport write failures.
pub async fn write_magic<W: AsyncWrite + Unpin>(writer: &mut W) -> eyre::Result<()> {
    writer
        .write_all(DAEMON_FRAME_MAGIC)
        .await
        .wrap_err("failed to write daemon protocol header")?;
    Ok(())
}

/// Read and verify the connection protocol magic header.
///
/// # Errors
/// Returns transport read failures or a protocol mismatch error.
pub async fn read_magic<R: AsyncRead + Unpin>(reader: &mut R) -> eyre::Result<()> {
    let mut magic = [0_u8; 8];
    reader
        .read_exact(&mut magic)
        .await
        .wrap_err("failed to read daemon protocol header")?;
    ensure!(
        &magic == DAEMON_FRAME_MAGIC,
        "unexpected daemon protocol header"
    );
    Ok(())
}

/// Serialize a typed Facet message and write it as a length-prefixed UTF-8 JSON frame.
///
/// # Errors
/// Returns serialization, frame-size, or transport write failures.
pub async fn write_frame<W, T>(writer: &mut W, message: &T) -> eyre::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Facet<'static>,
{
    let payload = facet_json::to_string(message).wrap_err("failed to encode daemon IPC frame")?;
    ensure!(
        payload.len() <= MAX_DAEMON_FRAME_BYTES,
        "daemon IPC frame exceeds maximum size ({} > {MAX_DAEMON_FRAME_BYTES} bytes)",
        payload.len()
    );
    let len = u32::try_from(payload.len()).wrap_err("daemon IPC frame length overflow")?;
    writer
        .write_all(&len.to_be_bytes())
        .await
        .wrap_err("failed to write daemon frame length")?;
    writer
        .write_all(payload.as_bytes())
        .await
        .wrap_err("failed to write daemon frame payload")?;
    writer
        .flush()
        .await
        .wrap_err("failed to flush daemon IPC frame")?;
    Ok(())
}

/// Read one length-prefixed UTF-8 JSON frame. Returns `Ok(None)` on clean EOF before the header.
///
/// # Errors
/// Returns transport read failures, oversized frame errors, or JSON decode errors.
pub async fn read_frame<R, T>(reader: &mut R) -> eyre::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: Facet<'static>,
{
    let mut header = [0_u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error).wrap_err("failed to read daemon frame length"),
    }
    let len = usize::try_from(u32::from_be_bytes(header)).wrap_err("frame length overflow")?;
    ensure!(
        len <= MAX_DAEMON_FRAME_BYTES,
        "daemon IPC frame exceeds maximum size ({len} > {MAX_DAEMON_FRAME_BYTES} bytes)"
    );
    let mut buf = vec![0_u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .wrap_err("failed to read daemon frame payload")?;
    let value = facet_json::from_slice(&buf).wrap_err("failed to decode daemon IPC frame")?;
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[test]
    fn constant_time_eq_compares_lengths_and_bytes() {
        assert!(constant_time_eq(b"abc123", b"abc123"));
        assert!(!constant_time_eq(b"abc123", b"abc124"));
        assert!(!constant_time_eq(b"abc123", b"abc12"));
    }

    #[tokio::test]
    async fn magic_and_frame_roundtrip_and_reject_garbage() -> eyre::Result<()> {
        let (mut client, mut server) = duplex(4096);
        write_magic(&mut client).await?;
        write_frame(&mut client, &String::from("hello daemon")).await?;
        drop(client);

        read_magic(&mut server).await?;
        let received: Option<String> = read_frame(&mut server).await?;
        assert_eq!(received.as_deref(), Some("hello daemon"));
        let eof: Option<String> = read_frame(&mut server).await?;
        assert_eq!(eof, None);

        let (mut bad_client, mut bad_server) = duplex(128);
        bad_client.write_all(b"GET / HTTP/1.1\r\n").await?;
        drop(bad_client);
        assert!(read_magic(&mut bad_server).await.is_err());
        Ok(())
    }
}
