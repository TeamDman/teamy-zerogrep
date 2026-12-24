use super::SubqProgressEvent;
use std::sync::Arc;

/// Callback receiving non-sensitive streaming and phase updates for the active task.
pub type SubqProgressSink = Arc<dyn Fn(SubqProgressEvent) + Send + Sync>;

tokio::task_local! {
    static SUBQ_PROGRESS_SINK: SubqProgressSink;
}

/// Run `future` with a task-local progress observer receiving SubQ phase and stream updates.
pub async fn with_subq_progress_observer<F>(sink: SubqProgressSink, future: F) -> F::Output
where
    F: Future,
{
    SUBQ_PROGRESS_SINK.scope(sink, future).await
}

/// Emit a progress event to the current task's observer, if one is installed.
pub fn emit_subq_progress(event: SubqProgressEvent) {
    let _ = SUBQ_PROGRESS_SINK.try_with(|sink| sink(event));
}

/// Returns whether the current task has an installed SubQ progress observer.
#[must_use]
pub fn has_subq_progress_observer() -> bool {
    SUBQ_PROGRESS_SINK.try_with(|_| ()).is_ok()
}
