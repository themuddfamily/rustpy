//! UI-thread frame times of popups, dialogs, menus and tool windows, through
//! complete IDE frames: the frame that opens each surface, the first and the
//! following keystrokes in it, and the frame that closes it, with AccessKit
//! off and on.
//!
//! The default test walks every surface once on a small project and checks
//! that each opens and closes; it asserts no wall-clock budget (this crate's
//! tests build without optimisation and share CI runners). The ignored
//! `popup_frame_timing_table` adds a project of a few thousand files and
//! prints the whole table:
//! `cargo test -p rustpy-ui --lib popup_frame_timing_table -- --ignored --nocapture`.
//! `RUSTPY_POPUP_TIMING_FILES` sets the large project's file count (3,000),
//! `RUSTPY_POPUP_TIMING_ONLY` limits it to some surfaces (`GoToFile,Completion`)
//! and `RUSTPY_POPUP_TIMING_ROUNDS` sets the rounds per project (2);
//! `RUSTPY_POPUP_TIMING_FRAMES` prints every frame and
//! `RUSTPY_POPUP_TIMING_LIBRARIES` waits for the interpreter's libraries to be
//! indexed (when the test finds an interpreter). Frames over 100 ms are
//! printed as they happen.
//!
//! The regression tests below check the work the UI thread does, not times.
use super::*;
use std::time::{Duration, Instant};

const SIZE: Vec2 = Vec2::new(1300.0, 850.0);

thread_local! {
    /// Lists of the project's files made on this thread (see
    /// `IdeApp::scoped_project_files`): a walk of the disk or a copy of the
    /// whole cached list.
    pub(super) static UI_FILE_LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) struct Harness {
    _root: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) app: IdeApp,
    pub(super) ctx: egui::Context,
    time: f64,
    /// Frame times of the surface being measured, in order.
    frames: Vec<Duration>,
}

/// `files` Python modules in nested packages, each declaring classes,
/// methods and functions (about six symbols a file).
pub(super) fn write_project(root: &Path, files: usize) {
    for n in 0..files {
        let dir = root
            .join(format!("pkg{}", n % 40))
            .join(format!("sub{}", n % 7));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("module_{n}.py")),
            format!(
                "import os\n\n\nclass Model{n}:\n    \"\"\"Model {n}.\"\"\"\n\n    def compute(self, factor: int) -> int:\n        return factor * {n}\n\n    def describe(self) -> str:\n        return os.path.join(\"m\", str({n}))\n\n\nclass Helper{n}(Model{n}):\n    pass\n\n\ndef helper_{n}(model: Model{n}) -> int:\n    return model.compute({n})\n\n\nCONSTANT_{n} = {n}\n"
            ),
        )
        .unwrap();
    }
    let mut main = String::from("import os\n\n\n");
    for n in 0..60 {
        main.push_str(&format!(
            "def function_{n}(value: int) -> int:\n    total = value + {n}\n    return total\n\n\n"
        ));
    }
    std::fs::write(root.join("main.py"), main).unwrap();
}

/// A 5,000-line module of classes and methods.
fn five_thousand_lines() -> String {
    let mut out = String::from("import os\n\n\n");
    for n in 0..500 {
        out.push_str(&format!(
            "class Big{n}:\n    def first(self, value: int) -> int:\n        return value + {n}\n\n    def second(self) -> str:\n        return os.sep\n\n\n"
        ));
        out.push_str("# padding\n# padding\n");
    }
    out
}

impl Harness {
    pub(super) fn new(files: usize, accesskit: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        write_project(&root, files);
        let mut settings = Settings {
            reopen_last_project: false,
            ..Settings::default()
        };
        settings.web_development.enabled = false;
        settings.menus.appearance.menu_mnemonics = true;
        settings.confirm_exit = true;
        settings.trust_project(&root);
        let mut app = IdeApp::new(settings, Some(root.clone()));
        app.open_file(&root.join("main.py"));
        app.completion_worker.grace = Duration::from_millis(30);
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        if accesskit {
            ctx.enable_accesskit();
        }
        let mut harness = Self {
            _root: dir,
            root,
            app,
            ctx,
            time: 0.0,
            frames: Vec::new(),
        };
        harness.wait_for_indexes(std::env::var_os("RUSTPY_POPUP_TIMING_LIBRARIES").is_some());
        harness
    }

