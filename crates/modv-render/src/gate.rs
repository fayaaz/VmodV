//! Cross-thread GPU submission gate.
//!
//! wgpu's [`wgpu::Surface::configure`] waits for the device to go idle, but
//! that wait races with submissions from other threads: if a thread submits
//! work while the wait is in progress, wgpu reports
//! "Failed to wait for GPU to come idle before reconfiguring the Surface" and
//! the default error handler panics. The VmodV shell submits preview work on
//! the `modv-preview` worker thread, so every surface reconfiguration and every
//! off-thread submission must be serialised through one of these gates.

use std::sync::{Arc, Mutex, MutexGuard};

/// A shared gate serialising GPU submissions against surface reconfiguration.
///
/// Clones share the same underlying lock.
#[derive(Clone, Default)]
pub struct SubmissionGate {
    inner: Arc<Mutex<()>>,
}

impl SubmissionGate {
    /// Create an unlocked gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Block until no reconfiguration is in progress.
    ///
    /// Hold the returned guard for the duration of the submission (or the
    /// reconfiguration). A poisoned lock is recovered: a panic while holding
    /// it must not wedge the render loop forever.
    pub fn acquire(&self) -> SubmissionGuard<'_> {
        SubmissionGuard {
            _guard: self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }
}

/// An acquired [`SubmissionGate`]; releasing it unblocks the next waiter.
pub struct SubmissionGuard<'a> {
    _guard: MutexGuard<'a, ()>,
}

#[cfg(test)]
mod tests {
    use super::SubmissionGate;
    use std::time::{Duration, Instant};

    #[test]
    fn a_submission_waits_while_a_reconfigure_holds_the_gate() {
        let gate = SubmissionGate::new();
        let held = gate.acquire();
        let start = Instant::now();

        let waiter = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                let _submission = gate.acquire();
                Instant::now()
            })
        };

        // The submitting thread must stay blocked while the gate is held.
        std::thread::sleep(Duration::from_millis(50));
        drop(held);
        let acquired_at = waiter.join().expect("the waiter thread finishes");

        assert!(
            acquired_at.duration_since(start) >= Duration::from_millis(50),
            "acquire returned before the reconfigure guard was released"
        );
    }

    #[test]
    fn the_gate_reopens_after_a_guard_is_dropped() {
        let gate = SubmissionGate::new();
        drop(gate.acquire());
        let _second = gate.acquire();
    }
}
