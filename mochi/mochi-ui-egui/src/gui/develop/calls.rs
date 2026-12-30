//! Exact-instance contract inspection, schema-driven arguments and original-call recovery.

mod arguments;

use self::arguments::{Field, default_arguments, fields};
use super::{Desktop, Message, icon, widgets};
use crate::gui::{CallPrefill, UiResult};
use eframe::egui::{self, RichText, Ui};
use iroha_data_model::{
    prelude::Quantity,
    smart_contract::manifest::{EntryPointKind, EntrypointAuthorizationV1, EntrypointDescriptor},
};
use mochi_core::developer::{CallRecovery, ContractInstance, DeveloperWorkspace};
use std::{collections::VecDeque, path::Path, sync::Arc};

const HISTORY_LIMIT: usize = 16;
const HISTORY_CHARS: usize = 4096;

pub(in crate::gui) struct ContractInspection {
    instance: Arc<ContractInstance>,
    pending: UiResult<Option<CallRecovery>>,
}

/// One completed read, call or recovery. Only the current result is retained in full.
pub(in crate::gui) struct Invocation {
    pub(in crate::gui) mutated: bool,
    title: String,
    address: String,
    arguments: String,
    pub(in crate::gui) result: UiResult<String>,
    hashes: Vec<(&'static str, String)>,
    recovery: Option<CallRecovery>,
    resumed: bool,
}

impl Default for Invocation {
    fn default() -> Self {
        Self {
            mutated: false,
            title: String::new(),
            address: String::new(),
            arguments: String::new(),
            result: Ok(String::new()),
            hashes: Vec::new(),
            recovery: None,
            resumed: false,
        }
    }
}

enum Target {
    Current(Arc<ContractInstance>),
    Retained(CallRecovery),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Read,
    Applied,
    Unconfirmed,
    Error,
}

struct HistoryEntry {
    title: String,
    address: String,
    arguments: String,
    status: Status,
    text: String,
    hashes: Vec<(&'static str, String)>,
}

fn excerpt(text: &str) -> String {
    let mut chars = text.chars();
    let mut clipped: String = chars.by_ref().take(HISTORY_CHARS).collect();
    if chars.next().is_some() {
        clipped.push('…');
    }
    clipped
}

fn kind_name(entry: &EntrypointDescriptor) -> &'static str {
    match entry.kind {
        EntryPointKind::View => "View",
        EntryPointKind::Kotoage => "Call",
        EntryPointKind::Hajimari => "Initialize",
        EntryPointKind::Kaizen => "Upgrade",
    }
}

/// Application state for one selected environment. The history never crosses a generation change.
pub(in crate::gui) struct CallForm {
    pub(in crate::gui) alias: String,
    pub(in crate::gui) instance: Option<Arc<ContractInstance>>,
    pub(in crate::gui) deployed_alias: Option<(String, String)>,
    expected_deployment: Option<String>,
    pub(in crate::gui) entrypoint: String,
    pub(in crate::gui) arguments: String,
    pub(in crate::gui) output: Option<UiResult<String>>,
    pub(in crate::gui) reviewing: bool,
    pub(in crate::gui) reveal: bool,
    load_requested: bool,
    fields: Option<Vec<Field>>,
    field_error: Option<String>,
    max_fee: String,
    recovery: Option<CallRecovery>,
    recovery_path: String,
    history: VecDeque<HistoryEntry>,
    showing_invocation: bool,
}

impl Default for CallForm {
    fn default() -> Self {
        Self {
            alias: String::new(),
            instance: None,
            deployed_alias: None,
            expected_deployment: None,
            entrypoint: String::new(),
            arguments: "{}".into(),
            output: None,
            reviewing: false,
            reveal: false,
            load_requested: false,
            fields: None,
            field_error: None,
            max_fee: "100".into(),
            recovery: None,
            recovery_path: String::new(),
            history: VecDeque::new(),
            showing_invocation: false,
        }
    }
}

impl CallForm {
    pub(in crate::gui) fn open_alias(&mut self, alias: String) {
        *self = Self {
            alias,
            load_requested: true,
            history: std::mem::take(&mut self.history),
            deployed_alias: self.deployed_alias.take(),
            ..Self::default()
        };
    }

    pub(in crate::gui) fn deployed(&mut self, prefill: CallPrefill) {
        self.open_alias(prefill.alias.clone());
        self.expected_deployment = Some(prefill.deployment_hash.clone());
        self.deployed_alias = Some((prefill.alias, prefill.deployment_hash));
        if let (Some(entrypoint), Some(arguments)) = (prefill.entrypoint, prefill.arguments) {
            self.entrypoint = entrypoint;
            self.arguments = arguments;
        }
    }