    /// One complete IDE frame; its time is recorded.
    pub(super) fn frame(&mut self, events: Vec<egui::Event>) -> Duration {
        let mut native = eframe::Frame::_new_kittest();
        let started = Instant::now();
        let output = self.ctx.run_ui(
            egui::RawInput {
                time: Some(self.time),
                events,
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut self.app, ui, &mut native),
        );
        let elapsed = started.elapsed();
        if elapsed > Duration::from_millis(100) {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            eprintln!(
                "slow frame: {elapsed:?}, ended at {:.3} s (unix)",
                at.as_secs_f64()
            );
        }
        output.drop_without_applying_deltas();
        self.time += 0.05;
        self.frames.push(elapsed);
        elapsed
    }

    /// Frames until the file list and the project's symbol index are built.
    fn wait_for_indexes(&mut self, wait_for_libraries: bool) {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            self.frame(vec![]);
            let files_ready = self
                .app
                .project_scope()
                .is_some_and(|scope| self.app.project_index.files.files_for(&scope).is_some());
            let index = &self.app.everywhere.index;
            // The interpreter's libraries only in the timing table: a test
            // does not wait for a whole standard library to be indexed.
            let libraries_ready = !index.library_pending || !wait_for_libraries;
            if files_ready && index.project.is_some() && !index.project_pending && libraries_ready {
                break;
            }
            assert!(Instant::now() < deadline, "the project was never indexed");
            std::thread::sleep(Duration::from_millis(20));
        }
        for _ in 0..5 {
            self.frame(vec![]);
        }
        self.frames.clear();
    }

    /// Runs `action` as a shortcut would, inside the timed frame.
    pub(super) fn action(&mut self, action: Action) -> Duration {
        let started = Instant::now();
        let ctx = self.ctx.clone();
        self.app.handle_action(action, &ctx);
        let before = started.elapsed();
        before + self.frame(vec![])
    }

    pub(super) fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame(vec![]);
        }
    }

    pub(super) fn take_frames(&mut self) -> Vec<Duration> {
        std::mem::take(&mut self.frames)
    }
}

pub(super) fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        },
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ]
}

fn text(c: char) -> Vec<egui::Event> {
    vec![egui::Event::Text(c.to_string())]
}

fn secondary_click(pos: Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(pos), button(true), button(false)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    SearchEverywhere,
    FindAction,
    GoToFile,
    GoToSymbol,
    /// Go to Symbol with "Include non-project items" (the interpreter's libraries).
    GoToSymbolLibraries,
    /// Go to Symbol before the project index exists (first indexing, or the
    /// index was deleted): the project's symbols come from a line scan.
    GoToSymbolUnindexed,
    GoToLine,
    RecentFiles,
    MenuBar,
    ContextMenu,
    Completion,
    ProjectView,
    StructureView,
    ProblemsView,
    GitView,
    TerminalView,
    ExitDialog,
    Notifications,
}

impl Surface {
    pub(super) const ALL: &'static [Surface] = &[
        Surface::SearchEverywhere,
        Surface::FindAction,
        Surface::GoToFile,
        Surface::GoToSymbol,
        Surface::GoToSymbolLibraries,
        Surface::GoToSymbolUnindexed,
        Surface::GoToLine,
        Surface::RecentFiles,
        Surface::MenuBar,
        Surface::ContextMenu,
        Surface::Completion,
        Surface::ProjectView,
        Surface::StructureView,
        Surface::ProblemsView,
        Surface::GitView,
        Surface::TerminalView,
        Surface::ExitDialog,
        Surface::Notifications,
    ];
}

