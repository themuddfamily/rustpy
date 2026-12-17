//! What one frame of the main IDE window costs in steady state: the menu bar,
//! toolbar, navigation bar, editor, Project tree, status bar, tool-window
//! stripes and an open bottom tool window, with AccessKit off and on.
//!
//! Each frame is measured for its time, its heap allocations (counted on the
//! UI thread by the allocator below) and the size of the AccessKit tree update
//! it hands to the platform adapter (which compares every node it is given with
//! the previous tree, so the node count is work done on every frame for a
//! screen reader). The tests assert counts, not times: an idle IDE asks for no
//! further frame, the accessibility tree holds the visible editor lines and
//! Project rows rather than the whole document or tree, and idle and typing
//! frames allocate a bounded amount whatever the size of the file.
//!
//! `cargo test -p rustpy-ui --lib frame_cost_table -- --ignored --nocapture`
//! prints the whole table.
use super::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The system allocator, counting the allocations of a thread while it measures.
struct Counting;

thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static ALLOCATED_BYTES: Cell<u64> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

thread_local! {
    static TRACE: Cell<Option<(usize, u64)>> = const { Cell::new(None) };
    static TRACES: std::cell::RefCell<Vec<(usize, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn count(bytes: usize) {
    // `try_with`: a thread that is being torn down still allocates.
    let _ = MEASURING.try_with(|measuring| {
        if measuring.get() {
            let n = ALLOCATIONS.try_with(|n| {
                n.set(n.get() + 1);
                n.get()
            });
            let _ = ALLOCATED_BYTES.try_with(|n| n.set(n.get() + bytes as u64));
            let _ = LARGEST.try_with(|n| n.set(n.get().max(bytes)));
            if let (Ok(n), Ok(Some((min, every)))) = (n, TRACE.try_with(Cell::get)) {
                if bytes >= min || n % every == 0 {
                    measuring.set(false);
                    let trace = std::backtrace::Backtrace::force_capture().to_string();
                    let _ = TRACES.try_with(|t| t.borrow_mut().push((bytes, trace)));
                    measuring.set(true);
                }
            }
        }
    });
}

/// Callers (rustpy frames) of the allocations of one frame: big ones and a sample.
fn traced(ide: &mut Ide, events: Vec<egui::Event>, min: usize, every: u64) {
    TRACE.with(|t| t.set(Some((min, every))));
    let cost = ide.frame(events);
    println!(
        "    traced frame: {} allocations, {} bytes",
        cost.allocations, cost.allocated
    );
    TRACE.with(|t| t.set(None));
    let traces = TRACES.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let mut by: HashMap<String, (usize, usize)> = HashMap::new();
    if let Some((_, trace)) = traces.iter().max_by_key(|(bytes, _)| *bytes) {
        if std::env::var_os("FRAME_COST_RAW").is_some() {
            println!("{trace}");
        }
    }
    for (bytes, trace) in traces {
        let lines: Vec<&str> = trace.lines().map(str::trim).collect();
        let frames: Vec<String> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                l.starts_with("at ") && (l.contains("crates/rustpy") || l.starts_with("at ./src/"))
            })
            .filter(|(_, l)| !l.contains("frame_cost_tests") && !l.contains("/app.rs:124"))
            .take(4)
            .map(|(_, l)| l[l.find("crates/").map_or(5, |at| at + 7)..].to_owned())
            .collect();
        let entry = by.entry(frames.join(" < ")).or_default();
        entry.0 += 1;
        entry.1 += bytes;
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|entry| std::cmp::Reverse(entry.1 .1));
    for (site, (n, bytes)) in by.into_iter().take(25) {
        println!("    {n:>5} {bytes:>9}  {site}");
    }
}

// SAFETY: every call is forwarded unchanged to `System`; the counters are
// const-initialised thread-locals without destructors, so they never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Allocations (count, bytes, largest) made on this thread while `f` runs.
fn allocations<T>(f: impl FnOnce() -> T) -> (T, u64, u64, usize) {
    ALLOCATIONS.with(|n| n.set(0));
    ALLOCATED_BYTES.with(|n| n.set(0));
    LARGEST.with(|n| n.set(0));
    MEASURING.with(|m| m.set(true));
    let out = f();
    MEASURING.with(|m| m.set(false));
    (
        out,
        ALLOCATIONS.with(Cell::get),
        ALLOCATED_BYTES.with(Cell::get),
        LARGEST.with(Cell::get),
    )
}

