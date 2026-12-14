//! The main menu bar as screen readers see it (AccessKit roles, names, states)
//! and its keyboard model, through the whole application frame.
use super::*;
use egui::accesskit::{HasPopup, Node, NodeId, Role, TreeUpdate};

const SIZE: Vec2 = Vec2::new(1000.0, 700.0);

struct Fixture {
    _root: tempfile::TempDir,
    app: IdeApp,
    ctx: egui::Context,
    time: f64,
    /// Every node seen so far, latest version, and the focus of the last pass.
    nodes: std::collections::HashMap<NodeId, Node>,
    focus: NodeId,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.py");
        std::fs::write(&path, "def greet():\n    return 1\n").unwrap();
        let mut settings = Settings {
            reopen_last_project: false,
            ..Settings::default()
        };
        settings.completion.show_as_you_type = false;
        settings.menus.appearance.menu_mnemonics = true;
        settings.trust_project(root.path());
        let mut app = IdeApp::new(settings, Some(root.path().into()));
        app.open_file(&path);
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        ctx.enable_accesskit();
        let mut fixture = Self {
            _root: root,
            app,
            ctx,
            time: 0.0,
            nodes: Default::default(),
            focus: NodeId(0),
        };
        fixture.settle();
        fixture
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let mut native = eframe::Frame::_new_kittest();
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
        self.time += 0.1;
        let update: TreeUpdate = output
            .platform_output
            .accesskit_update
            .clone()
            .expect("AccessKit is enabled");
        output.drop_without_applying_deltas();
        // egui sends the whole tree each pass.
        self.nodes = update.nodes.into_iter().collect();
        self.focus = update.focus;
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.frame(vec![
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
        ]);
        self.settle();
    }

    fn all(&self, role: Role, label: &str) -> Vec<(&NodeId, &Node)> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label() == Some(label))
            .collect()
    }

    fn one(&self, role: Role, label: &str) -> (&NodeId, &Node) {
        let found = self.all(role, label);
        assert_eq!(
            found.len(),
            1,
            "one {role:?} named {label:?}; named like it: {:?}",
            self.named_like(label)
        );
        found[0]
    }

    fn named_like(&self, label: &str) -> Vec<(Role, String)> {
        self.nodes
            .values()
            .filter_map(|node| {
                let name = node.label()?;
                name.starts_with(label)
                    .then(|| (node.role(), name.to_owned()))
            })
            .collect()
    }

    /// The nodes below `id`, depth first.
    fn descendants(&self, id: &NodeId) -> Vec<(NodeId, &Node)> {
        let mut out = Vec::new();
        for child in self.nodes[id].children() {
            if let Some(node) = self.nodes.get(child) {
                out.push((*child, node));
                out.extend(self.descendants(child));
            }
        }
        out
    }

    fn focused(&self) -> (Role, String) {
        let node = &self.nodes[&self.focus];
        (node.role(), node.label().unwrap_or_default().to_owned())
    }

    fn file_menu_open(&self) -> bool {
        egui::Popup::is_any_open(&self.ctx) && !self.all(Role::Menu, "File").is_empty()
    }
}

#[test]
fn menu_titles_are_menu_items_of_a_menu_bar() {
    let fixture = Fixture::new();
    let (bar, _) = fixture
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::MenuBar)
        .expect("a menu bar");
    let titles: Vec<_> = fixture
        .descendants(bar)
        .into_iter()
        .filter(|(_, node)| node.role() != Role::GenericContainer)
        .map(|(_, node)| (node.role(), node.label().unwrap_or_default().to_owned()))
        .collect();
    for title in ["File", "Edit", "View", "Help"] {
        assert!(
            titles.contains(&(Role::MenuItem, title.to_owned())),
            "{title} is a menu item of the menu bar: {titles:?}"
        );
    }
    assert!(fixture.all(Role::Button, "File").is_empty());
    let (_, file) = fixture.one(Role::MenuItem, "File");
    assert_eq!(file.has_popup(), Some(HasPopup::Menu));
    assert_eq!(
        file.is_expanded(),
        Some(false),
        "a closed menu is collapsed"
    );
}

