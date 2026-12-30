//! Go to anything: one keyboard-driven list of views, environments, ledger records and actions.
//!
//! The list only offers what the current state allows, and an entry does exactly what its own
//! button elsewhere does. Nothing here signs, submits, resets or approves.

use super::{
    Desktop, LocalnetDialog, View,
    accounts::QuickKind,
    project,
    widgets::{self, icon},
};
use eframe::egui::{
    self, Align, Align2, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Modifiers, RichText,
    Role, Sense, Ui, Vec2, WidgetInfo,
};
use mochi_core::developer::ManagedPhase;
use std::path::PathBuf;

/// Opens the list from any view.
pub(super) const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::K);
/// Reads the selected environment and its balances again.
pub(super) const REFRESH: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);

/// The number row reaches the first nine views in sidebar order; zero stays with egui's zoom.
const VIEW_KEYS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// Height of the visible part of the list; the rest scrolls.
const LIST_HEIGHT: f32 = 340.0;
/// Accounts and tokens considered for a match, newest snapshot first.
const LEDGER_MATCHES: usize = 40;

/// The shortcut that opens `view`, when it has one.
pub(super) fn view_shortcut(view: View) -> Option<KeyboardShortcut> {
    let index = View::ALL.iter().position(|other| *other == view)?;
    VIEW_KEYS
        .get(index)
        .map(|key| KeyboardShortcut::new(Modifiers::COMMAND, *key))
}

/// Where an entry leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    View(View),
    Environment(String),
    Quickstart,
    NewLocalnet,
    PrivateDataspace,
    Start,
    Stop,
    Refresh,
    Quick(QuickKind),
    Copy { value: String, what: &'static str },
    Block(u64),
    Transaction(String),
    Account(String),
    Token(String),
    Contract(PathBuf),
}

/// One row: what it is, what it says and what choosing it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) glyph: &'static str,
    pub(super) title: String,
    pub(super) kind: &'static str,
    /// Other words a developer may type for the same thing.
    pub(super) words: String,
    pub(super) target: Target,
}

impl Entry {
    fn new(
        glyph: &'static str,
        title: impl Into<String>,
        kind: &'static str,
        words: impl Into<String>,
        target: Target,
    ) -> Self {
        Self {
            glyph,
            title: title.into(),
            kind,
            words: words.into(),
            target,
        }
    }
}

/// The open list, its search text and the highlighted row.
#[derive(Debug, Default)]
pub(super) struct Jump {
    pub(super) query: String,
    pub(super) highlighted: usize,
}

/// How well `entry` answers `query`; lower is better and `None` hides it. Every typed word must
/// match, so `stop local` never offers an entry that only knows one of the two.
fn rank(entry: &Entry, query: &str) -> Option<usize> {
    let title = entry.title.to_lowercase();
    let other = format!("{} {}", entry.kind, entry.words).to_lowercase();
    query
        .split_whitespace()
        .map(|word| {
            if title.starts_with(word) {
                Some(0)
            } else if title.split_whitespace().any(|part| part.starts_with(word)) {
                Some(1)
            } else if title.contains(word) {
                Some(2)
            } else if other.contains(word) {
                Some(3)
            } else {
                None
            }
        })
        .sum()
}

/// Entries that answer `query`, best first and otherwise in their given order.
pub(super) fn matching(entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let mut ranked = entries
        .into_iter()
        .filter_map(|entry| rank(&entry, &query).map(|rank| (rank, entry)))
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

/// A block height or transaction hash typed directly. A hash is exactly 64 hex digits, so a
/// height can never be mistaken for one.
pub(super) fn typed_record(query: &str) -> Option<Entry> {
    let query = query.trim();
    if query.len() == 64 && query.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Some(Entry::new(
            icon::COINS,
            format!("Look up transaction {}", widgets::short_middle(query, 8)),
            "Transaction",
            "",
            Target::Transaction(query.to_owned()),
        ));
    }
    let height = query.strip_prefix('#').unwrap_or(query);
    let digits = !height.is_empty() && height.bytes().all(|byte| byte.is_ascii_digit());
    let height = digits
        .then(|| height.parse::<u64>().ok())
        .flatten()
        .filter(|height| *height > 0)?;
    Some(Entry::new(
        icon::BLOCKS,
        format!("Open block #{height}"),
        "Block",
        "",
        Target::Block(height),
    ))
}

