//! Poison-resilient synchronization helpers for long-running daemon registries.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Extension methods on [`Mutex`] that recover the inner guard if another task
/// panicked while holding the lock, preventing a single-request panic from
/// permanently poisoning shared server state.
pub(crate) trait MutexExt<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T>;
}

impl<T> MutexExt<T> for Mutex<T> {
    #[inline]
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Extension methods on [`RwLock`] that recover the inner guard after poisoning.
pub(crate) trait RwLockExt<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T>;
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> RwLockExt<T> for RwLock<T> {
    #[inline]
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    #[inline]
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::{MutexExt, RwLockExt};
    use std::sync::{Arc, Mutex, RwLock};

    #[test]
    fn mutex_recovers_after_poisoning() {
        let lock = Arc::new(Mutex::new(1usize));
        let poisoned = Arc::clone(&lock);
        let _ = std::thread::spawn(move || {
            let mut guard = poisoned.lock_unpoisoned();
            *guard = 42;
            panic!("simulated task panic");
        })
        .join();
        assert!(lock.is_poisoned());
        assert_eq!(*lock.lock_unpoisoned(), 42);
    }

    #[test]
    fn rwlock_recovers_after_poisoning() {
        let lock = Arc::new(RwLock::new(1usize));
        let poisoned = Arc::clone(&lock);
        let _ = std::thread::spawn(move || {
            let mut guard = poisoned.write_unpoisoned();
            *guard = 99;
            panic!("simulated writer panic");
        })
        .join();
        assert!(lock.is_poisoned());
        assert_eq!(*lock.read_unpoisoned(), 99);
        *lock.write_unpoisoned() = 100;
        assert_eq!(*lock.read_unpoisoned(), 100);
    }
}