/// The frame times of one surface's open, keystrokes and close.
#[derive(Debug)]
pub(super) struct Timing {
    pub(super) surface: Surface,
    pub(super) open: Duration,
    pub(super) first_key: Option<Duration>,
    /// Keystroke frames after the first.
    pub(super) steady: Vec<Duration>,
    pub(super) close: Duration,
    /// The longest frame of the whole sequence (including the idle frames
    /// between keystrokes, in which results arrive).
    pub(super) worst: Duration,
}

fn ms(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1000.0)
}

impl Timing {
    fn steady_p50(&self) -> Option<Duration> {
        let mut steady = self.steady.clone();
        steady.sort_unstable();
        steady.get(steady.len() / 2).copied()
    }

    pub(super) fn row(&self) -> String {
        let opt = |d: Option<Duration>| d.map_or("-".to_string(), ms);
        format!(
            "{:<17} {:>8} {:>9} {:>10} {:>10} {:>8} {:>8}",
            format!("{:?}", self.surface),
            ms(self.open),
            opt(self.first_key),
            opt(self.steady_p50()),
            opt(self.steady.iter().max().copied()),
            ms(self.close),
            ms(self.worst),
        )
    }
}

pub(super) const HEADER: &str =
    "surface           open(ms) 1st key   steady p50 steady max close    worst";

