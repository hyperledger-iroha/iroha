//! Navigation between signed collection pages, canonical transaction bodies and live events.
//!
//! Each panel owns its reply channel. Leaving an environment, changing validator or opening
//! another record drops the old receiver, so a late read cannot replace the new selection.

use super::{
    Desktop, UiResult, View,
    block_view::TransactionDetail,
    widgets::{self, Tone, icon},
};
use eframe::egui::{self, RichText, Ui};
use iroha_data_model::events::{EventBox, pipeline::PipelineEventBox};
use mochi_core::{
    EventStreamEvent,
    block_detail::format_utc_ms,
    developer::ManagedNetwork,
    state::inspection::{self, HistoryPage, HistoryRow, Identity, Scope},
};
use norito::json::{self, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, mpsc},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Inspector {
    browser: Option<Panel>,
    detail: Option<Panel>,
    back: VecDeque<Request>,
    hash: String,
    events: VecDeque<Observation>,
}

struct Observation {
    height: Option<u64>,
    block_hash: Option<String>,
    transaction: Option<String>,
    text: String,
}

impl Inspector {
    /// Only typed pipeline events establish the link. A free-form log line never does.
    pub(super) fn record(&mut self, event: &EventStreamEvent, transactions: &mut Vec<String>) {
        let EventStreamEvent::Event { event, .. } = event else {
            return;
        };
        let pipeline = match event.as_ref() {
            EventBox::Pipeline(item) => std::slice::from_ref(item),
            EventBox::PipelineBatch(batch) => batch.as_slice(),
            _ => return,
        };
        for item in pipeline.iter().rev().take(256).rev() {
            let observed = match item {
                PipelineEventBox::Transaction(tx) => Observation {
                    height: tx.block_height().map(|height| height.get()),
                    transaction: Some(tx.hash().to_string()),
                    block_hash: None,
                    text: super::bounded_text(&format!("Transaction {:?}", tx.status())),
                },
                PipelineEventBox::Block(block) => Observation {
                    height: Some(block.header().height().get()),
                    block_hash: Some(block.header().hash().to_string()),
                    transaction: None,
                    text: format!("Block {:?}", block.status()),
                },
                PipelineEventBox::Warning(warning) => Observation {
                    height: Some(warning.header.height().get()),
                    block_hash: Some(warning.header.hash().to_string()),
                    transaction: None,
                    text: super::bounded_text(&format!("{} · {}", warning.kind, warning.details)),
                },
                PipelineEventBox::Witness(_) => continue,
            };
            if let Some(hash) = &observed.transaction {
                transactions.push(hash.clone());
            }
            self.events.push_back(observed);
            if self.events.len() > 256 {
                self.events.pop_front();
            }
        }
    }

    pub(super) fn block_events(&self, ui: &mut Ui, height: u64, hash: &str) -> Option<Scope> {
        let mut selected = None;
        ui.collapsing("Pipeline events at this height", |ui| {
            let mut found = false;
            for event in self.events.iter().filter(|event| {
                event.height == Some(height)
                    && event.block_hash.as_deref().is_none_or(|id| id == hash)
            }) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&event.text);
                    if let Some(tx) = &event.transaction
                        && id_link(ui, tx)
                    {
                        selected = Some(Scope::Transaction(tx.clone()));
                    }
                });
                found = true;
            }
            if !found {
                widgets::hint(ui, "No matching live events retained from this validator.");
            }
        });
        selected
    }
}

#[derive(Clone)]
struct Request {
    scope: Scope,
    /// A clicked history row already has the location, even on very old pages.
    row: Option<Box<HistoryRow>>,
    history_cursor: Option<String>,
    record_cursor: Option<String>,
    balance_cursor: Option<String>,
}

impl Request {
    fn first(scope: Scope) -> Self {
        Self {
            scope,
            row: None,
            history_cursor: None,
            record_cursor: None,
            balance_cursor: None,
        }
    }

