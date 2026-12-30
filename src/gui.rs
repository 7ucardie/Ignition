//! The window: toolbar, the table of items, inspector, and the one confirmation dialog.

use crate::identity::{self, Signature, Signer};
use crate::item::{Item, KeepAlive, Kind, Scope, State, on_system_volume};
use crate::launchd;
use crate::menu::{self, Menu, MenuItem};
use crate::scan::{self, Ctl, Msg};
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const SEARCH_KEY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
const RESCAN_KEY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::R);
const ROW_HEIGHT: f32 = 22.0;
/// How often launchd is asked what is running while the section is on screen.
const REFRESH: Duration = Duration::from_secs(5);
const NOTICE_TIME: Duration = Duration::from_secs(8);
/// `codesign` processes at a time.
const SIGNERS: usize = 4;
/// Some system plists run to hundreds of lines; the inspector shows the start.
const RAW_LIMIT: usize = 20_000;

const GREEN: egui::Color32 = egui::Color32::from_rgb(0x3C, 0xB4, 0x6E);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(0xE8, 0x9A, 0x3C);
const RED: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x4E, 0x4E);
const BLUE: egui::Color32 = egui::Color32::from_rgb(0x4E, 0x9A, 0xE0);

const NEEDS_ADMIN: &str =
    "needs administrator rights; use System Settings › General › Login Items & Extensions";
const BY_ITS_APP: &str =
    "registered by its app; use System Settings › General › Login Items & Extensions";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Col {
    Name,
    Kind,
    Scope,
    State,
    Starts,
    Program,
    Signer,
}

const COLS: [Col; 7] = [
    Col::Name,
    Col::Kind,
    Col::Scope,
    Col::State,
    Col::Starts,
    Col::Program,
    Col::Signer,
];

impl Col {
    fn label(self) -> &'static str {
        match self {
            Col::Name => "Name",
            Col::Kind => "Kind",
            Col::Scope => "Scope",
            Col::State => "State",
            Col::Starts => "Starts",
            Col::Program => "Program",
            Col::Signer => "Signed by",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Col::Name => {
                "The launchd label, or the name of the app, command or extension; then the app it belongs to"
            }
            Col::Scope => {
                "You: only your session. All users: installed for this Mac. System: part of macOS"
            }
            Col::State => "What launchd says now, refreshed every few seconds",
            Col::Starts => "What makes it start",
            _ => "",
        }
    }
}

/// None is the order nobody chose: what is not Apple's first, then by kind and name.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sort {
    col: Option<Col>,
    desc: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ScopeFilter {
    All,
    You,
    AllUsers,
}

/// Something Ignition asks a sibling app of the Patina suite to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// The running process of an item (Redline).
    Process(i32),
    /// Disk usage of this folder or app bundle (RustDU).
    DiskUsage(PathBuf),
}

/// What decides which rows are shown and in what order.
struct View<'a> {
    /// Lower-case search words; all must match.
    tokens: &'a [String],
    hide_apple: bool,
    scope: ScopeFilter,
    sort: Sort,
}

enum Action {
    Select(String),
    Reveal(String),
    Copy(String),
    Redline(i32),
    RustDu(String),
    /// Open the Disable or Enable dialog for the item with this id.
    AskToggle(String),
    /// An entry of the Item menu (its id) for the item with this id, from its right-click
    /// menu or the inspector.
    Item(String, String),
}

/// The dialog in front of `launchd::set_enabled`.
struct Confirm {
    label: String,
    program: String,
    enable: bool,
}

/// What `launchctl` said to a Disable or Enable.
type Toggled = (String, bool, Result<(), String>);

pub struct App {
    /// Inside the Patina window: links go to the host instead of launching another app.
    embedded: bool,
    links: Vec<Link>,
    /// The section is the one on screen; launchd is not asked while it is not.
    active: bool,
    ctl: Sender<Ctl>,
    rx: Receiver<Msg>,
    items: Vec<Item>,
    /// A scan has come back.
    scanned: bool,
    scanning: bool,
    login_items_known: bool,
    /// Indices into `items`.
    rows: Vec<usize>,
    rows_dirty: bool,
    query: String,
    focus_search: bool,
    hide_apple: bool,
    scope: ScopeFilter,
    sort: Sort,
    /// The id of the selected item.
    selected: Option<String>,
    scroll_to: Option<usize>,
    /// Signature per path; None while codesign runs.
    sigs: HashMap<String, Option<Signature>>,
    /// The queue of the threads that run codesign; None when there are none.
    sig_req: Option<Sender<String>>,
    sig_tx: Sender<(String, Signature)>,
    sig_rx: Receiver<(String, Signature)>,
    confirm: Option<Confirm>,
    toggle_tx: Sender<Toggled>,
    toggle_rx: Receiver<Toggled>,
    notice: Option<(String, Instant)>,
    last_refresh: Instant,
    redline: Option<PathBuf>,
    rustdu: Option<PathBuf>,
}

/// The standalone window. `start` is what was typed after `ignition`: a search.
pub fn run(start: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ignition")
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([900.0, 500.0])
            .with_app_id("ignition")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/ignition.png"))
                    .expect("bundled icon is a valid png"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Ignition",
        opts,
        Box::new(move |cc| {
            let mut app = App::start(&cc.egui_ctx, false);
            if let Some(text) = start {
                app.show_search(&text);
            }
            let bar = menu::Native::new(&cc.egui_ctx);
            Ok(Box::new(Window(app, bar, Suite::default())))
        }),
    )?;
    Ok(())
}

/// The app as the only thing in its own window, with the way to the rest of the suite in the
/// application menu.
struct Window(App, menu::Native, Suite);

/// Whether the suite window is open, and the bundles found when it opened.
#[derive(Default)]
struct Suite {
    open: bool,
    found: Option<Vec<Option<std::path::PathBuf>>>,
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for id in self.1.clicked() {
            if id == crate::suite::MENU_ID {
                self.2.open = true;
            } else {
                self.0.menu_action(ctx, &id);
            }
        }
        self.0.logic(ctx, true);
        self.1.set(
            "Ignition",
            &crate::suite::with_menu("Ignition", self.0.menus()),
        );
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.ui(ui);
        let ctx = ui.ctx().clone();
        crate::suite::window(&ctx, &mut self.2.open, "Ignition", &mut self.2.found);
    }
}

impl App {
    /// For use inside another window (the Patina suite): links to sibling apps are handed to
    /// the host through `take_links` instead of launching them, and launchd is not asked
    /// while the section is not on screen.
    pub fn embedded(ctx: &egui::Context) -> Self {
        Self::start(ctx, true)
    }

    fn start(ctx: &egui::Context, embedded: bool) -> Self {
        let wake = ctx.clone();
        let (ctl, rx) = scan::spawn(move || wake.request_repaint());
        let mut app = App::new(ctl, rx);
        app.embedded = embedded;
        app.sig_req = Some(sign_pool(app.sig_tx.clone(), ctx.clone()));
        app
    }

    /// Search for this text (e.g. a label or a program path).
    pub fn show_search(&mut self, text: &str) {
        self.query = text.to_string();
        self.rows_dirty = true;
    }

    /// The menus for the state the app is in now: Ignition shows them in the macOS menu bar,
    /// and so does Patina while this section is on screen.
    pub fn menus(&self) -> Vec<Menu> {
        let item = MenuItem::action;
        let file = vec![item("file.rescan", "Rescan").shortcut(RESCAN_KEY)];
        let view = vec![
            item("view.hide_apple", "Hide Apple").checked(self.hide_apple),
            MenuItem::Separator,
            item("view.scope.all", "All Scopes").checked(self.scope == ScopeFilter::All),
            item("view.scope.you", "You").checked(self.scope == ScopeFilter::You),
            item("view.scope.all_users", "All Users").checked(self.scope == ScopeFilter::AllUsers),
            MenuItem::Separator,
            item("view.find", "Find…").shortcut(SEARCH_KEY),
        ];
        let entries = item_entries(self.chosen(), self.caps());
        vec![
            Menu {
                title: "File".to_string(),
                items: file,
            },
            Menu {
                title: "View".to_string(),
                items: view,
            },
            Menu {
                title: "Item".to_string(),
                items: entries,
            },
        ]
    }

