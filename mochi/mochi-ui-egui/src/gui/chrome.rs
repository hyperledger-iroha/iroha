//! Window chrome: the brand header with environment switcher and lifecycle controls, the
//! Ganache-style status strip, the navigation sidebar and message banners.

use super::{
    Desktop, LocalnetDialog, View,
    brand::{self, Mood},
    jump, preferences, theme,
    widgets::{self, Tone, icon},
};
use eframe::egui::{
    self, Align, Layout, PopupCloseBehavior, RichText, Sense, ThemePreference, Ui, Vec2,
};
use mochi_core::developer::ManagedPhase;

impl View {
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Home => icon::HOME,
            Self::Accounts => icon::ACCOUNTS,
            Self::Blocks => icon::BLOCKS,
            Self::Activity => icon::ACTIVITY,
            Self::State => icon::STATE,
            Self::Composer => icon::COMPOSE,
            Self::Transactions => icon::COINS,
            Self::Contracts => icon::CONTRACTS,
            Self::Proofs => icon::PROOFS,
            Self::Packages => icon::PACKAGES,
            Self::Endpoints => icon::ENDPOINTS,
            Self::Logs => icon::LOGS,
        }
    }

    /// Other words a developer may type to find this view.
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Home => "overview dashboard validators balances",
            Self::Accounts => "balances holdings mint send burn tokens wallet",
            Self::Blocks => "chain explorer height",
            Self::Activity => "events stream feed notes",
            Self::State => "query world domains peers assets",
            Self::Composer => "transaction instructions json draft sign",
            Self::Transactions => "history hash explorer",
            Self::Contracts => "deploy kotodama call view resume",
            Self::Proofs => "verify kernel theorems garden",
            Self::Packages => "musubi publish registry",
            Self::Endpoints => "torii url mcp sdk connect metrics terminal",
            Self::Logs => "supervisor errors output debug",
        }
    }
}

/// Environment-menu choices, applied after the popup closes.
enum EnvironmentChoice {
    Select(String),
    NewLocalnet,
    PrivateDataspace,
}

impl Desktop {
    pub(super) fn header(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let phase = self.shown_phase();
        ui.horizontal(|ui| {
            brand::lockup(
                ui,
                self.brand.as_ref(),
                palette.text,
                Mood::for_phase(phase),
            );
            ui.add_space(14.0);
            ui.add_enabled_ui(!self.busy, |ui| {
                self.environment_menu(ui);
                self.lifecycle_controls(ui);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.settings_menu(ui);
                self.workspace_menu(ui);
                self.jump_button(ui);
                if self.busy && self.foreground {
                    // Quick work shows no counter; longer work shows that it is still moving.
                    let running = self.busy_since.elapsed();
                    let mut label = self.working.to_owned();
                    if let Some(name) = &self.starting {
                        label = format!("{label} {name}");
                    }
                    label.push('…');
                    if running.as_secs() >= 2 {
                        label = format!("{label} {}", widgets::elapsed(running));
                    }
                    ui.add(egui::Label::new(RichText::new(label).color(palette.muted)).truncate());
                    ui.add(egui::Spinner::new().color(palette.sakura));
                }
            });
        });
    }

