//! Dialog spacing: representative dialogs, drawn headlessly through the real
//! drawing code, keep the standard margins of `theme::spacing` between the
//! dialog edge and their content and above their button row.
use super::*;
use crate::theme::spacing;
use crate::theme::UiTheme;
use crate::ui_snapshot::Harness;
use egui::epaint::{ClippedShape, Shape};
use egui::{Rect, Vec2};

/// Layout tolerance: text rows are laid out on fractional positions.
const SLACK: f32 = 1.0;

/// One drawn text run and its bounds.
struct Text {
    text: String,
    rect: Rect,
}

/// The dialog's frame (the largest rectangle filled with the window colour)
/// and every text inside it.
fn measure(shapes: &[ClippedShape], window_fill: egui::Color32) -> (Rect, Vec<Text>) {
    fn walk<'a>(shape: &'a Shape, out: &mut Vec<&'a Shape>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            other => out.push(other),
        }
    }
    let mut flat = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut flat);
    }
    let frame = flat
        .iter()
        .filter_map(|shape| match shape {
            Shape::Rect(rect) if rect.fill == window_fill && rect.blur_width == 0.0 => {
                Some(rect.rect)
            }
            _ => None,
        })
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .expect("the dialog frame is painted");
    let texts = flat
        .iter()
        .filter_map(|shape| match shape {
            Shape::Text(text) if !text.galley.text().trim().is_empty() => Some(Text {
                text: text.galley.text().to_owned(),
                rect: text.visual_bounding_rect(),
            }),
            _ => None,
        })
        .filter(|text| frame.contains_rect(text.rect.shrink(0.5)))
        .collect();
    (frame, texts)
}

/// Checks the margins of the dialog drawn by `draw` and the space above the
/// button row that holds `button` (the label of one of its buttons).
fn assert_dialog_spacing(
    name: &str,
    app: &mut IdeApp,
    button: &str,
    draw: fn(&mut IdeApp, &egui::Context),
) {
    let theme = UiTheme::dark();
    let mut harness = Harness::new(name, Vec2::new(1000.0, 700.0), &theme);
    let shapes = harness.settled_shapes(|ui| draw(app, &ui.ctx().clone()));
    let (frame, texts) = measure(&shapes, theme.panel_bg);
    assert!(!texts.is_empty(), "{name}: no text inside the dialog");
    let left = texts
        .iter()
        .map(|t| t.rect.left())
        .fold(f32::INFINITY, f32::min);
    let right = texts
        .iter()
        .map(|t| t.rect.right())
        .fold(f32::NEG_INFINITY, f32::max);
    let top = texts
        .iter()
        .map(|t| t.rect.top())
        .fold(f32::INFINITY, f32::min);
    let bottom = texts
        .iter()
        .map(|t| t.rect.bottom())
        .fold(f32::NEG_INFINITY, f32::max);
    let inset = |what: &str, got: f32, want: f32| {
        assert!(
            got + SLACK >= want,
            "{name}: {what} is {got:.1} pt, want at least {want} pt"
        );
    };
    inset("left margin", left - frame.left(), spacing::DIALOG_MARGIN_X);
    inset(
        "right margin",
        frame.right() - right,
        spacing::DIALOG_MARGIN_X,
    );
    // The first line is the title: in a title bar or drawn in the body.
    inset("top margin", top - frame.top(), spacing::TITLE_MARGIN_Y);
    // The button label sits inside the button's padding.
    inset(
        "bottom margin",
        frame.bottom() - bottom,
        spacing::DIALOG_MARGIN_Y + spacing::BUTTON_PADDING.y,
    );
    let label = texts
        .iter()
        .find(|t| t.text == button)
        .unwrap_or_else(|| panic!("{name}: no {button:?} button"));
    let above = texts
        .iter()
        .filter(|t| t.rect.bottom() <= label.rect.top() - spacing::BUTTON_PADDING.y)
        .map(|t| t.rect.bottom())
        .fold(f32::NEG_INFINITY, f32::max);
    inset(
        "space above the button row",
        label.rect.top() - spacing::BUTTON_PADDING.y - above,
        spacing::BUTTON_ROW_GAP,
    );
    // Neighbouring buttons in the row keep the standard gap.
    let row: Vec<&Text> = texts
        .iter()
        .filter(|t| (t.rect.center().y - label.rect.center().y).abs() < 2.0)
        .collect();
    let mut lefts: Vec<(f32, f32)> = row
        .iter()
        .map(|t| (t.rect.left(), t.rect.right()))
        .collect();
    lefts.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in lefts.windows(2) {
        inset(
            "gap between buttons",
            pair[1].0 - pair[0].1 - 2.0 * spacing::BUTTON_PADDING.x,
            spacing::BUTTON_GAP,
        );
    }
}

fn app() -> IdeApp {
    let mut app = IdeApp::new(Settings::default(), None);
    app.theme = UiTheme::dark();
    app
}

#[test]
fn exit_question_with_running_processes_keeps_the_dialog_margins() {
    let mut app = app();
    app.layout.exit_prompt = Some(layout::ExitPrompt {
        processes: vec!["Terminal session".into()],
        process_count: 1,
        dont_ask: false,
        cancel_id: None,
    });
    assert_dialog_spacing("exit_processes", &mut app, "Cancel", |app, ctx| {
        if app.layout.exit_prompt.is_some() {
            app.draw_exit_prompt(ctx);
        }
    });
}

#[test]
fn plain_exit_question_keeps_the_dialog_margins() {
    let mut app = app();
    app.layout.exit_prompt = Some(layout::ExitPrompt {
        processes: Vec::new(),
        process_count: 0,
        dont_ask: false,
        cancel_id: None,
    });
    assert_dialog_spacing("exit_plain", &mut app, "Cancel", |app, ctx| {
        if app.layout.exit_prompt.is_some() {
            app.draw_exit_prompt(ctx);
        }
    });
}

#[test]
fn unsaved_changes_question_keeps_the_dialog_margins() {
    let mut app = app();
    app.push_tab(EditorState::from_text("x = 1\n", Language::Python));
    app.dialog = Dialog::ConfirmClose {
        tab: 0,
        then_exit: false,
    };
    assert_dialog_spacing("unsaved_changes", &mut app, "Cancel", |app, ctx| {
        app.dialogs(ctx)
    });
}

#[test]
fn go_to_line_dialog_keeps_the_dialog_margins() {
    let mut app = app();
    app.push_tab(EditorState::from_text("x = 1\n", Language::Python));
    app.dialog = Dialog::GoToLine(String::new());
    assert_dialog_spacing("go_to_line", &mut app, "Cancel", |app, ctx| {
        app.dialogs(ctx)
    });
}

#[test]
fn trust_question_keeps_the_dialog_margins() {
    let mut app = app();
    app.dialog = Dialog::TrustProject(PathBuf::from("/projects/demo"));
    assert_dialog_spacing("trust_project", &mut app, "Trust Project", |app, ctx| {
        app.dialogs(ctx)
    });
}
