//! Spacing tokens: the one place that decides how much room dialogs, popups
//! and their button rows give their content.
//!
//! The values are in points at the default UI font size; [`scale`] grows
//! them with the font size chosen in Settings › Appearance (UI zoom already
//! scales points). [`apply`] installs the ones egui has a style knob for;
//! the helpers below cover the rest (a modal question's frame and title, the
//! space above a button row and the gap between its buttons).
//!
//! Dense areas (menus, lists, the editor, tool window rows) keep the compact
//! item spacing; only the frames of dialogs grow.

use egui::{Frame, Margin, Style, TextStyle, Ui, Vec2};

/// Gap between widgets in the same row (x) and between rows (y). Compact on
/// purpose: lists, trees and forms are dense.
pub const ITEM_SPACING: Vec2 = Vec2::new(6.0, 4.0);
/// Padding inside buttons (text to button edge).
pub const BUTTON_PADDING: Vec2 = Vec2::new(8.0, 3.0);
/// Inner margin of menus, context menus, completion lists, popups and
/// tooltips. Their rows carry their own padding, so the frame stays tight.
pub const POPUP_MARGIN: f32 = 6.0;
/// Inner margin of a dialog's content, left and right.
pub const DIALOG_MARGIN_X: f32 = 14.0;
/// Inner margin of a dialog's content, top and bottom (below the title bar
/// and below the button row).
pub const DIALOG_MARGIN_Y: f32 = 12.0;
/// Space above and below a dialog title in its title bar.
pub const TITLE_MARGIN_Y: f32 = 8.0;
/// Space between a title drawn inside a dialog (a modal question) and the
/// first line of its message.
pub const TITLE_GAP: f32 = 8.0;
/// Space between two paragraphs of a dialog's message.
pub const PARAGRAPH_GAP: f32 = 8.0;
/// Space between a dialog's content and its button row.
pub const BUTTON_ROW_GAP: f32 = 12.0;
/// Gap between the buttons of a button row.
pub const BUTTON_GAP: f32 = 8.0;

/// Body font size at the default UI font size.
const DEFAULT_BODY_SIZE: f32 = 12.5;

/// How much the dialog tokens grow with the UI font size of `style`
/// (1 at the default size).
pub fn scale(style: &Style) -> f32 {
    let body = style
        .text_styles
        .get(&TextStyle::Body)
        .map_or(DEFAULT_BODY_SIZE, |font| font.size);
    (body / DEFAULT_BODY_SIZE).clamp(0.75, 1.6)
}

/// `points` scaled for `style`, rounded to whole points so edges stay crisp.
pub fn scaled(style: &Style, points: f32) -> f32 {
    (points * scale(style)).round()
}

fn margin(x: f32, y: f32) -> Margin {
    Margin::symmetric(x.round() as i8, y.round() as i8)
}

/// Installs the tokens egui has a style setting for: item spacing, button
/// padding, the menu/popup margin and the dialog (window) margin.
pub fn apply(style: &mut Style) {
    style.spacing.item_spacing = ITEM_SPACING;
    style.spacing.button_padding = BUTTON_PADDING;
    style.spacing.menu_margin = Margin::same(POPUP_MARGIN as i8);
    style.spacing.window_margin = dialog_margin(style);
}

/// The inner margin of a dialog's content.
pub fn dialog_margin(style: &Style) -> Margin {
    margin(
        scaled(style, DIALOG_MARGIN_X),
        scaled(style, DIALOG_MARGIN_Y),
    )
}

/// The frame of a dialog: the window frame with the dialog margin. Used for
/// modal questions (`egui::Modal` defaults to the tighter popup frame).
pub fn dialog_frame(style: &Style) -> Frame {
    Frame::window(style).inner_margin(dialog_margin(style))
}

/// The frame of a dialog's title bar: the window frame with the title margin,
/// so the title lines up with the content below it.
pub fn title_frame(style: &Style) -> Frame {
    Frame::window(style).inner_margin(margin(
        scaled(style, DIALOG_MARGIN_X),
        scaled(style, TITLE_MARGIN_Y),
    ))
}