impl Desktop {
    /// Whether a dialog owns the keyboard. A review must never lose its keys to navigation.
    pub(super) fn dialog_open(&self) -> bool {
        self.review.is_some()
            || self.reset_intent
            || self.localnet_dialog.is_some()
            || self.private_dialog
    }

    /// Everything the current state allows, in the order an empty search lists it.
    fn jump_entries(&self) -> Vec<Entry> {
        let mut entries = View::ALL
            .into_iter()
            .map(|view| {
                Entry::new(
                    view.icon(),
                    view.label(),
                    view.section().unwrap_or("Overview"),
                    view.words(),
                    Target::View(view),
                )
            })
            .collect::<Vec<_>>();
        if self.busy || self.workspace.is_none() {
            return entries;
        }
        let current = self
            .selected
            .as_ref()
            .map(|selected| selected.network.prepared().context.name.as_str());
        entries.extend(
            self.names
                .iter()
                .filter(|name| current != Some(name.as_str()))
                .map(|name| {
                    Entry::new(
                        icon::FOLDER,
                        format!("Switch to {name}"),
                        "Environment",
                        "open select network",
                        Target::Environment(name.clone()),
                    )
                }),
        );
        if let Some(selected) = &self.selected {
            let prepared = selected.network.prepared();
            let name = &prepared.context.name;
            if matches!(selected.phase, ManagedPhase::Stopped | ManagedPhase::Failed) {
                entries.push(Entry::new(
                    icon::START,
                    format!("Start {name}"),
                    "Environment",
                    "run resume launch",
                    Target::Start,
                ));
            }
            if matches!(selected.phase, ManagedPhase::Ready | ManagedPhase::Starting) {
                entries.push(Entry::new(
                    icon::STOP,
                    format!("Stop {name}"),
                    "Environment",
                    "shut down halt",
                    Target::Stop,
                ));
            }
            entries.push(Entry::new(
                icon::REFRESH,
                "Refresh status and balances",
                "Environment",
                "reload update",
                Target::Refresh,
            ));
            if selected.phase == ManagedPhase::Ready {
                for (glyph, title, words, kind) in [
                    (
                        icon::SEND,
                        "Send tokens",
                        "transfer pay",
                        QuickKind::Transfer,
                    ),
                    (icon::MINT, "Mint tokens", "issue supply", QuickKind::Mint),
                    (icon::BURN, "Burn tokens", "destroy", QuickKind::Burn),
                    (
                        icon::COINS,
                        "Create a token",
                        "new asset",
                        QuickKind::NewToken,
                    ),
                    (
                        icon::NEW,
                        "Create an account",
                        "new user key",
                        QuickKind::NewAccount,
                    ),
                ] {
                    entries.push(Entry::new(
                        glyph,
                        title,
                        "Action",
                        words,
                        Target::Quick(kind),
                    ));
                }
            }
            let torii = prepared
                .peers
                .get(self.peer)
                .map_or(prepared.context.torii_url.as_str(), |peer| {
                    peer.torii_url.as_str()
                });
            for (title, value, what, words) in [
                ("Copy Torii URL", torii, "Torii URL", "endpoint api address"),
                (
                    "Copy network ID",
                    &prepared.context.network_id,
                    "network ID",
                    "identity",
                ),
                (
                    "Copy chain ID",
                    &prepared.context.chain_id,
                    "chain ID",
                    "identity",
                ),
                (
                    "Copy developer account",
                    &prepared.context.account_id,
                    "developer account",
                    "signer address me",
                ),
            ] {
                entries.push(Entry::new(
                    icon::ENDPOINTS,
                    title,
                    "Copy",
                    words,
                    Target::Copy {
                        value: value.to_owned(),
                        what,
                    },
                ));
            }
        }
        entries.push(Entry::new(
            icon::QUICKSTART,
            "Quickstart a new localnet",
            "Environment",
            "create start network validators",
            Target::Quickstart,
        ));
        entries.push(Entry::new(
            icon::NEW,
            "New localnet with a name…",
            "Environment",
            "create network",
            Target::NewLocalnet,
        ));
        entries.push(Entry::new(
            icon::PRIVATE,
            "New private data space…",
            "Environment",
            "create attach parent",
            Target::PrivateDataspace,
        ));
        entries
    }