    pub(super) fn inspect_receipt(&mut self) {
        if let Some((alias, hash)) = self.deployed_alias.clone() {
            self.open_alias(alias);
            self.expected_deployment = Some(hash);
            self.reveal = true;
        }
    }

    pub(in crate::gui) fn loaded(&mut self, result: UiResult<ContractInspection>) {
        self.load_requested = false;
        let inspection = match result {
            Ok(inspection) => inspection,
            Err(error) => {
                self.output = Some(Err(error));
                return;
            }
        };
        let instance = inspection.instance;
        if self
            .expected_deployment
            .as_ref()
            .is_some_and(|hash| *hash != instance.deployment_hash)
        {
            self.output = Some(Err("The alias now points to another deployment. Select the current instance to inspect its interface.".into()));
            return;
        }
        self.alias = instance.alias.clone();
        let preferred = instance
            .entrypoints
            .iter()
            .find(|entry| entry.name == self.entrypoint)
            .or_else(|| {
                instance
                    .entrypoints
                    .iter()
                    .find(|entry| entry.kind == EntryPointKind::View)
            })
            .or_else(|| instance.entrypoints.first());
        if let Some(entry) = preferred {
            self.select(entry, default_arguments(entry));
        }
        self.instance = Some(instance);
        match inspection.pending {
            Ok(pending) => self.recovery = pending,
            Err(error) => {
                self.output = Some(Err(format!("Could not check the previous call. {error}")))
            }
        }
    }

    fn select(&mut self, entry: &EntrypointDescriptor, arguments: String) {
        self.entrypoint = entry.name.clone();
        self.fields = fields(entry, &arguments);
        self.arguments = arguments;
        self.field_error = None;
        self.reviewing = false;
        self.output = None;
    }

    pub(in crate::gui) fn inspected(&mut self, result: UiResult<CallRecovery>) {
        self.reviewing = false;
        self.showing_invocation = false;
        match result {
            Ok(original) => {
                self.output = None;
                self.recovery = Some(original);
                self.recovery_path.clear();
            }
            Err(error) => self.output = Some(Err(error)),
        }
    }

    pub(in crate::gui) fn record(&mut self, invocation: Invocation) {
        let Invocation {
            title,
            address,
            arguments,
            result,
            hashes,
            recovery,
            resumed,
            mutated,
        } = invocation;
        let status = match &result {
            Ok(_) if mutated => Status::Applied,
            Ok(_) => Status::Read,
            Err(_) if recovery.is_some() => Status::Unconfirmed,
            Err(_) => Status::Error,
        };
        if let Some(original) = recovery {
            self.recovery = Some(original);
        } else if resumed && result.is_ok() {
            self.recovery = None;
        }
        self.history.push_front(HistoryEntry {
            title: excerpt(&title),
            address,
            arguments: excerpt(&arguments),
            status,
            text: excerpt(match &result {
                Ok(text) | Err(text) => text,
            }),
            hashes,
        });
        self.history.truncate(HISTORY_LIMIT);
        self.output = Some(result);
        self.showing_invocation = true;
        self.reviewing = false;
    }
}

impl Desktop {
    /// Set a sample invocation only if the selected artifact declares its method and fields.
    pub(in crate::gui) fn select_call(&mut self, entrypoint: &str, arguments: &str) -> bool {
        let Some(instance) = self.call.instance.clone() else {
            return false;
        };
        let Some(entry) = instance
            .entrypoints
            .iter()
            .find(|entry| entry.name == entrypoint)
        else {
            return false;
        };
        if fields(entry, arguments).is_none() {
            return false;
        }
        self.call.select(entry, arguments.to_owned());
        true
    }

