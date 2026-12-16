//! The work opening a project costs, counted rather than timed: walks of the
//! project folder, files parsed for their symbols, the threads doing either,
//! and the background runs the first frames start. The project's file list is
//! the one walk; the symbol index, Go to Symbol, the TODO scan and import
//! completion take their files from it.
//!
//! The ignored `startup_timeline` prints counts and wall-clock times for a
//! large synthetic project:
//! `cargo test -p rustpy-ui --lib startup_timeline -- --ignored --nocapture`
//! (`RUSTPY_STARTUP_FILES` sets the file count, 20,000 by default;
//! `RUSTPY_STARTUP_ACCESSKIT` turns AccessKit on).
use super::popup_frame_timing_tests::write_project;
use super::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const SIZE: Vec2 = Vec2::new(1300.0, 850.0);

pub(super) struct Startup {
    pub(super) _dir: Option<tempfile::TempDir>,
    pub(super) root: PathBuf,
    pub(super) app: IdeApp,
    ctx: egui::Context,
    time: f64,
    /// `(frame, its time)` of every frame run so far.
    pub(super) frames: Vec<Duration>,
    pub(super) opened: Duration,
}

pub(super) fn settings_for(root: &Path) -> Settings {
    let mut settings = Settings {
        reopen_last_project: false,
        ..Settings::default()
    };
    settings.web_development.enabled = false;
    settings.trust_project(root);
    settings
}

impl Startup {
    /// A project of `files` modules (see `write_project`), probed before it opens.
    pub(super) fn new(files: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        write_project(&root, files);
        let mut startup = Self::open(&root);
        startup._dir = Some(dir);
        startup
    }

    /// Opens `root` (already written) in a new IDE, probing its walks and parses.
    pub(super) fn open(root: &Path) -> Self {
        rustpy_project::files::probe_walks(root);
        rustpy_index::probe::probe_parses(root);
        let started = Instant::now();
        let mut app = IdeApp::new(settings_for(root), Some(root.to_path_buf()));
        app.open_file(&root.join("main.py"));
        let opened = started.elapsed();
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        if std::env::var_os("RUSTPY_STARTUP_ACCESSKIT").is_some() {
            ctx.enable_accesskit();
        }
        Self {
            _dir: None,
            root: root.to_path_buf(),
            app,
            ctx,
            time: 0.0,
            frames: Vec::new(),
            opened,
        }
    }

    pub(super) fn frame(&mut self) -> Duration {
        let mut native = eframe::Frame::_new_kittest();
        let started = Instant::now();
        let output = self.ctx.run_ui(
            egui::RawInput {
                time: Some(self.time),
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut self.app, ui, &mut native),
        );
        let elapsed = started.elapsed();
        output.drop_without_applying_deltas();
        self.time += 0.05;
        self.frames.push(elapsed);
        elapsed
    }

    /// Whether the file list and the project's symbol index are built and
    /// nothing indexes any more.
    pub(super) fn settled(&self) -> bool {
        let files_ready = self
            .app
            .project_scope()
            .is_some_and(|scope| self.app.project_index.files.files_for(&scope).is_some())
            && !self.app.project_index.files.is_building();
        files_ready
            && self.app.everywhere.index.project.is_some()
            && !self.app.symbol_indexes.busy()
            && !self.app.bg.project_index_running()
    }