    fn read(
        &self,
        network: &ManagedNetwork,
        peer: usize,
        handle: &tokio::runtime::Handle,
    ) -> UiResult<Details> {
        let reader = network.ledger_reader(peer).map_err(|e| e.to_string())?;
        let response = handle
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(30), async {
                    if let Scope::Transaction(hash) = &self.scope {
                        let (fetched, index) = match &self.row {
                            Some(row) => row.fetch(&reader).await?,
                            None => inspection::transaction(&reader, hash).await?,
                        };
                        return Ok(Details::Transaction(Box::new(TransactionDetail::new(
                            Arc::new(fetched.block),
                            fetched.bytes,
                            index,
                            network.address_discriminant(),
                        )?)));
                    }
                    let (identity, history) = tokio::join!(
                        inspection::identity(
                            &reader,
                            &self.scope,
                            self.record_cursor.as_deref(),
                            self.balance_cursor.as_deref()
                        ),
                        inspection::history(
                            &reader,
                            &self.scope,
                            self.history_cursor.as_deref(),
                            network.address_discriminant()
                        ),
                    );
                    Ok(Details::Listing { identity, history })
                })
                .await
            })
            .map_err(|_| "The validator did not complete the read in 30 seconds.".to_owned())?;
        network.validate().map_err(|e| e.to_string())?;
        response
    }
}

enum Details {
    Listing {
        identity: UiResult<Identity>,
        history: UiResult<HistoryPage>,
    },
    Transaction(Box<TransactionDetail>),
}

struct Panel {
    request: Request,
    reading: Option<mpsc::Receiver<UiResult<Details>>>,
    data: Option<UiResult<Details>>,
    height: Option<u64>,
}

enum Action {
    Open(Scope),
    OpenRow(HistoryRow),
    Block(u64),
    Query(Request),
    Back,
}

impl Panel {
    fn show(&mut self, ui: &mut Ui, ready: bool, latest: Option<u64>) -> Option<Action> {
        let mut action = None;
        if let Some(channel) = self.reading.as_ref() {
            match channel.try_recv() {
                Ok(response) => self.data = Some(response),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading the observed validator…");
                    });
                    return None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.data = Some(Err("The read ended early.".to_owned()))
                }
            }
            self.reading = None;
        }
        let scope = &self.request.scope;
        if !ready {
            widgets::hint(
                ui,
                "Start this environment to refresh the last observation.",
            );
        } else if latest != self.height && !matches!(scope, Scope::Transaction(_)) {
            widgets::hint(
                ui,
                "New blocks have arrived. Refresh for the latest records.",
            );
        }
        match self.data.as_mut()? {
            Err(error) => {
                widgets::banner(ui, Tone::Warning, error, false);
            }
            Ok(Details::Listing { identity, history }) => {
                if !matches!(scope, Scope::All) {
                    match identity {
                        Ok(record) => identity_view(ui, scope, record, &self.request, &mut action),
                        Err(error) => {
                            widgets::banner(ui, Tone::Warning, error, false);
                        }
                    }
                    ui.separator();
                    ui.heading("Transaction history");
                    if matches!(scope, Scope::Asset(_) | Scope::Definition(_)) {
                        widgets::hint(
                            ui,
                            "Shows instructions that reference this asset. Indirect changes from contracts or fees may be absent.",
                        );
                    }
                }
                match history {
                    Ok(page) => history_view(ui, page, &self.request, &mut action),
                    Err(error) => {
                        widgets::banner(ui, Tone::Warning, error, false);
                    }
                }
            }
            Ok(Details::Transaction(detail)) => {
                if ui
                    .link(format!("Open block #{}", detail.height()))
                    .clicked()
                {
                    action = Some(Action::Block(detail.height()));
                }
                if let Some(scope) = detail.show(ui) {
                    action = Some(Action::Open(scope));
                }
            }
        }
        action
    }
}

fn id_link(ui: &mut Ui, id: &str) -> bool {
    ui.link(RichText::new(widgets::short_middle(id, 8)).monospace())
        .on_hover_text(id)
        .clicked()
}

