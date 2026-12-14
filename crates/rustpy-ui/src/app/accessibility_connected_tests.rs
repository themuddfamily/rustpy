//! Real popup AccessKit announcements, retaining the ordinary App keyboard route.
use super::*;
const SOURCE: &str = "from typing import overload\n@overload\ndef f(value: str, count: int) -> str: ...\n@overload\ndef f(value: int, count: int) -> int: ...\ndef f(*args): ...\nf";
fn fixture() -> (tempfile::TempDir, IdeApp, egui::Context) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture.py");
    std::fs::write(&path, SOURCE).unwrap();
    let mut settings = Settings::default();
    settings.completion.show_as_you_type = false;
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
    app.open_file(&path);
    app.tabs[app.active.unwrap()].state.move_doc_end(false);
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx.enable_accesskit();
    frame(&mut app, &ctx, 0.0, vec![]);
    frame(&mut app, &ctx, 0.02, vec![]);
    (root, app, ctx)
}
fn frame(
    app: &mut IdeApp,
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
            ..Default::default()
        },
        |ui| {
            app.global_shortcuts(ui);
            app.dialogs(ui.ctx());
            egui::CentralPanel::default().show(ui, |ui| app.editor_area(ui));
        },
    );
    let update = output
        .platform_output
        .accesskit_update
        .clone()
        .expect("enabled AccessKit");
    output.drop_without_applying_deltas();
    update
}
fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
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
    ]
}
fn enter_call(app: &mut IdeApp, ctx: &egui::Context) {
    frame(app, ctx, 0.04, vec![egui::Event::Text("(".into())]);
    assert!(
        app.param_info.is_some(),
        "ordinary EditorView typing must auto-open help"
    );
}
fn announcement(update: &egui::accesskit::TreeUpdate, prefix: &str) -> String {
    update
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| {
            n.role() == egui::accesskit::Role::Status
                && n.label().is_some_and(|s| s.starts_with(prefix))
        })
        .expect("actual popup live region")
        .label()
        .unwrap()
        .to_owned()
}
#[test]
fn typing_and_ctrl_p_cycle_actual_signature_announcement_without_editing() {
    let (_root, mut app, ctx) = fixture();
    enter_call(&mut app, &ctx);
    let before = app.tabs[app.active.unwrap()].state.doc.text();
    let update = frame(
        &mut app,
        &ctx,
        0.06,
        key(egui::Key::P, egui::Modifiers::CTRL),
    );
    let text = announcement(&update, "Signature ");
    assert!(text.contains("of 2"));
    assert!(text.contains("Current parameter: value:"));
    assert_eq!(app.tabs[app.active.unwrap()].state.doc.text(), before);
}
#[test]
fn painter_completion_rows_expose_selected_name_and_detail() {
    let (_root, mut app, ctx) = fixture();
    app.completion.items = vec![CompletionItem {
        label: "π_value".into(),
        kind: CompletionKind::Variable,
        detail: "int".into(),
        insert: "π_value".into(),
        caret_offset: None,
        priority: 100,
    }];
    app.completion.selected = 0;
    let before = app.tabs[app.active.unwrap()].state.doc.text();
    let mut update: Option<egui::accesskit::TreeUpdate> = None;
    for time in [0.1, 0.2] {
        let output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
                ..Default::default()
            },
            |ui| {
                app.draw_completion(
                    ui,
                    Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(10.0, 20.0)),
                )
            },
        );
        let next = output.platform_output.accesskit_update.clone().unwrap();
        if let Some(all) = &mut update {
            all.nodes.extend(next.nodes);
        } else {
            update = Some(next);
        }
        output.drop_without_applying_deltas();
    }
    let update = update.unwrap();
    assert_eq!(
        announcement(&update, "Completion "),
        "Completion 1 of 1: π_value, int. Up and Down to select; Enter to insert; Escape to close"
    );
    assert!(update
        .nodes
        .iter()
        .any(|(_, n)| n.label() == Some("π_value, int")
            && n.toggled() == Some(egui::accesskit::Toggled::True)));
    assert_eq!(app.tabs[app.active.unwrap()].state.doc.text(), before);
}