const SIZE: Vec2 = Vec2::new(1300.0, 850.0);

#[derive(Clone, Copy)]
struct Setup {
    /// Lines of the open file.
    lines: usize,
    /// Directories (all expanded) and files per directory in the Project tree.
    dirs: usize,
    files: usize,
    accesskit: bool,
    bottom: Option<BottomTool>,
}

impl Setup {
    /// A long file in a small project.
    fn long_file(accesskit: bool) -> Self {
        Self {
            lines: 10_000,
            ..Self::small(accesskit)
        }
    }
    fn small(accesskit: bool) -> Self {
        Self {
            lines: 40,
            dirs: 2,
            files: 3,
            accesskit,
            bottom: Some(BottomTool::Problems),
        }
    }
    fn large(accesskit: bool) -> Self {
        Self {
            lines: 10_000,
            dirs: 30,
            files: 30,
            accesskit,
            bottom: Some(BottomTool::Problems),
        }
    }
}

struct Ide {
    _root: tempfile::TempDir,
    app: IdeApp,
    ctx: egui::Context,
    native: eframe::Frame,
    time: f64,
    accesskit: bool,
}

#[derive(Clone, Copy, Default)]
struct Cost {
    time: Duration,
    allocations: u64,
    allocated: u64,
    /// The largest single allocation.
    largest: usize,
    /// AccessKit nodes in the frame's tree update, and their debug-printed size.
    nodes: usize,
    node_bytes: usize,
    /// The frame asked for another one (now or after a delay).
    repaint: Option<Duration>,
    /// Copies of a whole document's text the frame made on the UI thread.
    text_copies: u64,
}

fn source(lines: usize) -> String {
    let mut out = String::new();
    for i in 0..lines {
        match i % 8 {
            0 => out.push_str(&format!("def function_{i}(value, count=3):\n")),
            1 => out.push_str("    \"\"\"Return the value scaled by the count.\"\"\"\n"),
            2 => out.push_str(&format!("    total = value * count + {i}\n")),
            3 => out.push_str("    if total > 100:\n"),
            4 => out.push_str("        return total - 100  # clamp\n"),
            5 => out.push_str("    return total\n"),
            _ => out.push('\n'),
        }
    }
    out
}

impl Ide {
    fn new(setup: Setup) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.py");
        std::fs::write(&path, source(setup.lines)).unwrap();
        let mut dirs = Vec::new();
        for d in 0..setup.dirs {
            let dir = root.path().join(format!("package_{d:02}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..setup.files {
                std::fs::write(dir.join(format!("module_{f:02}.py")), "x = 1\n").unwrap();
            }
            dirs.push(dir);
        }
        let mut settings = Settings::default();
        settings.completion.show_as_you_type = false;
        settings.trust_project(root.path());
        let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
        app.project.as_mut().unwrap().tree.expanded.extend(dirs);
        app.open_file(&path);
        app.bottom = setup.bottom;
        app.focus_editor = true;
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        if setup.accesskit {
            ctx.enable_accesskit();
        }
        let mut ide = Self {
            _root: root,
            app,
            ctx,
            native: eframe::Frame::_new_kittest(),
            time: 0.0,
            accesskit: setup.accesskit,
        };
        // Settle: fonts, layout, first-frame work and any start-up animation.
        for _ in 0..12 {
            ide.frame(vec![]);
        }
        ide
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Cost {
        self.time += 0.37;
        let input = egui::RawInput {
            time: Some(self.time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            ..Default::default()
        };
        let copies = rustpy_text::whole_text_copies_on_this_thread();
        let start = Instant::now();
        let (output, allocations, allocated, largest) = allocations(|| {
            self.ctx.run_ui(input, |ui| {
                eframe::App::ui(&mut self.app, ui, &mut self.native)
            })
        });
        let time = start.elapsed();
        let text_copies = rustpy_text::whole_text_copies_on_this_thread() - copies;
        let (nodes, node_bytes) = match &output.platform_output.accesskit_update {
            Some(update) if self.accesskit => (
                update.nodes.len(),
                update
                    .nodes
                    .iter()
                    .map(|(_, node)| format!("{node:?}").len())
                    .sum(),
            ),
            _ => (0, 0),
        };
        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        output.drop_without_applying_deltas();
        Cost {
            time,
            allocations,
            allocated,
            largest,
            nodes,
            node_bytes,
            repaint: (delay != Duration::MAX).then_some(delay),
            text_copies,
        }
    }

    fn update(&mut self, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        self.time += 0.37;
        let output = self.ctx.run_ui(
            egui::RawInput {
                time: Some(self.time),
                events,
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut self.app, ui, &mut self.native),
        );
        let update = output.platform_output.accesskit_update.clone().unwrap();
        output.drop_without_applying_deltas();
        update
    }

    /// The median cost of `n` frames, each with the events `events` makes.
    fn median(&mut self, n: usize, mut events: impl FnMut() -> Vec<egui::Event>) -> Cost {
        let mut costs: Vec<Cost> = (0..n).map(|_| self.frame(events())).collect();
        costs.sort_by_key(|c| c.time);
        let mut median = costs[n / 2];
        costs.sort_by_key(|c| c.allocations);
        median.allocations = costs[n / 2].allocations;
        costs.sort_by_key(|c| c.allocated);
        median.allocated = costs[n / 2].allocated;
        median.text_copies = costs.iter().map(|c| c.text_copies).max().unwrap_or(0);
        median
    }
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    vec![event(true), event(false)]
}

fn typed() -> Vec<egui::Event> {
    vec![egui::Event::Text("x".into())]
}

fn wheel(at: Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        },
    ]
}