#[test]
fn open_file_menu_is_a_named_menu_of_menu_items_without_shortcut_text() {
    let mut fixture = Fixture::new();
    fixture.press(egui::Key::F, egui::Modifiers::ALT);
    let (_, file) = fixture.one(Role::MenuItem, "File");
    assert_eq!(
        file.is_expanded(),
        Some(true),
        "the open menu's title is expanded"
    );
    let (menu, _) = fixture.one(Role::Menu, "File");
    let menu = *menu;
    let items: Vec<_> = fixture.descendants(&menu);
    let named = |role: Role, label: &str| {
        items
            .iter()
            .find(|(_, node)| node.role() == role && node.label() == Some(label))
            .map(|(_, node)| *node)
            .unwrap_or_else(|| {
                panic!(
                    "{role:?} {label:?} in the File menu: {:?}",
                    items
                        .iter()
                        .map(|(_, n)| (n.role(), n.label().unwrap_or_default()))
                        .collect::<Vec<_>>()
                )
            })
    };
    named(Role::MenuItem, "Open File…");
    // The name is the label alone; the shortcut is the keyboard shortcut.
    let settings = named(Role::MenuItem, "Settings…");
    assert_eq!(settings.keyboard_shortcut(), Some("Ctrl+Alt+S"));
    let exit = named(Role::MenuItem, "Exit");
    assert_eq!(exit.keyboard_shortcut(), None);
    assert!(
        items.iter().all(|(_, node)| {
            node.role() != Role::Button
                && node
                    .label()
                    .is_none_or(|label| label == label.trim() && !label.contains("Ctrl+"))
        }),
        "no buttons and no shortcut text or padding in names"
    );
    let power = named(Role::MenuItemCheckBox, "Power Save Mode");
    assert!(power.toggled().is_some(), "a check menu item has a state");
    let recent = named(Role::MenuItem, "Recent Projects");
    assert_eq!(recent.has_popup(), Some(HasPopup::Menu));
    assert_eq!(recent.is_expanded(), Some(false));
    assert!(
        items.iter().any(|(_, node)| node.role() == Role::Splitter),
        "separators are separators"
    );
}

#[test]
fn alt_f_then_down_moves_into_the_open_file_menu_and_escape_returns_to_its_title() {
    let mut fixture = Fixture::new();
    fixture.press(egui::Key::F, egui::Modifiers::ALT);
    assert_eq!(fixture.focused(), (Role::MenuItem, "File".into()));
    assert!(fixture.file_menu_open());

    fixture.press(egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Open File…".into()));
    assert!(fixture.file_menu_open(), "the menu stays open");

    fixture.press(egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(
        fixture.focused(),
        (Role::MenuItem, "Open Project Folder…".into())
    );
    fixture.press(egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Open File…".into()));
    // Up from the first item wraps to the last one.
    fixture.press(egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Exit".into()));

    fixture.press(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        !egui::Popup::is_any_open(&fixture.ctx),
        "Escape closes the menu"
    );
    assert_eq!(fixture.focused(), (Role::MenuItem, "File".into()));
    let (_, file) = fixture.one(Role::MenuItem, "File");
    assert_eq!(file.is_expanded(), Some(false));
    // A second Escape leaves the menu bar for the editor.
    fixture.press(egui::Key::Escape, egui::Modifiers::NONE);
    let (_, name) = fixture.focused();
    assert!(name.starts_with("Source editor"), "{:?}", fixture.focused());
}

#[test]
fn left_and_right_switch_menus_and_enter_opens_into_the_first_item() {
    let mut fixture = Fixture::new();
    fixture.press(egui::Key::F, egui::Modifiers::ALT);
    fixture.press(egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Open File…".into()));

    // From an item, Right opens the next menu at its first item.
    fixture.press(egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(fixture.one(Role::Menu, "Edit").1.role(), Role::Menu);
    assert!(fixture.all(Role::Menu, "File").is_empty(), "File closed");
    let (role, first) = fixture.focused();
    assert_eq!(role, Role::MenuItem);
    assert_ne!(first, "Edit", "the focus is in the Edit menu");

    // Left goes back to File; Escape returns to its title.
    fixture.press(egui::Key::ArrowLeft, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Open File…".into()));
    fixture.press(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "File".into()));

    // On a closed title, Right moves to the next title; Enter opens it and
    // puts the focus on its first item.
    fixture.press(egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(fixture.focused(), (Role::MenuItem, "Edit".into()));
    assert!(!egui::Popup::is_any_open(&fixture.ctx));
    fixture.press(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!fixture.all(Role::Menu, "Edit").is_empty());
    assert_eq!(fixture.focused().1, first);
}

#[test]
fn right_opens_a_submenu_at_its_first_item_and_left_closes_it() {
    let mut fixture = Fixture::new();
    fixture.press(egui::Key::F, egui::Modifiers::ALT);
    fixture.press(egui::Key::ArrowDown, egui::Modifiers::NONE);
    let mut guard = 0;
    while fixture.focused().1 != "Manage IDE Settings" {
        fixture.press(egui::Key::ArrowDown, egui::Modifiers::NONE);
        guard += 1;
        assert!(guard < 40, "Down reaches the Manage IDE Settings submenu");
    }
    fixture.press(egui::Key::ArrowRight, egui::Modifiers::NONE);
    let (_, opener) = fixture.one(Role::MenuItem, "Manage IDE Settings");
    assert_eq!(opener.is_expanded(), Some(true));
    let (submenu, _) = fixture.one(Role::Menu, "Manage IDE Settings");
    let submenu = *submenu;
    let focus = fixture.focus;
    assert!(
        fixture
            .descendants(&submenu)
            .iter()
            .any(|(id, _)| *id == focus),
        "the focus is in the submenu: {:?}",
        fixture.focused()
    );
    fixture.press(egui::Key::ArrowLeft, egui::Modifiers::NONE);
    assert_eq!(
        fixture.focused(),
        (Role::MenuItem, "Manage IDE Settings".into())
    );
    assert!(fixture.all(Role::Menu, "Manage IDE Settings").is_empty());
    assert!(fixture.file_menu_open());
}