    /// Does what the menu item with this id does. Unknown ids are ignored.
    pub fn menu_action(&mut self, ctx: &egui::Context, id: &str) {
        match id {
            "file.rescan" => self.rescan(),
            "view.hide_apple" => {
                self.hide_apple = !self.hide_apple;
                self.rows_dirty = true;
            }
            "view.scope.all" => self.set_scope(ScopeFilter::All),
            "view.scope.you" => self.set_scope(ScopeFilter::You),
            "view.scope.all_users" => self.set_scope(ScopeFilter::AllUsers),
            "view.find" => self.focus_search = true,
            _ => {}
        }
        // Nothing selected: the item entries do nothing rather than guess.
        let Some(chosen) = self.chosen() else { return };
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        let action = match id {
            "item.reveal_definition" => path(&chosen.definition).map(Action::Reveal),
            "item.reveal_program" => chosen
                .program
                .clone()
                .filter(|_| !chosen.missing)
                .map(Action::Reveal),
            "item.copy_path" => copy_path(chosen).map(Action::Copy),
            "item.copy_label" => Some(chosen.label.clone())
                .filter(|l| !l.is_empty())
                .map(Action::Copy),
            "item.redline" => match chosen.state {
                State::Running(pid) => Some(Action::Redline(pid)),
                _ => None,
            },
            "item.rustdu" => disk_target(chosen).map(Action::RustDu),
            "item.toggle" => Some(Action::AskToggle(chosen.id.clone())),
            _ => None,
        };
        if let Some(action) = action {
            self.apply(action, ctx);
        }
    }

    fn caps(&self) -> Caps {
        // Standalone, only the sibling apps that are installed are offered.
        Caps {
            redline: self.embedded || self.redline.is_some(),
            rustdu: self.embedded || self.rustdu.is_some(),
        }
    }

    fn chosen(&self) -> Option<&Item> {
        let id = self.selected.as_ref()?;
        self.items.iter().find(|i| &i.id == id)
    }

    /// The requests for sibling apps raised since the last call.
    pub fn take_links(&mut self) -> Vec<Link> {
        std::mem::take(&mut self.links)
    }

    /// Background work for every frame. Keyboard shortcuts are only handled when `active`:
    /// the section is the one on screen.
    pub fn logic(&mut self, ctx: &egui::Context, active: bool) {
        self.active = active;
        self.poll();
        if active {
            self.keys(ctx);
            if self.scanned && self.last_refresh.elapsed() >= REFRESH {
                self.last_refresh = Instant::now();
                let _ = self.ctl.send(Ctl::Refresh);
            }
            ctx.request_repaint_after(REFRESH);
        }
        if self.rows_dirty {
            self.rebuild_rows();
        }
        if self.notice.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Draws the whole app into `ui`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut actions: Vec<Action> = Vec::new();
        self.top_bar(ui);
        self.status_bar(ui);
        self.inspector(ui, &mut actions);
        egui::CentralPanel::default().show(ui, |ui| self.table(ui, &mut actions));
        for a in actions {
            self.apply(a, &ctx);
        }
        self.confirm_dialog(&ctx);
    }