fn editor_has_focus(ide: &Ide) -> bool {
    let id = ide.app.tabs[ide.app.active.unwrap()].view.id;
    ide.ctx.memory(|memory| memory.has_focus(id))
}

/// Prints the cost of idle, typing, caret and scrolling frames for a small and
/// a large file and Project tree, with AccessKit off and on.
#[test]
#[ignore = "prints a table; run with --ignored --nocapture"]
fn frame_cost_table() {
    println!(
        "{:<44} {:>9} {:>8} {:>10} {:>7} {:>10} {:>8} {:>6}",
        "frame", "time µs", "allocs", "alloc B", "nodes", "node B", "repaint", "copies"
    );
    let terminal = |accesskit| Setup {
        bottom: Some(BottomTool::Terminal),
        ..Setup::small(accesskit)
    };
    for (name, setup) in [
        ("small", Setup::small(false)),
        ("10k lines", Setup::long_file(false)),
        ("small+AK", Setup::small(true)),
        ("10k lines, 900 rows", Setup::large(false)),
        ("10k lines, 900 rows+AK", Setup::large(true)),
        ("terminal+AK", terminal(true)),
    ] {
        let mut ide = Ide::new(setup);
        let over_editor = Pos2::new(SIZE.x * 0.6, SIZE.y * 0.4);
        let rows: [(&str, Cost); 5] = [
            ("idle", ide.median(15, Vec::new)),
            ("typing", ide.median(15, typed)),
            ("caret down", ide.median(15, || key(egui::Key::ArrowDown))),
            ("scroll", ide.median(15, || wheel(over_editor))),
            ("idle after", ide.median(15, Vec::new)),
        ];
        for (frame, cost) in rows {
            println!(
                "{:<44} {:>9} {:>8} {:>10} {:>7} {:>10} {:>8} {:>6}",
                format!("{name}: {frame}"),
                cost.time.as_micros(),
                cost.allocations,
                cost.allocated,
                cost.nodes,
                cost.node_bytes,
                cost.repaint
                    .map_or("-".to_owned(), |d| format!("{}ms", d.as_millis())),
                cost.text_copies,
            );
        }
        if setup.accesskit {
            let update = ide.update(Vec::new());
            let mut roles: HashMap<String, usize> = HashMap::new();
            for (_, node) in &update.nodes {
                *roles.entry(format!("{:?}", node.role())).or_default() += 1;
            }
            let mut roles: Vec<_> = roles.into_iter().collect();
            roles.sort_by_key(|entry| std::cmp::Reverse(entry.1));
            println!("  roles: {roles:?}");
        }
        if std::env::var_os("FRAME_COST_TRACE").is_some() {
            println!("  idle allocation sites:");
            traced(&mut ide, Vec::new(), 32 * 1024, 53);
            println!("  typing allocation sites:");
            for _ in 0..3 {
                traced(&mut ide, typed(), 32 * 1024, 7);
            }
        }
        println!("  repaint causes when idle: {:?}", ide.ctx.repaint_causes());
        ide.app.notifications.clear();
        ide.app.settings.editor.caret_blinking = false;
        let mut delays = Vec::new();
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(15));
            delays.push(ide.frame(Vec::new()).repaint);
        }
        println!(
            "  without blink or balloons, last idle repaints: {:?} causes {:?}",
            &delays[30..],
            ide.ctx.repaint_causes()
        );
    }
}