    /// Accounts and tokens in the last balance read that contain the typed text.
    fn ledger_entries(&self, query: &str) -> Vec<Entry> {
        let query = query.trim().to_lowercase();
        let (Some(ledger), Some(selected)) = (&self.ledger, &self.selected) else {
            return Vec::new();
        };
        if query.len() < 2 {
            return Vec::new();
        }
        let developer = &selected.network.prepared().context.account_id;
        let tokens = ledger
            .definitions_for(developer)
            .into_iter()
            .filter(|definition| {
                definition.to_lowercase().contains(&query)
                    || ledger
                        .asset_label(definition)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|definition| {
                Entry::new(
                    icon::COINS,
                    ledger.asset_label(definition),
                    "Token",
                    definition,
                    Target::Token(definition.to_owned()),
                )
            });
        let accounts = ledger
            .account_ids()
            .filter(|account| account.to_lowercase().contains(&query))
            .map(|account| {
                Entry::new(
                    icon::ACCOUNTS,
                    if account == developer {
                        format!("{} · you", widgets::short_middle(account, 12))
                    } else {
                        widgets::short_middle(account, 12)
                    },
                    "Account",
                    account,
                    Target::Account(account.to_owned()),
                )
            });
        tokens.chain(accounts).take(LEDGER_MATCHES).collect()
    }

    /// Contract files of the open project that contain the typed text.
    fn contract_entries(&self, query: &str) -> Vec<Entry> {
        let query = query.trim().to_lowercase();
        let (Some(workspace), Some(found)) = (&self.workspace, &self.project_contracts) else {
            return Vec::new();
        };
        if self.busy || query.len() < 2 {
            return Vec::new();
        }
        let root = workspace.project_path();
        found
            .iter()
            .map(|path| (path, project::label(root, path)))
            .filter(|(_, label)| label.to_lowercase().contains(&query))
            .map(|(path, label)| {
                Entry::new(
                    icon::CONTRACTS,
                    label,
                    "Contract file",
                    "",
                    Target::Contract(path.clone()),
                )
            })
            .collect()
    }

    /// What the list shows for the typed text.
    pub(super) fn jump_results(&self, query: &str) -> Vec<Entry> {
        let mut entries = self.jump_entries();
        entries.extend(self.contract_entries(query));
        entries.extend(self.ledger_entries(query));
        let mut results = matching(entries, query);
        if self.ready()
            && let Some(record) = typed_record(query)
        {
            results.insert(0, record);
        }
        results
    }

    /// Follow one entry through the same handlers its own control uses.
    pub(super) fn jump_to(&mut self, context: &egui::Context, target: Target) {
        match target {
            Target::View(view) => self.open_view(view),
            Target::Environment(name) => self.select(name),
            Target::Quickstart => self.quickstart(),
            Target::NewLocalnet => self.localnet_dialog = Some(LocalnetDialog::new(&self.names)),
            Target::PrivateDataspace => self.private_dialog = true,
            Target::Start => self.lifecycle(true),
            Target::Stop => self.lifecycle(false),
            Target::Refresh => self.refresh_now(),
            Target::Quick(kind) => {
                self.invalidate_review();
                self.quick.kind = kind;
                self.view = View::Accounts;
            }
            Target::Copy { value, what } => widgets::copy_to_clipboard(context, value, what),
            Target::Block(height) => {
                self.view = View::Blocks;
                self.open_block(height);
            }
            Target::Transaction(hash) => self.inspect_transaction(&hash),
            Target::Account(id) => self.inspect_account(&id),
            Target::Token(id) => self.inspect_definition(&id),
            Target::Contract(path) => self.choose_project_contract(&path),
        }
    }

    /// Window-wide keys. Dialogs and open menus keep theirs.
    pub(super) fn shortcuts(&mut self, context: &egui::Context) {
        if self.dialog_open() || self.jump.is_some() || egui::Popup::is_any_open(context) {
            return;
        }
        if context.input_mut(|input| input.consume_shortcut(&OPEN)) {
            self.jump = Some(Jump::default());
            return;
        }
        if context.input_mut(|input| input.consume_shortcut(&REFRESH)) {
            self.refresh_now();
        }
        for (view, key) in View::ALL.into_iter().zip(VIEW_KEYS) {
            let shortcut = KeyboardShortcut::new(Modifiers::COMMAND, key);
            if context.input_mut(|input| input.consume_shortcut(&shortcut)) {
                self.open_view(view);
            }
        }
        // Escape steps out of the innermost open record. A focused field keeps its own Escape.
        if !context.egui_wants_keyboard_input()
            && (self.inspector_open() || (self.view == View::Blocks && self.block_view.is_some()))
            && context.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
            && !self.close_inspector()
        {
            self.block_view = None;
        }
    }

    pub(super) fn jump_window(&mut self, context: &egui::Context) {
        let Some(mut jump) = self.jump.take() else {
            return;
        };
        // A deployment review can arrive while the list is open; the review comes first.
        if self.dialog_open() {
            return;
        }
        self.find_contracts();
        let id = egui::Id::unique("mochi-jump");
        let (up, down, enter) = context.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let mut chosen = None;
        let width = (context.content_rect().width() - 64.0).clamp(280.0, 560.0);
        let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 88.0));
        let modal = egui::Modal::new(id).area(area).show(context, |ui| {
            ui.set_width(width);
            let palette = widgets::palette(ui);
            let field = ui.add(
                egui::TextEdit::singleline(&mut jump.query)
                    .hint_text("Go to a view, environment, contract, account, token, block or transaction")
                    .font(FontId::proportional(16.0))
                    .desired_width(f32::INFINITY),
            );
            if !field.has_focus() {
                field.request_focus();
            }
            if field.changed() {
                jump.highlighted = 0;
            }
            let results = self.jump_results(&jump.query);
            let last = results.len().saturating_sub(1);
            if down {
                jump.highlighted = if jump.highlighted >= last {
                    0
                } else {
                    jump.highlighted + 1
                };
            }
            if up {
                jump.highlighted = if jump.highlighted == 0 {
                    last
                } else {
                    jump.highlighted - 1
                };
            }
            jump.highlighted = jump.highlighted.min(last);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            if results.is_empty() {
                widgets::hint(
                    ui,
                    "Nothing matches. Try a view, an environment, a contract file or a block height.",
                );
            }
            egui::ScrollArea::vertical()
                .id_salt("mochi-jump-results")
                .max_height(LIST_HEIGHT.min(ui.ctx().content_rect().height() * 0.5))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (index, entry) in results.iter().enumerate() {
                        let highlighted = index == jump.highlighted;
                        let row = row(ui, entry, highlighted);
                        if highlighted && (up || down) {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() {
                            chosen = Some(entry.target.clone());
                        }
                    }
                });
            if enter && let Some(entry) = results.get(jump.highlighted) {
                chosen = Some(entry.target.clone());
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Up and Down to choose  ·  Enter to open  ·  Esc to close")
                    .small()
                    .color(palette.faint),
            );
        });
        if let Some(target) = chosen {
            self.jump_to(context, target);
        } else if !modal.should_close() {
            self.jump = Some(jump);
        }
    }
}