/// Opens `surface`, types into it and closes it, timing each frame.
pub(super) fn measure(h: &mut Harness, surface: Surface) -> Timing {
    h.take_frames();
    let main = h.root.join("main.py");
    let (open, keys, close): (Duration, Vec<Vec<egui::Event>>, Vec<egui::Event>) = match surface {
        Surface::SearchEverywhere => (
            h.action(Action::SearchEverywhere),
            "model12".chars().map(text).collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::FindAction => (
            h.action(Action::FindAction),
            "toggle".chars().map(text).collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::GoToFile => (
            h.action(Action::GoToFile),
            "module_12".chars().map(text).collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::GoToSymbol => (
            h.action(Action::GoToSymbol),
            "helper_1".chars().map(text).collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::GoToSymbolLibraries => {
            let open = h.action(Action::GoToSymbol);
            h.app.everywhere.include_non_project = true;
            (
                open,
                "join".chars().map(text).collect(),
                key(egui::Key::Escape, egui::Modifiers::NONE),
            )
        }
        Surface::GoToSymbolUnindexed => {
            // The next frame takes the index's snapshot again.
            h.app.everywhere.index = crate::symbol_index::IndexSnapshot::default();
            (
                h.action(Action::GoToSymbol),
                "helper_1".chars().map(text).collect(),
                key(egui::Key::Escape, egui::Modifiers::NONE),
            )
        }
        Surface::GoToLine => (
            h.action(Action::GoToLine),
            "120".chars().map(text).collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::RecentFiles => {
            for n in 0..3 {
                let path = h
                    .root
                    .join(format!("pkg{n}"))
                    .join(format!("sub{n}"))
                    .join(format!("module_{n}.py"));
                if path.exists() {
                    h.app.open_file(&path);
                }
            }
            h.app.open_file(&main);
            h.idle(2);
            h.take_frames();
            (
                h.action(Action::RecentFiles),
                (0..4)
                    .map(|_| key(egui::Key::ArrowDown, egui::Modifiers::NONE))
                    .collect(),
                key(egui::Key::Escape, egui::Modifiers::NONE),
            )
        }
        Surface::MenuBar => (
            h.frame(key(egui::Key::F, egui::Modifiers::ALT)),
            (0..10)
                .map(|_| key(egui::Key::ArrowRight, egui::Modifiers::NONE))
                .collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::ContextMenu => (
            h.frame(secondary_click(Pos2::new(650.0, 300.0))),
            (0..5)
                .map(|_| key(egui::Key::ArrowDown, egui::Modifiers::NONE))
                .collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::Completion => {
            let index = h.app.active.unwrap();
            let end = h.app.tabs[index].state.doc.len();
            h.app.tabs[index]
                .state
                .set_carets(vec![crate::editor::Caret::at(end)]);
            h.app.focus_editor = true;
            h.idle(2);
            h.take_frames();
            (
                h.frame(text('f')),
                "unction_1".chars().map(text).collect(),
                key(egui::Key::Escape, egui::Modifiers::NONE),
            )
        }
        Surface::ProjectView
        | Surface::StructureView
        | Surface::ProblemsView
        | Surface::GitView
        | Surface::TerminalView => {
            let action = tool_action(surface);
            // The left tool windows start open: close first, then measure opening.
            if tool_open(h, surface) {
                h.action(action);
                h.idle(2);
                h.take_frames();
            }
            (
                h.action(action),
                (0..3)
                    .map(|_| key(egui::Key::ArrowDown, egui::Modifiers::NONE))
                    .collect(),
                Vec::new(),
            )
        }
        Surface::ExitDialog => (
            h.action(Action::Exit),
            (0..3)
                .map(|_| key(egui::Key::Tab, egui::Modifiers::NONE))
                .collect(),
            key(egui::Key::Escape, egui::Modifiers::NONE),
        ),
        Surface::Notifications => {
            let started = Instant::now();
            for n in 0..3 {
                h.app.notify(
                    crate::notifications::NotificationKind::Info,
                    "Timing",
                    format!("Notification {n}"),
                    "A notification body that wraps over a line or two in the balloon.",
                    Vec::new(),
                );
            }
            let notify = started.elapsed();
            (
                notify + h.action(Action::ToggleNotificationsView),
                (0..3)
                    .map(|_| key(egui::Key::ArrowDown, egui::Modifiers::NONE))
                    .collect(),
                Vec::new(),
            )
        }
    };
    // The frame after the open one lays the popup out at its size.
    h.idle(2);
    let mut first_key = None;
    let mut steady = Vec::new();
    for (i, events) in keys.into_iter().enumerate() {
        let t = h.frame(events);
        if i == 0 {
            first_key = Some(t);
        } else {
            steady.push(t);
        }
        // Background results (completion, providers) land between keys.
        std::thread::sleep(Duration::from_millis(5));
        h.frame(vec![]);
    }
    if surface == Surface::GoToSymbolLibraries {
        h.app.everywhere.include_non_project = false;
    }
    let close = match surface {
        Surface::ProjectView
        | Surface::StructureView
        | Surface::ProblemsView
        | Surface::GitView
        | Surface::TerminalView => h.action(tool_action(surface)),
        Surface::Notifications => h.action(Action::ToggleNotificationsView),
        _ => h.frame(close),
    };
    h.idle(2);
    assert_closed(h, surface);
    let frames = h.take_frames();
    if std::env::var_os("RUSTPY_POPUP_TIMING_FRAMES").is_some() {
        let all: Vec<String> = frames.iter().map(|&d| ms(d)).collect();
        eprintln!("{surface:?} frames (ms): {}", all.join(" "));
    }
    Timing {
        surface,
        open,
        first_key,
        steady,
        close,
        worst: frames.iter().copied().max().unwrap_or_default().max(open),
    }
}

fn tool_action(surface: Surface) -> Action {
    match surface {
        Surface::ProjectView => Action::ToggleProjectView,
        Surface::StructureView => Action::ToggleStructureView,
        Surface::ProblemsView => Action::ToggleProblemsView,
        Surface::GitView => Action::ToggleGitView,
        _ => Action::ToggleTerminal,
    }
}

fn tool_open(h: &Harness, surface: Surface) -> bool {
    match surface {
        Surface::ProjectView => h.app.layout.left_visible && h.app.left_tool == LeftTool::Project,
        Surface::StructureView => {
            h.app.layout.left_visible && h.app.left_tool == LeftTool::Structure
        }
        _ => false,
    }
}

/// Every surface is gone after its close: no popup is left to distort the next
/// measurement.
fn assert_closed(h: &mut Harness, surface: Surface) {
    let app = &mut h.app;
    assert!(
        !app.everywhere.visible,
        "{surface:?}: Search Everywhere open"
    );
    assert!(
        !app.nav.recent_files.visible,
        "{surface:?}: Recent Files open"
    );
    assert!(!app.completion.visible, "{surface:?}: completion open");
    assert!(
        matches!(app.dialog, Dialog::None),
        "{surface:?}: a dialog is open"
    );
    // The exit question's Escape answers Cancel: the IDE keeps running.
    assert!(!app.exit_requested, "{surface:?}: the IDE exits");
    if app.layout.exit_prompt.is_some() {
        panic!("{surface:?}: the exit question is open");
    }
    assert!(
        !egui::Popup::is_any_open(&h.ctx),
        "{surface:?}: a popup or menu is open"
    );
}

/// Every surface, or those named in `RUSTPY_POPUP_TIMING_ONLY` (comma
/// separated, e.g. `Completion,GoToFile`).
pub(super) fn measure_all(h: &mut Harness) -> Vec<Timing> {
    let only = std::env::var("RUSTPY_POPUP_TIMING_ONLY").unwrap_or_default();
    Surface::ALL
        .iter()
        .filter(|s| only.is_empty() || only.split(',').any(|name| name == format!("{s:?}")))
        .map(|&s| measure(h, s))
        .collect()
}

/// The surfaces open, take keys and close through complete IDE frames, with
/// AccessKit on (the screen-reader path builds a tree each frame).
#[test]
fn every_popup_opens_takes_keys_and_closes_in_complete_frames() {
    let mut h = Harness::new(12, true);
    let timings = measure_all(&mut h);
    eprintln!("{HEADER}");
    for t in &timings {
        eprintln!("{}", t.row());
    }
    // Wall clock is no gate here (unoptimised build, shared runners); a frame
    // of several seconds is still a hang, not noise.
    for t in &timings {
        assert!(
            t.worst < Duration::from_secs(10),
            "{:?} took {:?} in one frame",
            t.surface,
            t.worst
        );
    }
}

/// The full table: a small and a large project, AccessKit off and on.
#[test]
#[ignore = "timing table; run with --ignored --nocapture"]
fn popup_frame_timing_table() {
    // The menu bar copies the keymap every frame.
    let keymap = Keymap::default_keymap();
    let started = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(keymap.clone());
    }
    eprintln!("keymap copy: {:?}", started.elapsed() / 100);
    let large = std::env::var("RUSTPY_POPUP_TIMING_FILES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3000);
    for files in [12, large] {
        for accesskit in [false, true] {
            let started = Instant::now();
            let mut h = Harness::new(files, accesskit);
            let index = &h.app.everywhere.index;
            eprintln!(
                "\n{files} files, AccessKit {}: indexed in {:?}; library index {}",
                if accesskit { "on" } else { "off" },
                started.elapsed(),
                match (&index.library, index.library_pending) {
                    (Some(_), false) => "ready",
                    (_, true) => "building",
                    (None, false) => "none",
                }
            );
            if !accesskit {
                // What opening Go to Symbol without a project index cost the
                // UI thread before the line scan moved to a worker.
                let started = Instant::now();
                let found = crate::search_ui::scan_symbols(&h.root).len();
                eprintln!(
                    "line scan of the project ({found} symbols): {:?}",
                    started.elapsed()
                );
            }
            // Two rounds: the first includes one-time costs (glyphs, caches).
            let rounds: usize = std::env::var("RUSTPY_POPUP_TIMING_ROUNDS")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(2);
            for round in 1..=rounds {
                let timings = measure_all(&mut h);
                eprintln!("-- round {round}\n{HEADER}");
                for t in &timings {
                    eprintln!("{}", t.row());
                }
            }
            // Go to Symbol with a 5,000-line editor with unsaved changes (its
            // symbols come from its text, not the index).
            let big = h.root.join("big.py");
            std::fs::write(&big, five_thousand_lines()).unwrap();
            h.app.open_file(&big);
            h.app.testing_edit_active_document("x = 1\n");
            h.idle(3);
            for round in 1..=2 {
                let t = measure(&mut h, Surface::GoToSymbol);
                eprintln!("{}   (5,000-line unsaved editor, round {round})", t.row());
            }
            let index = h
                .app
                .tabs
                .iter()
                .position(|t| t.state.path.as_deref() == Some(&big));
            if let Some(index) = index {
                h.app.tabs[index].state.doc.set_text("", &[], &[]).unwrap();
            }
        }
    }
}

/// Opening Search Everywhere and its Go to File / Symbol / Class / Action
/// tabs neither walks the project nor copies its file list on the UI thread
/// (a cost that grew with the project: 25 ms per open at 20,000 files in
/// this unoptimised build); the providers list the files on their worker,
/// also when the cached list is not current.
#[test]
fn opening_search_everywhere_lists_no_project_files_on_the_ui_thread() {
    let mut h = Harness::new(30, false);
    for cached in [true, false] {
        if !cached {
            // No file watcher (as when the OS refuses one): the list is walked.
            h.app.fs_watcher = None;
        }
        for action in [
            Action::SearchEverywhere,
            Action::FindAction,
            Action::GoToFile,
            Action::GoToSymbol,
            Action::GoToClass,
        ] {
            UI_FILE_LISTINGS.with(|n| n.set(0));
            h.action(action);
            assert_eq!(
                UI_FILE_LISTINGS.with(|n| n.get()),
                0,
                "{action:?} listed the project's files on the UI thread (cached list: {cached})"
            );
            assert!(h.app.everywhere.visible, "{action:?} opened the popup");
            let read = h.app.everywhere.finish_providers();
            assert!(
                read.iter().any(|path| path.ends_with("main.py")),
                "{action:?}: the providers read the project's files: {read:?}"
            );
            let listed_on = *h.app.everywhere.provider_files_listed_on.lock().unwrap();
            assert!(
                listed_on.is_some_and(|thread| thread != std::thread::current().id()),
                "{action:?}: the file list was made on a worker"
            );
            h.frame(key(egui::Key::Escape, egui::Modifiers::NONE));
            h.idle(1);
            assert!(!h.app.everywhere.visible);
        }
    }
}

/// Before the project index exists, Go to Symbol finds the project's
/// symbols by a line scan that reads and parses every Python file: it runs on
/// a worker (it took the UI thread before, for every open within five
/// seconds of the last), and the popup takes its results in a later frame.
#[test]
fn go_to_symbol_without_a_project_index_scans_the_project_on_a_worker() {
    let mut h = Harness::new(30, false);
    h.app.everywhere.index = crate::symbol_index::IndexSnapshot::default();
    let ctx = h.ctx.clone();
    h.app.handle_action(Action::GoToSymbol, &ctx);
    assert!(h.app.everywhere.visible);
    assert!(
        h.app.everywhere.symbol_scan_pending(),
        "the line scan runs on a worker"
    );
    assert_eq!(
        h.app.everywhere.scanned_symbols(),
        0,
        "the UI thread did not scan the project"
    );
    // The popup takes the scan's results in a later frame.
    let deadline = Instant::now() + Duration::from_secs(60);
    while h.app.everywhere.symbol_scan_pending() {
        assert!(Instant::now() < deadline, "the scan never finished");
        std::thread::sleep(Duration::from_millis(5));
        h.frame(vec![]);
    }
    assert!(
        h.app.everywhere.scanned_symbols() > 30,
        "the scan found the project's symbols"
    );
}

/// Opening the Terminal and the Python Console tool windows starts no
/// process and writes no startup file on the UI thread (the shell start took
/// 10-31 ms of the opening frame here, more under ConPTY): the terminal tab
/// shows at once while its shell starts on a worker.
#[test]
fn opening_the_terminal_and_console_starts_no_process_on_the_ui_thread() {
    // Terminal sessions retire process-wide (see `in_own_process`).
    if rustpy_ui_base::test_support::in_own_process(
        "app::popup_frame_timing_tests::opening_the_terminal_and_console_starts_no_process_on_the_ui_thread",
    ) {
        return;
    }
    let mut h = Harness::new(12, false);
    let (spawns, writes, consoles) = (
        rustpy_terminal::pty_spawns_on_this_thread(),
        rustpy_terminal::integration::file_writes_on_this_thread(),
        rustpy_console::starts_on_this_thread(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    h.action(Action::ToggleTerminal);
    // The window waits for the interpreter's discovery, then opens a session.
    let mut opening = Duration::ZERO;
    while h.app.terminal_panel.tab_count() == 0 {
        assert!(Instant::now() < deadline, "no session tab was opened");
        std::thread::sleep(Duration::from_millis(10));
        opening = h.frame(vec![]);
    }
    eprintln!("the frame that opened the session: {opening:?}");
    assert_eq!(rustpy_terminal::pty_spawns_on_this_thread(), spawns);
    assert_eq!(
        rustpy_terminal::integration::file_writes_on_this_thread(),
        writes
    );
    while h.app.terminal_panel.tabs[0].terminal.is_starting() {
        assert!(Instant::now() < deadline, "the shell never started");
        std::thread::sleep(Duration::from_millis(10));
        h.frame(vec![]);
    }
    h.action(Action::TogglePythonConsole);
    while !(h.app.py_console.is_running() || h.app.py_console.start_error().is_some()) {
        assert!(Instant::now() < deadline, "the console was never started");
        std::thread::sleep(Duration::from_millis(10));
        h.frame(vec![]);
    }
    assert_eq!(
        rustpy_console::starts_on_this_thread(),
        consoles,
        "the console's interpreter started on a worker"
    );
    h.app.terminate_processes();
}

/// The first lookup of a session waited (up to the 30 ms grace, in the
/// opening frame) for what the completion engine initialises on first use.
/// An idle IDE with a current Python editor runs one throwaway lookup on a
/// worker instead, once per analysis world, and lays out the lookup's fonts.
#[test]
fn completion_is_warmed_on_a_worker_once_per_analysis() {
    let mut h = Harness::new(12, false);
    let world = super::completion_worker::world(&h.app.project.as_ref().unwrap().analysis);
    assert_eq!(
        h.app.completion_worker.warmed(),
        (world, true),
        "the idle IDE warmed completion"
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while h.app.completion_worker.warming() {
        assert!(Instant::now() < deadline, "the warm-up never ended");
        std::thread::sleep(Duration::from_millis(5));
        h.frame(vec![]);
    }
    // Once per world: idle frames start no other warm-up for it (the project
    // may replace its analysis meanwhile, e.g. once its interpreter is found;
    // that one is warmed too).
    loop {
        h.idle(5);
        let world = super::completion_worker::world(&h.app.project.as_ref().unwrap().analysis);
        if !h.app.completion_worker.warming() {
            assert_eq!(h.app.completion_worker.warmed(), (world, true));
            h.idle(5);
            if !h.app.completion_worker.warming() {
                break;
            }
        }
        assert!(Instant::now() < deadline, "the warm-up never settled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first analysis of an editor built the spelling dictionary in a frame
/// (15 ms in a debug build, whatever input that frame carried, such as the
/// first Alt+F). A worker builds it once the project is open.
#[test]
fn the_spelling_dictionary_is_built_on_a_worker() {
    // The dictionary is process-wide: a fresh process has none yet.
    if rustpy_ui_base::test_support::in_own_process(
        "app::popup_frame_timing_tests::the_spelling_dictionary_is_built_on_a_worker",
    ) {
        return;
    }
    let mut h = Harness::new(12, false);
    assert!(h.app.settings.inspections.spelling);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !super::spell_dictionary_built() {
        assert!(Instant::now() < deadline, "no worker built the dictionary");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The editor's analysis (which uses the dictionary) has been requested.
    let i = h.app.active.unwrap();
    while h.app.tabs[i].state.semantic_version.is_none() {
        assert!(Instant::now() < deadline, "the editor was never analysed");
        std::thread::sleep(Duration::from_millis(5));
        h.frame(vec![]);
    }
    assert_eq!(
        super::SPELL_BUILDS.with(std::cell::Cell::get),
        0,
        "the UI thread built no spelling dictionary"
    );
}
