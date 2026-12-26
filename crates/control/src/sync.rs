use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks without panicking after a panic elsewhere.
///
/// No critical section in this crate leaves its data half changed, so the data
/// is still consistent.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
