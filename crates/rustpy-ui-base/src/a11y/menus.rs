//! The main menu bar for screen readers and the keyboard.
//!
//! egui draws a menu bar as a row of buttons and each open menu as a popup
//! area holding more buttons, so a screen reader hears "File button" and an
//! unnamed container of buttons whose names include the shortcut text. After
//! the bar is drawn, [`MenuBar`] walks its AccessKit nodes and gives them the
//! standard roles: a menu bar of menu items that open (`has_popup`, expanded or
//! collapsed) a menu named after its title, holding menu items, check and
//! radio menu items and separators, with submenus marked the same way.
//!
//! It also gives the menus the usual keyboard model, which egui's spatial
//! arrow-key focus does not provide: on a menu title, Down, Enter or Space
//! move into the menu's first item (Up into its last) and Left / Right go to
//! the neighbouring menu; in a menu, Up / Down (Home / End) move between the
//! items, Right opens a submenu or goes to the next menu, Left closes a
//! submenu or goes to the previous menu, and Escape closes the menu and puts
//! the focus back on its title; Escape on a closed title returns to the
//! widget that had the focus before the menu bar. Pointer use is unchanged.

use egui::accesskit::{Action, HasPopup, Node, NodeId, Orientation, Role};
use egui::{Context, Id, Key, Modifiers};

/// What the last pass's walk found, for the keyboard handling of the next one.
#[derive(Clone, Default)]
struct Nav {
    /// The menu titles, left to right.
    titles: Vec<Title>,
    /// The menus that are open, outermost first.
    menus: Vec<Menu>,
    /// The title to focus when Escape closes the open menu that has the focus.
    escape_to: Option<Id>,
    /// The menu title that had the focus, with its menu closed.
    on_closed_title: bool,
    /// The last widget outside the menus that had the focus: Escape on a
    /// closed menu title goes back to it.
    outside: Option<Id>,
    /// A menu (popup id) whose first (or, with `true`, last) enabled item
    /// takes the focus as soon as it is shown and usable.
    pending: Option<(Id, bool)>,
}

#[derive(Clone, Copy)]
struct Title {
    id: Id,
    enabled: bool,
}

#[derive(Clone)]
struct Menu {
    popup: Id,
    /// The menu title this menu (or its parent menu) belongs to.
    title: Id,
    /// For a submenu: the menu holding it and the item that opens it.
    parent: Option<(Id, Id)>,
    items: Vec<Item>,
}

#[derive(Clone, Copy)]
struct Item {
    id: Id,
    enabled: bool,
    /// The popup id of the submenu this item opens.
    submenu: Option<Id>,
}

fn nav_id() -> Id {
    Id::new("rustpy-menu-bar-accessibility")
}

fn load(ctx: &Context) -> Nav {
    ctx.data(|data| data.get_temp::<Nav>(nav_id()))
        .unwrap_or_default()
}

fn store(ctx: &Context, nav: Nav) {
    ctx.data_mut(|data| data.insert_temp(nav_id(), nav));
}

/// The popup a menu title opens: `egui::Popup::default_response_id` of the
/// title's response (see `egui::menu::MenuButton`).
fn title_popup(title: Id) -> Id {
    title.with("popup")
}

/// The AccessKit node of a popup: its area's interaction widget.
fn popup_node(popup: Id) -> Id {
    popup.with("move")
}

/// [`egui::MenuBar`] with menu roles and keyboard navigation for its menus;
/// use it for the application's main menu bar.
#[derive(Default)]
pub struct MenuBar;

impl MenuBar {
    pub fn new() -> Self {
        Self
    }

    /// Shows the menu bar, like [`egui::MenuBar::ui`].
    pub fn ui<R>(
        self,
        ui: &mut egui::Ui,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R> {
        let ctx = ui.ctx().clone();
        let mut nav = load(&ctx);
        keyboard(&ctx, &mut nav);
        store(&ctx, nav);
        let response = egui::MenuBar::new().ui(ui, add_contents);
        let mut nav = load(&ctx);
        describe(&ctx, response.response.id, &mut nav);
        store(&ctx, nav);
        response
    }
}

/// Names a menu item drawn with a shortcut: the name is `label` alone and the
/// shortcut is the item's keyboard shortcut, not part of its name.
pub fn menu_item(response: &egui::Response, label: &str, shortcut: &str) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_role(Role::MenuItem);
        node.set_label(label.trim());
        if shortcut.trim().is_empty() {
            node.clear_keyboard_shortcut();
        } else {
            node.set_keyboard_shortcut(shortcut.trim());
        }
    });
}

