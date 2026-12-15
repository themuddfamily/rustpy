//! Typing into the Settings search field must not stall the UI thread.
use super::*;
use std::time::{Duration, Instant};

struct Fixture {
    app: IdeApp,
    ctx: egui::Context,
    _root: tempfile::TempDir,
}

fn fixture(accesskit: bool) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.py");
    std::fs::write(&path, "value = 1\n").unwrap();
    std::fs::write(root.path().join("util.py"), "def f():\n    pass\n").unwrap();
    let mut settings = Settings::default();
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().into()));
    app.open_file(&path);
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    if accesskit {
        ctx.enable_accesskit();
    }
    let mut f = Fixture {
        app,
        ctx,
        _root: root,
    };
    frame(&mut f, vec![]);
    frame(&mut f, vec![]);
    f
}

/// One frame of the main window with the dialogs on top; returns its duration.
fn frame(f: &mut Fixture, events: Vec<egui::Event>) -> Duration {
    let start = Instant::now();
    let output = f.ctx.run_ui(
        egui::RawInput {
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1300.0, 900.0))),
            ..Default::default()
        },
        |ui| {
            f.app.global_shortcuts(ui);
            egui::CentralPanel::default().show(ui, |ui| {
                f.app.editor_area(ui);
                f.app.bottom_panel(ui);
            });
            f.app.dialogs(ui.ctx());
            f.app.dialog_policy_windows(ui.ctx());
        },
    );
    output.drop_without_applying_deltas();
    f.app.frame_count += 1;
    start.elapsed()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn backspace() -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key: egui::Key::Backspace,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]
}

/// Generous for an unoptimized test build on a loaded runner; the option
/// search used to take seconds on the first keystroke and half a second on
/// each further one.
const FRAME_BUDGET: Duration = Duration::from_millis(1500);

/// Opens Settings, types a query a key at a time, clears it and visits every
/// page, as the screen reader acceptance run does; returns every frame's time.
fn search_session(accesskit: bool) -> (Fixture, Vec<(String, Duration)>) {
    let mut f = fixture(accesskit);
    let mut frames = Vec::new();
    f.app.dialog = Dialog::Settings;
    frames.push(("open".to_string(), frame(&mut f, vec![])));
    frames.push(("open, second frame".to_string(), frame(&mut f, vec![])));
    // The acceptance run typed two seconds after opening; the index is built by then.
    let start = Instant::now();
    f.app.settings_ui.option_search.wait();
    eprintln!(
        "accesskit={accesskit}: index ready {:.0} ms after opening",
        ms(start.elapsed())
    );
    let query = "Accessibility";
    for c in query.chars() {
        let took = frame(&mut f, vec![egui::Event::Text(c.to_string())]);
        frames.push((format!("type {c:?}"), took));
    }
    assert_eq!(
        f.app.settings_ui.search, query,
        "the search field had the keyboard"
    );
    for _ in 0..query.len() {
        frames.push(("backspace".to_string(), frame(&mut f, backspace())));
    }
    assert!(f.app.settings_ui.search.is_empty());
    for (_, pages) in TREE {
        for (title, page) in *pages {
            f.app.settings_ui.page = *page;
            frames.push((format!("show {title}"), frame(&mut f, vec![])));
        }
    }
    assert!(matches!(f.app.dialog, Dialog::Settings));
    (f, frames)
}

#[test]
fn typing_in_settings_search_does_not_build_anything_on_the_ui_thread() {
    for accesskit in [false, true] {
        let (f, frames) = search_session(accesskit);
        let search = &f.app.settings_ui.option_search;
        assert_eq!(
            search.builds, 1,
            "the option index is built once per opening"
        );
        let index = search.index().expect("the option index was built");
        assert_ne!(
            index.built_on,
            std::thread::current().id(),
            "the option index is built off the UI thread"
        );
        let typing: Vec<f64> = frames
            .iter()
            .filter(|(what, _)| what.starts_with("type"))
            .map(|(_, took)| ms(*took).round())
            .collect();
        let (slowest, took) = frames.iter().max_by_key(|(_, took)| *took).unwrap();
        eprintln!(
            "accesskit={accesskit}: typing {typing:?} ms; slowest frame {slowest} {:.0} ms",
            ms(*took)
        );
        assert!(
            *took < FRAME_BUDGET,
            "accesskit={accesskit}: {slowest} took {:.0} ms",
            ms(*took)
        );
    }
}

#[test]
fn option_search_finds_the_pages_that_show_an_option() {
    let mut f = fixture(false);
    f.app.dialog = Dialog::Settings;
    frame(&mut f, vec![]);
    let search = &mut f.app.settings_ui.option_search;
    search.wait();
    assert!(!search.is_building());
    let tab_size = search.pages_matching("tab size");
    assert!(tab_size.contains(SettingsPage::CodeStyle), "{tab_size:?}");
    assert!(!tab_size.contains(SettingsPage::Terminal), "{tab_size:?}");
    let ai = search.pages_matching("ai max tokens");
    assert!(ai.contains(SettingsPage::AiAssistant), "{ai:?}");
    assert!(!search
        .pages_matching("no such option at all")
        .contains(SettingsPage::AiAssistant));
    // The answer for a query is kept: a frame without typing reuses it.
    assert_eq!(search.pages_matching("tab size"), tab_size);
}

#[test]
fn reopening_settings_rebuilds_the_index_once() {
    let mut f = fixture(false);
    for opening in 1..=2 {
        f.app.dialog = Dialog::Settings;
        frame(&mut f, vec![]);
        frame(&mut f, vec![egui::Event::Text("x".into())]);
        frame(&mut f, vec![egui::Event::Text("y".into())]);
        assert_eq!(f.app.settings_ui.option_search.builds, opening);
        // Something else replaced the dialog: it counts as cancelled.
        f.app.dialog = Dialog::None;
        frame(&mut f, vec![]);
        frame(&mut f, vec![]);
    }
}