    fn new(ctl: Sender<Ctl>, rx: Receiver<Msg>) -> Self {
        let (sig_tx, sig_rx) = mpsc::channel();
        let (toggle_tx, toggle_rx) = mpsc::channel();
        App {
            embedded: false,
            links: Vec::new(),
            active: true,
            ctl,
            rx,
            items: Vec::new(),
            scanned: false,
            // The scan thread starts with one.
            scanning: true,
            login_items_known: false,
            rows: Vec::new(),
            rows_dirty: false,
            query: String::new(),
            focus_search: false,
            hide_apple: true,
            scope: ScopeFilter::All,
            sort: Sort {
                col: None,
                desc: false,
            },
            selected: None,
            scroll_to: None,
            sigs: HashMap::new(),
            sig_req: None,
            sig_tx,
            sig_rx,
            confirm: None,
            toggle_tx,
            toggle_rx,
            notice: None,
            last_refresh: Instant::now(),
            redline: find_app("Redline"),
            rustdu: find_app("RustDU"),
        }
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Scan(scan) => {
                    self.items = scan.items;
                    self.login_items_known = scan.login_items_known;
                    self.scanned = true;
                    self.scanning = false;
                    if self.selected.is_some() && self.chosen().is_none() {
                        self.selected = None;
                    }
                    self.request_signatures();
                }
                Msg::State(launchd) => scan::apply_state(&mut self.items, &launchd),
            }
            self.rows_dirty = true;
        }
        while let Ok((path, sig)) = self.sig_rx.try_recv() {
            self.sigs.insert(path, Some(sig));
            self.rows_dirty = true;
        }
        while let Ok((label, enable, result)) = self.toggle_rx.try_recv() {
            self.note(match result {
                Ok(()) if enable => format!("{label} is enabled from your next login on"),
                Ok(()) => format!("{label} is disabled from your next login on"),
                Err(e) => format!("launchctl refused for {label}: {e}"),
            });
            let _ = self.ctl.send(Ctl::Refresh);
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > NOTICE_TIME)
        {
            self.notice = None;
        }
    }

    /// Hands every path not yet asked about to the codesign threads.
    fn request_signatures(&mut self) {
        let Some(queue) = &self.sig_req else { return };
        for item in &self.items {
            if let Some(path) = &item.sign_path
                && wants_codesign(item)
                && !self.sigs.contains_key(path)
            {
                self.sigs.insert(path.clone(), None);
                let _ = queue.send(path.clone());
            }
        }
    }

    fn note(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    fn rescan(&mut self) {
        // The menu bar and the keyboard both report the same ⌘R.
        if !self.scanning {
            self.scanning = true;
            let _ = self.ctl.send(Ctl::Rescan);
        }
    }

    fn set_scope(&mut self, scope: ScopeFilter) {
        self.scope = scope;
        self.rows_dirty = true;
    }

    fn rebuild_rows(&mut self) {
        self.rows_dirty = false;
        let tokens: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let signers: Vec<Option<Signer>> = self
            .items
            .iter()
            .map(|i| signed(i, &self.sigs).signer())
            .collect();
        self.rows = build_rows(
            &self.items,
            &signers,
            &View {
                tokens: &tokens,
                hide_apple: self.hide_apple,
                scope: self.scope,
                sort: self.sort,
            },
        );
    }

    fn click_sort(&mut self, col: Col) {
        self.sort = if self.sort.col == Some(col) {
            Sort {
                col: Some(col),
                desc: !self.sort.desc,
            }
        } else {
            Sort {
                col: Some(col),
                desc: false,
            }
        };
        self.rows_dirty = true;
    }

    fn move_selection(&mut self, down: bool) {
        if self.rows.is_empty() {
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|id| self.rows.iter().position(|&i| &self.items[i].id == id));
        let next = match (at, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(self.rows.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.scroll_to = Some(next);
        self.selected = Some(self.items[self.rows[next]].id.clone());
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Select(id) => self.selected = Some(id),
            Action::Reveal(path) => {
                spawn_quiet(Command::new("/usr/bin/open").arg("-R").arg(path));
            }
            Action::Copy(text) => ctx.copy_text(text),
            Action::Redline(pid) if self.embedded => self.links.push(Link::Process(pid)),
            Action::Redline(pid) => {
                if let Some(app) = &self.redline {
                    // -n: a Redline that is already open would ignore the pid.
                    spawn_quiet(
                        Command::new("/usr/bin/open")
                            .arg("-n")
                            .arg("-a")
                            .arg(app)
                            .arg("--args")
                            .arg(pid.to_string()),
                    );
                }
            }
            Action::RustDu(folder) if self.embedded => {
                self.links.push(Link::DiskUsage(folder.into()));
            }
            Action::RustDu(folder) => {
                if let Some(app) = &self.rustdu {
                    spawn_quiet(
                        Command::new("/usr/bin/open")
                            .arg("-n")
                            .arg("-a")
                            .arg(app)
                            .arg("--args")
                            .arg(folder),
                    );
                }
            }
            Action::Item(item, entry) => {
                self.selected = Some(item);
                self.menu_action(ctx, &entry);
            }
            Action::AskToggle(id) => {
                if let Some(item) = self.items.iter().find(|i| i.id == id)
                    && toggle(item) == Toggle::Offer
                {
                    self.confirm = Some(Confirm {
                        label: item.label.clone(),
                        program: item.program.clone().unwrap_or_default(),
                        enable: item.disabled,
                    });
                }
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_shortcut(&SEARCH_KEY)) {
            self.focus_search = true;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&RESCAN_KEY)) {
            self.rescan();
        }
        if self.confirm.is_some() {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.query.is_empty() {
                self.selected = None;
            } else {
                self.show_search("");
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            self.move_selection(true);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            self.move_selection(false);
        }
    }
}

// MARK: panels

impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let hint = format!("Search items  {}", ui.ctx().format_shortcut(&SEARCH_KEY));
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let search = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text(hint)
                            .desired_width(230.0),
                    )
                    .on_hover_text(
                        "Label, name, program path, signer or kind; every word must match",
                    );
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                if search.changed() {
                    self.rows_dirty = true;
                }
                ui.separator();
                if ui
                    .toggle_value(&mut self.hide_apple, "Hide Apple")
                    .on_hover_text(
                        "Leave out what is under /System and what Apple signed, so the list is what you or software you installed added",
                    )
                    .changed()
                {
                    self.rows_dirty = true;
                }
                ui.separator();
                let scope = self.scope;
                ui.selectable_value(&mut self.scope, ScopeFilter::All, "All");
                ui.selectable_value(&mut self.scope, ScopeFilter::You, "You")
                    .on_hover_text("Only what starts in your own session");
                ui.selectable_value(&mut self.scope, ScopeFilter::AllUsers, "All users")
                    .on_hover_text("Only what is installed for every user of this Mac");
                if scope != self.scope {
                    self.rows_dirty = true;
                }
                ui.separator();
                let rescan = ui
                    .add_enabled(!self.scanning, egui::Button::new("Rescan"))
                    .on_hover_text(format!(
                        "Read everything again  {}",
                        ui.ctx().format_shortcut(&RESCAN_KEY)
                    ));
                if rescan.clicked() {
                    self.rescan();
                }
                if self.scanning {
                    ui.spinner();
                }
            });
            ui.add_space(5.0);
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.scanned {
                    let signers: Vec<Option<Signer>> = self
                        .rows
                        .iter()
                        .map(|&i| signed(&self.items[i], &self.sigs).signer())
                        .collect();
                    let missing = self.rows.iter().filter(|&&i| self.items[i].missing).count();
                    let unsigned = signers
                        .iter()
                        .filter(|s| **s == Some(Signer::Unsigned))
                        .count();
                    ui.label(counts(self.items.len(), self.rows.len(), missing, unsigned))
                        .on_hover_text(
                            "Missing program and unsigned are counted among the items shown",
                        );
                }
                if let Some((text, _)) = &self.notice {
                    ui.colored_label(ORANGE, format!("· {text}"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("Ignition {VERSION}"));
                    if self.scanned && !self.login_items_known {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(
                                    "login items registered by apps show without their on/off state; sudo ignition shows it ·",
                                )
                                .weak(),
                            )
                            .truncate(),
                        )
                        .on_hover_text(
                            "macOS tells only root which of the items apps registered are switched on in System Settings › General › Login Items & Extensions. Start Ignition from a terminal with sudo to see it.",
                        );
                    }
                });
            });
        });
    }

    fn table(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let caps = self.caps();
        if !self.scanned {
            ui.centered_and_justified(|ui| {
                ui.weak("Looking for everything that starts by itself…");
            });
            return;
        }
        if self.rows.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak(if self.query.trim().is_empty() {
                    "Nothing to show with these filters"
                } else {
                    "No item matches the search"
                });
            });
            return;
        }
        // A selectable label takes a click on its text as the start of a selection, so the
        // row under it would not be selected; the inspector is where text is copied from.
        ui.style_mut().interaction.selectable_labels = false;
        let (items, rows, sort, sigs) = (&self.items, &self.rows, self.sort, &self.sigs);
        let selected = self.selected.as_deref();
        let mut header_clicks: Vec<Col> = Vec::new();
        let mut table = TableBuilder::new(ui)
            .id_salt("items")
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(330.0).at_least(160.0).clip(true))
            .column(Column::initial(120.0).at_least(80.0).clip(true))
            .column(Column::initial(80.0).at_least(60.0).clip(true))
            .column(Column::initial(100.0).at_least(70.0).clip(true))
            .column(Column::initial(210.0).at_least(90.0).clip(true))
            .column(Column::initial(330.0).at_least(120.0).clip(true))
            .column(Column::remainder().at_least(90.0).clip(true))
            .min_scrolled_height(0.0);
        if let Some(row) = self.scroll_to.take() {
            table = table.scroll_to_row(row, None);
        }
        table
            .header(24.0, |mut h| {
                for col in COLS {
                    h.col(|ui| {
                        if header_button(ui, col, sort).clicked() {
                            header_clicks.push(col);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let item = &items[rows[row.index()]];
                    row.set_selected(selected == Some(item.id.as_str()));
                    row.col(|ui| name_cell(ui, item));
                    row.col(|ui| cell(ui, egui::RichText::new(item.kind.label())));
                    row.col(|ui| cell(ui, egui::RichText::new(item.scope.label()).weak()));
                    row.col(|ui| {
                        let text = egui::RichText::new(state_text(item));
                        cell(ui, match state_color(&item.state) {
                            Some(color) => text.color(color),
                            None => text.weak(),
                        });
                    });
                    row.col(|ui| cell(ui, egui::RichText::new(&item.starts)));
                    row.col(|ui| match &item.program {
                        Some(program) if item.missing => {
                            ui.add(
                                egui::Label::new(egui::RichText::new(program).color(RED))
                                    .truncate(),
                            )
                            .on_hover_text(
                                "Missing program: this file is not there, so the item is a leftover",
                            );
                        }
                        Some(program) => cell(ui, egui::RichText::new(program)),
                        None => cell(ui, egui::RichText::new("—").weak()),
                    });
                    row.col(|ui| {
                        let (text, color) = signed(item, sigs).cell();
                        cell(ui, match color {
                            Some(color) => egui::RichText::new(text).color(color),
                            None => egui::RichText::new(text).weak(),
                        });
                    });
                    let resp = row.response();
                    if resp.clicked() || resp.secondary_clicked() {
                        actions.push(Action::Select(item.id.clone()));
                    }
                    resp.context_menu(|ui| {
                        let entries = item_entries(Some(item), caps);
                        if let Some(id) = draw_entries(ui, item, &entries, false) {
                            actions.push(Action::Item(item.id.clone(), id));
                        }
                    });
                });
            });
        for col in header_clicks {
            self.click_sort(col);
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let caps = self.caps();
        let Some(item) = self.chosen() else { return };
        let sig = signed(item, &self.sigs);
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(460.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new(&item.name).heading()).truncate());
                ui.horizontal_wrapped(|ui| {
                    badge(ui, item.kind.label(), BLUE);
                    badge(
                        ui,
                        item.scope.label(),
                        if item.scope == Scope::You {
                            BLUE
                        } else {
                            ORANGE
                        },
                    );
                    badge(
                        ui,
                        item.state.short(),
                        state_color(&item.state).unwrap_or(egui::Color32::GRAY),
                    );
                    if let (text, Some(color)) = sig.cell() {
                        badge(ui, &text, color);
                    }
                    if item.missing {
                        badge(ui, "missing program", RED);
                    }
                });
                ui.add_space(2.0);
                ui.label(describe(item));
                if let Some(error) = &item.error {
                    ui.colored_label(RED, error);
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| item_buttons(ui, item, caps, actions));
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| inspector_body(ui, item, &sig, actions));
            });
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let (mut go, mut cancel) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("toggle")).show(ctx, |ui| {
            ui.set_width(460.0);
            let verb = if c.enable { "Enable" } else { "Disable" };
            ui.heading(format!("{verb} this launch agent?"));
            field(ui, "Label", &c.label);
            field(ui, "Program", if c.program.is_empty() { "—" } else { &c.program });
            ui.label(if c.enable {
                "launchd will load it again in your session. This takes effect at your next login: it is not started now."
            } else {
                "launchd will no longer load it in your session. This takes effect at your next login: it is not stopped now, and no file is changed or deleted."
            });
            ui.weak(format!(
                "Runs: launchctl {} gui/{}/{}",
                verb.to_lowercase(),
                launchd::my_uid(),
                c.label
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                let button =
                    egui::Button::new(egui::RichText::new(verb).color(egui::Color32::WHITE))
                        .fill(egui::Color32::from_rgb(0xC9, 0x3C, 0x3C));
                if ui.add(button).clicked() {
                    go = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if go {
            let (label, enable) = (c.label.clone(), c.enable);
            self.confirm = None;
            // launchctl is a subprocess: the window does not wait for it.
            let (tx, ctx) = (self.toggle_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let result = launchd::set_enabled(&label, enable);
                let _ = tx.send((label, enable, result));
                ctx.request_repaint();
            });
        } else if cancel {
            self.confirm = None;
        }
    }
}

/// Threads that run `codesign` for the paths sent to the returned queue.
fn sign_pool(results: Sender<(String, Signature)>, ctx: egui::Context) -> Sender<String> {
    let (tx, rx) = mpsc::channel::<String>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..SIGNERS {
        let (rx, results, ctx) = (rx.clone(), results.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                // The lock is held while waiting, so the others wait their turn behind it.
                let next = rx.lock().ok().and_then(|queue| queue.recv().ok());
                let Some(path) = next else { break };
                let sig = identity::signature(&path);
                if results.send((path, sig)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }
    tx
}

// MARK: rows

/// What is known about who signed an item's program.
enum Signed<'a> {
    /// Nothing to sign: no program, or it is missing.
    Nothing,
    Checking,
    /// On the sealed system volume, where only macOS itself can be: Apple's without asking.
    Sealed,
    Known(&'a Signature),
}

impl Signed<'_> {
    fn signer(&self) -> Option<Signer> {
        match self {
            Signed::Nothing | Signed::Checking => None,
            Signed::Sealed => Some(Signer::Apple),
            Signed::Known(sig) => Some(sig.signer.clone()),
        }
    }

    /// The text of the Signed by column and its colour; None is weak.
    fn cell(&self) -> (String, Option<egui::Color32>) {
        match self.signer() {
            Some(signer) => {
                let color = match signer {
                    Signer::Apple | Signer::AppStore => GREEN,
                    Signer::Developer(_) => BLUE,
                    Signer::AdHoc | Signer::Script | Signer::Unknown => ORANGE,
                    Signer::Unsigned => RED,
                };
                (signer_label(&signer), Some(color))
            }
            None if matches!(self, Signed::Checking) => ("checking…".to_string(), None),
            None => ("—".to_string(), None),
        }
    }
}

/// Whether `codesign` has to be asked about this item.
fn wants_codesign(item: &Item) -> bool {
    !item.missing
        && item
            .sign_path
            .as_deref()
            .is_some_and(|p| p.starts_with('/') && !on_system_volume(p))
}

fn signed<'a>(item: &Item, sigs: &'a HashMap<String, Option<Signature>>) -> Signed<'a> {
    let Some(path) = item.sign_path.as_deref().filter(|_| !item.missing) else {
        return Signed::Nothing;
    };
    if on_system_volume(path) {
        return Signed::Sealed;
    }
    match sigs.get(path) {
        Some(Some(sig)) => Signed::Known(sig),
        Some(None) => Signed::Checking,
        None if path.starts_with('/') => Signed::Checking,
        None => Signed::Nothing,
    }
}

pub(crate) fn signer_label(signer: &Signer) -> String {
    match signer {
        Signer::Apple => "Apple".to_string(),
        Signer::AppStore => "App Store".to_string(),
        Signer::Developer(name) => name.clone(),
        Signer::AdHoc => "ad hoc".to_string(),
        Signer::Unsigned => "unsigned".to_string(),
        Signer::Script => "script".to_string(),
        Signer::Unknown => "unknown".to_string(),
    }
}

/// What Hide Apple leaves out: everything under /System, and everything whose program Apple
/// signed. A definition outside /System that starts a program that ships with macOS
/// (`/bin/sh -c …`, `/usr/bin/python3 script`) stays: someone else put it there.
pub(crate) fn is_apple(item: &Item, signer: Option<&Signer>) -> bool {
    if item.in_system() {
        return true;
    }
    let ships_with_macos = item.program.as_deref().is_some_and(on_system_volume);
    signer == Some(&Signer::Apple) && !ships_with_macos
}

/// The rows of the table: indices into `items`, filtered and sorted. `signers` runs
/// parallel to `items`.
fn build_rows(items: &[Item], signers: &[Option<Signer>], view: &View) -> Vec<usize> {
    let apple: Vec<bool> = items
        .iter()
        .zip(signers)
        .map(|(item, signer)| is_apple(item, signer.as_ref()))
        .collect();
    let mut rows: Vec<usize> = (0..items.len())
        .filter(|&i| !(view.hide_apple && apple[i]))
        .filter(|&i| match view.scope {
            ScopeFilter::All => true,
            ScopeFilter::You => items[i].scope == Scope::You,
            ScopeFilter::AllUsers => items[i].scope == Scope::AllUsers,
        })
        .filter(|&i| matches(&items[i], signers[i].as_ref(), view.tokens))
        .collect();
    let by_name = |a: usize, b: usize| {
        items[a]
            .name
            .to_lowercase()
            .cmp(&items[b].name.to_lowercase())
            .then_with(|| items[a].id.cmp(&items[b].id))
    };
    let signer_text = |i: usize| signers[i].as_ref().map(signer_label).unwrap_or_default();
    rows.sort_by(|&a, &b| {
        let (x, y) = (&items[a], &items[b]);
        let Some(col) = view.sort.col else {
            return apple[a]
                .cmp(&apple[b])
                .then(x.kind.cmp(&y.kind))
                .then_with(|| by_name(a, b));
        };
        let order = match col {
            Col::Name => Ordering::Equal,
            Col::Kind => x.kind.cmp(&y.kind),
            Col::Scope => x.scope.cmp(&y.scope),
            Col::State => x.state.rank().cmp(&y.state.rank()),
            Col::Starts => x.starts.cmp(&y.starts),
            Col::Program => x.program.cmp(&y.program),
            Col::Signer => signer_text(a)
                .to_lowercase()
                .cmp(&signer_text(b).to_lowercase()),
        }
        .then_with(|| by_name(a, b));
        if view.sort.desc {
            order.reverse()
        } else {
            order
        }
    });
    rows
}

/// Every word is in the name, label, owning app, program, kind or signer.
fn matches(item: &Item, signer: Option<&Signer>, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let hay = [
        item.name.as_str(),
        item.label.as_str(),
        item.owner.as_ref().map_or("", |(name, _)| name.as_str()),
        item.program.as_deref().unwrap_or(""),
        item.kind.label(),
        &signer.map(signer_label).unwrap_or_default(),
    ]
    .join("\n")
    .to_lowercase();
    tokens.iter().all(|t| hay.contains(t.as_str()))
}

/// "83 items · 12 shown · 3 missing program · 2 unsigned"
fn counts(items: usize, shown: usize, missing: usize, unsigned: usize) -> String {
    let mut text = format!(
        "{items} item{} · {shown} shown",
        if items == 1 { "" } else { "s" }
    );
    if missing > 0 {
        text.push_str(&format!(" · {missing} missing program"));
    }
    if unsigned > 0 {
        text.push_str(&format!(" · {unsigned} unsigned"));
    }
    text
}

#[derive(Debug, PartialEq)]
enum Toggle {
    /// Disable… or Enable… is offered.
    Offer,
    /// Shown greyed out, with this reason.
    Refuse(&'static str),
    /// Not shown at all.
    Never,
}

/// Whether Ignition may switch this item off and on: only a launch agent of the user's own
/// session that is defined by a plist in a LaunchAgents folder, and never one under /System.
fn toggle(item: &Item) -> Toggle {
    if item.in_system() {
        return Toggle::Never;
    }
    match item.kind {
        Kind::LaunchAgent if item.error.is_some() || item.label.is_empty() => Toggle::Never,
        Kind::LaunchAgent if item.owner.is_some() => Toggle::Refuse(BY_ITS_APP),
        Kind::LaunchAgent => Toggle::Offer,
        Kind::LoginItem => Toggle::Refuse(BY_ITS_APP),
        Kind::LaunchDaemon | Kind::SystemExtension | Kind::KernelExtension => {
            Toggle::Refuse(NEEDS_ADMIN)
        }
        Kind::CronJob | Kind::LoginHook => Toggle::Never,
        Kind::Service | Kind::Timer | Kind::Autostart => Toggle::Never,
    }
}

/// What Copy Path copies: the program, or else the definition.
fn copy_path(item: &Item) -> Option<String> {
    item.program.clone().or_else(|| {
        item.definition
            .as_ref()
            .map(|d| d.to_string_lossy().into_owned())
    })
}

/// What RustDU is asked to show: the app the program lives in, else its folder.
fn disk_target(item: &Item) -> Option<String> {
    if let Some((_, app)) = &item.owner {
        return Some(app.to_string_lossy().into_owned());
    }
    let path = item.program.as_deref().filter(|p| p.starts_with('/'))?;
    if let Some(bundle) = identity::bundle(path) {
        return Some(bundle.path);
    }
    let folder = Path::new(path).parent()?.to_string_lossy().into_owned();
    // The whole disk is not what anyone means by this.
    (folder != "/").then_some(folder)
}

/// What the item is, in a sentence.
fn describe(item: &Item) -> String {
    if item.error.is_some() {
        return format!(
            "A {} definition that could not be read.",
            item.kind.label().to_lowercase()
        );
    }
    let by = |what: &str| match &item.owner {
        Some((app, _)) => format!("{what} that the app {app} carries and registers itself."),
        None => format!("{what}."),
    };
    match (item.kind, item.scope) {
        (Kind::LaunchAgent, _) if item.owner.is_some() => {
            by("A launch agent: launchd starts it in your login session")
        }
        (Kind::LaunchAgent, Scope::You) => {
            "A launch agent of yours: launchd starts it in your login session.".to_string()
        }
        (Kind::LaunchAgent, Scope::AllUsers) => {
            "A launch agent installed for all users: launchd starts it in the session of everyone who logs in.".to_string()
        }
        (Kind::LaunchAgent, Scope::System) => {
            "A launch agent that is part of macOS: launchd starts it in every login session.".to_string()
        }
        (Kind::LaunchDaemon, Scope::System) => {
            "A launch daemon that is part of macOS: launchd runs it in the background, whoever is logged in.".to_string()
        }
        (Kind::LaunchDaemon, _) => by(
            "A launch daemon: launchd runs it in the background, as root unless it says otherwise, whoever is logged in",
        ),
        (Kind::LoginItem, _) => by("A helper app that opens when you log in"),
        (Kind::CronJob, _) if item.definition.as_ref().is_some_and(|d| d.starts_with("/etc/periodic")) => {
            "A maintenance script that periodic runs on a schedule.".to_string()
        }
        (Kind::CronJob, Scope::You) => "A line in your crontab: cron runs the command on its schedule.".to_string(),
        (Kind::CronJob, _) => "A line in the system crontab: cron runs the command on its schedule.".to_string(),
        (Kind::LoginHook, _) => {
            "A script the login window runs as root when someone logs in or out. Apple has long deprecated these.".to_string()
        }
        (Kind::SystemExtension, _) => {
            "A system extension: part of an app that the system runs outside the kernel, for networking, drivers or security.".to_string()
        }
        (Kind::KernelExtension, _) => {
            "A third-party kernel extension: code that runs inside the kernel once it is loaded.".to_string()
        }
        (Kind::Service, _) => "A systemd service that starts by itself.".to_string(),
        (Kind::Timer, _) => "A systemd timer: it starts a service on its schedule.".to_string(),
        (Kind::Autostart, _) => "An entry the desktop session opens at login.".to_string(),
    }
}

/// Every trigger with what the Starts column leaves out.
fn trigger_lines(item: &Item) -> Vec<String> {
    let t = &item.triggers;
    let mut lines = t.words(item.kind);
    if let KeepAlive::When(conditions) = &t.keep_alive {
        lines.retain(|l| l != "kept alive on conditions");
        lines.push(format!(
            "kept alive on conditions: {}",
            conditions.join(", ")
        ));
    }
    if !t.sockets.is_empty() {
        lines.retain(|l| l != "on a connection");
        lines.push(format!(
            "on a connection to its sockets: {}",
            t.sockets.join(", ")
        ));
    }
    if !t.mach_services.is_empty() {
        lines.push(format!(
            "on demand, when something asks for its services: {}",
            t.mach_services.join(", ")
        ));
    }
    if lines.is_empty() {
        lines.push("on demand".to_string());
    }
    lines
}

// MARK: inspector and menus

/// Which sibling apps can be asked.
#[derive(Clone, Copy)]
struct Caps {
    redline: bool,
    rustdu: bool,
}

/// The Item menu for this item, greyed out when there is none. The menu bar shows it for the
/// selected row and the right-click menu for the row clicked: one list, so they cannot differ.
fn item_entries(item: Option<&Item>, caps: Caps) -> Vec<MenuItem> {
    let action = MenuItem::action;
    let has = |f: fn(&Item) -> bool| item.is_some_and(f);
    let mut entries = vec![
        action("item.reveal_definition", "Reveal Definition")
            .enabled(has(|i| i.definition.is_some())),
        action("item.reveal_program", "Reveal Program")
            .enabled(has(|i| i.program.is_some() && !i.missing)),
        action("item.copy_path", "Copy Path").enabled(has(|i| copy_path(i).is_some())),
        action("item.copy_label", "Copy Label").enabled(has(|i| !i.label.is_empty())),
    ];
    let mut links = Vec::new();
    if caps.redline {
        links.push(
            action("item.redline", "Inspect in Redline")
                .enabled(has(|i| matches!(i.state, State::Running(_)))),
        );
    }
    if caps.rustdu {
        links.push(
            action("item.rustdu", "Inspect in RustDU").enabled(has(|i| disk_target(i).is_some())),
        );
    }
    if !links.is_empty() {
        entries.push(MenuItem::Separator);
        entries.extend(links);
    }
    entries.push(MenuItem::Separator);
    let enable = has(|i| i.disabled);
    entries.push(
        action("item.toggle", if enable { "Enable…" } else { "Disable…" })
            .enabled(has(|i| toggle(i) == Toggle::Offer)),
    );
    entries
}

/// What hovering an Item menu entry for this item says; for a greyed-out one, why.
fn entry_tip(item: &Item, id: &str) -> Option<String> {
    match id {
        "item.redline" => match item.state {
            State::Running(pid) => Some(format!("The running process, pid {pid}")),
            _ => None,
        },
        "item.rustdu" => disk_target(item).map(|t| format!("Disk usage of {t}")),
        "item.toggle" => match toggle(item) {
            Toggle::Offer => {
                Some("Asks first. Takes effect at your next login; no file is changed".into())
            }
            Toggle::Refuse(why) => Some(why.into()),
            Toggle::Never => None,
        },
        _ => None,
    }
}

/// Draws Item menu entries as buttons and returns the id of the one clicked. `compact` is the
/// inspector's row of buttons: no separators, and a greyed-out entry only when it says why.
fn draw_entries(
    ui: &mut egui::Ui,
    item: &Item,
    entries: &[MenuItem],
    compact: bool,
) -> Option<String> {
    let mut clicked = None;
    for entry in entries {
        match entry {
            MenuItem::Separator if !compact => {
                ui.separator();
            }
            MenuItem::Action {
                id, label, enabled, ..
            } => {
                let tip = entry_tip(item, id);
                if compact && !enabled && tip.is_none() {
                    continue;
                }
                let mut resp = ui.add_enabled(*enabled, egui::Button::new(label));
                if let Some(tip) = tip {
                    resp = resp.on_hover_text(&tip).on_disabled_hover_text(tip);
                }
                if resp.clicked() {
                    clicked = Some(id.clone());
                    if !compact {
                        ui.close();
                    }
                }
            }
            _ => {}
        }
    }
    clicked
}

/// The inspector's buttons: these entries of the Item menu, as the menu has them.
const INSPECTOR_ENTRIES: [&str; 4] = [
    "item.copy_label",
    "item.redline",
    "item.rustdu",
    "item.toggle",
];

fn item_buttons(ui: &mut egui::Ui, item: &Item, caps: Caps, actions: &mut Vec<Action>) {
    let entries: Vec<MenuItem> = item_entries(Some(item), caps)
        .into_iter()
        .filter(|e| match e {
            MenuItem::Action { id, .. } => INSPECTOR_ENTRIES.contains(&id.as_str()),
            _ => false,
        })
        .collect();
    if let Some(id) = draw_entries(ui, item, &entries, true) {
        actions.push(Action::Item(item.id.clone(), id));
    }
}

fn inspector_body(ui: &mut egui::Ui, item: &Item, sig: &Signed, actions: &mut Vec<Action>) {
    if !item.label.is_empty() && item.label != item.name {
        field(ui, "Label", &item.label);
    }
    if let Some((app, path)) = &item.owner {
        field(
            ui,
            "Belongs to the app",
            &format!("{app}\n{}", path.display()),
        );
    }
    if let Some(definition) = &item.definition {
        let path = definition.to_string_lossy();
        path_field(ui, "Definition", &path, true, actions);
    }
    if let Some(program) = &item.program {
        let label = if item.missing {
            "Program (missing: this file is not there)"
        } else {
            "Program"
        };
        path_field(ui, label, program, !item.missing, actions);
    }
    if !item.args.is_empty() {
        field(ui, "Arguments", &item.args.join(" "));
    }
    for (label, value) in &item.detail {
        field(ui, label, value);
    }

    ui.weak("Starts");
    for line in trigger_lines(item) {
        ui.add(egui::Label::new(format!("• {line}")).wrap());
    }
    ui.add_space(4.0);

    let mut state = item.state.long();
    if item.disabled && item.state != State::Disabled {
        state.push_str("\nDisabled in launchd: it is not loaded at the next login");
    }
    if let Some(code) = item.last_exit {
        state.push_str(&format!("\nLast exit status {code}"));
    }
    field(ui, "State", &state);

    match sig {
        Signed::Known(sig) => {
            field(ui, "Signed by", &signer_text(sig));
            if !sig.identifier.is_empty() {
                field(ui, "Identifier", &sig.identifier);
            }
            if !sig.team.is_empty() {
                field(ui, "Team", &sig.team);
            }
        }
        Signed::Sealed => field(
            ui,
            "Signed by",
            "Apple: it is on the sealed system volume, which holds nothing but macOS",
        ),
        Signed::Checking => field(ui, "Signed by", "checking…"),
        Signed::Nothing => {}
    }

    if !item.raw.is_empty() || item.env_hidden {
        egui::CollapsingHeader::new("Raw definition")
            .default_open(false)
            .show(ui, |ui| {
                if item.env_hidden {
                    ui.colored_label(ORANGE, "environment variables hidden");
                }
                let (text, cut) = match item.raw.char_indices().nth(RAW_LIMIT) {
                    Some((at, _)) => (&item.raw[..at], true),
                    None => (item.raw.as_str(), false),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap());
                if cut {
                    ui.weak("… the rest is in the file");
                }
            });
    }
}

/// A path with Reveal in Finder and Copy Path under it.
fn path_field(ui: &mut egui::Ui, label: &str, path: &str, exists: bool, actions: &mut Vec<Action>) {
    ui.weak(label);
    ui.add(egui::Label::new(egui::RichText::new(path).monospace()).wrap());
    ui.horizontal(|ui| {
        if exists && ui.small_button("Reveal in Finder").clicked() {
            actions.push(Action::Reveal(path.to_string()));
        }
        if ui.small_button("Copy Path").clicked() {
            actions.push(Action::Copy(path.to_string()));
        }
    });
    ui.add_space(4.0);
}

// MARK: cells and widgets

fn header_button(ui: &mut egui::Ui, col: Col, sort: Sort) -> egui::Response {
    let text = if sort.col == Some(col) {
        format!("{} {}", col.label(), if sort.desc { "▼" } else { "▲" })
    } else {
        col.label().to_string()
    };
    let r = ui.add(egui::Button::new(egui::RichText::new(text).strong()).frame(false));
    if col.tip().is_empty() {
        r
    } else {
        r.on_hover_text(col.tip())
    }
}

/// One line, cut with an ellipsis where the column ends: a cell never widens its column.
fn cell(ui: &mut egui::Ui, text: egui::RichText) {
    ui.add(egui::Label::new(text).truncate());
}

/// The name, then the owning app in a weaker colour.
fn name_cell(ui: &mut egui::Ui, item: &Item) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let color = if item.error.is_some() {
        RED
    } else {
        ui.visuals().text_color()
    };
    job.append(
        &item.name,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        },
    );
    if let Some((app, _)) = &item.owner {
        job.append(
            app,
            10.0,
            egui::TextFormat {
                font_id: font,
                color: ui.visuals().weak_text_color(),
                ..Default::default()
            },
        );
    }
    ui.add(egui::Label::new(job).truncate());
}