/// One result row; its kind sits at the right edge and the highlighted row is tinted.
fn row(ui: &mut Ui, entry: &Entry, highlighted: bool) -> egui::Response {
    let palette = widgets::palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            true,
            highlighted,
            format!("{}, {}", entry.title, entry.kind),
        )
    });
    let fill = if highlighted {
        palette.sakura_soft
    } else if response.hovered() {
        palette.inset
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(10.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let label = |ui: &mut Ui, text: RichText| {
        // The row owns the click; a selectable label would take it for text selection.
        ui.add(egui::Label::new(text).selectable(false).truncate());
    };
    let tint = if highlighted {
        palette.sakura
    } else {
        palette.muted
    };
    row.painter().text(
        rect.left_center() + Vec2::new(20.0, 0.0),
        Align2::CENTER_CENTER,
        entry.glyph,
        FontId::proportional(15.0),
        tint,
    );
    row.add_space(24.0);
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        label(ui, RichText::new(entry.kind).small().color(palette.faint));
        if let Target::View(view) = &entry.target
            && let Some(shortcut) = view_shortcut(*view)
        {
            let keys = ui.ctx().format_shortcut(&shortcut);
            label(ui, RichText::new(keys).small().color(palette.faint));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            label(ui, RichText::new(&entry.title).color(palette.text));
        });
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{render_frame, text_position};

    fn press(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    }

    fn command() -> Modifiers {
        // egui matches `COMMAND` against the platform's own command key.
        Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Modifiers::NONE
        }
    }

    #[test]
    fn every_typed_word_must_match_and_titles_come_first() {
        let entries = vec![
            Entry::new(icon::STOP, "Stop local", "Environment", "", Target::Stop),
            Entry::new(
                icon::LOGS,
                "Logs",
                "Network",
                "stopped errors",
                Target::View(View::Logs),
            ),
            Entry::new(icon::START, "Start demo", "Environment", "", Target::Start),
        ];
        let titles = |query: &str| {
            matching(entries.clone(), query)
                .into_iter()
                .map(|entry| entry.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles("stop"), ["Stop local", "Logs"]);
        assert_eq!(titles("  STOP loc "), ["Stop local"]);
        assert_eq!(titles("environment"), ["Stop local", "Start demo"]);
        assert!(titles("stop missing").is_empty());
        assert_eq!(titles("").len(), 3, "an empty search lists everything");
    }

    #[test]
    fn typed_heights_and_hashes_are_never_confused() {
        let hash = "1".repeat(64);
        let target = |query: &str| typed_record(query).map(|entry| entry.target);
        assert_eq!(target(" 42 "), Some(Target::Block(42)));
        assert_eq!(target("#7"), Some(Target::Block(7)));
        assert_eq!(target(&hash), Some(Target::Transaction(hash.clone())));
        for other in [
            "",
            "#",
            "0",
            "-1",
            "12x",
            "99999999999999999999999",
            &hash[1..],
        ] {
            assert_eq!(target(other), None, "{other}");
        }
    }

    #[test]
    fn records_and_actions_need_a_running_environment() {
        let desktop = Desktop::model("unused".into());
        assert!(desktop.jump_results("42").is_empty(), "no network to read");
        let results = desktop.jump_results("");
        assert_eq!(results.len(), View::ALL.len());
        assert!(
            results
                .iter()
                .all(|entry| matches!(entry.target, Target::View(_)))
        );
        assert!(
            desktop.jump_results("quickstart").is_empty(),
            "no workspace is open"
        );
    }

    #[test]
    fn the_list_opens_from_the_keyboard_and_follows_the_highlight() {
        let context = egui::Context::default();
        let mut desktop = Desktop::model("unused".into());
        let _ = render_frame(&context, press(Key::K, command()), &mut |ui| {
            desktop.show(ui)
        });
        assert!(desktop.jump.is_some());
        let output = render_frame(&context, Vec::new(), &mut |ui| desktop.show(ui));
        assert!(
            text_position(
                &output,
                "Up and Down to choose  ·  Enter to open  ·  Esc to close"
            )
            .is_some()
        );
        desktop.jump.as_mut().unwrap().query = "transactions".into();
        let _ = render_frame(&context, press(Key::Enter, Modifiers::NONE), &mut |ui| {
            desktop.show(ui);
        });
        assert_eq!(desktop.view, View::Transactions);
        assert!(desktop.jump.is_none() && !desktop.busy);
    }

    #[test]
    fn number_keys_change_views_but_never_behind_a_dialog() {
        let context = egui::Context::default();
        let mut desktop = Desktop::model("unused".into());
        let key = |desktop: &mut Desktop, key| {
            let _ = render_frame(&context, press(key, command()), &mut |ui| desktop.show(ui));
        };
        key(&mut desktop, Key::Num2);
        assert_eq!(desktop.view, View::Contracts);
        desktop.localnet_dialog = Some(LocalnetDialog::new(&[]));
        key(&mut desktop, Key::Num1);
        assert_eq!(desktop.view, View::Contracts);
        key(&mut desktop, Key::K);
        assert!(desktop.jump.is_none(), "a dialog keeps the keyboard");
        assert_eq!(view_shortcut(View::Logs), None);
    }
}