    fn load_contract(&mut self) {
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), &self.selected) else {
            return;
        };
        let network = selected.network.clone();
        let alias = self.call.alias.clone();
        self.call.load_requested = false;
        self.spawn("Loading contract", move || {
            Message::ContractLoaded(
                workspace
                    .inspect_contract(&network, &alias)
                    .map(|instance| ContractInspection {
                        pending: workspace
                            .pending_call(&network, &instance)
                            .map_err(|error| error.to_string()),
                        instance: Arc::new(instance),
                    })
                    .map_err(|error| error.to_string()),
            )
        });
    }

    fn inspect_call_journal(&mut self) {
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), &self.selected) else {
            return;
        };
        let network = selected.network.clone();
        let journal = workspace.resolve_path(Path::new(self.call.recovery_path.trim()));
        self.spawn("Reading journal", move || {
            Message::CallInspected(
                workspace
                    .inspect_call(&network, &journal)
                    .map_err(|error| error.to_string()),
            )
        });
    }

    /// Select a verified view, or submit a call only after the intervening review.
    pub(in crate::gui) fn run_contract(&mut self) {
        let Some(instance) = self.call.instance.clone() else {
            return;
        };
        let Some(entry) = instance
            .entrypoints
            .iter()
            .find(|entry| entry.name == self.call.entrypoint)
        else {
            return;
        };
        let mutate = entry.kind != EntryPointKind::View;
        if mutate != self.call.reviewing
            || self.call.field_error.is_some()
            || (mutate && self.call.recovery.is_some())
        {
            return;
        }
        self.execute_invocation(Target::Current(instance));
    }

    fn execute_invocation(&mut self, target: Target) {
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), &self.selected) else {
            return;
        };
        if self.busy || !self.ready() {
            return;
        }
        let network = selected.network.clone();
        let entrypoint = self.call.entrypoint.clone();
        let arguments = self.call.arguments.clone();
        let max_fee = self.call.max_fee.clone();
        let resumed = matches!(target, Target::Retained(_));
        let mutated = resumed || self.call.reviewing;
        self.call.reviewing = false;
        self.call.output = None;
        self.spawn(
            if mutated {
                "Calling contract"
            } else {
                "Running view"
            },
            move || {
                let mut invocation = Invocation {
                    mutated,
                    resumed,
                    ..Default::default()
                };
                let report = match target {
                    Target::Retained(original) => {
                        invocation.address = original.address.clone();
                        invocation.arguments = original.arguments.clone();
                        invocation.title =
                            format!("Resume · {} · {}", original.alias, original.entrypoint);
                        workspace.resume_call(&network, &original)
                    }
                    Target::Current(instance) => {
                        invocation.address = instance.address.clone();
                        invocation.arguments = arguments.clone();
                        let kind = if mutated { "Call" } else { "View" };
                        invocation.title = format!("{kind} · {} · {entrypoint}", instance.alias);
                        if !mutated {
                            invocation.result = workspace
                                .view_contract(&network, &instance, &entrypoint, &arguments)
                                .and_then(|view| Ok(norito::json::to_string_pretty(&view.result)?))
                                .map_err(|error| error.to_string());
                            return Message::ContractResult(Box::new(invocation));
                        }
                        workspace.call_contract(
                            &network,
                            &instance,
                            &entrypoint,
                            &arguments,
                            &max_fee,
                        )
                    }
                };
                invocation.result = match report {
                    Ok(report) => {
                        let mut lines = vec![format!(
                            "{} · {} on {}",
                            invocation.title, report.status, report.context
                        )];
                        if let Some(receipt) = report.receipt {
                            for (label, step) in [
                                ("Permission grant", receipt.grant.as_ref()),
                                ("Call", Some(&receipt.call)),
                            ] {
                                if let Some(step) = step {
                                    invocation.hashes.push((label, step.hash.clone()));
                                    let charge = step.charge.as_ref().map_or_else(
                                        || "fee receipt unavailable".to_owned(),
                                        |fee| {
                                            format!(
                                                "{} {} paid · {} gas",
                                                fee.fee_amount, fee.fee_asset, fee.gas_used
                                            )
                                        },
                                    );
                                    lines.push(format!(
                                        "{label} · block {} · {charge}",
                                        step.block_height
                                    ));
                                }
                            }
                        }
                        lines.push(format!("Journal · {}", report.journal.display()));
                        Ok(lines.join("\n"))
                    }
                    Err(error) => {
                        let mut text = error.to_string();
                        if let Some(path) = DeveloperWorkspace::pending_call_journal(&error) {
                            match workspace.inspect_call(&network, path) {
                                Ok(recovery) => {
                                    if let Some(hash) = &recovery.grant_hash {
                                        invocation.hashes.push(("Signed grant", hash.clone()));
                                    }
                                    invocation
                                        .hashes
                                        .push(("Signed call", recovery.hash.clone()));
                                    invocation.recovery = Some(recovery);
                                }
                                Err(cause) => text.push_str(&format!(
                                    "\nCould not read the original call. {cause}"
                                )),
                            }
                        }
                        Err(text)
                    }
                };
                Message::ContractResult(Box::new(invocation))
            },
        );
    }

    pub(super) fn contract_calls(&mut self, ui: &mut Ui) {
        let ready = self.ready() && !self.busy;
        let mut inspect_hash = None;
        let card = widgets::card(ui, |ui| {
            widgets::card_title(ui, icon::CONTRACTS, "Deployed contracts");
            if !self.ready() {
                widgets::hint(
                    ui,
                    "Start the environment to inspect a contract, call it or read its state.",
                );
            }
            ui.add_enabled_ui(ready, |ui| {
                self.contract_picker(ui);
                if let Some(instance) = self.call.instance.clone() {
                    self.contract_methods(ui, &instance, &mut inspect_hash);
                }
                self.call_recovery(ui, &mut inspect_hash);
            });
            self.invocation_results(ui, &mut inspect_hash);
        });
        if std::mem::take(&mut self.call.reveal) {
            card.response.scroll_to_me(Some(egui::Align::Min));
        }
        if let Some(hash) = inspect_hash {
            self.inspect_transaction(&hash);
        } else if self.call.load_requested && ready && !self.busy {
            self.load_contract();
        }
    }

    fn contract_picker(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            if let Some(Ok(saved)) = &self.saved_deployments {
                egui::ComboBox::from_id_salt("callable-aliases")
                    .selected_text("Saved instances")
                    .show_ui(ui, |ui| {
                        let mut any = false;
                        for deployment in saved.iter().filter(|item| item.has_receipt) {
                            any = true;
                            let name = deployment.alias.to_string();
                            if ui
                                .selectable_label(self.call.alias == name, &name)
                                .clicked()
                            {
                                chosen = Some(name);
                            }
                        }
                        if !any {
                            widgets::hint(ui, "No completed deployments.");
                        }
                    });
            }
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.call.alias)
                        .hint_text("Contract alias")
                        .desired_width(245.0),
                )
                .changed()
            {
                self.call.open_alias(self.call.alias.clone());
                self.call.load_requested = false;
            }
            let label = if self.call.instance.is_some() {
                "Refresh interface"
            } else {
                "Inspect contract"
            };
            if ui
                .add_enabled(!self.call.alias.trim().is_empty(), egui::Button::new(label))
                .clicked()
            {
                chosen = Some(self.call.alias.trim().into());
            }
        });
        if let Some(alias) = chosen {
            self.call.open_alias(alias);
        }
    }

    fn contract_methods(
        &mut self,
        ui: &mut Ui,
        instance: &ContractInstance,
        inspect_hash: &mut Option<String>,
    ) {
        let palette = widgets::palette(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&instance.name).strong());
            widgets::pill(
                ui,
                "Verified interface",
                palette.matcha,
                palette.matcha_soft,
            );
            if ui.link("Deployment transaction").clicked() {
                *inspect_hash = Some(instance.deployment_hash.clone());
            }
        });
        widgets::copy_field(ui, "Address", &instance.address);
        widgets::copy_field(ui, "Code hash", &instance.code_hash);
        if !instance.states.is_empty() {
            egui::CollapsingHeader::new(format!("Declared state · {}", instance.states.len()))
                .id_salt(&instance.address)
                .show(ui, |ui| {
                    widgets::hint(
                        ui,
                        "Run a view below to read values exposed by this contract.",
                    );
                    for state in &instance.states {
                        ui.monospace(format!("{} · {}", state.name, state.type_name));
                    }
                });
        }
        self.sample_call_controls(ui);
        ui.add_space(4.0);
        for (view, title) in [(true, "Read-only views"), (false, "State-changing calls")] {
            if !instance
                .entrypoints
                .iter()
                .any(|entry| (entry.kind == EntryPointKind::View) == view)
            {
                continue;
            }
            ui.label(widgets::eyebrow(palette, title));
            ui.horizontal_wrapped(|ui| {
                for entry in instance
                    .entrypoints
                    .iter()
                    .filter(|entry| (entry.kind == EntryPointKind::View) == view)
                {
                    let label = if matches!(
                        entry.kind,
                        EntryPointKind::Hajimari | EntryPointKind::Kaizen
                    ) {
                        format!("{} · {}", entry.name, kind_name(entry))
                    } else {
                        entry.name.clone()
                    };
                    if ui
                        .selectable_label(self.call.entrypoint == entry.name, label)
                        .clicked()
                        && self.call.entrypoint != entry.name
                    {
                        self.call.select(entry, default_arguments(entry));
                    }
                }
            });
        }
        let Some(entry) = instance
            .entrypoints
            .iter()
            .find(|entry| entry.name == self.call.entrypoint)
        else {
            widgets::hint(ui, "No callable methods in this interface.");
            return;
        };
        ui.separator();
        let access = match &entry.authorization {
            EntrypointAuthorizationV1::Anyone => "Anyone".into(),
            EntrypointAuthorizationV1::Permission(permission) => format!("Requires {permission}"),
            EntrypointAuthorizationV1::RuntimeLifecycle => "Lifecycle permission".into(),
        };
        ui.label(
            RichText::new(format!(
                "{} · {} → {} · {access}",
                kind_name(entry),
                entry.name,
                entry.return_type.as_deref().unwrap_or("()")
            ))
            .strong(),
        );
        let is_view = entry.kind == EntryPointKind::View;
        let fee_label = self
            .ledger
            .as_ref()
            .map(|ledger| ledger.asset_label(&instance.fee_asset))
            .unwrap_or_else(|| instance.fee_asset.clone());
        if !self.call.reviewing {
            self.call.edit_arguments(ui, entry);
            let valid = self.call.field_error.is_none();
            if is_view {
                if ui
                    .add_enabled(valid, widgets::primary_button(palette, "Run view"))
                    .on_hover_text("Free read. No transaction is signed.")
                    .clicked()
                {
                    self.run_contract();
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Total fee cap");
                    ui.add(egui::TextEdit::singleline(&mut self.call.max_fee).desired_width(90.0));
                    ui.label(&fee_label).on_hover_text(&instance.fee_asset);
                });
                let valid_fee = self
                    .call
                    .max_fee
                    .trim()
                    .parse::<Quantity>()
                    .is_ok_and(|fee| !fee.is_zero());
                if !valid_fee {
                    widgets::hint(ui, "Enter a positive fee cap.");
                }
                if ui
                    .add_enabled(
                        valid && valid_fee && self.call.recovery.is_none(),
                        widgets::primary_button(palette, "Review call"),
                    )
                    .clicked()
                {
                    self.call.reviewing = true;
                    self.call.output = None;
                }
            }
        } else {
            widgets::accent_card(ui, Some(palette.kinako), |ui| {
                let Some(selected) = &self.selected else {
                    return;
                };
                let context = &selected.network.prepared().context;
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {}",
                        context.name, instance.alias, entry.name
                    ))
                    .strong(),
                );
                widgets::copy_field(ui, "Payer", &context.account_id);
                widgets::copy_field(ui, "Contract", &instance.address);
                widgets::code_block(ui, &self.call.arguments, "call arguments");
                ui.label(format!(
                    "At most {} {fee_label} in total",
                    self.call.max_fee.trim()
                ));
                widgets::copy_field(ui, "Fee asset", &instance.fee_asset);
                if entry.authorization == EntrypointAuthorizationV1::RuntimeLifecycle {
                    widgets::hint(
                        ui,
                        "This cap includes any required permission grant to your account. The grant can apply even if the call fails.",
                    );
                }
                widgets::hint(
                    ui,
                    "The validator quotes fees before submission. Quotes above this cap stop the call.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(widgets::primary_button(palette, "Sign and submit call"))
                        .clicked()
                    {
                        self.run_contract();
                    }
                    if ui.button("Back to parameters").clicked() {
                        self.call.reviewing = false;
                    }
                });
            });
        }
    }

    fn call_recovery(&mut self, ui: &mut Ui, inspect_hash: &mut Option<String>) {
        let palette = widgets::palette(ui);
        if let Some(original) = &self.call.recovery {
            let mut resume = false;
            let mut close = false;
            widgets::accent_card(ui, Some(palette.kinako), |ui| {
                ui.label(
                    RichText::new(format!(
                        "Original call · {} · {}",
                        original.alias, original.entrypoint
                    ))
                    .strong(),
                );
                widgets::copy_field(ui, "Address", &original.address);
                widgets::copy_field(ui, "Journal", &original.journal.display().to_string());
                widgets::code_block(ui, &original.arguments, "retained arguments");
                ui.label(format!("Original fee limits · {}", original.fee_limits));
                for (label, hash) in [
                    ("Signed grant", original.grant_hash.as_ref()),
                    ("Signed call", Some(&original.hash)),
                ] {
                    if let Some(hash) = hash {
                        transaction_link(ui, label, hash, inspect_hash);
                    }
                }
                widgets::hint(
                    ui,
                    "Resume checks the original hashes and can submit a stage that was never attempted. It cannot sign a replacement.",
                );
                resume = ui
                    .add(widgets::primary_button(palette, "Resume original call"))
                    .clicked();
                close = ui
                    .button("Close recovery")
                    .on_hover_text("The original journal remains available.")
                    .clicked();
            });
            if resume {
                self.execute_invocation(Target::Retained(original.clone()));
            } else if close {
                self.call.recovery = None;
            }
        } else {
            egui::CollapsingHeader::new("Recover a call by journal").show(ui, |ui| {
                widgets::hint(
                    ui,
                    "Use the original call journal even if the contract alias has moved.",
                );
                widgets::text_field(ui, "Call journal path", "", &mut self.call.recovery_path);
                if ui
                    .add_enabled(
                        !self.call.recovery_path.trim().is_empty(),
                        egui::Button::new("Inspect original call"),
                    )
                    .on_disabled_hover_text("Enter the call journal's path first")
                    .clicked()
                {
                    self.inspect_call_journal();
                }
            });
        }
    }

    fn invocation_results(&mut self, ui: &mut Ui, inspect_hash: &mut Option<String>) {
        let palette = widgets::palette(ui);
        let mut read_state = false;
        if let Some(output) = &self.call.output {
            let (accent, text) = match output {
                Ok(text) => (palette.matcha, text),
                Err(text) => (palette.aka, text),
            };
            widgets::accent_card(ui, Some(accent), |ui| {
                if text.len() > 16_384 {
                    widgets::code_block(ui, &excerpt(text), "result excerpt");
                    if ui.button("Copy complete result").clicked() {
                        widgets::copy_to_clipboard(ui.ctx(), text, "contract result");
                    }
                } else {
                    widgets::code_block(ui, text, "contract result");
                }
                if let Some(last) = self
                    .call
                    .history
                    .front()
                    .filter(|_| self.call.showing_invocation)
                {
                    for (label, hash) in &last.hashes {
                        transaction_link(ui, label, hash, inspect_hash);
                    }
                    if last.status == Status::Applied
                        && self.call.instance.as_ref().is_some_and(|instance| {
                            instance.address == last.address
                                && instance
                                    .entrypoints
                                    .iter()
                                    .any(|entry| entry.kind == EntryPointKind::View)
                        })
                    {
                        read_state = ui
                            .add_enabled(!self.busy, egui::Button::new("Inspect read-only views"))
                            .clicked();
                    }
                }
            });
        }
        if read_state
            && let Some(instance) = self.call.instance.clone()
            && let Some(view) = instance
                .entrypoints
                .iter()
                .find(|entry| entry.kind == EntryPointKind::View)
        {
            self.call.select(view, default_arguments(view));
            self.call.reveal = true;
        }
        if !self.call.history.is_empty() {
            egui::CollapsingHeader::new(format!(
                "Recent invocations · {}",
                self.call.history.len()
            ))
            .show(ui, |ui| {
                widgets::hint(
                    ui,
                    "Up to 16 recent results for this environment. Long results are shortened.",
                );
                for (index, entry) in self.call.history.iter().enumerate() {
                    let status = match entry.status {
                        Status::Read => "Read",
                        Status::Applied => "Applied",
                        Status::Unconfirmed => "Outcome unknown",
                        Status::Error => "Error",
                    };
                    egui::CollapsingHeader::new(format!("{} · {status}", entry.title))
                        .id_salt(index)
                        .show(ui, |ui| {
                            widgets::copy_field(ui, "Address", &entry.address);
                            ui.label("Arguments");
                            widgets::code_block(ui, &entry.arguments, "argument excerpt");
                            ui.label("Result");
                            widgets::code_block(ui, &entry.text, "result excerpt");
                            for (label, hash) in &entry.hashes {
                                transaction_link(ui, label, hash, inspect_hash);
                            }
                        });
                }
            });
        }
    }
}

fn transaction_link(ui: &mut Ui, label: &str, hash: &str, inspect_hash: &mut Option<String>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        if ui
            .link(widgets::short_middle(hash, 12))
            .on_hover_text(hash)
            .clicked()
        {
            *inspect_hash = Some(hash.to_owned());
        }
        widgets::copy_button(ui, hash, "transaction hash");
    });
}

#[cfg(test)]
mod tests;