#[test]
fn actual_choice_keys_announce_filtered_selection_and_stop_after_escape() {
    let (_root, mut app, ctx) = fixture();
    app.choice = Some(ChoicePopup::new(
        ChoiceKind::Surround,
        "Surround With".into(),
        vec![
            ("if".into(), "Conditional π".into()),
            ("while".into(), "Loop 😀".into()),
        ],
    ));
    let before = app.tabs[app.active.unwrap()].state.doc.text();
    let version = app.tabs[app.active.unwrap()].state.doc.version();
    let paint = |app: &mut IdeApp, time, events| {
        let output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
                ..Default::default()
            },
            |ui| {
                app.global_shortcuts(ui);
                app.draw_choice_popup(ui.ctx());
                app.dialogs(ui.ctx());
            },
        );
        let update = output.platform_output.accesskit_update.clone().unwrap();
        output.drop_without_applying_deltas();
        update
    };
    paint(&mut app, 0.1, vec![]);
    paint(&mut app, 0.2, vec![]);
    let update = paint(
        &mut app,
        0.3,
        key(egui::Key::ArrowDown, egui::Modifiers::NONE),
    );
    assert_eq!(app.choice.as_ref().unwrap().selected, 1);
    assert!(announcement(&update, "Surround With.").contains("Choice 2 of 2: while, Loop 😀"));
    assert!(update
        .nodes
        .iter()
        .any(|(_, n)| n.label() == Some("while, Loop 😀") && n.is_selected() == Some(true)));
    let update = paint(&mut app, 0.4, vec![egui::Event::Text("if".into())]);
    assert!(announcement(&update, "Surround With.").contains("Choice 1 of 1: if, Conditional π"));
    let update = paint(&mut app, 0.5, key(egui::Key::Escape, egui::Modifiers::NONE));
    assert!(app.choice.is_none());
    assert!(!update
        .nodes
        .iter()
        .any(|(_, n)| n.role() == egui::accesskit::Role::Status
            && n.label().is_some_and(|s| s.starts_with("Surround With."))));
    assert_eq!(app.tabs[app.active.unwrap()].state.doc.text(), before);
    assert_eq!(app.tabs[app.active.unwrap()].state.doc.version(), version);
}

#[test]
fn choice_does_not_announce_behind_settings() {
    let (_root, mut app, ctx) = fixture();
    app.choice = Some(ChoicePopup::new(
        ChoiceKind::Surround,
        "Surround With".into(),
        vec![("if".into(), "Conditional".into())],
    ));
    app.handle_action(Action::Settings, &ctx);
    assert!(
        app.choice.is_some(),
        "suppression is tested with the underlying chooser retained"
    );
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(0.2),
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
            ..Default::default()
        },
        |ui| {
            app.draw_choice_popup(ui.ctx());
            app.dialogs(ui.ctx());
        },
    );
    assert!(!output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .any(|(_, n)| n.role() == egui::accesskit::Role::Status
            && n.label().is_some_and(|s| s.starts_with("Surround With."))));
    output.drop_without_applying_deltas();
}
/// Names of the text fields in an AccessKit update; a hint text is not a name, and NVDA
/// announced the Settings search and Go to Line fields as an unnamed "edit".
fn text_field_names(update: &egui::accesskit::TreeUpdate) -> Vec<String> {
    update
        .nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| {
            matches!(
                n.role(),
                egui::accesskit::Role::TextInput
                    | egui::accesskit::Role::SearchInput
                    | egui::accesskit::Role::MultilineTextInput
            )
        })
        .map(|n| n.label().unwrap_or_default().to_owned())
        .collect()
}
#[test]
fn go_to_line_and_settings_search_fields_have_accessible_names() {
    let (_root, mut app, ctx) = fixture();
    app.dialog = Dialog::GoToLine(String::new());
    let mut names = Vec::new();
    for step in 0..3 {
        names = text_field_names(&frame(&mut app, &ctx, 0.1 + step as f64 * 0.02, vec![]));
    }
    assert!(
        names.iter().any(|name| name == "[Line] [:column]"),
        "Go to Line field names: {names:?}"
    );
    app.dialog = Dialog::None;
    for step in 0..3 {
        let output = ctx.run_ui(
            egui::RawInput {
                time: Some(0.2 + step as f64 * 0.02),
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
                ..Default::default()
            },
            |ui| app.settings_window(ui.ctx()),
        );
        names = text_field_names(output.platform_output.accesskit_update.as_ref().unwrap());
        output.drop_without_applying_deltas();
    }
    assert!(
        names.iter().any(|name| name == "Search settings"),
        "Settings field names: {names:?}"
    );
}

#[test]
fn navigation_bar_keyboard_owner_has_an_accessible_name() {
    let (_root, mut app, ctx) = fixture();
    let mut named = false;
    for step in 0..3 {
        let output = ctx.run_ui(
            egui::RawInput {
                time: Some(0.1 + step as f64 * 0.02),
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
                ..Default::default()
            },
            |ui| app.navigation_bar(ui),
        );
        named = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Navigation Bar"));
        output.drop_without_applying_deltas();
    }
    assert!(named, "the navigation bar's keyboard owner has no name");
}

/// Focusable nodes of `update` that a screen reader can only announce by
/// their role: no name of their own and no label relation. NVDA read the
/// Settings page list divider (egui's panel resize handle) as an empty
/// "custom" element.
fn unnamed_focusable_nodes(update: &egui::accesskit::TreeUpdate) -> Vec<String> {
    let parents: std::collections::HashMap<_, _> = update
        .nodes
        .iter()
        .flat_map(|(id, n)| n.children().iter().map(move |child| (*child, *id)))
        .collect();
    let nodes: std::collections::HashMap<_, _> = update.nodes.iter().cloned().collect();
    // The nearest named ancestor, to tell where an unnamed element is.
    let context = |mut id| {
        while let Some(parent) = parents.get(&id) {
            id = *parent;
            if let Some(label) = nodes.get(&id).and_then(|n| n.label()) {
                return label.to_owned();
            }
        }
        String::new()
    };
    update
        .nodes
        .iter()
        .filter(|(_, n)| n.supports_action(egui::accesskit::Action::Focus))
        .filter(|(_, n)| n.label().is_none_or(str::is_empty) && n.labelled_by().is_empty())
        // A label's name is its text.
        .filter(|(_, n)| {
            !(n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|v| !v.is_empty()))
        })
        .map(|(id, n)| {
            let bounds = n.bounds().unwrap_or_default();
            format!(
                "{:?} @{:.0},{:.0} {:.0}x{:.0} in '{}'",
                n.role(),
                bounds.x0,
                bounds.y0,
                bounds.width(),
                bounds.height(),
                context(*id)
            )
        })
        .collect()
}