/// A modal question titled `title`, with the dialog frame (instead of the
/// popup frame). [`ModalDialog::show`] draws the title and exposes the question
/// to screen readers as a modal dialog.
pub fn modal(ctx: &egui::Context, id: egui::Id, title: impl Into<String>) -> ModalDialog {
    ModalDialog {
        modal: egui::Modal::new(id).frame(dialog_frame(&ctx.global_style())),
        title: title.into(),
        message: None,
    }
}

/// A modal question being built (see [`modal`]).
#[must_use = "show the modal question with `show`"]
pub struct ModalDialog {
    modal: egui::Modal,
    title: String,
    message: Option<String>,
}

impl ModalDialog {
    /// The question's message as one sentence for screen readers (its
    /// accessible description), read with the title when the dialog takes the
    /// keyboard focus: the labels drawn in it are not, as egui's labels never
    /// get the focus.
    pub fn message(mut self, message: impl Into<String>) -> Self {
        let message = message.into();
        self.message = (!message.trim().is_empty()).then_some(message);
        self
    }

    /// Shows the question: its title (see [`dialog_title`]), then `content`.
    /// Its node is a modal dialog named by the title and described by the
    /// message, holding the content, so a screen reader announces
    /// "Exit RustPy dialog, A process is still running: … Terminate and exit?"
    /// before the focused button instead of only the button.
    pub fn show<T>(
        self,
        ctx: &egui::Context,
        content: impl FnOnce(&mut Ui) -> T,
    ) -> egui::ModalResponse<T> {
        let Self {
            modal,
            title,
            message,
        } = self;
        modal.show(ctx, |ui| {
            crate::a11y::modal_dialog(ui.ctx(), ui.unique_id(), &title, message.as_deref());
            dialog_title(ui, title.as_str());
            content(ui)
        })
    }
}

/// Adds vertical space so the visible gap to the previous widget is `points`
/// (scaled), whatever the item spacing adds on its own.
fn gap(ui: &mut Ui, points: f32) {
    let extra = scaled(ui.style(), points) - ui.spacing().item_spacing.y;
    if extra > 0.0 {
        ui.add_space(extra);
    }
}

/// The title of a dialog drawn inside its body (modal questions), followed by
/// the standard space before the message.
pub fn dialog_title(ui: &mut Ui, title: impl Into<egui::RichText>) -> egui::Response {
    let response = ui.heading(title);
    gap(ui, TITLE_GAP);
    response
}

/// The standard space between two paragraphs of a dialog's message.
pub fn paragraph_gap(ui: &mut Ui) {
    gap(ui, PARAGRAPH_GAP);
}

/// A dialog's button row: the standard space above it and the standard gap
/// between its buttons, laid out left to right.
pub fn dialog_buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    gap(ui, BUTTON_ROW_GAP);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = scaled(ui.style(), BUTTON_GAP);
        add(ui)
    })
}

/// [`dialog_buttons`] aligned to the right edge of the dialog (buttons are
/// added right to left: the first one ends up rightmost).
pub fn dialog_buttons_right<R>(
    ui: &mut Ui,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    gap(ui, BUTTON_ROW_GAP);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = scaled(ui.style(), BUTTON_GAP);
        add(ui)
    })
}

/// The frame of a dialog's button bar docked at its bottom edge below a
/// separator line (Settings): the standard space between the line and the
/// buttons; the dialog margin is below them.
pub fn button_bar_frame(style: &Style) -> Frame {
    let top = scaled(style, BUTTON_ROW_GAP - ITEM_SPACING.y).round() as i8;
    Frame::new().inner_margin(Margin {
        left: 0,
        right: 0,
        top,
        bottom: 0,
    })
}

/// One item of a bulleted list in a dialog's message, indented like nested
/// content (without the guide line `Ui::indent` draws).
pub fn bullet(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().indent - ui.spacing().item_spacing.x);
        ui.label("•");
        ui.label(text)
    })
    .inner
}
