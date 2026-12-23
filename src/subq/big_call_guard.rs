use std::sync::mpsc::Sender;

/// Signals the holder to release both locks when the call completes.
#[must_use = "dropping the guard releases the big-call gate"]
#[derive(Debug)]
pub struct BigCallGuard {
    release: Option<Sender<()>>,
}

impl BigCallGuard {
    pub(super) fn bypass() -> Self {
        Self { release: None }
    }

    pub(super) fn holding(release: Sender<()>) -> Self {
        Self {
            release: Some(release),
        }
    }
}

impl Drop for BigCallGuard {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            // The receiver may already be gone after a failed acquisition.
            let _ = release.send(());
        }
    }
}

#[test]
fn drop_queues_release_before_the_holder_is_ready_to_receive() {
    use std::sync::mpsc;
    use std::sync::mpsc::TryRecvError;

    let (release, released) = mpsc::channel();
    let guard = BigCallGuard::holding(release);
    assert_eq!(released.try_recv(), Err(TryRecvError::Empty));
    drop(guard);
    assert_eq!(released.try_recv(), Ok(()));
    assert_eq!(released.try_recv(), Err(TryRecvError::Disconnected));
}