    fn environment_menu(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let current = self
            .selected
            .as_ref()
            .map(|selected| selected.network.prepared().context.name.clone());
        let color = self
            .shown_phase()
            .map_or(palette.faint, |phase| theme::phase_colors(palette, phase).0);
        let label = current
            .clone()
            .unwrap_or_else(|| "Choose environment".to_owned());
        let response = egui::Frame::new()
            .fill(palette.inset)
            .corner_radius(egui::CornerRadius::same(theme::CONTROL_RADIUS))
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    widgets::dot(ui, color, 4.5);
                    ui.label(RichText::new(&label).strong().color(palette.text));
                    ui.label(RichText::new(icon::MENU).color(palette.muted));
                });
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Switch, create or attach environments");
        let mut choice = None;
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(240.0);
            ui.label(widgets::eyebrow(palette, "Environments"));
            if self.names.is_empty() {
                ui.label(RichText::new("None yet").color(palette.faint));
            }
            for name in &self.names {
                let selected = current.as_ref() == Some(name);
                if ui.selectable_label(selected, name.as_str()).clicked() && !selected {
                    choice = Some(EnvironmentChoice::Select(name.clone()));
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.workspace.is_some(),
                    egui::Button::new(format!("{}  New localnet…", icon::NEW)),
                )
                .clicked()
            {
                choice = Some(EnvironmentChoice::NewLocalnet);
            }
            if ui
                .add_enabled(
                    self.workspace.is_some(),
                    egui::Button::new(format!("{}  Private data space…", icon::PRIVATE)),
                )
                .clicked()
            {
                choice = Some(EnvironmentChoice::PrivateDataspace);
            }
        });
        match choice {
            Some(EnvironmentChoice::Select(name)) => self.select(name),
            Some(EnvironmentChoice::NewLocalnet) => {
                self.localnet_dialog = Some(LocalnetDialog::new(&self.names));
            }
            Some(EnvironmentChoice::PrivateDataspace) => self.private_dialog = true,
            None => {}
        }
    }

    fn lifecycle_controls(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let phase = self.selected.as_ref().map(|selected| selected.phase);
        if self.selected.is_none() {
            if ui
                .add_enabled(
                    self.workspace.is_some(),
                    widgets::primary_button(palette, &format!("{}  Quickstart", icon::QUICKSTART)),
                )
                .on_hover_text("Create and start a new four-validator localnet")
                .clicked()
            {
                self.quickstart();
            }
            return;
        }
        // Only the actions this phase allows are shown, so the next step is never one of
        // several greyed-out buttons.
        let startable = matches!(phase, Some(ManagedPhase::Stopped | ManagedPhase::Failed));
        if startable {
            if ui
                .add_enabled(
                    self.workspace.is_some(),
                    widgets::primary_button(palette, &format!("{}  Start", icon::START)),
                )
                .on_hover_text("Start this environment's validators")
                .clicked()
            {
                self.lifecycle(true);
            }
        } else if ui
            .add(widgets::tonal_button(
                &format!("{}  Stop", icon::STOP),
                palette.text,
                palette.inset,
            ))
            .on_hover_text("Stop the validators; keys, ledger and selection are kept")
            .clicked()
        {
            self.lifecycle(false);
        }
        let refresh = ui
            .add(
                widgets::tonal_button(icon::REFRESH, palette.text, palette.inset)
                    .min_size(Vec2::new(34.0, 32.0)),
            )
            .on_hover_text(format!(
                "Refresh ({})",
                ui.ctx().format_shortcut(&jump::REFRESH)
            ));
        refresh.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Refresh")
        });
        if refresh.clicked() {
            self.refresh_now();
        }
        if startable
            && ui
                .add(widgets::tonal_button(
                    &format!("{}  Reset…", icon::RESET),
                    palette.aka,
                    palette.aka_soft,
                ))
                .on_hover_text("Erase this stopped environment's local ledger and keys")
                .clicked()
        {
            self.reset_intent = true;
        }
    }

    /// Read the selected environment, and with it the balances, again.
    pub(super) fn refresh_now(&mut self) {
        if self.busy || self.selected.is_none() {
            return;
        }
        self.error = None;
        self.ledger_stale = true;
        // The open State or Logs view reads its own content again.
        self.state_read = None;
        self.logs_view.read = None;
        self.refresh_selection();
    }

    /// Show a view. Choosing Blocks again leaves an opened block for the list.
    pub(super) fn open_view(&mut self, view: View) {
        if view == View::Blocks && self.view == View::Blocks {
            self.block_view = None;
        }
        self.view = view;
    }

    fn jump_button(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let keys = ui.ctx().format_shortcut(&jump::OPEN);
        if ui
            .add(widgets::tonal_button(
                &format!("Go to…  {keys}"),
                palette.muted,
                palette.inset,
            ))
            .on_hover_text("Find a view, environment, account, token, block or action")
            .clicked()
        {
            self.jump = Some(jump::Jump::default());
        }
    }

    /// Appearance choices and the window's keyboard shortcuts.
    fn settings_menu(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let response = ui
            .add(
                widgets::tonal_button(icon::SETTINGS, palette.text, palette.inset)
                    .min_size(Vec2::new(34.0, 32.0)),
            )
            .on_hover_text("Appearance and keyboard shortcuts");
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Settings")
        });
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(300.0)
            .show(|ui| {
                let context = ui.ctx().clone();
                ui.label(widgets::eyebrow(palette, "Theme"));
                let mut theme = context.options(|options| options.theme_preference);
                if widgets::segmented(
                    ui,
                    &mut theme,
                    &[
                        (ThemePreference::System, "System"),
                        (ThemePreference::Light, "Light"),
                        (ThemePreference::Dark, "Dark"),
                    ],
                ) {
                    context.set_theme(theme);
                }
                ui.add_space(4.0);
                ui.label(widgets::eyebrow(palette, "Text size"));
                ui.horizontal(|ui| {
                    let zoom = context.zoom_factor();
                    for (label, larger, name) in
                        [("−", false, "Smaller text"), ("+", true, "Larger text")]
                    {
                        let next = preferences::zoom_step(zoom, larger);
                        let button = ui.add_enabled(
                            (next - zoom).abs() > f32::EPSILON,
                            egui::Button::new(label).min_size(Vec2::new(32.0, 28.0)),
                        );
                        button.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                        });
                        if button.on_hover_text(name).clicked() {
                            context.set_zoom_factor(next);
                        }
                    }
                    ui.label(RichText::new(format!("{:.0}%", zoom * 100.0)).color(palette.muted));
                    if (zoom - 1.0).abs() > f32::EPSILON && ui.button("Reset").clicked() {
                        context.set_zoom_factor(1.0);
                    }
                });
                ui.add_space(4.0);
                let mut reduced = ui.style().animation_time <= 0.0;
                if ui.checkbox(&mut reduced, "Reduce motion").changed() {
                    preferences::set_reduced_motion(&context, reduced);
                }
                ui.separator();
                ui.label(widgets::eyebrow(palette, "Keyboard"));
                egui::Grid::new("mochi-shortcuts")
                    .num_columns(2)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        let first = jump::view_shortcut(View::ALL[0]);
                        let views = first.map_or_else(String::new, |shortcut| {
                            format!("{} – 9", context.format_shortcut(&shortcut))
                        });
                        for (keys, action) in [
                            (context.format_shortcut(&jump::OPEN), "Go to anything"),
                            (views, "Open a view, in sidebar order"),
                            (context.format_shortcut(&jump::REFRESH), "Refresh"),
                            ("Esc".to_owned(), "Close a record or dialog"),
                        ] {
                            ui.label(RichText::new(keys).monospace().color(palette.text));
                            ui.label(RichText::new(action).color(palette.muted));
                            ui.end_row();
                        }
                    });
            });
    }

    fn workspace_menu(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let current = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.project_path());
        let folder = current.and_then(|path| path.file_name()).map_or_else(
            || current.map_or_else(|| "Workspace".to_owned(), |path| path.display().to_string()),
            |name| name.to_string_lossy().into_owned(),
        );
        let response = ui
            .add(widgets::tonal_button(
                &format!("{}  {}", icon::FOLDER, widgets::short_middle(&folder, 12)),
                palette.text,
                palette.inset,
            ))
            .on_hover_text(current.map_or_else(
                || "Open a workspace".to_owned(),
                |path| format!("Workspace: {}", path.display()),
            ));
        let mut open = false;
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(460.0)
            .show(|ui| {
                ui.label(widgets::eyebrow(palette, "Workspace"));
                widgets::hint(
                    ui,
                    "Mochi and Kagami share environments per workspace directory. Opening one starts nothing.",
                );
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.horizontal(|ui| {
                        self.workspace_path.show(ui);
                        if ui.add(widgets::primary_button(palette, "Open")).clicked() {
                            open = true;
                        }
                    });
                });
                if let Some(workspace) = &self.workspace
                    && self.workspace_path.native != workspace.project_path()
                {
                    widgets::hint(ui, &format!("Still using {}", workspace.project_path().display()));
                    if ui.add_enabled(!self.busy, egui::Button::new("Discard path edit")).clicked() {
                        self.workspace_path = super::WorkspacePath::new(workspace.project_path().to_owned());
                    }
                }
                if let Some(workspace) = &self.workspace {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("State: {}", workspace.state_root().display()))
                            .small()
                            .color(palette.faint),
                    );
                }
            });
        if open {
            self.open();
        }
    }

    pub(super) fn status_strip(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = if ui.available_width() < 1000.0 { 12.0 } else { 22.0 };
            if let Some(selected) = &self.selected {
                let prepared = selected.network.prepared();
                let context = &prepared.context;
                widgets::stat(ui, "Status", |ui| {
                    widgets::phase_pill(ui, self.shown_phase().unwrap_or(selected.phase));
                });
                widgets::stat(ui, "Validators", |ui| {
                    if self.starting_selected() {
                        ui.label("Checking…");
                        return;
                    }
                    ui.horizontal(|ui| {
                        widgets::validator_dots(ui, &selected.validators, prepared.peers.len());
                        ui.label(
                            RichText::new(format!("{}/{}", selected.running, prepared.peers.len()))
                                .strong()
                                .color(palette.text),
                        );
                    });
                });
                widgets::stat(ui, "Block height", |ui| {
                    ui.label(
                        RichText::new(
                            self.latest_height
                                .map_or_else(|| "—".to_owned(), |height| format!("#{height}")),
                        )
                        .strong()
                        .color(palette.sky),
                    );
                });
                let torii = prepared
                    .peers
                    .get(self.peer)
                    .map_or(context.torii_url.as_str(), |peer| peer.torii_url.as_str());
                for (label, value, keep) in [
                    ("Chain", context.chain_id.as_str(), 10),
                    ("Network", context.network_id.as_str(), 6),
                    ("Data space", context.dataspace_alias.as_str(), 12),
                    ("Torii", torii, 24),
                ] {
                    widgets::stat(ui, label, |ui| {
                        let response = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(widgets::short_middle(value, keep))
                                        .monospace()
                                        .color(palette.text),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text(format!("{value}\nClick to copy"))
                            .on_hover_cursor(egui::CursorIcon::Copy);
                        if response.clicked() {
                            widgets::copy_to_clipboard(ui.ctx(), value, &label.to_lowercase());
                        }
                    });
                }
            } else if let Some(name) = &self.attaching {
                ui.add(egui::Spinner::new().color(palette.sakura));
                ui.label(
                    RichText::new(format!("Setting up private data space {name}…"))
                        .color(palette.text),
                );
                if let Some(status) = &self.attachment_progress {
                    widgets::phase_pill(ui, status.local.phase);
                    ui.label(
                        RichText::new(format!(
                            "{} / 4 local validators",
                            status.local.running_peers
                        ))
                        .color(palette.muted),
                    );
                }
            } else if let Some(name) = &self.starting {
                ui.label(
                    RichText::new(format!("Creating {name}. It is selected when its validators are ready."))
                        .color(palette.text),
                );
            } else if self.workspace.is_some() {
                ui.label(
                    RichText::new(
                        "No environment selected. Quickstart creates a new local network. Choose an existing one to resume it.",
                    )
                    .color(palette.muted),
                );
            } else {
                let status = if self.busy { "Opening workspace…" } else { "Choose a workspace directory to start." };
                ui.label(RichText::new(status).color(palette.muted));
            }
        });
    }

    pub(super) fn navigation(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let compact = ui.available_height() < 640.0;
        ui.spacing_mut().item_spacing.y = if compact { 1.0 } else { 3.0 };
        let mut last = None;
        egui::ScrollArea::vertical()
            .id_salt("navigation")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for view in View::ALL {
                    if let Some(section) = view.section()
                        && last != Some(section)
                    {
                        ui.add_space(if compact { 3.0 } else { 8.0 });
                        ui.label(widgets::eyebrow(palette, section));
                        last = Some(section);
                    }
                    let badge = (view == View::Accounts)
                        .then_some(self.ledger.as_ref())
                        .flatten()
                        .map(|ledger| ledger.accounts.entries.len());
                    let mut item = widgets::nav_item(
                        ui,
                        self.view == view,
                        view.icon(),
                        view.label(),
                        badge,
                        compact,
                    );
                    if let Some(shortcut) = jump::view_shortcut(view) {
                        item = item.on_hover_text(ui.ctx().format_shortcut(&shortcut));
                    }
                    if item.clicked() {
                        self.open_view(view);
                    }
                }
                if let Some(selected) = &self.selected {
                    let peers = selected.network.prepared().peers.len();
                    ui.add_space(14.0);
                    ui.label(widgets::eyebrow(palette, "Observe validator"));
                    let mut chosen = self.peer;
                    ui.add_enabled_ui(!self.busy, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                            for index in 0..peers {
                                let selected = index == chosen;
                                let button = egui::Button::new(
                                    RichText::new(format!("V{}", index + 1)).strong().color(
                                        if selected {
                                            palette.on_sakura
                                        } else {
                                            palette.muted
                                        },
                                    ),
                                )
                                .fill(if selected {
                                    palette.sakura
                                } else {
                                    palette.inset
                                })
                                .corner_radius(egui::CornerRadius::same(8))
                                .min_size(Vec2::new(36.0, 28.0));
                                if ui
                                    .add(button)
                                    .on_hover_text(format!("Stream from validator {}", index + 1))
                                    .clicked()
                                {
                                    chosen = index;
                                }
                            }
                        });
                    });
                    if chosen != self.peer {
                        self.observe_peer(chosen);
                    }
                }
            });
        // The mascot only takes room the navigation does not need on short windows. It sits in
        // the proof garden's circle while that view is open.
        if ui.available_height() > 190.0 && self.view != View::Proofs {
            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                ui.add_space(12.0);
                let mood = Mood::for_phase(self.shown_phase());
                brand::speech_bubble(ui, mood.caption(), palette.inset, palette.muted);
                brand::mascot(ui, self.brand.as_ref(), 92.0, mood);
            });
        }
    }

    /// Error, notice and validator-failure messages above the current view.
    pub(super) fn banners(&mut self, ui: &mut Ui) {
        if let (Some(error), Some(workspace)) = (&self.workspace_path.open_error, &self.workspace) {
            let reason = format!(
                "Could not open {}. {error} Still using {}.",
                self.workspace_path.text,
                workspace.project_path().display()
            );
            if widgets::banner(ui, Tone::Error, &reason, true) {
                self.workspace_path.open_error = None;
            } else if ui
                .add_enabled(!self.busy, egui::Button::new("Retry opening workspace"))
                .clicked()
            {
                self.open();
            }
        }
        if let Some(error) = self.error.clone()
            && widgets::banner(ui, Tone::Error, &error, true)
        {
            self.error = None;
        }
        if self.error.is_some() {
            ui.horizontal_wrapped(|ui| {
                if self.workspace.is_none() {
                    widgets::hint(ui, "Check the workspace directory and the matching Kagami and iroha3d installation.");
                    if ui.add_enabled(!self.busy, egui::Button::new("Retry opening workspace")).clicked() {
                        self.open();
                    }
                } else if self.selected.is_some() {
                    if ui.add_enabled(!self.busy, egui::Button::new("Read validator logs")).clicked() {
                        self.show_logs(Some(self.peer));
                    }
                    if ui.button("Check endpoints").clicked() {
                        self.endpoint_peer = self.peer;
                        self.view = View::Endpoints;
                    }
                } else if self.names.is_empty() {
                    widgets::hint(ui, "No environments are listed. Retry Quickstart or reopen the workspace.");
                } else {
                    widgets::hint(ui, "Open the environment menu to inspect a retained network.");
                }
            });
        }
        if let Some(notice) = self.notice.clone()
            && widgets::banner(ui, Tone::Success, &notice, true)
        {
            self.notice = None;
        }
        if !self.starting_selected()
            && let Some(failure) = self
                .selected
                .as_ref()
                .and_then(|selected| selected.failure.clone())
        {
            widgets::banner(ui, Tone::Error, &failure, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{click_label, render_frame, text_position};

    #[test]
    fn retained_restart_shows_progress_and_preserves_the_last_observation() {
        use crate::gui::{Message, attachment_tests, load_network_selection};

        let (_temporary, workspace, runtime) = attachment_tests::workspace();
        let network = attachment_tests::prepare_selected(&workspace, &runtime);
        let mut desktop = Desktop::model(workspace.project_path().to_owned());
        let mut selected = load_network_selection(&workspace, network).unwrap();
        selected.phase = ManagedPhase::Failed;
        selected.failure = Some("Previous listener timeout".into());
        desktop.selected = Some(selected);
        desktop.workspace = Some(workspace);
        desktop.busy = true;
        desktop.foreground = true;
        desktop.starting = Some("original".into());
        let context = egui::Context::default();
        let frame = |desktop: &mut Desktop| {
            render_frame(&context, vec![], &mut |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    desktop.status_strip(ui);
                    desktop.banners(ui);
                    desktop.home(ui);
                });
            })
        };
        let _ = frame(&mut desktop);
        let pending = frame(&mut desktop);
        for label in [
            "Starting",
            "Checking…",
            "Four validators check their genesis and connect. Mochi waits up to 30 s for them.",
        ] {
            assert!(text_position(&pending, label).is_some(), "{label}");
        }
        assert!(text_position(&pending, "Previous listener timeout").is_none());
        assert!(!desktop.ready());
        assert_eq!(
            desktop.selected.as_ref().unwrap().phase,
            ManagedPhase::Failed
        );
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::LocalnetStarted {
                    result: Err("Start refused".into()),
                    names: Ok(vec!["original".into()]),
                },
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.starting, None);
        let _ = frame(&mut desktop);
        let failed = frame(&mut desktop);
        for label in ["Failed", "Start refused", "Previous listener timeout"] {
            assert!(text_position(&failed, label).is_some(), "{label}");
        }
    }

    #[test]
    fn startup_error_only_points_to_retained_networks_when_listed() {
        let (_temporary, workspace, _runtime) = crate::gui::attachment_tests::workspace();
        let context = egui::Context::default();
        let mut desktop = Desktop::model(workspace.project_path().to_owned());
        desktop.workspace = Some(workspace);
        desktop.error = Some("localnet startup did not complete within 30s".into());
        let retry = "No environments are listed. Retry Quickstart or reopen the workspace.";
        let inspect = "Open the environment menu to inspect a retained network.";
        for has_retained in [false, true] {
            if has_retained {
                desktop.names.push("local".into());
            }
            let output = render_frame(&context, vec![], &mut |ui| {
                egui::CentralPanel::default().show(ui, |ui| desktop.banners(ui));
            });
            assert_eq!(text_position(&output, retry).is_some(), !has_retained);
            assert_eq!(text_position(&output, inspect).is_some(), has_retained);
            assert!(desktop.selected.is_none());
        }
    }

    #[test]
    fn grouped_sidebar_separates_composing_from_inspecting() {
        let context = egui::Context::default();
        let mut desktop = Desktop::model("unused".into());
        let mut draw = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.set_max_width(180.0);
                desktop.navigation(ui);
            });
        };
        let output = render_frame(&context, vec![], &mut draw);
        for label in [
            "BUILD",
            "INTERACT",
            "EXPLORE",
            "NETWORK",
            "Compose",
            "Transactions",
        ] {
            assert!(text_position(&output, label).is_some(), "{label}");
        }
        click_label(&context, "Transactions", &mut draw);
        assert_eq!(desktop.view, View::Transactions);
        assert_ne!(View::Composer.section(), View::Transactions.section());
    }

    #[test]
    fn settings_change_the_theme_and_motion_the_window_uses() {
        let context = egui::Context::default();
        let mut desktop = Desktop::model("unused".into());
        let mut draw = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| desktop.header(ui));
        };
        click_label(&context, icon::SETTINGS, &mut draw);
        click_label(&context, "Dark", &mut draw);
        assert_eq!(
            context.options(|options| options.theme_preference),
            ThemePreference::Dark
        );
        assert!(!preferences::Preferences::of(&context).reduce_motion);
        click_label(&context, "Reduce motion", &mut draw);
        assert!(preferences::Preferences::of(&context).reduce_motion);
    }

    #[test]
    fn refreshing_without_an_environment_or_during_work_does_nothing() {
        let mut desktop = Desktop::model("unused".into());
        desktop.error = Some("still relevant".into());
        desktop.refresh_now();
        assert!(!desktop.ledger_stale && desktop.observation.is_none());
        assert_eq!(desktop.error.as_deref(), Some("still relevant"));
    }

    #[test]
    fn choosing_blocks_again_returns_to_the_list() {
        let mut desktop = Desktop::model("unused".into());
        desktop.view = View::Blocks;
        desktop.open_block(4);
        desktop.open_view(View::Blocks);
        assert!(desktop.block_view.is_none());
        desktop.open_view(View::Logs);
        assert_eq!(desktop.view, View::Logs);
    }
}
