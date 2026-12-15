//! One ordered writer thread for a file that is saved periodically.
//!
//! The UI thread hands over a snapshot and returns at once. A newer snapshot
//! replaces one that is still queued, so the file always ends with the last
//! snapshot and is never rewritten with an older one. [`LatestWriter::flush`]
//! waits (bounded) until everything handed over has been written; callers flush
//! before they write synchronously or read the file back, and on exit.
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

type Write<T> = dyn Fn(T) -> Result<(), String> + Send + Sync;

struct State<T> {
    queued: Option<T>,
    busy: bool,
    closed: bool,
    started: bool,
    /// Snapshots handed over / finished (written, failed or superseded).
    submitted: u64,
    finished: u64,
    last_error: Option<String>,
}

struct Shared<T> {
    name: String,
    state: Mutex<State<T>>,
    changed: Condvar,
    write: Box<Write<T>>,
}

pub struct LatestWriter<T: Send + 'static> {
    shared: Arc<Shared<T>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T: Send + 'static> LatestWriter<T> {
    /// `write` runs on the writer thread, one snapshot at a time, in order.
    pub fn new(
        name: impl Into<String>,
        write: impl Fn(T) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                name: name.into(),
                state: Mutex::new(State {
                    queued: None,
                    busy: false,
                    closed: false,
                    started: false,
                    submitted: 0,
                    finished: 0,
                    last_error: None,
                }),
                changed: Condvar::new(),
                write: Box::new(write),
            }),
        }
    }

    /// Queues `value` for writing, replacing a queued older snapshot. Never
    /// touches the file system on the calling thread.
    pub fn submit(&self, value: T) {
        let mut state = lock(&self.shared.state);
        if state.queued.replace(value).is_some() {
            // The superseded snapshot counts as finished.
            state.finished += 1;
        }
        state.submitted += 1;
        if !state.started {
            state.started = true;
            let shared = Arc::clone(&self.shared);
            let spawned = std::thread::Builder::new()
                .name(format!("{} writer", self.shared.name))
                .spawn(move || run(shared));
            if let Err(error) = spawned {
                // Without a thread the snapshot is written here, as before.
                state.started = false;
                let value = state.queued.take().unwrap();
                drop(state);
                log::warn!("cannot start the {} writer: {error}", self.shared.name);
                let result = (self.shared.write)(value);
                let mut state = lock(&self.shared.state);
                state.finished += 1;
                state.last_error = result.err();
                self.shared.changed.notify_all();
                return;
            }
        }
        self.shared.changed.notify_all();
    }

    /// Drops a queued snapshot that a newer synchronous write supersedes.
    pub fn discard_queued(&self) {
        let mut state = lock(&self.shared.state);
        if state.queued.take().is_some() {
            state.finished += 1;
            self.shared.changed.notify_all();
        }
    }

    /// Waits up to `timeout` until every snapshot handed over so far has been
    /// written (or superseded). False when the writer is still busy.
    pub fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared.state);
        let target = state.submitted;
        while state.finished < target {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }

    /// Whether a snapshot is queued or being written.
    pub fn pending(&self) -> bool {
        let state = lock(&self.shared.state);
        state.busy || state.queued.is_some()
    }

    /// The error of the most recent write, once.
    pub fn take_error(&self) -> Option<String> {
        lock(&self.shared.state).last_error.take()
    }
}

impl<T: Send + 'static> Drop for LatestWriter<T> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.closed = true;
        self.shared.changed.notify_all();
    }
}

fn run<T: Send + 'static>(shared: Arc<Shared<T>>) {
    loop {
        let value = {
            let mut state = lock(&shared.state);
            loop {
                if let Some(value) = state.queued.take() {
                    state.busy = true;
                    break value;
                }
                if state.closed {
                    return;
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        let result = (shared.write)(value);
        if let Err(error) = &result {
            log::warn!("cannot save {}: {error}", shared.name);
        }
        let mut state = lock(&shared.state);
        state.busy = false;
        state.finished += 1;
        state.last_error = result.err();
        shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A writer whose writes wait for `release` and report their thread.
    fn gated() -> (
        LatestWriter<u32>,
        mpsc::Sender<()>,
        mpsc::Receiver<(u32, std::thread::ThreadId)>,
    ) {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (seen_tx, seen_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let writer = LatestWriter::new("test", move |value: u32| {
            seen_tx.send((value, std::thread::current().id())).unwrap();
            lock(&release_rx).recv().map_err(|e| e.to_string())?;
            if value == 13 {
                return Err("unlucky".into());
            }
            Ok(())
        });
        (writer, release_tx, seen_rx)
    }

    #[test]
    fn submit_returns_while_the_write_is_blocked_and_writes_off_the_calling_thread() {
        let (writer, release, seen) = gated();
        writer.submit(1);
        let (value, thread) = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(value, 1);
        assert_ne!(thread, std::thread::current().id());
        assert!(writer.pending());
        assert!(!writer.flush(Duration::from_millis(20)));
        release.send(()).unwrap();
        assert!(writer.flush(Duration::from_secs(10)));
        assert!(!writer.pending());
    }

    #[test]
    fn a_newer_snapshot_supersedes_a_queued_one_and_order_is_kept() {
        let (writer, release, seen) = gated();
        writer.submit(1);
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)).unwrap().0, 1);
        // 1 is being written; 2 and 3 queue behind it, 3 replaces 2.
        writer.submit(2);
        writer.submit(3);
        release.send(()).unwrap();
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)).unwrap().0, 3);
        release.send(()).unwrap();
        assert!(writer.flush(Duration::from_secs(10)));
        assert!(seen.try_recv().is_err(), "2 must never be written");
    }

    #[test]
    fn discarded_snapshots_count_as_flushed_and_errors_are_reported() {
        let (writer, release, seen) = gated();
        writer.submit(13);
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)).unwrap().0, 13);
        writer.submit(4);
        writer.discard_queued();
        release.send(()).unwrap();
        assert!(writer.flush(Duration::from_secs(10)));
        assert_eq!(writer.take_error().as_deref(), Some("unlucky"));
        assert!(seen.try_recv().is_err());
    }
}
