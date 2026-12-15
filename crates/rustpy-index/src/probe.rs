//! Which source files below a probed folder were parsed for their symbols,
//! and on which thread: tests check that opening a project parses each of
//! its files once at most, and never on the UI thread. Costs one atomic load
//! per parse while nothing is probed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread::ThreadId;

type Parses = Vec<(PathBuf, ThreadId)>;
static PROBES: Mutex<Vec<(PathBuf, Parses)>> = Mutex::new(Vec::new());
static PROBING: AtomicBool = AtomicBool::new(false);

/// Starts recording the parses of files below `root`.
pub fn probe_parses(root: &Path) {
    let mut probes = PROBES.lock().unwrap_or_else(|e| e.into_inner());
    probes.retain(|(probed, _)| probed != root);
    probes.push((root.to_path_buf(), Vec::new()));
    PROBING.store(true, Ordering::Relaxed);
}

/// The parses of files below `root` since [`probe_parses`]: `(file, thread)`.
pub fn probed_parses(root: &Path) -> Vec<(PathBuf, ThreadId)> {
    PROBES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(probed, _)| probed == root)
        .map(|(_, parses)| parses.clone())
        .unwrap_or_default()
}

/// Records that `path` is being parsed for its symbols (by the index or another
/// project-wide scan).
pub fn note_parse(path: &Path) {
    if !PROBING.load(Ordering::Relaxed) {
        return;
    }
    let mut probes = PROBES.lock().unwrap_or_else(|e| e.into_inner());
    for (root, parses) in probes.iter_mut() {
        if path.starts_with(root) {
            parses.push((path.to_path_buf(), std::thread::current().id()));
        }
    }
}
