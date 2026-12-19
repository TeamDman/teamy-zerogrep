use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use tokio::sync::OwnedSemaphorePermit;

/// Keeps both the process-local permit and the OS lock until the call completes.
#[must_use = "dropping the guard releases the big-call gate"]
#[derive(Debug)]
pub struct BigCallGuard {
    holder: Option<(Sender<()>, JoinHandle<()>)>,
    _permit: Option<OwnedSemaphorePermit>,
}

impl BigCallGuard {
    pub(super) fn bypass() -> Self {
        Self {
            holder: None,
            _permit: None,
        }
    }

    pub(super) fn holding(
        permit: OwnedSemaphorePermit,
        release: Sender<()>,
        thread: JoinHandle<()>,
    ) -> Self {
        Self {
            holder: Some((release, thread)),
            _permit: Some(permit),
        }
    }
}

impl Drop for BigCallGuard {
    fn drop(&mut self) {
        if let Some((release, thread)) = self.holder.take() {
            // The receiver may already be gone after a failed acquisition.
            let _ = release.send(());
            if thread.join().is_err() {
                tracing::error!("big-call lock holder panicked");
            }
        }
        // Drop the local permit only after the OS unlock has completed.
    }
}
