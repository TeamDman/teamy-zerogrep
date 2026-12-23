use super::BigCallGuard;
use super::SubqError;
use sha2::Digest;
use sha2::Sha256;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use teamy_cancellation::CancellationScope;
use tokio::sync::Semaphore;
use tokio::sync::oneshot;
#[cfg(windows)]
use windows::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows::core::Owned;

/// Serializes large requests in one SubQ quota pool, including across processes.
#[derive(Debug, Clone)]
pub struct BigCallGate {
    threshold: usize,
    permit: Arc<Semaphore>,
    #[cfg(windows)]
    name: String,
    #[cfg(not(windows))]
    path: PathBuf,
}

impl BigCallGate {
    #[must_use]
    pub fn new(scope_key: impl AsRef<str>, lock_dir: PathBuf, threshold: usize) -> Self {
        let digest = format!("{:x}", Sha256::digest(scope_key.as_ref().as_bytes()));
        let name = format!("teamy-zerogrep-big-call-{}", &digest[..16]);
        #[cfg(windows)]
        drop(lock_dir);
        Self {
            threshold,
            permit: Arc::new(Semaphore::new(1)),
            #[cfg(windows)]
            name: format!(r"Local\{name}"),
            #[cfg(not(windows))]
            path: lock_dir.join(format!("{name}.lock")),
        }
    }

    /// # Errors
    /// Returns cancellation or a failure to start the holder or acquire the lock.
    pub async fn acquire(
        &self,
        est_tokens: usize,
        cancellation: &CancellationScope,
    ) -> Result<BigCallGuard, SubqError> {
        cancellation.bail_if_cancelled()?;
        if est_tokens < self.threshold {
            return Ok(BigCallGuard::bypass());
        }
        let permit = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(SubqError::Cancelled),
            result = Arc::clone(&self.permit).acquire_owned() => {
                result.map_err(|_error| SubqError::Cancelled)?
            }
        };
        let gate = self.clone();
        let scope = cancellation.clone();
        let (ready, acquired) = oneshot::channel();
        let (release, released) = mpsc::channel();
        // The holder owns both locks so dropping a future never joins an OS
        // thread on the async worker, even while waiting for the OS lock.
        thread::Builder::new()
            .name("subq-big-call".into())
            .spawn(move || {
                match gate.lock(&scope, &released) {
                    Err(error) => {
                        // The acquiring future may have been dropped.
                        let _ = ready.send(Err(error));
                    }
                    Ok(handle) => {
                        if ready.send(Ok(())).is_ok() {
                            let _ = released.recv();
                        }
                        #[cfg(windows)]
                        {
                            use windows::Win32::System::Threading::ReleaseMutex;
                            // SAFETY: This thread acquired the live mutex in lock().
                            if let Err(error) = unsafe { ReleaseMutex(*handle) } {
                                tracing::error!(%error, "failed to release big-call mutex");
                            }
                        }
                        drop(handle);
                    }
                }
                drop(permit);
            })?;
        let guard = BigCallGuard::holding(release);
        acquired.await.map_err(io::Error::other)??;
        cancellation.bail_if_cancelled()?;
        Ok(guard)
    }

    #[cfg(windows)]
    fn lock(
        &self,
        cancellation: &CancellationScope,
        released: &mpsc::Receiver<()>,
    ) -> Result<Owned<HANDLE>, SubqError> {
        use windows::Win32::Foundation::WAIT_ABANDONED;
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::Foundation::WAIT_TIMEOUT;
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::Win32::System::Threading::WaitForSingleObject;
        use windows::core::HSTRING;

        let name = HSTRING::from(&self.name);
        // SAFETY: The NUL-terminated name stays live through the call. No
        // security descriptor or initial ownership is requested.
        let handle = unsafe { CreateMutexW(None, false, &name) }.map_err(io::Error::other)?;
        // SAFETY: The successful call transfers one fresh handle to this owner.
        let handle = unsafe { Owned::new(handle) };
        loop {
            if cancellation.is_cancelled() || released.try_recv() != Err(mpsc::TryRecvError::Empty)
            {
                return Err(SubqError::Cancelled);
            }
            // SAFETY: The holder thread owns the live handle throughout the wait.
            match unsafe { WaitForSingleObject(*handle, 50) } {
                WAIT_OBJECT_0 => return Ok(handle),
                WAIT_ABANDONED => {
                    tracing::warn!("recovered abandoned big-call mutex");
                    return Ok(handle);
                }
                WAIT_TIMEOUT => {}
                _ => return Err(SubqError::Io(io::Error::last_os_error())),
            }
        }
    }

    #[cfg(not(windows))]
    fn lock(
        &self,
        cancellation: &CancellationScope,
        released: &mpsc::Receiver<()>,
    ) -> Result<std::fs::File, SubqError> {
        use std::fs;
        use std::fs::OpenOptions;
        use std::fs::TryLockError;
        use std::time::Duration;

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&self.path)?;
        loop {
            if cancellation.is_cancelled() {
                return Err(SubqError::Cancelled);
            }
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(error)) => return Err(SubqError::Io(error)),
                Err(TryLockError::WouldBlock) => {
                    if released.recv_timeout(Duration::from_millis(50))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        return Err(SubqError::Cancelled);
                    }
                }
            }
        }
    }
}