/// The State cell. Disabling takes effect at the next login: until then the job is still what
/// launchd says, and the row would not show that anything changed.
fn state_text(item: &Item) -> String {
    let state = item.state.short();
    match item.state {
        State::Running(_) | State::Loaded if item.disabled => format!("{state}, off at next login"),
        _ => state.to_string(),
    }
}

fn state_color(state: &State) -> Option<egui::Color32> {
    match state {
        State::Running(_) => Some(GREEN),
        State::Loaded | State::On | State::Scheduled | State::Installed => Some(BLUE),
        State::Other(text) if text.contains("activated") => Some(BLUE),
        State::Broken => Some(RED),
        State::Other(_) | State::Unknown => Some(ORANGE),
        State::Disabled | State::Off | State::NotLoaded => None,
    }
}

fn badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.2))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(color));
        });
}

/// A weak label with its value underneath, wrapped: paths and command lines get long.
fn field(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.weak(label);
    ui.add(egui::Label::new(egui::RichText::new(value).monospace()).wrap());
    ui.add_space(4.0);
}

fn signer_text(sig: &Signature) -> String {
    let who = match &sig.signer {
        Signer::Apple => "Apple: part of macOS or an Apple app".to_string(),
        Signer::AppStore => "Apple, for the Mac App Store".to_string(),
        Signer::Developer(name) => format!("{name}, a developer identified by Apple"),
        Signer::AdHoc => {
            "Nobody in particular (ad hoc): built on this Mac or by a tool such as Homebrew"
                .to_string()
        }
        Signer::Unsigned => "Not signed".to_string(),
        Signer::Script => {
            "A script: text that an interpreter runs, not signed as programs are".to_string()
        }
        Signer::Unknown => "Could not be read".to_string(),
    };
    if sig.hardened {
        format!("{who}; hardened runtime")
    } else {
        who
    }
}