fn identity_view(
    ui: &mut Ui,
    scope: &Scope,
    identity: &Identity,
    request: &Request,
    action: &mut Option<Action>,
) {
    if let Some(row) = &identity.record {
        for (key, label) in [
            ("label", "Label"),
            ("value", "Balance"),
            ("total_quantity", "Total supply"),
            ("circulating_quantity", "Circulating"),
            ("locked_quantity", "Locked"),
            ("mintable", "Mintability"),
            ("owning_domain", "Domain"),
            ("owning_dataspace", "Data space"),
        ] {
            if let Some(value) = row.get(key).filter(|value| !value.is_null()) {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| json::to_json(value).unwrap_or_default());
                widgets::copy_field(ui, label, &text);
            }
        }
        for (key, label) in [
            ("owned_by", "Owner"),
            ("account_id", "Holder"),
            ("definition_id", "Token"),
        ] {
            if let Some(id) = row.get(key).and_then(Value::as_str) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    if id_link(ui, id) {
                        *action = Some(Action::Open(if key == "definition_id" {
                            Scope::Definition(id.to_owned())
                        } else {
                            Scope::Account(id.to_owned())
                        }));
                    }
                    widgets::copy_button(ui, id, label);
                });
            }
        }
        ui.collapsing("Current record and metadata", |ui| {
            if let Ok(text) = json::to_json_pretty(row) {
                widgets::code_block(ui, &text, "record");
            }
        });
    } else if let Some(next) = &identity.record_next {
        widgets::hint(
            ui,
            "This part of the ledger did not contain the current record. More pages are available.",
        );
        if ui.button("Continue record search").clicked() {
            *action = Some(Action::Query(Request {
                record_cursor: Some(next.clone()),
                ..request.clone()
            }));
        }
    } else {
        widgets::hint(
            ui,
            "No current record is visible to this reader. Historical transactions may still be available.",
        );
    }
    if !matches!(scope, Scope::Account(_) | Scope::Definition(_)) {
        return;
    }
    let account = matches!(scope, Scope::Account(_));
    ui.heading(if account { "Balances" } else { "Holders" });
    for row in &identity.balances {
        let text = |key| row.get(key).and_then(Value::as_str);
        ui.horizontal_wrapped(|ui| {
            if let Some(id) = text(if account {
                "definition_id"
            } else {
                "account_id"
            }) && id_link(ui, id)
            {
                *action = Some(Action::Open(if account {
                    Scope::Definition(id.into())
                } else {
                    Scope::Account(id.into())
                }));
            }
            if let Some(asset) = text("id") {
                let value = row.get("value").map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| json::to_json(v).unwrap_or_default())
                });
                if ui
                    .link(value.as_deref().unwrap_or("Open balance"))
                    .on_hover_text(asset)
                    .clicked()
                {
                    *action = Some(Action::Open(Scope::Asset(asset.into())));
                }
                if let Some((_, scope)) = asset.rsplit_once("#dataspace:") {
                    ui.label(format!("Data space {scope}"));
                }
            }
        });
    }
    if let Some(next) = &identity.next {
        if ui.button("Next balances").clicked() {
            *action = Some(Action::Query(Request {
                balance_cursor: Some(next.clone()),
                ..request.clone()
            }));
        }
    } else if identity.balances.is_empty() {
        widgets::hint(ui, "No balances on this page.");
    }
}

