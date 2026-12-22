//! Keeps work that takes much memory from happening all at once.
use std::sync::{Condvar, Mutex, PoisonError};

/// Bytes that may be in use at the same time.
pub(crate) struct Gate {
    free: Mutex<usize>,
    size: usize,
    changed: Condvar,
}

struct Pass<'a>(&'a Gate, usize);

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(PoisonError::into_inner) += self.1;
        self.0.changed.notify_all();
    }
}

impl Gate {
    pub const fn new(size: usize) -> Self {
        Gate { free: Mutex::new(size), size, changed: Condvar::new() }
    }

    /// Runs `work` once `bytes` are free. It must not wait for other threads.
    pub fn pass<T>(&self, bytes: usize, work: impl FnOnce() -> T) -> T {
        let bytes = bytes.min(self.size);
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free < bytes {
            free = self.changed.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
        *free -= bytes;
        drop(free);
        let _pass = Pass(self, bytes);
        work()
    }
}