// MARK: helpers

fn spawn_quiet(cmd: &mut Command) {
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// A sibling app of the suite, when it is installed.
fn find_app(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    [
        Some(PathBuf::from(format!("/Applications/{name}.app"))),
        home.map(|h| h.join(format!("Applications/{name}.app"))),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_dir())
}

// MARK: as a Patina module

/// `ignition --patina-module`: the app without a window of its own, for Patina to show.
pub fn serve_module() -> std::io::Result<()> {
    crate::module::serve("Ignition", VERSION, App::embedded)
}

/// What a jump from another app asks Ignition to search for. A folder is searched as its path,
/// which finds the items whose program lies in it; a process is not something Ignition lists.
fn search_for(request: crate::module::Request) -> Option<String> {
    use crate::module::Request;
    match request {
        Request::Search(text) => Some(text),
        Request::Folder(folder) => Some(folder.to_string_lossy().into_owned()),
        Request::Pid(_) => None,
    }
}

fn link_to_wire(link: Link) -> crate::module::Link {
    use crate::module::Link as Wire;
    match link {
        Link::Process(pid) => Wire::Process(pid),
        Link::DiskUsage(folder) => Wire::DiskUsage(folder),
    }
}

impl crate::module::Module for App {
    fn logic(&mut self, ctx: &egui::Context, active: bool) {
        App::logic(self, ctx, active);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        App::ui(self, ui);
    }

    fn menus(&self) -> Vec<Menu> {
        App::menus(self)
    }

    fn menu_action(&mut self, ctx: &egui::Context, id: &str) {
        App::menu_action(self, ctx, id);
    }

    fn take_links(&mut self) -> Vec<crate::module::Link> {
        App::take_links(self)
            .into_iter()
            .map(link_to_wire)
            .collect()
    }

    fn open(&mut self, request: crate::module::Request) {
        if let Some(text) = search_for(request) {
            self.show_search(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Triggers;
    use std::collections::HashSet;

    fn item(kind: Kind, scope: Scope, name: &str, definition: &str, program: &str) -> Item {
        let mut item = Item::new(
            kind,
            scope,
            format!("{}:{definition}:{name}", kind.label()),
            name.into(),
        )
        .with_triggers(Triggers::default());
        item.label = name.into();
        item.definition = Some(definition.into());
        if !program.is_empty() {
            item.program = Some(program.into());
            item.sign_path = item.program.clone();
        }
        item
    }

    /// (item, who signed its program)
    fn sample() -> (Vec<Item>, Vec<Option<Signer>>) {
        let agent = Kind::LaunchAgent;
        let daemon = Kind::LaunchDaemon;
        let dev = || Some(Signer::Developer("Example Inc.".into()));
        let rows = vec![
            (
                item(
                    daemon,
                    Scope::System,
                    "com.apple.sysd",
                    "/System/Library/LaunchDaemons/com.apple.sysd.plist",
                    "/usr/libexec/sysd",
                ),
                Some(Signer::Apple),
            ),
            (
                item(
                    daemon,
                    Scope::AllUsers,
                    "com.example.vpnd",
                    "/Library/LaunchDaemons/com.example.vpnd.plist",
                    "/opt/example/vpnd",
                ),
                dev(),
            ),
            (
                item(
                    agent,
                    Scope::You,
                    "local.zeta",
                    "/Users/me/Library/LaunchAgents/local.zeta.plist",
                    "/opt/tools/zeta",
                ),
                Some(Signer::Unsigned),
            ),
            (
                item(
                    agent,
                    Scope::You,
                    "Local.alpha",
                    "/Users/me/Library/LaunchAgents/Local.alpha.plist",
                    "/bin/sh",
                ),
                Some(Signer::Apple),
            ),
            (
                item(
                    agent,
                    Scope::AllUsers,
                    "com.apple.addon",
                    "/Library/LaunchAgents/com.apple.addon.plist",
                    "/Library/Apple/addon",
                ),
                Some(Signer::Apple),
            ),
            (
                item(
                    Kind::CronJob,
                    Scope::You,
                    "/usr/local/bin/backup --all",
                    "",
                    "/usr/local/bin/backup",
                ),
                None,
            ),
        ];
        rows.into_iter().unzip()
    }

    fn names(items: &[Item], signers: &[Option<Signer>], view: &View) -> Vec<String> {
        build_rows(items, signers, view)
            .into_iter()
            .map(|i| items[i].name.clone())
            .collect()
    }

    const DEFAULT: Sort = Sort {
        col: None,
        desc: false,
    };

    fn view(hide_apple: bool, scope: ScopeFilter, sort: Sort) -> View<'static> {
        View {
            tokens: &[],
            hide_apple,
            scope,
            sort,
        }
    }

    #[test]
    fn what_counts_as_apple() {
        let (items, signers) = sample();
        let apple: Vec<bool> = items
            .iter()
            .zip(&signers)
            .map(|(i, s)| is_apple(i, s.as_ref()))
            .collect();
        // Under /System; a developer's; unsigned; your own agent running Apple's shell;
        // Apple's own program installed outside /System; not signed yet.
        assert_eq!(apple, [true, false, false, false, true, false]);
        // Under /System is Apple's whatever the signature says, or before it is known.
        assert!(is_apple(&items[0], None));
        assert!(is_apple(&items[0], Some(&Signer::Unsigned)));
        // The App Store signs other people's apps.
        assert!(!is_apple(&items[1], Some(&Signer::AppStore)));
    }

    #[test]
    fn hide_apple_and_the_default_order() {
        let (items, signers) = sample();
        // Agents before daemons before cron jobs, by name whatever the case.
        assert_eq!(
            names(&items, &signers, &view(true, ScopeFilter::All, DEFAULT)),
            [
                "Local.alpha",
                "local.zeta",
                "com.example.vpnd",
                "/usr/local/bin/backup --all"
            ]
        );
        // With Apple's shown, they come after everything else.
        assert_eq!(
            names(&items, &signers, &view(false, ScopeFilter::All, DEFAULT)),
            [
                "Local.alpha",
                "local.zeta",
                "com.example.vpnd",
                "/usr/local/bin/backup --all",
                "com.apple.addon",
                "com.apple.sysd"
            ]
        );
    }

    #[test]
    fn scope_filter() {
        let (items, signers) = sample();
        assert_eq!(
            names(&items, &signers, &view(false, ScopeFilter::You, DEFAULT)),
            ["Local.alpha", "local.zeta", "/usr/local/bin/backup --all"]
        );
        assert_eq!(
            names(
                &items,
                &signers,
                &view(false, ScopeFilter::AllUsers, DEFAULT)
            ),
            ["com.example.vpnd", "com.apple.addon"]
        );
    }

    #[test]
    fn sorting_by_a_column() {
        let (mut items, signers) = sample();
        items[2].state = State::Running(7);
        items[1].state = State::Disabled;
        let by = |col, desc| Sort {
            col: Some(col),
            desc,
        };
        let all = |sort| names(&items, &signers, &view(true, ScopeFilter::All, sort));
        assert_eq!(
            all(by(Col::Name, false)),
            [
                "/usr/local/bin/backup --all",
                "com.example.vpnd",
                "Local.alpha",
                "local.zeta"
            ]
        );
        assert_eq!(all(by(Col::Name, true))[0], "local.zeta");
        assert_eq!(all(by(Col::State, false))[0], "local.zeta");
        assert_eq!(all(by(Col::State, false))[3], "com.example.vpnd");
        assert_eq!(all(by(Col::Program, false))[0], "Local.alpha");
        // Not signed yet sorts as nothing, before every name.
        assert_eq!(
            all(by(Col::Signer, false)),
            [
                "/usr/local/bin/backup --all",
                "Local.alpha",
                "com.example.vpnd",
                "local.zeta"
            ]
        );
    }

    #[test]
    fn search() {
        let (items, signers) = sample();
        let find = |query: &str| {
            let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            names(
                &items,
                &signers,
                &View {
                    tokens: &tokens,
                    hide_apple: false,
                    scope: ScopeFilter::All,
                    sort: DEFAULT,
                },
            )
        };
        assert_eq!(find("ZETA"), ["local.zeta"]);
        assert_eq!(find("/opt/example"), ["com.example.vpnd"]);
        assert_eq!(find("example inc"), ["com.example.vpnd"]);
        assert_eq!(find("unsigned"), ["local.zeta"]);
        assert_eq!(find("cron"), ["/usr/local/bin/backup --all"]);
        // Every word has to match, in any field.
        assert_eq!(find("daemon apple"), ["com.apple.sysd"]);
        assert_eq!(find("daemon zeta"), Vec::<String>::new());
        let mut owned = items[1].clone();
        owned.owner = Some(("Example VPN".into(), "/Applications/Example VPN.app".into()));
        assert!(matches(&owned, None, &["example vpn".to_string()]));
    }

    #[test]
    fn the_status_line() {
        assert_eq!(
            counts(83, 12, 3, 2),
            "83 items · 12 shown · 3 missing program · 2 unsigned"
        );
        assert_eq!(counts(1, 1, 0, 0), "1 item · 1 shown");
    }

    #[test]
    fn what_may_be_switched_off() {
        let agent =
            |scope, definition: &str| item(Kind::LaunchAgent, scope, "x", definition, "/opt/x");
        assert_eq!(
            toggle(&agent(Scope::You, "/Users/me/Library/LaunchAgents/x.plist")),
            Toggle::Offer
        );
        assert_eq!(
            toggle(&agent(Scope::AllUsers, "/Library/LaunchAgents/x.plist")),
            Toggle::Offer
        );
        assert_eq!(
            toggle(&agent(
                Scope::System,
                "/System/Library/LaunchAgents/x.plist"
            )),
            Toggle::Never
        );
        let mut embedded = agent(
            Scope::You,
            "/Applications/X.app/Contents/Library/LaunchAgents/x.plist",
        );
        embedded.owner = Some(("X".into(), "/Applications/X.app".into()));
        assert_eq!(toggle(&embedded), Toggle::Refuse(BY_ITS_APP));
        let mut broken = agent(Scope::You, "/Users/me/Library/LaunchAgents/x.plist");
        broken.error = Some("bad".into());
        assert_eq!(toggle(&broken), Toggle::Never);
        let daemon = item(
            Kind::LaunchDaemon,
            Scope::AllUsers,
            "x",
            "/Library/LaunchDaemons/x.plist",
            "/opt/x",
        );
        assert_eq!(toggle(&daemon), Toggle::Refuse(NEEDS_ADMIN));
        let system_daemon = item(
            Kind::LaunchDaemon,
            Scope::System,
            "x",
            "/System/Library/LaunchDaemons/x.plist",
            "/usr/libexec/x",
        );
        assert_eq!(toggle(&system_daemon), Toggle::Never);
        let cron = item(Kind::CronJob, Scope::You, "x", "", "");
        assert_eq!(toggle(&cron), Toggle::Never);
    }

    #[test]
    fn what_rustdu_is_asked_to_show() {
        let at = |program: &str| {
            disk_target(&item(
                Kind::LaunchAgent,
                Scope::You,
                "x",
                "/x.plist",
                program,
            ))
        };
        assert_eq!(
            at("/Applications/Example.app/Contents/MacOS/helper").as_deref(),
            Some("/Applications/Example.app")
        );
        assert_eq!(
            at("/opt/example/bin/tool").as_deref(),
            Some("/opt/example/bin")
        );
        assert_eq!(at("/vmunix"), None);
        assert_eq!(at("tool"), None);
        assert_eq!(at(""), None);
    }

    #[test]
    fn signatures_are_only_asked_for_where_they_say_something() {
        let (mut items, _) = sample();
        // On the sealed system volume: Apple's without asking.
        assert!(!wants_codesign(&items[0]));
        assert!(wants_codesign(&items[1]));
        items[1].missing = true;
        assert!(!wants_codesign(&items[1]));
        let sigs = HashMap::new();
        assert_eq!(signed(&items[0], &sigs).signer(), Some(Signer::Apple));
        assert_eq!(signed(&items[1], &sigs).signer(), None);
        assert_eq!(signed(&items[1], &sigs).cell().0, "—");
        assert_eq!(signed(&items[2], &sigs).cell().0, "checking…");
    }

    #[test]
    fn triggers_in_the_inspector() {
        let mut it = item(Kind::LaunchAgent, Scope::You, "x", "/x.plist", "/opt/x");
        assert_eq!(trigger_lines(&it), ["on demand"]);
        it.triggers.run_at_load = true;
        it.triggers.keep_alive = KeepAlive::When(vec!["Crashed = true".into()]);
        it.triggers.mach_services = vec!["com.example.xpc".into()];
        assert_eq!(
            trigger_lines(&it),
            [
                "at login",
                "kept alive on conditions: Crashed = true",
                "on demand, when something asks for its services: com.example.xpc"
            ]
        );
    }

    fn app() -> (App, Receiver<Ctl>) {
        let (ctl, ctl_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        // The sender is dropped: no scan ever arrives.
        drop(tx);
        (App::new(ctl, rx), ctl_rx)
    }

    #[test]
    fn every_menu_item_has_its_own_id_and_is_acted_on() {
        let (mut app, ctl_rx) = app();
        let mut running = item(
            Kind::LaunchAgent,
            Scope::You,
            "local.zeta",
            "/Users/me/Library/LaunchAgents/local.zeta.plist",
            "/opt/tools/zeta",
        );
        running.state = State::Running(4242);
        app.items = vec![running];
        // As inside Patina, where both sibling apps are there.
        app.embedded = true;
        let menus = app.menus();
        assert_eq!(
            menus.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(),
            ["File", "View", "Item"]
        );
        let ids: Vec<String> = menu::ids(&menus).iter().map(|s| s.to_string()).collect();
        let unique: HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        assert!(ids.iter().all(|id| {
            id.split('.').count() >= 2
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_')
        }));
        let enabled = |menus: &[Menu], id: &str| {
            menus.iter().flat_map(|m| &m.items).any(
                |i| matches!(i, MenuItem::Action { id: have, enabled: true, .. } if have == id),
            )
        };
        let ticked = |menus: &[Menu], id: &str| {
            menus.iter().flat_map(|m| &m.items).any(|i| {
                matches!(i, MenuItem::Action { id: have, checked: Some(true), .. } if have == id)
            })
        };
        // Nothing is selected: the item entries are greyed out and do nothing.
        assert!(!enabled(&menus, "item.toggle") && !enabled(&menus, "item.copy_label"));
        let ctx = egui::Context::default();
        app.menu_action(&ctx, "item.toggle");
        app.menu_action(&ctx, "item.redline");
        assert!(app.confirm.is_none() && app.links.is_empty());

        // Every id does something that can be seen.
        app.selected = Some(app.items[0].id.clone());
        let menus = app.menus();
        for id in &ids {
            assert!(
                enabled(&menus, id),
                "{id} is greyed out with a running agent selected"
            );
        }
        app.scanning = false;
        app.menu_action(&ctx, "file.rescan");
        assert!(matches!(ctl_rx.try_recv(), Ok(Ctl::Rescan)));
        // A second ⌘R while the first scan runs is not a second scan.
        app.menu_action(&ctx, "file.rescan");
        assert!(ctl_rx.try_recv().is_err());
        assert!(ticked(&menus, "view.hide_apple") && ticked(&menus, "view.scope.all"));
        app.menu_action(&ctx, "view.hide_apple");
        app.menu_action(&ctx, "view.scope.you");
        assert!(!app.hide_apple && app.scope == ScopeFilter::You);
        assert!(ticked(&app.menus(), "view.scope.you") && !ticked(&app.menus(), "view.scope.all"));
        app.menu_action(&ctx, "view.scope.all_users");
        assert!(app.scope == ScopeFilter::AllUsers);
        app.menu_action(&ctx, "view.scope.all");
        assert!(app.scope == ScopeFilter::All);
        app.menu_action(&ctx, "view.find");
        assert!(app.focus_search);
        app.menu_action(&ctx, "item.redline");
        app.menu_action(&ctx, "item.rustdu");
        assert_eq!(
            app.take_links(),
            [Link::Process(4242), Link::DiskUsage("/opt/tools".into())]
        );
        assert!(app.take_links().is_empty());
        // Opens the dialog; only its button runs launchctl.
        app.menu_action(&ctx, "item.toggle");
        let confirm = app.confirm.take().expect("the dialog is open");
        assert_eq!(confirm.label, "local.zeta");
        assert_eq!(confirm.program, "/opt/tools/zeta");
        assert!(!confirm.enable);
        // The ones that open Finder or fill the clipboard are left alone here.
        let handled = [
            "file.rescan",
            "view.hide_apple",
            "view.scope.all",
            "view.scope.you",
            "view.scope.all_users",
            "view.find",
            "item.reveal_definition",
            "item.reveal_program",
            "item.copy_path",
            "item.copy_label",
            "item.redline",
            "item.rustdu",
            "item.toggle",
        ];
        assert_eq!(ids, handled);
        app.menu_action(&ctx, "no.such.item");
    }

    #[test]
    fn a_disabled_job_that_still_runs_says_so() {
        let mut item = sample().0.remove(0);
        item.state = State::Running(42);
        item.disabled = true;
        assert_eq!(state_text(&item), "Running, off at next login");
        item.state = State::Disabled;
        assert_eq!(state_text(&item), "Disabled");
        item.state = State::Running(42);
        item.disabled = false;
        assert_eq!(state_text(&item), "Running");
    }

    #[test]
    fn a_disabled_agent_is_offered_enable() {
        let (mut app, _ctl) = app();
        let mut off = item(
            Kind::LaunchAgent,
            Scope::You,
            "local.off",
            "/Users/me/Library/LaunchAgents/local.off.plist",
            "/opt/off",
        );
        off.disabled = true;
        off.state = State::Disabled;
        app.selected = Some(off.id.clone());
        app.items = vec![off];
        let menus = app.menus();
        let label = menus.iter().flat_map(|m| &m.items).find_map(|i| match i {
            MenuItem::Action { id, label, .. } if id == "item.toggle" => Some(label.clone()),
            _ => None,
        });
        assert_eq!(label.as_deref(), Some("Enable…"));
        app.menu_action(&egui::Context::default(), "item.toggle");
        assert!(app.confirm.is_some_and(|c| c.enable));
    }

    #[test]
    fn the_right_click_menu_is_the_item_menu_of_the_menu_bar() {
        let (mut app, _ctl) = app();
        let (mut items, _) = sample();
        items[2].state = State::Running(4242);
        items[3].disabled = true;
        app.items = items;
        let item_menu = |app: &App| {
            app.menus()
                .into_iter()
                .find(|m| m.title == "Item")
                .expect("an Item menu")
                .items
        };
        let enabled = |entries: &[MenuItem]| -> Vec<(String, bool)> {
            entries
                .iter()
                .filter_map(|e| match e {
                    MenuItem::Action { id, enabled, .. } => Some((id.clone(), *enabled)),
                    _ => None,
                })
                .collect()
        };
        let mut greyed = 0;
        for embedded in [true, false] {
            app.embedded = embedded;
            app.redline = None;
            app.rustdu = None;
            for item in app.items.clone() {
                app.selected = Some(item.id.clone());
                let bar = item_menu(&app);
                let row = item_entries(Some(&item), app.caps());
                // Labels, order, separators and what is greyed out.
                assert_eq!(row, bar, "{}", item.name);
                assert_eq!(enabled(&row), enabled(&bar));
                greyed += enabled(&row).iter().filter(|(_, on)| !on).count();
            }
        }
        assert!(
            greyed > 0,
            "some entries are greyed out, and both menus agree on them"
        );

        // An entry chosen on a row acts on that row, even with another one selected, and
        // Disable… still only opens the dialog.
        app.embedded = true;
        app.selected = Some(app.items[0].id.clone());
        let ctx = egui::Context::default();
        let zeta = app.items[2].id.clone();
        app.apply(Action::Item(zeta.clone(), "item.toggle".into()), &ctx);
        assert_eq!(app.selected.as_ref(), Some(&zeta));
        let confirm = app.confirm.take().expect("the dialog is open");
        assert_eq!(confirm.label, "local.zeta");
        app.apply(Action::Item(zeta, "item.redline".into()), &ctx);
        assert_eq!(app.take_links(), [Link::Process(4242)]);
    }

    #[test]
    fn standalone_only_offers_the_apps_that_are_installed() {
        let (mut app, _ctl) = app();
        app.redline = None;
        app.rustdu = None;
        let menus = app.menus();
        let ids = menu::ids(&menus);
        assert!(!ids.contains(&"item.redline") && !ids.contains(&"item.rustdu"));
        app.rustdu = Some("/Applications/RustDU.app".into());
        let menus = app.menus();
        assert!(menu::ids(&menus).contains(&"item.rustdu"));
    }

    #[test]
    fn search_from_the_command_line() {
        let (mut app, _ctl) = app();
        let (items, _) = sample();
        app.items = items;
        app.scanned = true;
        app.show_search("zeta");
        assert!(app.rows_dirty);
        app.rebuild_rows();
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.items[app.rows[0]].name, "local.zeta");
        app.move_selection(true);
        assert_eq!(app.chosen().map(|i| i.name.as_str()), Some("local.zeta"));
    }

    #[test]
    fn a_jump_from_patina_becomes_a_search() {
        use crate::module::{Module, Request};
        assert_eq!(
            search_for(Request::Search("tailscale".into())).as_deref(),
            Some("tailscale")
        );
        assert_eq!(
            search_for(Request::Folder("/opt/tools".into())).as_deref(),
            Some("/opt/tools")
        );
        assert_eq!(search_for(Request::Pid(4242)), None);

        let (mut app, _ctl) = app();
        let (items, _) = sample();
        app.items = items;
        app.scanned = true;
        Module::open(&mut app, Request::Folder("/opt/tools".into()));
        assert_eq!(app.query, "/opt/tools");
        app.rebuild_rows();
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.items[app.rows[0]].name, "local.zeta");
        // What Ignition cannot show leaves the view as it was.
        Module::open(&mut app, Request::Pid(4242));
        assert_eq!(app.query, "/opt/tools");
        assert!(!app.rows_dirty);
    }

    #[test]
    fn links_go_out_as_the_suite_links() {
        use crate::module::{Link as Wire, Module};
        assert_eq!(link_to_wire(Link::Process(4242)), Wire::Process(4242));
        assert_eq!(
            link_to_wire(Link::DiskUsage("/Applications/Tailscale.app".into())),
            Wire::DiskUsage("/Applications/Tailscale.app".into())
        );
        let (mut app, _ctl) = app();
        app.links = vec![Link::Process(7), Link::DiskUsage("/opt/tools".into())];
        assert_eq!(
            Module::take_links(&mut app),
            [Wire::Process(7), Wire::DiskUsage("/opt/tools".into())]
        );
        assert!(Module::take_links(&mut app).is_empty());
    }
}