impl Ide {
    /// Places the caret at `offset` of the active editor.
    fn caret_at(&mut self, offset: usize) {
        let state = &mut self.app.tabs[self.app.active.unwrap()].state;
        state.set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }

    /// Draws idle frames (letting background work run between them) until
    /// one asks for no frame within 200 ms; how many that took.
    #[cfg(unix)]
    fn settle(&mut self, limit: usize) -> Option<usize> {
        (0..limit).find(|_| {
            std::thread::sleep(Duration::from_millis(10));
            self.frame(Vec::new())
                .repaint
                .is_none_or(|delay| delay >= Duration::from_millis(200))
        })
    }

    fn repaint_requested_from(&self, file: &str) -> bool {
        self.ctx
            .repaint_causes()
            .iter()
            .any(|cause| cause.file.ends_with(file))
    }
}

/// The idle frames of an editor showing a long file do work for the lines in
/// view, not for the whole document: no allocation as large as the document
/// (copies of its text, of its highlight spans), and about as many
/// allocations as for a short file (not one per definition or fold region).
/// The caret sits next to a bracket (matching-brace highlight) and the view
/// is scrolled into a function (sticky lines). The accessibility tree holds
/// what is visible, not the document or the whole Project tree.
#[test]
fn idle_frames_of_a_long_file_cost_what_a_short_file_costs() {
    let idle = |setup: Setup| {
        let mut ide = Ide::new(setup);
        assert!(editor_has_focus(&ide));
        // After `def function_0(`: the matching-brace highlight runs every frame.
        ide.caret_at(source(1).find('(').unwrap() + 1);
        let over_editor = Pos2::new(SIZE.x * 0.6, SIZE.y * 0.4);
        for _ in 0..2 {
            ide.frame(wheel(over_editor));
        }
        // Enough frames for one without a background result to apply: on a busy
        // machine those arrive late and their work is not what is measured.
        let costs: Vec<Cost> = (0..16).map(|_| ide.frame(Vec::new())).collect();
        let len = ide.app.tabs[ide.app.active.unwrap()].state.doc.len();
        (costs, usize::from(len), ide)
    };
    let (short, _, _) = idle(Setup::small(true));
    let (long, len, mut ide) = idle(Setup::long_file(true));
    // The smallest of the frames: work repeated every frame shows in each.
    let largest = long.iter().map(|c| c.largest).min().unwrap();
    if largest >= len {
        // Where it came from, for the failure below.
        traced(&mut ide, Vec::new(), len, u64::MAX);
    }
    assert!(
        largest < len,
        "every idle frame allocated {largest} bytes at once for a document of {len} bytes"
    );
    let fewest = |costs: &[Cost]| costs.iter().map(|c| c.allocations).min().unwrap();
    assert!(
        fewest(&long) < fewest(&short) + 1500,
        "idle frame allocations: {} for 10,000 lines, {} for 40 lines",
        fewest(&long),
        fewest(&short)
    );
    // The visual rows (a row per line) are reused while the lines, folds and
    // wrapping stay: they were built every frame.
    let least = |costs: &[Cost]| costs.iter().map(|c| c.allocated).min().unwrap();
    assert!(
        // Rebuilding the rows cost more than the document's whole length (316 KB for
        // 240 KB). Without it the long file is 30 to 60 KB above the short one, and on
        // some runs 132 KB in every frame, from a cause not yet traced.
        least(&long) < least(&short) + len as u64 * 3 / 4,
        "idle frame bytes: {} for 10,000 lines, {} for 40 lines",
        least(&long),
        least(&short)
    );
    let nodes = |costs: &[Cost]| costs.iter().map(|c| c.nodes).max().unwrap();
    assert!(
        nodes(&long) < nodes(&short) + 60,
        "AccessKit nodes: {} for 10,000 lines, {} for 40 lines",
        nodes(&long),
        nodes(&short)
    );
}