    /// Frames until [`Self::settled`] holds, then `extra` more.
    pub(super) fn settle(&mut self, extra: Duration) {
        let deadline = Instant::now() + Duration::from_secs(600);
        while !self.settled() {
            assert!(Instant::now() < deadline, "the project never settled");
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
        let until = Instant::now() + extra;
        while Instant::now() < until {
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn walks(&self) -> Vec<std::thread::ThreadId> {
        rustpy_project::files::probed_walks(&self.root)
    }

    /// Parses per file.
    pub(super) fn parses(&self) -> HashMap<PathBuf, usize> {
        let mut out = HashMap::new();
        for (path, _) in rustpy_index::probe::probed_parses(&self.root) {
            *out.entry(path).or_default() += 1;
        }
        out
    }

    pub(super) fn parse_threads(&self) -> Vec<std::thread::ThreadId> {
        rustpy_index::probe::probed_parses(&self.root)
            .into_iter()
            .map(|(_, thread)| thread)
            .collect()
    }
}

/// Opening a project walks it once, off the UI thread, and parses each of
/// its Python files once at most, off the UI thread; opening it again with
/// its stored index parses none.
#[test]
fn opening_a_project_walks_it_once_and_parses_each_file_once() {
    let mut s = Startup::new(40);
    s.settle(Duration::from_millis(300));
    let ui = std::thread::current().id();
    let walks = s.walks();
    assert_eq!(walks.len(), 1, "walks of the project on open: {walks:?}");
    assert!(!walks.contains(&ui), "the UI thread walked the project");
    let parses = s.parses();
    let python = 41;
    assert_eq!(parses.len(), python, "every Python file is indexed");
    let most = parses.values().copied().max().unwrap_or(0);
    assert_eq!(most, 1, "a file was parsed {most} times: {parses:?}");
    assert!(
        !s.parse_threads().contains(&ui),
        "the UI thread parsed project files"
    );
    // Opened again: the stored index is current, nothing is parsed.
    let root = s.root.clone();
    let dir = s._dir.take();
    drop(s);
    let mut again = Startup::open(&root);
    again.settle(Duration::from_millis(300));
    assert_eq!(again.walks().len(), 1, "walks on reopening");
    assert!(
        again.parses().is_empty(),
        "reopening parsed files although the stored index is current: {:?}",
        again.parses()
    );
    drop(again);
    drop(dir);
}

impl Startup {
    /// Runs one project-wide import completion (a second Ctrl+Space) for
    /// `prefix` typed at the end of `main.py` and waits for its result;
    /// returns the walks of the project it made.
    pub(super) fn import_completion(&mut self, prefix: &str) -> usize {
        let main = self.root.join("main.py");
        let text = format!("{}{prefix}", std::fs::read_to_string(&main).unwrap());
        let analysis = Arc::new(Analysis::for_project(&self.root));
        let id = analysis.set_file_text(&main, &text);
        let file = analysis.file(id).unwrap();
        let caret = TextSize::new(text.len() as u32);
        self.app.completion.prefix_start = caret - TextSize::new(prefix.len() as u32);
        let before = self.walks().len();
        self.app
            .start_import_completion_mode(analysis, file, caret, true, false, false);
        let deadline = Instant::now() + Duration::from_secs(120);
        while self.app.import_completion.is_some() {
            assert!(
                Instant::now() < deadline,
                "import completion never finished"
            );
            std::thread::sleep(Duration::from_millis(10));
            self.frame();
        }
        self.walks().len() - before
    }
}

/// Project-wide import completion takes the project's files from the file
/// list: no request walks the project.
#[test]
fn import_completion_takes_the_file_list_instead_of_walking() {
    let mut s = Startup::new(20);
    // The file watcher's reports of the project's creation arrive late on macOS and
    // rebuild the list (a walk that no request made): let them pass first.
    s.settle(Duration::from_millis(1500));
    while s.app.fs_dirty_since.is_some() || !s.settled() {
        s.settle(Duration::from_millis(100));
    }
    for round in 0..3 {
        assert_eq!(
            s.import_completion("Mode"),
            0,
            "import completion request {round} walked the project"
        );
    }
}

/// No gutter navigation worker starts while the project's file list is still
/// being built (each step of opening the project changed what it was asked
/// for, and each change started a worker that found nothing), nor in a project
/// too large for it to search. (The settling of other changes is tested in
/// `gutter_actions`.)
#[test]
fn opening_a_large_project_runs_no_gutter_navigation() {
    super::gutter_actions::RUNS.with(|runs| runs.set(0));
    let mut s = Startup::new(300);
    s.settle(Duration::from_millis(500));
    let runs = super::gutter_actions::RUNS.with(|runs| runs.get());
    assert_eq!(runs, 0, "gutter navigation ran {runs} times at start-up");
}

/// Prints the start-up timeline of a large project: counts first, wall clock
/// second (unoptimised build).
#[test]
#[ignore = "timeline; run with --ignored --nocapture"]
fn startup_timeline() {
    let files: usize = std::env::var("RUSTPY_STARTUP_FILES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20_000);
    let started = Instant::now();
    let mut s = Startup::new(files);
    let written = started.elapsed();
    let mut first_frames = Vec::new();
    let opened_at = Instant::now();
    let mut settled_at = None;
    let deadline = Instant::now() + Duration::from_secs(900);
    let mut extra = 0;
    loop {
        let before = opened_at.elapsed();
        let t = s.frame();
        if first_frames.len() < 20 || t > Duration::from_millis(100) {
            first_frames.push((before, t));
        }
        if settled_at.is_none() && s.settled() {
            settled_at = Some(opened_at.elapsed());
        }
        if settled_at.is_some() {
            extra += 1;
            if extra > 30 {
                break;
            }
        }
        assert!(Instant::now() < deadline, "never settled");
        std::thread::sleep(Duration::from_millis(10));
    }
    let ui = std::thread::current().id();
    let walks = s.walks();
    let parses = s.parses();
    eprintln!("project of {files} modules written in {written:?}");
    eprintln!(
        "walks: {} ({} on the UI thread)",
        walks.len(),
        walks.iter().filter(|t| **t == ui).count()
    );
    eprintln!(
        "files parsed: {}, parses: {}, most parses of one file: {}, on the UI thread: {}",
        parses.len(),
        parses.values().sum::<usize>(),
        parses.values().max().copied().unwrap_or(0),
        s.parse_threads().iter().filter(|t| **t == ui).count()
    );
    eprintln!(
        "IdeApp::new + open main.py: {:?}; settled after {:?}; {} frames",
        s.opened,
        settled_at.unwrap_or_default(),
        s.frames.len()
    );
    eprintln!(
        "gutter navigation runs: {}",
        super::gutter_actions::RUNS.with(|runs| runs.get())
    );
    let worst = s.frames.iter().max().copied().unwrap_or_default();
    eprintln!("worst frame: {worst:?}");
    for (at, t) in first_frames {
        eprintln!("  frame at {at:?}: {t:?}");
    }
    for round in 0..2 {
        let started = Instant::now();
        let walks = s.import_completion("Mode");
        eprintln!(
            "import completion {round}: {walks} walks, {:?}",
            started.elapsed()
        );
    }
}