/// `ui.separator()`; in a menu, a separator for screen readers too.
pub fn menu_separator(ui: &mut egui::Ui) -> egui::Response {
    let response = ui.separator();
    if egui::menu::is_in_menu(ui) {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(Role::Splitter);
            node.set_orientation(Orientation::Horizontal);
        });
    }
    response
}

fn pressed(ctx: &Context, key: Key) -> bool {
    ctx.input(|input| {
        input.events.iter().any(|event| {
            matches!(event, egui::Event::Key { key: k, pressed: true, modifiers, .. }
                if *k == key && modifiers.is_none())
        })
    })
}

/// Takes `key` from the input and keeps egui from also moving the focus with it.
fn take(ctx: &Context, key: Key) -> bool {
    if !pressed(ctx, key) {
        return false;
    }
    ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    true
}

fn focus(ctx: &Context, id: Id) {
    ctx.memory_mut(|memory| memory.request_focus(id));
}

/// The enabled title next to `from` (`step` 1 or -1), wrapping around.
fn neighbour(titles: &[Title], from: usize, step: isize) -> Option<Title> {
    let n = titles.len() as isize;
    (1..n)
        .map(|k| titles[(from as isize + step * k).rem_euclid(n) as usize])
        .find(|t| t.enabled)
}

/// Moves to title `to`; with `open`, opens its menu (and with `into`, focuses
/// the menu's first item once it is shown).
fn switch_to(ctx: &Context, nav: &mut Nav, to: Title, open: bool, into: bool) {
    focus(ctx, to.id);
    if open {
        egui::Popup::open_id(ctx, title_popup(to.id));
    }
    nav.pending = (open && into).then_some((title_popup(to.id), false));
}

fn keyboard(ctx: &Context, nav: &mut Nav) {
    if pressed(ctx, Key::Escape) {
        // egui has already dropped the focus; open popups close themselves.
        if let Some(title) = nav.escape_to {
            focus(ctx, title);
        } else if let (true, Some(outside)) = (nav.on_closed_title, nav.outside) {
            focus(ctx, outside);
        }
        nav.pending = None;
        return;
    }
    let Some(focused) = ctx.memory(|memory| memory.focused()) else {
        return;
    };
    if let Some(at) = nav.titles.iter().position(|t| t.id == focused) {
        let popup = title_popup(focused);
        let open = egui::Popup::is_id_open(ctx, popup);
        if take(ctx, Key::ArrowDown) || take(ctx, Key::Enter) || take(ctx, Key::Space) {
            egui::Popup::open_id(ctx, popup);
            nav.pending = Some((popup, false));
        } else if take(ctx, Key::ArrowUp) {
            egui::Popup::open_id(ctx, popup);
            nav.pending = Some((popup, true));
        } else if take(ctx, Key::ArrowRight) {
            if let Some(to) = neighbour(&nav.titles, at, 1) {
                switch_to(ctx, nav, to, open, false);
            }
        } else if take(ctx, Key::ArrowLeft) {
            if let Some(to) = neighbour(&nav.titles, at, -1) {
                switch_to(ctx, nav, to, open, false);
            }
        }
        return;
    }
    let Some(menu) = nav
        .menus
        .iter()
        .find(|m| m.items.iter().any(|i| i.id == focused))
        .cloned()
    else {
        return;
    };
    let usable: Vec<Item> = menu.items.iter().copied().filter(|i| i.enabled).collect();
    let Some(at) = usable.iter().position(|i| i.id == focused) else {
        return;
    };
    let item = usable[at];
    let title_at = nav.titles.iter().position(|t| t.id == menu.title);
    if take(ctx, Key::ArrowDown) {
        focus(ctx, usable[(at + 1) % usable.len()].id);
    } else if take(ctx, Key::ArrowUp) {
        focus(ctx, usable[(at + usable.len() - 1) % usable.len()].id);
    } else if take(ctx, Key::Home) {
        focus(ctx, usable[0].id);
    } else if take(ctx, Key::End) {
        focus(ctx, usable[usable.len() - 1].id);
    } else if let (Some(submenu), true) = (item.submenu, pressed(ctx, Key::ArrowRight)) {
        take(ctx, Key::ArrowRight);
        // A submenu opens when its menu's state names it; mark it shown first,
        // or egui forgets an item it has not seen open.
        egui::menu::MenuState::mark_shown(ctx, submenu);
        egui::menu::MenuState::from_id(ctx, menu.popup, |state| state.open_item = Some(submenu));
        nav.pending = Some((submenu, false));
    } else if let (Some(submenu), true) = (
        item.submenu,
        pressed(ctx, Key::Enter) || pressed(ctx, Key::Space),
    ) {
        // egui toggles the submenu itself; follow it into an opened one.
        let open = egui::menu::MenuState::from_id(ctx, menu.popup, |state| {
            state.open_item == Some(submenu)
        });
        if !open {
            nav.pending = Some((submenu, false));
        }
    } else if let (Some((parent, opener)), true) = (menu.parent, pressed(ctx, Key::ArrowLeft)) {
        take(ctx, Key::ArrowLeft);
        egui::menu::MenuState::from_id(ctx, parent, |state| state.open_item = None);
        focus(ctx, opener);
    } else if let Some(at) = title_at {
        let step = if take(ctx, Key::ArrowRight) {
            1
        } else if take(ctx, Key::ArrowLeft) {
            -1
        } else {
            return;
        };
        if let Some(to) = neighbour(&nav.titles, at, step) {
            switch_to(ctx, nav, to, true, true);
        }
    }
}