fn history_view(ui: &mut Ui, page: &HistoryPage, request: &Request, action: &mut Option<Action>) {
    let palette = widgets::palette(ui);
    if page.rows.is_empty() {
        widgets::hint(
            ui,
            if page.next.is_some() {
                "No matches in this part of the ledger. Continue to older transactions."
            } else {
                "No matching transactions in the remaining visible history."
            },
        );
    }
    for row in &page.rows {
        ui.horizontal_wrapped(|ui| {
            match row.applied {
                Some(true) => widgets::pill(ui, "Applied", palette.matcha, palette.matcha_soft),
                Some(false) => widgets::pill(ui, "Rejected", palette.aka, palette.aka_soft),
                None => widgets::pill(ui, "Unknown", palette.muted, palette.inset),
            };
            if id_link(ui, &row.hash) {
                *action = Some(Action::OpenRow(row.clone()));
            }
            widgets::copy_button(ui, &row.hash, "transaction hash");
            if ui
                .link(format!("#{}", row.height))
                .on_hover_text("Open block")
                .clicked()
            {
                *action = Some(Action::Block(row.height.get()));
            }
            if let Some(account) = &row.authority {
                ui.label("by");
                if id_link(ui, account) {
                    *action = Some(Action::Open(Scope::Account(account.clone())));
                }
            }
            if let Some(ms) = row.timestamp_ms {
                ui.label(
                    RichText::new(format_utc_ms(ms))
                        .small()
                        .color(palette.muted),
                );
            }
        });
        ui.separator();
    }
    if let Some(next) = &page.next
        && ui.button("Older transactions").clicked()
    {
        *action = Some(Action::Query(Request {
            history_cursor: Some(next.clone()),
            ..request.clone()
        }));
    }
}

impl Desktop {
    fn read_inspector(&self, request: Request) -> Panel {
        let mut panel = Panel {
            request,
            reading: None,
            data: None,
            height: self.latest_height,
        };
        if let Scope::Transaction(hash) = &panel.request.scope
            && let Some(detail) = self.opened_transaction(hash)
        {
            panel.data = Some(detail.map(Box::new).map(Details::Transaction));
            return panel;
        }
        if let (Some(selected), Some(runtime)) = (&self.selected, &self.runtime)
            && self.ready()
        {
            let handle = runtime.handle().clone();
            let network = selected.network.clone();
            let peer = self.peer;
            let (tx, rx) = mpsc::channel();
            panel.reading = Some(rx);
            let request = panel.request.clone();
            let waker = self.sender.waker.clone();
            std::thread::spawn(move || {
                let _ = tx.send(request.read(&network, peer, &handle));
                waker.wake();
            });
        } else {
            panel.data = Some(Err(
                "This validator is unavailable. Start the environment and retry.".into(),
            ));
        }
        panel
    }

    pub(super) fn inspect_account(&mut self, id: &str) {
        self.inspect(Scope::Account(id.to_owned()));
    }

    pub(super) fn inspect_asset(&mut self, id: &str) {
        self.inspect(Scope::Asset(id.to_owned()));
    }

    pub(super) fn inspect_definition(&mut self, id: &str) {
        self.inspect(Scope::Definition(id.to_owned()));
    }

    pub(super) fn inspect_transaction(&mut self, hash: &str) {
        self.inspect(Scope::Transaction(hash.trim().to_owned()));
    }

    pub(super) fn inspect(&mut self, scope: Scope) {
        self.inspector.back.clear();
        self.inspector.detail = Some(self.read_inspector(Request::first(scope)));
    }

    fn follow(&mut self, action: Action) {
        let request = match action {
            Action::Block(height) => {
                self.view = View::Blocks;
                self.open_block(height);
                if let Some(Ok(Details::Transaction(detail))) =
                    self.inspector.detail.take().and_then(|panel| panel.data)
                    && let Some(view) = &mut self.block_view
                {
                    detail.fill_block(view);
                }
                self.inspector.back.clear();
                return;
            }
            Action::Back => {
                if let Some(previous) = self.inspector.back.pop_back() {
                    self.inspector.detail = Some(self.read_inspector(previous));
                }
                return;
            }
            Action::Open(scope) => Request::first(scope),
            Action::OpenRow(row) => {
                let mut request = Request::first(Scope::Transaction(row.hash.clone()));
                request.row = Some(Box::new(row));
                request
            }
            Action::Query(request) => {
                let browser = matches!(request.scope, Scope::All);
                let panel = self.read_inspector(request);
                if browser {
                    self.inspector.browser = Some(panel);
                } else {
                    self.inspector.detail = Some(panel);
                }
                return;
            }
        };
        if let Some(previous) = self.inspector.detail.take() {
            self.inspector.back.push_back(previous.request);
            if self.inspector.back.len() > 16 {
                self.inspector.back.pop_front();
            }
        }
        self.inspector.detail = Some(self.read_inspector(request));
    }

