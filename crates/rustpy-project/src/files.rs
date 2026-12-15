//! Project file enumeration respecting roots, ignore rules and exclusions.

use crate::scope::ProjectScope;
use rustpy_core::ProgressReporter;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    "__pycache__",
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    "venv",
    ".venv",
    "env",
    ".env",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    "build",
    "dist",
    "target",
    ".idea",
    ".rustpy",
];

/// Whether `dir` is tagged as a cache by a `CACHEDIR.TAG` file (Cache Directory
/// Tagging Specification): Cargo target directories under any name, and the
/// caches of pip and other tools. Build output is never project source.
fn is_cache_dir(dir: &Path) -> bool {
    use std::io::Read;
    const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    let Ok(file) = std::fs::File::open(dir.join("CACHEDIR.TAG")) else {
        return false;
    };
    let mut head = Vec::with_capacity(SIGNATURE.len());
    file.take(SIGNATURE.len() as u64)
        .read_to_end(&mut head)
        .is_ok_and(|_| head == SIGNATURE)
}

/// Lists project files (respecting .gitignore and skipping caches).
pub fn project_files(root: &Path) -> Vec<PathBuf> {
    project_files_in(&ProjectScope::new(root))
}

/// [`project_files`] without the contents of `excluded` directories (folders
/// marked *Excluded* in the Project view).
pub fn project_files_excluding(root: &Path, excluded: &[PathBuf]) -> Vec<PathBuf> {
    project_files_in(&ProjectScope::new(root).with_excluded(excluded.iter().cloned()))
}

/// Lists the files of `scope`, sorted: `.gitignore` is respected, caches and
/// VCS directories are skipped and excluded directories are not entered.
pub fn project_files_in(scope: &ProjectScope) -> Vec<PathBuf> {
    project_files_in_with_cancel(scope, &|| false)
}

/// Walks of the disk made since the process started (see [`walk_count`]).
static WALKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many project walks ran in this process: tests assert that idle frames,
/// watcher events in unlisted folders and window switches do not walk the disk.
pub fn walk_count() -> usize {
    WALKS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Walk roots being probed, with the threads that walked each (see [`probe_walks`]).
type WalkProbes = Vec<(PathBuf, Vec<std::thread::ThreadId>)>;
static WALK_PROBES: std::sync::Mutex<WalkProbes> = std::sync::Mutex::new(Vec::new());
static PROBING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts recording the walks of `root` (tests: [`walk_count`] counts every
/// walk of the process, while tests running beside each other walk their own
/// projects). Each walk whose first root is `root` is recorded with its thread.
pub fn probe_walks(root: &Path) {
    let mut probes = WALK_PROBES.lock().unwrap_or_else(|e| e.into_inner());
    probes.retain(|(probed, _)| probed != root);
    probes.push((root.to_path_buf(), Vec::new()));
    PROBING.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The threads that walked `root` since [`probe_walks`], one entry per walk.
pub fn probed_walks(root: &Path) -> Vec<std::thread::ThreadId> {
    WALK_PROBES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(probed, _)| probed == root)
        .map(|(_, threads)| threads.clone())
        .unwrap_or_default()
}

fn note_walk(root: &Path) {
    if !PROBING.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut probes = WALK_PROBES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, threads)) = probes.iter_mut().find(|(probed, _)| probed == root) {
        threads.push(std::thread::current().id());
    }
}

/// Whether a file-system change at `path` can never change the files listed
/// for a walk of `root`: it lies below `root` in a folder (or is a file) the
/// walk always skips, such as `.rustpy`, `.git`, `__pycache__` or another hidden
/// entry. Ignore files and excluded folders are not consulted, so a false
/// answer only means the change may matter.
pub fn never_listed(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    relative.components().any(|part| {
        let std::path::Component::Normal(name) = part else {
            return false;
        };
        name.to_str()
            .is_some_and(|name| name.starts_with('.') || SKIP_DIRS.contains(&name))
    })
}