/// The parts of a node the walk needs.
struct Seen {
    role: Role,
    label: String,
    children: Vec<NodeId>,
    enabled: bool,
    focusable: bool,
    toggled: bool,
}

fn seen(node: &Node) -> Seen {
    Seen {
        role: node.role(),
        label: node.label().unwrap_or_default().to_owned(),
        children: node.children().to_vec(),
        enabled: !node.is_disabled(),
        focusable: node.supports_action(Action::Focus),
        toggled: node.toggled().is_some(),
    }
}

fn read(ctx: &Context, id: Id) -> Option<Seen> {
    ctx.accesskit_node_builder(id, |node| seen(node))
}

fn egui_id(node: NodeId) -> Option<Id> {
    // SAFETY: not a memory-safety contract; every AccessKit node egui builds
    // is keyed by an egui `Id` (`Id::accesskit_id` is its value), so the value
    // is the high-entropy, non-zero hash of an existing `Id`.
    (node.0 != 0).then(|| unsafe { Id::from_high_entropy_bits(node.0) })
}

/// Whether the popup's area was shown this pass (its node hangs off the root);
/// asking for a node that does not exist would create an empty one.
fn shown(ctx: &Context, popup: Id) -> bool {
    let node = popup_node(popup).accesskit_id();
    ctx.accesskit_node_builder(egui::accesskit_root_id(), |root| {
        root.children().contains(&node)
    })
    .unwrap_or(false)
}

/// A title or item label as spoken: without trailing spaces (an empty shortcut
/// column) and without egui's submenu arrow.
fn spoken(label: &str) -> (String, bool) {
    let label = label.trim_end();
    match label.strip_suffix(egui::menu::SubMenuButton::RIGHT_ARROW) {
        Some(rest) => (rest.trim_end().to_owned(), true),
        None => (label.to_owned(), false),
    }
}

/// The ids, in order, of the nodes below `id` that are not plain containers.
fn widgets(ctx: &Context, id: Id, out: &mut Vec<(Id, Seen)>) {
    let Some(node) = read(ctx, id) else { return };
    for child in node.children {
        let Some(child) = egui_id(child) else {
            continue;
        };
        let Some(seen) = read(ctx, child) else {
            continue;
        };
        if matches!(
            seen.role,
            Role::Button
                | Role::MenuItem
                | Role::CheckBox
                | Role::RadioButton
                | Role::MenuItemCheckBox
                | Role::MenuItemRadio
                | Role::Splitter
                | Role::Label
                | Role::TextInput
        ) {
            out.push((child, seen));
        } else {
            widgets(ctx, child, out);
        }
    }
}