    pub(super) fn transactions(&mut self, ui: &mut Ui) {
        widgets::page_title(
            ui,
            "Transactions",
            "Browse committed history or look up an original transaction hash.",
        );
        let ready = self.ready();
        let kept = self.inspector.browser.as_ref().is_some_and(|panel| {
            matches!(
                panel.data,
                Some(Ok(Details::Listing { history: Ok(_), .. }))
            )
        });
        if !ready && !kept {
            // An unfinished or failed read has nothing to show; the next start reads afresh.
            self.inspector.browser = None;
            self.network_prompt(
                ui,
                icon::COINS,
                "An environment's committed transactions are listed here, newest first.",
            );
            return;
        }
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let hash = ui.add(
                egui::TextEdit::singleline(&mut self.inspector.hash)
                    .hint_text("Transaction hash")
                    .desired_width(350.0),
            );
            let lookup = ui
                .add_enabled(
                    ready && !self.inspector.hash.trim().is_empty(),
                    egui::Button::new("Look up"),
                )
                .clicked();
            if lookup
                || (ready
                    && hash.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !self.inspector.hash.trim().is_empty())
            {
                self.inspect_transaction(&self.inspector.hash.clone());
            }
            let idle = self
                .inspector
                .browser
                .as_ref()
                .is_none_or(|panel| panel.reading.is_none());
            if ready
                && (self.inspector.browser.is_none()
                    || ui
                        .add_enabled(idle, egui::Button::new("Show latest"))
                        .clicked())
            {
                action = Some(Action::Query(Request::first(Scope::All)));
            }
        });
        widgets::card(ui, |ui| {
            if let Some(panel) = &mut self.inspector.browser
                && let Some(clicked) = panel.show(ui, ready, self.latest_height)
            {
                action = Some(clicked);
            }
        });
        if let Some(action) = action {
            self.follow(action);
        }
    }

    /// Whether an account, balance, token or transaction record is open.
    pub(super) fn inspector_open(&self) -> bool {
        self.inspector.detail.is_some()
    }

    /// Close the open record and its back history; returns whether one was open.
    pub(super) fn close_inspector(&mut self) -> bool {
        self.inspector.back.clear();
        self.inspector.detail.take().is_some()
    }

    pub(super) fn inspector_window(&mut self, context: &egui::Context) {
        let ready = self.ready();
        let Some(panel) = self.inspector.detail.as_mut() else {
            return;
        };
        let (title, id) = match &panel.request.scope {
            Scope::Account(id) => ("Account", id),
            Scope::Asset(id) => ("Balance", id),
            Scope::Definition(id) => ("Asset definition", id),
            Scope::Transaction(hash) => ("Transaction", hash),
            Scope::All => return,
        };
        let id = id.clone();
        let mut open = true;
        let mut action = None;
        egui::Window::new(title)
            .id(egui::Id::unique("ledger-inspector"))
            .open(&mut open)
            .default_size([700.0, 500.0])
            .vscroll(true)
            .show(context, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if !self.inspector.back.is_empty() && ui.button("‹ Back").clicked() {
                        action = Some(Action::Back);
                    }
                    if ui
                        .add_enabled(
                            ready && panel.reading.is_none(),
                            egui::Button::new("Refresh"),
                        )
                        .clicked()
                    {
                        action = Some(Action::Query(Request {
                            row: panel.request.row.clone(),
                            ..Request::first(panel.request.scope.clone())
                        }));
                    }
                    ui.label(format!("Validator {}", self.peer + 1));
                });
                widgets::copy_field(ui, title, &id);
                if let Some(clicked) = panel.show(ui, ready, self.latest_height) {
                    action = Some(clicked);
                }
                if matches!(panel.request.scope, Scope::Transaction(_)) {
                    ui.separator();
                    ui.heading("Live pipeline events");
                    let mut found = false;
                    for event in self.inspector.events.iter().filter(|event| {
                        event
                            .transaction
                            .as_deref()
                            .is_some_and(|hash| hash.eq_ignore_ascii_case(&id))
                    }) {
                        ui.label(&event.text);
                        found = true;
                    }
                    if !found {
                        widgets::hint(ui, "No matching events retained from this validator.");
                    }
                }
            });
        if !open {
            self.close_inspector();
        } else if let Some(action) = action {
            self.follow(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{click_label, render_frame, text_position};
    use super::*;
    use iroha_data_model::events::pipeline::{BlockEvent, BlockStatus};
    use mochi_core::{EventCategory, EventSummary, block_detail::sample_block};
    use std::{num::NonZeroU64, path::PathBuf};

    fn desktop() -> Desktop {
        Desktop::model(PathBuf::from("unused"))
    }

    #[test]
    fn a_failed_history_read_gives_way_to_start_when_the_environment_stops() {
        use crate::gui::{attachment_tests, inspect_workspace};
        let (_temporary, workspace, runtime) = attachment_tests::workspace();
        let _network = attachment_tests::prepare_selected(&workspace, &runtime);
        let mut app = Desktop::model(workspace.project_path().into());
        app.replace_workspace(inspect_workspace(workspace).unwrap());
        app.inspector.browser = Some(Panel {
            request: Request::first(Scope::All),
            reading: None,
            data: Some(Ok(Details::Listing {
                identity: Err("not read".into()),
                history: Err("connection refused".into()),
            })),
            height: None,
        });
        let output = render_frame(&egui::Context::default(), Vec::new(), &mut |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.transactions(ui));
        });
        let start = format!("{}  Start original", icon::START);
        assert!(text_position(&output, &start).is_some());
        assert!(text_position(&output, "connection refused").is_none());
        assert!(app.inspector.browser.is_none(), "a start reads afresh");
    }

    #[test]
    fn links_open_scoped_history_and_forget_it_on_validator_change() {
        let mut app = desktop();
        app.inspect_account("alice");
        assert!(matches!(
            app.inspector.detail.as_ref().unwrap().request.scope,
            Scope::Account(_)
        ));
        app.inspect_asset("x#alice");
        assert!(matches!(
            app.inspector.detail.as_ref().unwrap().request.scope,
            Scope::Asset(_)
        ));
        app.inspect_definition("x");
        app.follow(Action::Open(Scope::Transaction("original".into())));
        app.follow(Action::Back);
        assert!(matches!(
            app.inspector.detail.as_ref().unwrap().request.scope,
            Scope::Definition(_)
        ));
        app.inspect_transaction(" abc ");
        assert_eq!(
            app.inspector.detail.as_ref().unwrap().request.scope,
            Scope::Transaction("abc".into())
        );
        app.follow(Action::Block(43));
        assert_eq!(app.view, View::Blocks);
        assert_eq!(app.block_view.as_ref().unwrap().height, 43);
        app.inspect_account("bob");
        app.observe_peer(1);
        assert!(app.inspector.detail.is_none());
        assert!(app.inspector.back.is_empty());
    }

    #[test]
    fn a_late_reply_cannot_repopulate_a_different_identity() {
        let mut app = desktop();
        app.inspect_account("alice");
        let (tx, rx) = mpsc::channel();
        app.inspector.detail.as_mut().unwrap().reading = Some(rx);
        app.inspect_account("bob");
        assert!(tx.send(Err("stale".into())).is_err());
        let ctx = egui::Context::default();
        let mut draw = |ui: &mut Ui| app.inspector_window(ui.ctx());
        render_frame(&ctx, vec![], &mut draw);
        let output = render_frame(&ctx, vec![], &mut draw);
        assert!(text_position(&output, "bob").is_some());
        assert!(text_position(&output, "stale").is_none());
    }

    #[test]
    fn paged_history_links_a_rejection_to_its_exact_input_and_exposes_supply() {
        let mut panel = Panel {
            request: Request::first(Scope::Definition("token".into())),
            reading: None,
            data: Some(Ok(Details::Listing {
                identity: Ok(Identity {
                    record: Some(
                        norito::json!({"id":"token","total_quantity":"19.2500","owned_by":"alice"}),
                    ),
                    record_next: None,
                    balances: vec![
                        norito::json!({"id":"token#bob","account_id":"bob","value":"2.3"}),
                    ],
                    next: Some("next-balances".into()),
                }),
                history: Ok(HistoryPage {
                    rows: vec![inspection::HistoryRow {
                        hash: "original".into(),
                        height: NonZeroU64::new(9).unwrap(),
                        index: 1,
                        block_hash: None,
                        authority: Some("alice".into()),
                        timestamp_ms: None,
                        applied: Some(false),
                    }],
                    next: Some("next-transactions".into()),
                }),
            })),
            height: Some(9),
        };
        let context = egui::Context::default();
        let mut action = None;
        let mut draw = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                if let Some(selected) = panel.show(ui, true, Some(9)) {
                    action = Some(selected);
                }
            });
        };
        let output = render_frame(&context, vec![], &mut draw);
        for label in ["19.2500", "Rejected", "Next balances", "Older transactions"] {
            assert!(text_position(&output, label).is_some(), "{label}");
        }
        click_label(&context, "original", &mut draw);
        assert!(matches!(&action, Some(Action::OpenRow(row)) if row.hash == "original"));
        let mut desktop = desktop();
        desktop.follow(action.unwrap());
        let request = &desktop.inspector.detail.as_ref().unwrap().request;
        assert_eq!(request.scope, Scope::Transaction("original".into()));
        assert_eq!(request.row.as_ref().unwrap().index, 1);
    }

    #[test]
    fn only_typed_pipeline_events_are_retained_and_their_count_is_bounded() {
        let mut inspector = Inspector::default();
        let block = sample_block(Ok(Default::default()), vec![]);
        let event = PipelineEventBox::Block(BlockEvent {
            header: block.header(),
            status: BlockStatus::Applied,
        });
        let mut links = Vec::new();
        inspector.record(
            &EventStreamEvent::Text {
                text: "Block #5".into(),
            },
            &mut links,
        );
        assert!(links.is_empty());
        assert!(inspector.events.is_empty());
        inspector.record(
            &EventStreamEvent::Event {
                event: Arc::new(EventBox::PipelineBatch(vec![event; 300])),
                summary: EventSummary {
                    category: EventCategory::Pipeline,
                    label: "test".into(),
                    detail: None,
                },
                raw_len: 1,
            },
            &mut links,
        );
        assert!(links.is_empty());
        assert_eq!(inspector.events.len(), 256);
        assert_eq!(inspector.events[0].height, Some(1));
        assert_eq!(
            inspector.events[0].block_hash,
            Some(block.hash().to_string())
        );

        use iroha_data_model::{
            events::pipeline::{TransactionEvent, TransactionStatus},
            transaction::TransactionEntrypoint,
        };
        let Some(TransactionEntrypoint::External(signed)) = block.network_entrypoints().next()
        else {
            panic!("the fixture contains a signed transaction");
        };
        let hash = signed.hash();
        let input = block
            .network_entrypoints()
            .next()
            .unwrap()
            .hash()
            .to_string();
        assert_eq!(input, hash.to_string());
        inspector.record(
            &EventStreamEvent::Event {
                event: Arc::new(EventBox::Pipeline(PipelineEventBox::Transaction(
                    TransactionEvent {
                        hash,
                        block_height: NonZeroU64::new(1),
                        lane_id: Default::default(),
                        dataspace_id: Default::default(),
                        status: TransactionStatus::Approved,
                    },
                ))),
                summary: EventSummary {
                    category: EventCategory::Pipeline,
                    label: "test".into(),
                    detail: None,
                },
                raw_len: 1,
            },
            &mut links,
        );
        assert_eq!(links, std::slice::from_ref(&input));
        assert_eq!(
            inspector.events.back().unwrap().transaction.as_deref(),
            Some(input.as_str())
        );
    }
}
