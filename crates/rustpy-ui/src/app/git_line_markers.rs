//! Gutter change markers of the active editor against HEAD, computed off the
//! UI thread.
//!
//! A frame only compares the file and document version on screen with the
//! markers it has and, when they differ, starts (after a pause in typing) one
//! hidden background task. The task opens the repository, finds the file's
//! blob in HEAD and diffs it against a snapshot of the buffer. The HEAD text is
//! cached per file and reused without opening the repository until a Git change
//! is reported ([`LineMarkers::git_changed`]); after one, the blob id is read
//! again and the text is re-read only when the id changed. A result is shown
//! only for the file, document version and Git state it was computed for;
//! anything else is dropped and recomputed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rustpy_vcs::{GitRepo, LineChange};

/// Pause in typing before the markers are recomputed (seconds).
pub(super) const DEBOUNCE: f64 = 0.15;
/// HEAD texts kept (one per file shown since).
const CACHED_FILES: usize = 64;

/// HEAD text of one file as last read.
struct CachedHead {
    /// The Git state the entry was checked against.
    generation: u64,
    /// The blob id in HEAD and its text; `None` when the file is not in HEAD.
    blob: Option<(String, Arc<str>)>,
}

type HeadCache = Arc<Mutex<HashMap<PathBuf, CachedHead>>>;

struct MarkerJob {
    path: PathBuf,
    version: u64,
    generation: u64,
    handle: rustpy_core::TaskHandle<Vec<LineChange>>,
}

/// What the active editor shows: the file, its repository and its text.
pub(super) struct MarkerRequest<'a> {
    pub path: &'a Path,
    pub version: u64,
    /// The work tree of the repository the file belongs to; `None` when the
    /// file is not under version control by Git (no markers).
    pub root: Option<&'a Path>,
}

#[derive(Default)]
pub(super) struct LineMarkers {
    cache: HeadCache,
    /// Bumped whenever Git reports a change (commit, checkout, index).
    generation: u64,
    /// The Git state the markers on screen were computed for.
    shown_generation: u64,
    job: Option<MarkerJob>,
    /// The file and version last seen on screen, and when it was first seen:
    /// a new version restarts the pause.
    seen: Option<(PathBuf, u64, f64)>,
}

impl LineMarkers {
    /// Git reported a change: cached HEAD blob ids are checked again and the
    /// markers on screen are recomputed (they stay visible meanwhile).
    pub(super) fn git_changed(&mut self) {
        self.generation += 1;
    }

    /// Whether a background computation is running.
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Brings `shown` up to date with `request` without blocking: takes a
    /// finished result, starts a computation when due. Returns how long to
    /// wait before calling again when a computation is waiting for a pause in
    /// typing (a finished task repaints by itself).
    pub(super) fn refresh(
        &mut self,
        shown: &mut Option<(PathBuf, u64, Vec<LineChange>)>,
        request: Option<MarkerRequest<'_>>,
        rope: impl FnOnce() -> Box<dyn FnOnce() -> String + Send>,
        now: f64,
    ) -> Option<f64> {
        let Some(request) = request else {
            self.seen = None;
            return None;
        };
        if let Some(result) = self.job.as_mut().and_then(|job| job.handle.try_result()) {
            let job = self.job.take().expect("polled job");
            let current = job.path == request.path
                && job.version == request.version
                && job.generation == self.generation;
            if let (true, Ok(changes)) = (current, result) {
                *shown = Some((job.path, job.version, changes));
                self.shown_generation = job.generation;
            }
        }
        let shown_file = shown.as_ref().filter(|(p, _, _)| p == request.path);
        if shown_file.is_some_and(|(_, v, _)| *v == request.version)
            && self.shown_generation == self.generation
        {
            self.seen = None;
            return None;
        }
        let Some(root) = request.root else {
            *shown = Some((request.path.to_path_buf(), request.version, Vec::new()));
            self.shown_generation = self.generation;
            self.seen = None;
            return None;
        };
        if self.job.is_some() {
            return None;
        }
        let first_seen = match &self.seen {
            Some((p, v, at)) if p == request.path && *v == request.version => *at,
            _ => {
                self.seen = Some((request.path.to_path_buf(), request.version, now));
                now
            }
        };
        // Typing in the file whose markers are on screen waits for a pause;
        // another file, or a Git change, is computed at once.
        let typing = shown_file.is_some() && self.shown_generation == self.generation;
        if typing && now - first_seen < DEBOUNCE {
            return Some(DEBOUNCE - (now - first_seen));
        }
        let text = rope();
        let (path, root, cache, generation) = (
            request.path.to_path_buf(),
            root.to_path_buf(),
            self.cache.clone(),
            self.generation,
        );
        let handle = rustpy_core::TaskManager::global()
            .task("Git change markers")
            .hidden()
            .spawn({
                let path = path.clone();
                move |_progress| Ok(compute(&cache, generation, &root, &path, &text()))
            });
        self.job = Some(MarkerJob {
            path,
            version: request.version,
            generation,
            handle,
        });
        self.seen = None;
        None
    }
}

