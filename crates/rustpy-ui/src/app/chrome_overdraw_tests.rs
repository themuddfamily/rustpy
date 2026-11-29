//! Nothing that belongs to the tool windows or the editor is drawn over the
//! window chrome: the keyboard focus ring and the panel resize lines stay
//! between the header rows (menu, toolbar, navigation bar) and the status bar,
//! also for a scrolled editor in a small window.
use super::*;

const SIZE: Vec2 = Vec2::new(700.0, 450.0);

fn frame(
    app: &mut IdeApp,
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    let mut native = eframe::Frame::_new_kittest();
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            ..Default::default()
        },
        |ui| eframe::App::ui(app, ui, &mut native),
    );
    let shapes = output.shapes.clone();
    output.drop_without_applying_deltas();
    shapes
}

/// Every shape, with nested shape lists flattened, and its clip rect.
fn flatten(shapes: &[egui::epaint::ClippedShape]) -> Vec<(Rect, egui::Shape)> {
    fn walk(clip: Rect, shape: &egui::Shape, out: &mut Vec<(Rect, egui::Shape)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(clip, shape, out)),
            shape => out.push((clip, shape.clone())),
        }
    }
    let mut out = Vec::new();
    for shape in shapes {
        walk(shape.clip_rect, &shape.shape, &mut out);
    }
    out
}

fn panel_rect(ctx: &egui::Context, id: &str) -> Rect {
    egui::PanelState::load(ctx, egui::Id::new(id))
        .unwrap_or_else(|| panic!("panel {id} was not shown"))
        .outer_rect
}

/// The part of the window between the header rows and the status bar.
fn body(ctx: &egui::Context) -> Rect {
    Rect::from_x_y_ranges(
        0.0..=SIZE.x,
        panel_rect(ctx, "project_navigation_bar").bottom()..=panel_rect(ctx, "status_bar").top(),
    )
}

/// The visible extent of a painted shape (its bounds within its clip rect).
fn visible(clip: Rect, shape: &egui::Shape) -> Rect {
    shape.visual_bounding_rect().intersect(clip)
}

fn pointer(pos: Pos2, pressed: Option<bool>) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(pos)];
    if let Some(pressed) = pressed {
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    events
}

fn fixture(bottom: Option<BottomTool>) -> (tempfile::TempDir, IdeApp, egui::Context, f64) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dist").join("deploy");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("long.py");
    let source: String = (0..400).map(|i| format!("value_{i} = {i}\n")).collect();
    std::fs::write(&path, source).unwrap();
    let mut settings = Settings::default();
    settings.completion.show_as_you_type = false;
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().into()));
    app.open_file(&path);
    app.bottom = bottom;
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let mut time = 0.0;
    for _ in 0..4 {
        frame(&mut app, &ctx, time, vec![]);
        time += 0.1;
    }
    (root, app, ctx, time)
}

#[test]
fn focus_ring_of_a_scrolled_editor_stays_below_the_header_rows() {
    let (_root, mut app, ctx, mut time) = fixture(None);
    // Focus the editor and move to the end of the file: the editor widget is
    // far taller (and wider) than its viewport.
    app.focus_editor = true;
    frame(&mut app, &ctx, time, vec![]);
    time += 0.1;
    let end = egui::Event::Key {
        key: egui::Key::End,
        physical_key: Some(egui::Key::End),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    frame(&mut app, &ctx, time, vec![end]);
    time += 0.1;
    // And with the wheel, so that the widget extends above its viewport too.
    let over_editor = panel_rect(&ctx, "project_panel").right_center() + egui::vec2(150.0, 0.0);
    for _ in 0..3 {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -5.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        };
        frame(
            &mut app,
            &ctx,
            time,
            vec![egui::Event::PointerMoved(over_editor), wheel],
        );
        time += 0.1;
    }
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = frame(&mut app, &ctx, time, vec![]);
        time += 0.1;
    }
    let editor = ctx
        .memory(|memory| memory.focused())
        .and_then(|id| ctx.read_response(id))
        .expect("the editor has the keyboard focus");
    assert!(
        editor.rect.top() < 0.0,
        "the fixture scrolls the editor: {:?}",
        editor.rect
    );
    let body = body(&ctx);
    let ring = egui::Stroke::new(
        rustpy_settings::accessibility::AccessibilitySettings::default().ring_width(),
        ctx.global_style().visuals.selection.stroke.color,
    );
    let rings: Vec<Rect> = flatten(&shapes)
        .into_iter()
        .filter_map(|(clip, shape)| match &shape {
            egui::Shape::Rect(rect)
                if rect.stroke == ring && rect.stroke_kind == egui::StrokeKind::Outside =>
            {
                Some(visible(clip, &shape))
            }
            _ => None,
        })
        .collect();
    assert!(!rings.is_empty(), "the focused editor shows a focus ring");
    for drawn in rings {
        // The ring sits just outside the outline of the visible editor.
        let slack = 2.0 + ring.width + 1.0;
        assert!(
            body.expand(slack).contains_rect(drawn),
            "focus ring {drawn:?} is drawn outside the editor area {body:?}"
        );
    }
}

#[test]
fn hovered_and_dragged_panel_resize_lines_stay_between_header_and_status_bar() {
    let (_root, mut app, ctx, mut time) = fixture(Some(BottomTool::Problems));
    let style = ctx.global_style();
    let highlighted = [
        style.visuals.widgets.hovered.fg_stroke,
        style.visuals.widgets.active.fg_stroke,
    ];
    let left = panel_rect(&ctx, "project_panel");
    let bottom = panel_rect(&ctx, "bottom_tools");
    for grab in [
        egui::pos2(left.right() - 2.0, left.center().y),
        egui::pos2(bottom.center().x, bottom.top() + 2.0),
    ] {
        let mut seen = 0;
        for (events, drag) in [
            (pointer(grab, None), false),
            (pointer(grab, None), false),
            (pointer(grab, Some(true)), true),
            (pointer(grab + egui::vec2(-12.0, -12.0), None), true),
            (pointer(grab + egui::vec2(-24.0, -24.0), None), true),
        ] {
            let shapes = frame(&mut app, &ctx, time, events);
            time += 0.1;
            let body = body(&ctx);
            for (clip, shape) in flatten(&shapes) {
                let egui::Shape::LineSegment { stroke, .. } = shape else {
                    continue;
                };
                if !highlighted.contains(&stroke) {
                    continue;
                }
                seen += 1;
                let drawn = visible(clip, &shape);
                assert!(
                    body.expand(stroke.width).contains_rect(drawn),
                    "resize line {drawn:?} (dragging: {drag}) leaves the area {body:?}"
                );
            }
        }
        frame(&mut app, &ctx, time, pointer(grab, Some(false)));
        time += 0.1;
        assert!(seen > 0, "the resize line at {grab:?} was highlighted");
    }
}
