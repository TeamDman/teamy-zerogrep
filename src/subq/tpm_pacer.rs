use super::SubqError;
use super::TpmReservation;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio::time::sleep;

type Window = VecDeque<(Instant, Arc<AtomicUsize>)>;

/// Sliding-window input-token budget shared by all Savant requests.
#[derive(Debug)]
pub struct TpmPacer {
    limit: usize,
    window: Duration,
    events: Mutex<Window>,
    changed: Notify,
}

impl TpmPacer {
    /// # Panics
    /// Panics if the window cannot be represented by a nonnegative duration.
    #[must_use]
    pub fn new(limit: usize, window_s: f64) -> Self {
        Self {
            limit,
            window: Duration::from_secs_f64(window_s),
            events: Mutex::default(),
            changed: Notify::new(),
        }
    }

    fn active(&self) -> MutexGuard<'_, Window> {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        while events
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= self.window)
        {
            events.pop_front();
        }
        events
    }

    fn used(events: &Window) -> usize {
        events
            .iter()
            .map(|(_, tokens)| tokens.load(Ordering::Relaxed))
            .fold(0, usize::saturating_add)
    }

    #[must_use]
    pub fn in_window(&self) -> usize {
        Self::used(&self.active())
    }

    /// Returns a reservation and the number of seconds spent waiting for room.
    /// An oversized request can proceed alone in an empty window.
    ///
    /// # Errors
    /// Returns cancellation if the caller stops before admission.
    pub async fn acquire(
        &self,
        tokens: usize,
        cancellation: &CancellationScope,
    ) -> Result<(TpmReservation, f64), SubqError> {
        let start = Instant::now();
        let mut waited = 0.0;
        loop {
            cancellation.bail_if_cancelled()?;
            // Subscribe before checking capacity so a simultaneous settlement
            // cannot leave the caller asleep for the entire window.
            let changed = self.changed.notified();
            let wait = {
                let mut events = self.active();
                if let Some((oldest, _)) = events.front()
                    && Self::used(&events)
                        .checked_add(tokens)
                        .is_none_or(|sum| sum > self.limit)
                {
                    self.window.saturating_sub(oldest.elapsed())
                } else {
                    let amount = Arc::new(AtomicUsize::new(tokens));
                    events.push_back((Instant::now(), Arc::clone(&amount)));
                    return Ok((TpmReservation(amount), waited));
                }
            };
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(SubqError::Cancelled),
                () = changed => {}
                () = sleep(wait) => {}
            }
            waited = start.elapsed().as_secs_f64();
        }
    }

    /// Correct a reservation made on this pacer without extending its lifetime.
    pub fn settle(&self, reservation: TpmReservation, actual_tokens: usize) {
        let TpmReservation(amount) = reservation;
        if amount.swap(actual_tokens, Ordering::Relaxed) > actual_tokens {
            self.changed.notify_waiters();
        }
    }
}