/// Enumerates the scope until cancelled; returns the sorted files collected so far.
pub fn project_files_in_with_cancel(scope: &ProjectScope, stop: &dyn Fn() -> bool) -> Vec<PathBuf> {
    let roots = scope.walk_roots();
    let Some((first, rest)) = roots.split_first() else {
        return Vec::new();
    };
    WALKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    note_walk(first);
    let started = std::time::Instant::now();
    let mut builder = ignore::WalkBuilder::new(first);
    for r in rest {
        builder.add(r);
    }
    let excluded = scope.excluded.clone();
    let ignored = scope.ignored_patterns.clone();
    builder
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        .follow_links(false)
        .max_depth(Some(24))
        .filter_entry(move |e| {
            let skipped = e
                .path()
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| SKIP_DIRS.contains(&n));
            !skipped
                && !(e.file_type().is_some_and(|t| t.is_dir()) && is_cache_dir(e.path()))
                && !excluded.iter().any(|x| e.path().starts_with(x))
                && !rustpy_settings::editor_pages::matches(&ignored, e.path())
        });
    let mut files = Vec::new();
    for entry in builder.build().flatten() {
        if stop() {
            break;
        }
        if entry.file_type().is_some_and(|t| t.is_file()) {
            files.push(entry.into_path());
        }
    }
    files.sort();
    files.dedup();
    log::debug!(
        "project walk of {}: {} files in {} ms (thread {})",
        first.display(),
        files.len(),
        started.elapsed().as_millis(),
        std::thread::current().name().unwrap_or("unnamed"),
    );
    files
}

/// [`project_files_excluding`] for background tasks: stops early (with the
/// files found so far) once `progress` is cancelled.
pub fn project_files_with_progress(
    root: &Path,
    excluded: &[PathBuf],
    progress: &ProgressReporter,
) -> Vec<PathBuf> {
    project_files_in_with_cancel(
        &ProjectScope::new(root).with_excluded(excluded.iter().cloned()),
        &|| progress.is_cancelled(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_cache_directories_are_not_project_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (path, text) in [
            ("main.py", "x = 1\n"),
            // A Cargo target directory under a name no rule knows.
            (
                "target-win/CACHEDIR.TAG",
                "Signature: 8a477f597d28d172789f06886806bc55\n# cache\n",
            ),
            ("target-win/debug/build/gen.py", "y = 2\n"),
            // Only the exact signature marks a cache.
            ("notes/CACHEDIR.TAG", "not a cache tag\n"),
            ("notes/kept.py", "z = 3\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let files: Vec<_> = project_files(root)
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "py"))
            .collect();
        assert_eq!(files, [root.join("main.py"), root.join("notes/kept.py")]);
    }

    #[test]
    fn changes_in_skipped_and_hidden_folders_are_never_listed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (path, text) in [
            ("main.py", "x = 1\n"),
            (".rustpy/workspace.json", "{}"),
            (".git/HEAD", "ref: refs/heads/main\n"),
            ("pkg/__pycache__/m.cpython-314.pyc", ""),
            ("pkg/.hidden.py", "y = 2\n"),
            ("pkg/m.py", "z = 3\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let listed = project_files(root);
        for path in [
            ".rustpy",
            ".rustpy/workspace.json",
            ".rustpy/.workspace.1.tmp",
            ".git/index.lock",
            "pkg/__pycache__/m.cpython-314.pyc",
            "pkg/.hidden.py",
        ] {
            let path = root.join(path);
            assert!(never_listed(root, &path), "{}", path.display());
            assert!(!listed.contains(&path), "{}", path.display());
        }
        for path in ["main.py", "pkg/m.py", "pkg", "new.py"] {
            assert!(!never_listed(root, &root.join(path)), "{path}");
        }
        // Outside the walked folder nothing is claimed; the folder's own name
        // does not count either (a project may live in a folder named `build`).
        assert!(!never_listed(root, Path::new("/elsewhere/.git/HEAD")));
        let build = root.join("build");
        assert!(!never_listed(&build, &build.join("main.py")));
    }
}
