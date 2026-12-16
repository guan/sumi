use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

/// Counts requests that change GitHub, so that quitting does not cut them off.
#[derive(Clone, Default)]
pub struct Pending(Arc<(Mutex<usize>, Condvar)>);

/// Held while a request is running.
pub struct Guard(Pending);

impl Pending {
    pub fn start(&self) -> Guard {
        *self.0.0.lock().unwrap() += 1;
        Guard(self.clone())
    }

    /// Blocks until every request has finished, or the timeout passes.
    pub fn wait(&self, timeout: Duration) {
        let (count, changed) = &*self.0;
        let guard = count.lock().unwrap();
        drop(changed.wait_timeout_while(guard, timeout, |count| *count > 0));
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let (count, changed) = &*self.0.0;
        *count.lock().unwrap() -= 1;
        changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn wait_returns_once_requests_finish() {
        let pending = Pending::default();
        let guard = pending.start();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(guard);
        });

        let start = Instant::now();
        pending.wait(Duration::from_secs(10));
        assert!(start.elapsed() >= Duration::from_millis(50));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