fn describe(ctx: &Context, bar: Id, nav: &mut Nav) {
    if read(ctx, bar).is_none() {
        // AccessKit is off.
        return;
    }
    ctx.accesskit_node_builder(bar, |node| node.set_role(Role::MenuBar));
    let mut found = Vec::new();
    widgets(ctx, bar, &mut found);
    nav.titles.clear();
    nav.menus.clear();
    for (id, seen) in found {
        if seen.role != Role::Button && seen.role != Role::MenuItem {
            continue;
        }
        let popup = title_popup(id);
        let open = egui::Popup::is_id_open(ctx, popup) && shown(ctx, popup);
        let (label, _) = spoken(&seen.label);
        ctx.accesskit_node_builder(id, |node| {
            node.set_role(Role::MenuItem);
            node.set_label(label.clone());
            node.set_has_popup(HasPopup::Menu);
            node.set_expanded(open);
            if open {
                node.set_controls(vec![popup_node(popup).accesskit_id()]);
            } else {
                node.clear_controls();
            }
        });
        nav.titles.push(Title {
            id,
            enabled: seen.enabled,
        });
        if open {
            describe_menu(ctx, popup, &label, id, None, nav);
        }
    }
    if let Some((popup, _)) = nav.pending {
        if !nav.menus.iter().any(|m| m.popup == popup) && !shown(ctx, popup) {
            nav.pending = None;
        }
    }
    let focused = ctx.memory(|memory| memory.focused());
    let in_menus = |id: Id| {
        nav.titles.iter().any(|t| t.id == id)
            || nav.menus.iter().any(|m| m.items.iter().any(|i| i.id == id))
    };
    if let Some(id) = focused.filter(|id| !in_menus(*id)) {
        nav.outside = Some(id);
    }
    nav.on_closed_title = focused.is_some_and(|id| {
        nav.titles.iter().any(|t| t.id == id) && !nav.menus.iter().any(|m| m.title == id)
    });
    nav.escape_to = focused.and_then(|focused| {
        nav.menus
            .iter()
            .find(|m| m.items.iter().any(|i| i.id == focused))
            .map(|m| m.title)
            .or_else(|| {
                nav.menus
                    .iter()
                    .any(|m| m.title == focused)
                    .then_some(focused)
            })
    });
}

fn describe_menu(
    ctx: &Context,
    popup: Id,
    title: &str,
    root: Id,
    parent: Option<(Id, Id)>,
    nav: &mut Nav,
) {
    let area = popup_node(popup);
    ctx.accesskit_node_builder(area, |node| {
        node.set_role(Role::Menu);
        node.set_label(title);
    });
    let mut found = Vec::new();
    widgets(ctx, area, &mut found);
    let mut items = Vec::new();
    let mut submenus = Vec::new();
    for (id, seen) in found {
        let role = match seen.role {
            Role::Button if seen.toggled => Role::MenuItemRadio,
            Role::Button | Role::MenuItem => Role::MenuItem,
            Role::CheckBox | Role::MenuItemCheckBox => Role::MenuItemCheckBox,
            Role::RadioButton | Role::MenuItemRadio => Role::MenuItemRadio,
            _ => continue,
        };
        let (label, arrow) = spoken(&seen.label);
        let submenu = arrow.then(|| egui::menu::SubMenu::id_from_widget_id(id));
        let open = submenu.is_some_and(|submenu| {
            egui::menu::MenuState::from_id(ctx, popup, |state| state.open_item == Some(submenu))
                && shown(ctx, submenu)
        });
        ctx.accesskit_node_builder(id, |node| {
            node.set_role(role);
            node.set_label(label.clone());
            if let Some(submenu) = submenu {
                node.set_has_popup(HasPopup::Menu);
                node.set_expanded(open);
                if open {
                    node.set_controls(vec![popup_node(submenu).accesskit_id()]);
                }
            }
        });
        if seen.focusable {
            items.push(Item {
                id,
                enabled: seen.enabled,
                submenu,
            });
        }
        if let (Some(submenu), true) = (submenu, open) {
            submenus.push((submenu, label, id));
        }
    }
    if let Some((pending, last)) = nav.pending {
        if pending == popup {
            let mut usable = items.iter().filter(|i| i.enabled);
            let target = if last {
                usable.next_back()
            } else {
                usable.next()
            };
            // Nothing is usable while egui sizes a popup it has just opened;
            // the focus moves in on the next pass.
            if let Some(target) = target {
                focus(ctx, target.id);
                nav.pending = None;
            }
        }
    }
    nav.menus.push(Menu {
        popup,
        title: root,
        parent,
        items,
    });
    for (submenu, label, opener) in submenus {
        describe_menu(ctx, submenu, &label, root, Some((popup, opener)), nav);
    }
}