/// Typing in a long file makes no copy of its text on the UI thread (the
/// background runs share one snapshot per version, built off it), and its
/// frames allocate far less than the nine copies of the document they used
/// to make: what remains in proportion to its length is the highlight spans
/// moved through the edit.
#[test]
fn typing_in_a_long_file_copies_no_text_on_the_ui_thread() {
    let typing = |setup: Setup| {
        let mut ide = Ide::new(setup);
        assert!(editor_has_focus(&ide));
        let costs: Vec<Cost> = (0..8).map(|_| ide.frame(typed())).collect();
        let state = &ide.app.tabs[ide.app.active.unwrap()].state;
        assert!(state.doc.text().starts_with("xxxxxxxxdef function_0"));
        (costs, usize::from(state.doc.len()))
    };
    let (short, _) = typing(Setup::small(false));
    let (long, len) = typing(Setup::long_file(false));
    let copies: Vec<u64> = long.iter().map(|c| c.text_copies).collect();
    assert_eq!(
        copies,
        vec![0; long.len()],
        "copies of the document per typing frame"
    );
    let least = |costs: &[Cost]| costs.iter().map(|c| c.allocated).min().unwrap();
    assert!(
        least(&long) < least(&short) + 10 * len as u64,
        "typing frame bytes: {} for a document of {len} bytes, {} for 40 lines",
        least(&long),
        least(&short)
    );
}

/// A large Project tree gives the accessibility tree the rows in view only.
#[test]
fn accessibility_tree_holds_the_project_rows_in_view() {
    let mut ide = Ide::new(Setup {
        dirs: 30,
        files: 30,
        ..Setup::small(true)
    });
    let update = ide.update(Vec::new());
    let rows = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::TreeItem)
        .count();
    // 930 rows; the window shows about 35 of them.
    assert!((10..80).contains(&rows), "{rows} tree items");
    assert!(update.nodes.len() < 400, "{} nodes", update.nodes.len());
}

/// Moving the caret without a runtime plugin to tell schedules nothing: it
/// used to keep the IDE drawing a frame every 50 ms for 300 ms after every
/// caret move and keystroke, each frame building the whole accessibility tree.
/// Idle frames also keep the published menu snapshot (it was copied, with the
/// keymap, every frame).
#[test]
fn caret_moves_schedule_no_frames_and_idle_frames_republish_nothing() {
    let mut ide = Ide::new(Setup::small(true));
    ide.app.settings.editor.caret_blinking = false;
    for keys in [key(egui::Key::ArrowDown), typed(), key(egui::Key::ArrowUp)] {
        ide.frame(keys);
        ide.frame(Vec::new());
        assert!(
            !ide.repaint_requested_from("plugin_runtime.rs"),
            "{:?}",
            ide.ctx.repaint_causes()
        );
    }
    let ctx = ide.ctx.clone();
    let menus = || rustpy_ui_base::menu_snapshot::snapshot(&ctx).unwrap();
    let before = menus();
    ide.frame(Vec::new());
    ide.frame(key(egui::Key::ArrowDown));
    assert!(std::sync::Arc::ptr_eq(&before, &menus()));
}

/// An open terminal that prints nothing, with the keyboard in the editor,
/// lets the IDE stop drawing: its output wakes the window instead of a 60 ms
/// timer, and only a focused terminal's cursor blinks.
#[cfg(unix)]
#[test]
fn an_open_quiet_terminal_lets_the_ide_go_idle() {
    let mut ide = Ide::new(Setup {
        bottom: Some(BottomTool::Terminal),
        ..Setup::small(true)
    });
    for _ in 0..200 {
        if ide.app.terminal_panel.tab_count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        ide.frame(Vec::new());
    }
    assert!(
        ide.app.terminal_panel.tab_count() > 0,
        "the terminal started"
    );
    ide.app.settings.editor.caret_blinking = false;
    ide.app.notifications.clear();
    ide.app.focus_editor = true;
    ide.frame(Vec::new());
    assert!(editor_has_focus(&ide));
    assert!(
        ide.settle(400).is_some(),
        "the IDE keeps drawing: {:?}",
        ide.ctx.repaint_causes()
    );
}
