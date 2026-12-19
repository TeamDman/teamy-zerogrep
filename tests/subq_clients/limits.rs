use std::time::Duration;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::subq::BigCallGate;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::subq::TpmPacer;
use tokio::time::advance;
use tokio::time::pause;
use tokio::time::timeout;
use uuid::Uuid;

#[tokio::test]
async fn pacer_settles_and_expires_each_reservation_at_its_own_deadline() -> eyre::Result<()> {
    pause();
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let pacer = TpmPacer::new(10, 65.0);
            let (first, waited) = pacer.acquire(10, &scope).await?;
            assert!(waited.abs() < f64::EPSILON);
            let (second, ()) = tokio::join!(biased;
                pacer.acquire(6, &scope),
                async {
                    advance(Duration::from_secs(5)).await;
                    pacer.settle(first, 4);
                }
            );
            let (second, waited) = second?;
            assert!((waited - 5.0).abs() < 0.01);
            assert_eq!(pacer.in_window(), 10);

            // The first reservation expires at t=65, the second at t=70.
            let (_, waited) = pacer.acquire(4, &scope).await?;
            assert!((waited - 60.0).abs() < 0.01);
            pacer.settle(second, 8);
            assert_eq!(pacer.in_window(), 12);
            advance(Duration::from_secs(5)).await;
            assert_eq!(pacer.in_window(), 4);
            let (_, waited) = pacer.acquire(12, &scope).await?;
            assert!((waited - 60.0).abs() < 0.01);
            assert_eq!(pacer.in_window(), 12);

            let (blocked, ()) = tokio::join!(biased;
                pacer.acquire(1, &scope),
                async { scope.request_cancel("cancel pending reservation"); }
            );
            assert!(matches!(blocked, Err(SubqError::Cancelled)));
            assert_eq!(pacer.in_window(), 12);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn big_calls_serialize_but_small_calls_bypass_the_queue() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let dir = tempfile::tempdir()?;
            let gate = BigCallGate::new(Uuid::new_v4().to_string(), dir.path().to_owned(), 100);
            let first = gate.acquire(100, &scope).await?;
            let mut task = tokio::spawn({
                let scope = scope.clone();
                let gate = gate.clone();
                async move { gate.acquire(101, &scope).await }
            });
            timeout(Duration::from_millis(100), &mut task)
                .await
                .unwrap_err();
            let _small = timeout(Duration::from_secs(2), gate.acquire(99, &scope)).await??;
            drop(first);
            let _next = timeout(Duration::from_secs(2), task).await???;
            let (blocked, ()) = tokio::join!(biased;
                gate.acquire(100, &scope),
                async { scope.request_cancel("cancel waiting for local permit"); }
            );
            assert!(matches!(blocked, Err(SubqError::Cancelled)));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn cancellation_interrupts_a_pending_os_lock() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let key = Uuid::new_v4().to_string();
    // Two instances share the OS lock but have independent semaphores.
    let first = BigCallGate::new(&key, dir.path().to_owned(), 1);
    let second = BigCallGate::new(&key, dir.path().to_owned(), 1);
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let held = first.acquire(1, &scope).await?;
            let mut pending = std::pin::pin!(second.acquire(1, &scope));
            timeout(Duration::from_millis(100), &mut pending)
                .await
                .unwrap_err();
            scope.request_cancel("cancel waiting for OS lock");
            let result = timeout(Duration::from_secs(2), pending).await?;
            assert!(matches!(result, Err(SubqError::Cancelled)));
            drop(held);
            Ok(())
        })
        .await
}

#[cfg(windows)]
const CHILD_KEY: &str = "TEAMY_ZEROGREP_TEST_MUTEX_KEY";

#[cfg(windows)]
#[tokio::test]
async fn mutex_child() -> eyre::Result<()> {
    use std::io;
    use std::io::Read;
    use std::io::Write;

    let Ok(key) = std::env::var(CHILD_KEY) else {
        return Ok(());
    };
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let dir = tempfile::tempdir()?;
            let gate = BigCallGate::new(key, dir.path().to_owned(), 1);
            let guard = gate.acquire(1, &scope).await?;
            let mut signal = io::stdout().lock();
            signal.write_all(b"mutex-ready\n")?;
            signal.flush()?;
            let mut command = [0_u8];
            io::stdin().read_exact(&mut command)?;
            if command == *b"A" {
                // Simulate process death with a live holder. The helper's
                // filtered test binary exits as soon as this test returns.
                std::mem::forget(guard);
            }
            Ok(())
        })
        .await
}

#[cfg(windows)]
#[tokio::test]
async fn mutex_serializes_across_processes_and_recovers_after_abandonment() -> eyre::Result<()> {
    use std::env;
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::io::BufReader;
    use tokio::process::Command;

    timeout(
        Duration::from_secs(20),
        CancellationToken::new().with_async_scope(|scope| async move {
            for command in *b"RA" {
                let key = Uuid::new_v4().to_string();
                let mut child = Command::new(env::current_exe()?)
                    .args(["--exact", "limits::mutex_child", "--nocapture"])
                    .env(CHILD_KEY, &key)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
                loop {
                    let line = lines
                        .next_line()
                        .await?
                        .ok_or_else(|| eyre::eyre!("mutex helper exited without acquiring"))?;
                    if line.ends_with("mutex-ready") {
                        break;
                    }
                }
                let dir = tempfile::tempdir()?;
                let gate = BigCallGate::new(key, dir.path().to_owned(), 1);
                let mut pending = std::pin::pin!(gate.acquire(1, &scope));
                timeout(Duration::from_millis(150), &mut pending)
                    .await
                    .unwrap_err();
                child.stdin.take().unwrap().write_all(&[command]).await?;
                let guard = pending.await?;
                assert!(child.wait().await?.success());
                drop(guard);
                let _reacquired = gate.acquire(1, &scope).await?;
            }
            eyre::Ok(())
        }),
    )
    .await?
}