/// The markers of `path` (in the work tree `root`) with the buffer `current`
/// against HEAD, reading the HEAD text from `cache` when it is known for
/// `generation`. Runs on a background thread.
fn compute(
    cache: &HeadCache,
    generation: u64,
    root: &Path,
    path: &Path,
    current: &str,
) -> Vec<LineChange> {
    let cached = {
        let cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(path).map(|c| (c.generation, c.blob.clone()))
    };
    let head = match cached {
        Some((g, blob)) if g == generation => blob.map(|(_, text)| text),
        previous => {
            probe::record(probe::Work::Discover, path);
            let Some(git) = GitRepo::discover(root) else {
                return Vec::new();
            };
            let blob = git.head_blob_id(path).and_then(|id| {
                match previous
                    .and_then(|(_, blob)| blob)
                    .filter(|(old, _)| *old == id)
                {
                    Some(same) => Some(same),
                    None => {
                        probe::record(probe::Work::ReadBlob, path);
                        git.blob_text(&id).map(|text| (id, Arc::<str>::from(text)))
                    }
                }
            });
            let text = blob.as_ref().map(|(_, text)| text.clone());
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() >= CACHED_FILES && !cache.contains_key(path) {
                cache.clear();
            }
            cache.insert(path.to_path_buf(), CachedHead { generation, blob });
            text
        }
    };
    let Some(head) = head else {
        return Vec::new();
    };
    probe::record(probe::Work::Diff, path);
    rustpy_vcs::line_changes(&head, current)
}

/// Records, in tests, which thread did which piece of work for which file.
mod probe {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Work {
        Discover,
        ReadBlob,
        Diff,
    }

    #[cfg(test)]
    pub(super) static LOG: std::sync::Mutex<
        Vec<(Work, std::path::PathBuf, std::thread::ThreadId)>,
    > = std::sync::Mutex::new(Vec::new());

    #[cfg(test)]
    pub(super) fn record(work: Work, path: &std::path::Path) {
        LOG.lock().unwrap_or_else(|e| e.into_inner()).push((
            work,
            path.to_path_buf(),
            std::thread::current().id(),
        ));
    }

    #[cfg(not(test))]
    pub(super) fn record(_: Work, _: &std::path::Path) {}
}

#[cfg(test)]
mod tests {
    use super::probe::{Work, LOG};
    use super::*;

    struct Repo {
        dir: PathBuf,
        file: PathBuf,
    }