fn settings_frame(
    app: &mut IdeApp,
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
            ..Default::default()
        },
        |ui| app.settings_window(ui.ctx()),
    );
    let update = output.platform_output.accesskit_update.clone().unwrap();
    output.drop_without_applying_deltas();
    update
}

#[test]
fn settings_window_has_no_unnamed_focusable_element_and_a_named_page_list_splitter() {
    let (_root, mut app, ctx) = fixture();
    app.handle_action(Action::Settings, &ctx);
    // The page the Windows acceptance run dumps with UI Automation.
    app.settings_ui.page = settings_ui::SettingsPage::Accessibility;
    let mut update = settings_frame(&mut app, &ctx, 0.1, vec![]);
    for step in 1..3 {
        update = settings_frame(&mut app, &ctx, 0.1 + step as f64 * 0.02, vec![]);
    }
    let unnamed = unnamed_focusable_nodes(&update);
    assert!(
        unnamed.is_empty(),
        "unnamed focusable Settings elements: {unnamed:?}"
    );
    let handle = egui::Id::new("settings_tree").with("__resize");
    let splitter = update
        .nodes
        .iter()
        .find(|(id, _)| *id == handle.accesskit_id())
        .map(|(_, n)| n)
        .expect("the page list resize handle is exposed");
    assert_eq!(splitter.role(), egui::accesskit::Role::Splitter);
    assert_eq!(splitter.label(), Some("Settings page list width"));
    assert_eq!(
        splitter.orientation(),
        Some(egui::accesskit::Orientation::Vertical)
    );
    assert!(splitter.description().unwrap().contains("arrow keys"));
    // The focused splitter moves with the arrow keys, through the same panel
    // state the mouse drag changes.
    let width = |ctx: &egui::Context| {
        egui::PanelState::load(ctx, egui::Id::new("settings_tree"))
            .unwrap()
            .outer_rect
            .width()
    };
    let before = width(&ctx);
    ctx.memory_mut(|memory| memory.request_focus(handle));
    settings_frame(&mut app, &ctx, 0.2, vec![]);
    settings_frame(
        &mut app,
        &ctx,
        0.22,
        key(egui::Key::ArrowRight, egui::Modifiers::NONE),
    );
    let update = settings_frame(&mut app, &ctx, 0.24, vec![]);
    assert!(
        (width(&ctx) - before - crate::a11y::SPLITTER_STEP).abs() < 2.0,
        "{before} -> {}",
        width(&ctx)
    );
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(handle));
    let value = update
        .nodes
        .iter()
        .find(|(id, _)| *id == handle.accesskit_id())
        .and_then(|(_, n)| n.numeric_value())
        .unwrap();
    assert!((value - f64::from(width(&ctx))).abs() < 2.0, "{value}");
    settings_frame(
        &mut app,
        &ctx,
        0.26,
        key(egui::Key::ArrowLeft, egui::Modifiers::NONE),
    );
    settings_frame(&mut app, &ctx, 0.28, vec![]);
    assert!((width(&ctx) - before).abs() < 2.0);
}

/// The whole IDE frame, with a split editor and the tool windows open: every
/// Tab stop has a name, so the panel resize handles are named splitters and
/// the toolbars and status bar have none.
#[test]
fn main_frame_has_no_unnamed_focusable_element() {
    let (_root, mut app, ctx) = fixture();
    app.bottom = Some(BottomTool::Problems);
    app.handle_action(Action::SplitVertically, &ctx);
    let mut native = eframe::Frame::_new_kittest();
    let mut update = None;
    for step in 0..4 {
        let output = ctx.run_ui(
            egui::RawInput {
                time: Some(0.1 + step as f64 * 0.02),
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1300.0, 850.0))),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut app, ui, &mut native),
        );
        update = output.platform_output.accesskit_update.clone();
        output.drop_without_applying_deltas();
    }
    let update = update.unwrap();
    let splitters: Vec<&str> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Splitter)
        .filter_map(|(_, n)| n.label())
        .collect();
    for name in [
        "Left tool window width",
        "Bottom tool window height",
        "First editor group width",
    ] {
        assert!(splitters.contains(&name), "{name} in {splitters:?}");
    }
    let unnamed = unnamed_focusable_nodes(&update);
    assert!(
        unnamed.is_empty(),
        "unnamed focusable IDE elements: {unnamed:?}"
    );
}
