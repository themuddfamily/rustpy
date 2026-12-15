//! Where the time of a file analysis goes: when [`measure`] runs an
//! analysis, every [`mark`] on that thread records the time since the
//! previous mark under the name of the phase that just ended. Outside
//! [`measure`] a mark only looks at a thread-local flag.

use std::cell::RefCell;
use std::time::{Duration, Instant};

struct Recording {
    last: Instant,
    phases: Vec<(&'static str, Duration)>,
}

thread_local! {
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

/// The phase `name` ended now.
pub fn mark(name: &'static str) {
    RECORDING.with(|recording| {
        if let Some(recording) = recording.borrow_mut().as_mut() {
            let now = Instant::now();
            recording.phases.push((name, now - recording.last));
            recording.last = now;
        }
    });
}

/// Runs `f`, returning its result and the phases marked meanwhile on this
/// thread, in order (a phase marked more than once is listed once, summed).
pub fn measure<T>(f: impl FnOnce() -> T) -> (T, Vec<(&'static str, Duration)>) {
    let outer = RECORDING.with(|recording| {
        recording.borrow_mut().replace(Recording {
            last: Instant::now(),
            phases: Vec::new(),
        })
    });
    let result = f();
    let recorded =
        RECORDING.with(|recording| std::mem::replace(&mut *recording.borrow_mut(), outer));
    let mut phases: Vec<(&'static str, Duration)> = Vec::new();
    for (name, time) in recorded.map(|r| r.phases).unwrap_or_default() {
        match phases.iter_mut().find(|(n, _)| *n == name) {
            Some((_, total)) => *total += time,
            None => phases.push((name, time)),
        }
    }
    (result, phases)
}