    impl Repo {
        fn new(name: &str, text: &str) -> Repo {
            let dir = std::env::temp_dir().join(format!(
                "rustpy-markers-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dunce::canonicalize(&dir).unwrap();
            let file = dir.join("a.py");
            std::fs::write(&file, text).unwrap();
            let repo = Repo { dir, file };
            repo.commit("initial");
            repo
        }

        fn commit(&self, message: &str) {
            for args in [
                vec!["init", "-q"],
                vec!["add", "a.py"],
                vec![
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-q",
                    "-m",
                    message,
                ],
            ] {
                let out = std::process::Command::new("git")
                    .args(&args)
                    .current_dir(&self.dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("HOME", &self.dir)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "git {args:?}: {out:?}");
            }
        }

        fn log(&self, work: Work) -> Vec<std::thread::ThreadId> {
            LOG.lock()
                .unwrap()
                .iter()
                .filter(|(w, p, _)| *w == work && *p == self.file)
                .map(|(_, _, t)| *t)
                .collect()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Calls `refresh` like frames do (`now` advancing) until the markers on
    /// screen are for `version`, and returns them.
    fn settle(
        markers: &mut LineMarkers,
        shown: &mut Option<(PathBuf, u64, Vec<LineChange>)>,
        repo: &Repo,
        version: u64,
        text: &str,
        now: &mut f64,
    ) -> Vec<LineChange> {
        let start = std::time::Instant::now();
        loop {
            let snapshot = text.to_string();
            markers.refresh(
                shown,
                Some(MarkerRequest {
                    path: &repo.file,
                    version,
                    root: Some(&repo.dir),
                }),
                || Box::new(move || snapshot),
                *now,
            );
            if let Some((_, v, changes)) = shown.as_ref().filter(|(_, v, _)| *v == version) {
                assert_eq!(*v, version);
                if markers.shown_generation == markers.generation {
                    return changes.clone();
                }
            }
            assert!(start.elapsed().as_secs() < 20, "markers for {version}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            *now += 0.05;
        }
    }

    #[test]
    fn markers_are_computed_off_the_calling_thread_and_match_a_direct_diff() {
        let head = "a = 1\nb = 2\nc = 3\nd = 4\n";
        let repo = Repo::new("thread", head);
        let mut markers = LineMarkers::default();
        let mut shown = None;
        let mut now = 0.0;
        let edits = [
            "a = 1\nb = 2\nc = 3\nd = 4\n",
            "a = 1\nb = 20\nc = 3\nd = 4\n",
            "a = 1\nb = 20\nc = 3\nnew\nd = 4\n",
            "b = 20\nc = 3\nnew\nd = 4\n",
            "",
            "x\ny\n",
        ];
        let git = GitRepo::discover(&repo.dir).unwrap();
        for (version, text) in edits.iter().enumerate() {
            let changes = settle(
                &mut markers,
                &mut shown,
                &repo,
                version as u64,
                text,
                &mut now,
            );
            assert_eq!(
                changes,
                git.line_changes(&repo.file, text),
                "edit {version}"
            );
        }
        let me = std::thread::current().id();
        for work in [Work::Discover, Work::ReadBlob, Work::Diff] {
            let threads = repo.log(work);
            assert!(!threads.is_empty(), "{work:?} happened");
            assert!(!threads.contains(&me), "{work:?} on the calling thread");
        }
        assert_eq!(
            repo.log(Work::Discover).len(),
            1,
            "the repository is opened once"
        );
        assert_eq!(repo.log(Work::ReadBlob).len(), 1, "HEAD is read once");
    }

    #[test]
    fn typing_waits_for_a_pause_and_outdated_results_are_dropped() {
        let repo = Repo::new("stale", "a\nb\n");
        let mut markers = LineMarkers::default();
        let mut shown = None;
        let mut now = 0.0;
        settle(&mut markers, &mut shown, &repo, 1, "a\nb\n", &mut now);
        let request = |version| {
            Some(MarkerRequest {
                path: &repo.file,
                version,
                root: Some(&repo.dir),
            })
        };
        // Version 2 while typing: nothing starts before the pause.
        let wait = markers.refresh(&mut shown, request(2), || Box::new(|| "a\nB\n".into()), now);
        assert!(wait.is_some() && !markers.busy());
        now += DEBOUNCE;
        markers.refresh(&mut shown, request(2), || Box::new(|| "a\nB\n".into()), now);
        assert!(markers.busy(), "the pause is over");
        // Version 3 arrives before the result for 2 is taken: 2 is dropped.
        let start = std::time::Instant::now();
        while markers.busy() {
            assert!(start.elapsed().as_secs() < 20);
            markers.refresh(&mut shown, request(3), || Box::new(|| "x\nB\n".into()), now);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            shown.as_ref().unwrap().1,
            1,
            "the result for 2 is not shown"
        );
        let changes = settle(&mut markers, &mut shown, &repo, 3, "x\nB\n", &mut now);
        assert_eq!(changes, rustpy_vcs::line_changes("a\nb\n", "x\nB\n"));
    }

    #[test]
    fn a_git_change_rereads_head_only_when_the_blob_changed() {
        let repo = Repo::new("head", "a\nb\n");
        let mut markers = LineMarkers::default();
        let mut shown = None;
        let mut now = 0.0;
        settle(&mut markers, &mut shown, &repo, 1, "a\nc\n", &mut now);
        settle(&mut markers, &mut shown, &repo, 2, "a\nd\n", &mut now);
        assert_eq!(repo.log(Work::ReadBlob).len(), 1);
        // A Git change that leaves the file's blob alone: id checked, no read.
        markers.git_changed();
        let changes = settle(&mut markers, &mut shown, &repo, 2, "a\nd\n", &mut now);
        assert_eq!(changes, rustpy_vcs::line_changes("a\nb\n", "a\nd\n"));
        assert_eq!(repo.log(Work::Discover).len(), 2);
        assert_eq!(repo.log(Work::ReadBlob).len(), 1);
        // A commit of the file: the new HEAD text is used.
        std::fs::write(&repo.file, "a\nd\n").unwrap();
        repo.commit("second");
        markers.git_changed();
        let changes = settle(&mut markers, &mut shown, &repo, 2, "a\nd\n", &mut now);
        assert!(changes.is_empty(), "{changes:?}");
        assert_eq!(repo.log(Work::ReadBlob).len(), 2);
    }

    #[test]
    fn files_outside_git_cost_nothing() {
        let mut markers = LineMarkers::default();
        let mut shown = None;
        let path = PathBuf::from("/nowhere/a.py");
        markers.refresh(
            &mut shown,
            Some(MarkerRequest {
                path: &path,
                version: 4,
                root: None,
            }),
            || panic!("no snapshot of the text"),
            0.0,
        );
        assert!(!markers.busy());
        assert_eq!(shown, Some((path, 4, Vec::new())));
    }
}
