use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

/// One reservation in a pacer's sliding window. Dropping it without a usage
/// report leaves the estimated charge in place until it expires.
#[derive(Debug)]
pub struct TpmReservation(pub(super) Arc<AtomicUsize>);
