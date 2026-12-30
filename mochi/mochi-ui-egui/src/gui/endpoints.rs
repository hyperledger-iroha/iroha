//! Connection details for the selected environment: endpoints, identities and terminal snippets.
//!
//! Everything shown here is public metadata from the managed context. Generated keys, API tokens
//! and owner-private configuration paths are never rendered.

use super::{
    Desktop, Message,
    widgets::{self, icon},
};
use eframe::egui::{self, RichText, Ui};

/// One Torii route worth handing to tests, SDKs or agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) label: &'static str,
    pub(crate) path: &'static str,
    pub(crate) detail: &'static str,
}

/// Routes served by every managed validator. Diagnostics are unauthenticated on ordinary
/// localnets; private dataspace roots require their generated API token on every route.
pub(crate) const ROUTES: &[Route] = &[
    Route {
        label: "Torii API",
        path: "",
        detail: "Base URL for SDK clients and the iroha CLI",
    },
    Route {
        label: "Health",
        path: "health",
        detail: "Liveness probe for test harnesses",
    },
    Route {
        label: "Status",
        path: "status",
        detail: "Block height, peers and queue telemetry",
    },
    Route {
        label: "Metrics",
        path: "metrics",
        detail: "Prometheus exposition",
    },
    Route {
        label: "OpenAPI",
        path: "openapi.json",
        detail: "Machine-readable API description",
    },
    Route {
        label: "MCP",
        path: "v1/mcp",
        detail: "Model Context Protocol endpoint for AI agents",
    },
];

/// Join a Torii base URL and a relative route without doubling slashes.
pub(crate) fn route_url(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    if path.is_empty() {
        format!("{base}/")
    } else {
        format!("{base}/{path}")
    }
}

/// Quote one POSIX shell argument only when it needs quoting.
pub(crate) fn shell_arg(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._/:@%+=,-".contains(character));
    if plain {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// Copyable terminal commands for the exact environment, sharing Kagami's workspace store.
///
/// A non-Unicode path cannot be copied losslessly into a shell. Omitting the workspace
/// flag could select a different project through Kagami's workspace discovery.
pub(crate) fn terminal_snippets(
    name: &str,
    workspace: Option<&str>,
    torii: &str,
    peer: usize,
    public_status: bool,
) -> Vec<(&'static str, String)> {
    let mut snippets = Vec::new();
    if public_status {
        snippets.push((
            "Probe this validator",
            format!("curl -fsS {}", shell_arg(&route_url(torii, "status"))),
        ));
    }
    let Some(path) = workspace else {
        return snippets;
    };
    let name = shell_arg(name);
    let workspace = format!(" --workspace {}", shell_arg(path));
    snippets.extend([
        (
            "Show this environment",
            format!("kagami localnet status {name}{workspace}"),
        ),
        (
            "Read validator logs",
            format!("kagami localnet logs {name}{workspace} --peer {peer}"),
        ),
        (
            "Deploy a contract from the terminal",
            format!("kagami contract deploy path/to/contract.ko --context {name}{workspace}"),
        ),
        (
            "Stop the validators (state is kept)",
            format!("kagami localnet down {name}{workspace}"),
        ),
        (
            "Locate your managed SDK context locally",
            format!("kagami context show {name}{workspace} --json"),
        ),
    ]);
    snippets
}

impl Desktop {
    /// Read Torii status using only the generated observer for this exact network.
    pub(super) fn check_connection(&mut self, peer: usize) {
        let (Some(selected), Some(runtime)) = (&self.selected, &self.runtime) else {
            return;
        };
        if self.busy || !self.ready() || peer >= selected.network.prepared().peers.len() {
            return;
        }
        let network = selected.network.clone();
        let handle = runtime.handle().clone();
        self.connection = None;
        self.spawn("Testing connection", move || {
            let result = (|| {
                let client = network.observer(peer).map_err(|error| error.to_string())?;
                let status = handle
                    .block_on(async {
                        tokio::time::timeout(
                            std::time::Duration::from_secs(5),
                            client.fetch_status(),
                        )
                        .await
                    })
                    .map_err(|_| "Torii did not respond within five seconds.".to_owned())?
                    .map_err(|error| error.to_string())?;
                network.validate().map_err(|error| error.to_string())?;
                Ok(status.blocks)
            })();
            Message::Connection { peer, result }
        });
    }

    pub(super) fn endpoints(&mut self, ui: &mut Ui) {
        widgets::page_title(
            ui,
            "Endpoints",
            "Point tests, SDKs, CLIs and AI agents at this environment. Click any value to copy it.",
        );
        let Some(selected) = &self.selected else {
            self.network_prompt(
                ui,
                icon::ENDPOINTS,
                "An environment's Torii, metrics and MCP addresses appear here, ready to copy.",
            );
            return;
        };
        let palette = widgets::palette(ui);
        let prepared = selected.network.prepared();
        let context = &prepared.context;
        let private = !matches!(selected.attachment, Ok(None));
        let peers = prepared.peers.len();
        let mut chosen = self.endpoint_peer.min(peers.saturating_sub(1));
        let mut check = false;
        let mut logs = false;
        let mut inspect = false;
        widgets::accent_card(ui, Some(palette.sakura), |ui| {
            widgets::card_title(ui, icon::ENDPOINTS, "Connect your app");
            widgets::hint(
                ui,
                "Choose a validator and use its Torii URL as your SDK base URL. Match the network ID below before signing.",
            );
            let labels = (1..=peers)
                .map(|number| format!("Validator {number}"))
                .collect::<Vec<_>>();
            let options = labels
                .iter()
                .enumerate()
                .map(|(index, label)| (index, label.as_str()))
                .collect::<Vec<_>>();
            ui.horizontal_wrapped(|ui| widgets::segmented(ui, &mut chosen, &options));
            if let Some(peer) = prepared.peers.get(chosen) {
                widgets::copy_field(ui, "Torii URL", &peer.torii_url);
            }
            check = ui
                .add_enabled(
                    self.ready() && !self.busy,
                    widgets::primary_button(palette, "Test connection"),
                )
                .on_disabled_hover_text(self.blocked().unwrap_or_default())
                .clicked();
            if !self.ready() {
                widgets::hint(ui, "Start this environment to check Torii.");
            } else if let Some((_, result)) =
                self.connection.as_ref().filter(|(peer, _)| *peer == chosen)
            {
                match result {
                    Ok(height) => {
                        ui.colored_label(
                            palette.matcha,
                            format!("Last check · Torii answered at block #{height}"),
                        );
                        widgets::hint(
                            ui,
                            "Compare with /status in your app. A status read checks connectivity only.",
                        );
                    }
                    Err(error) => {
                        widgets::banner(
                            ui,
                            widgets::Tone::Error,
                            &super::bounded_text(error),
                            false,
                        );
                        widgets::hint(
                            ui,
                            "Check this validator’s logs and retry once it is ready.",
                        );
                        logs = ui.button("Open validator logs").clicked();
                    }
                }
            }
        });
        ui.add_space(12.0);
        widgets::card(ui, |ui| {
            widgets::card_title(ui, icon::KEY, "Network identity");
            ui.add_space(4.0);
            widgets::copy_field(ui, "Chain ID", &context.chain_id);
            widgets::copy_field(ui, "Network ID", &context.network_id);
            widgets::copy_field(ui, "Developer account", &context.account_id);
            inspect = ui.link("Inspect account and history").clicked();
            widgets::copy_field(
                ui,
                "Data space",
                &format!("{} (#{})", context.dataspace_alias, context.dataspace_id),
            );
            widgets::hint(
                ui,
                "The developer account signs Mochi's transactions. Its key stays in the owner-private workspace store.",
            );
        });
        ui.add_space(12.0);
        widgets::card(ui, |ui| {
            widgets::card_title(ui, icon::ENDPOINTS, "Validator routes");
            ui.add_space(4.0);
            if let Some(peer) = prepared.peers.get(chosen) {
                egui::Grid::new("validator-routes")
                    .num_columns(3)
                    .spacing([16.0, 10.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for route in ROUTES {
                            let url = route_url(&peer.torii_url, route.path);
                            ui.vertical(|ui| {
                                ui.set_min_width(250.0);
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.label(RichText::new(route.label).strong().color(palette.text));
                                ui.label(RichText::new(route.detail).small().color(palette.muted));
                            });
                            ui.label(RichText::new(&url).monospace().color(palette.text));
                            widgets::copy_button(ui, &url, &format!("{} URL", route.label));
                            ui.end_row();
                        }
                    });
            }
            if private {
                ui.add_space(6.0);
                widgets::banner(
                    ui,
                    widgets::Tone::Info,
                    "Private data spaces require the generated API token. Use the managed client context for authenticated requests. Mochi keeps the token private.",
                    false,
                );
            }
        });
        self.endpoint_peer = chosen;
        ui.add_space(12.0);
        let torii = prepared
            .peers
            .get(chosen)
            .map_or(context.torii_url.as_str(), |peer| peer.torii_url.as_str());
        let Some(workspace) = &self.workspace else {
            return;
        };
        let path = workspace.project_path().to_str();
        let snippets = terminal_snippets(&context.name, path, torii, chosen, !private);
        widgets::card(ui, |ui| {
            widgets::card_title(ui, icon::LOGS, "From your terminal");
            widgets::hint(
                ui,
                "Kagami shares this workspace with Mochi, so these commands act on the same environment.",
            );
            ui.add_space(4.0);
            for (title, command) in &snippets {
                ui.label(RichText::new(*title).strong().color(palette.text));
                widgets::code_block(ui, command, "command");
                ui.add_space(4.0);
            }
            if path.is_none() {
                widgets::hint(
                    ui,
                    "Kagami commands are hidden because this workspace path cannot be copied exactly as text.",
                );
            }
        });
        if inspect {
            let id = context.account_id.clone();
            self.inspect_account(&id);
        }
        if check {
            self.check_connection(chosen);
        }
        if logs {
            self.show_logs(Some(chosen));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_urls_join_without_doubled_slashes() {
        assert_eq!(
            route_url("http://127.0.0.1:8080/", "status"),
            "http://127.0.0.1:8080/status"
        );
        assert_eq!(
            route_url("http://127.0.0.1:8080", ""),
            "http://127.0.0.1:8080/"
        );
        assert_eq!(
            route_url("http://127.0.0.1:8080//", "v1/mcp"),
            "http://127.0.0.1:8080/v1/mcp"
        );
        assert!(ROUTES.iter().all(|route| !route.path.starts_with('/')));
    }

    #[test]
    fn shell_arguments_are_quoted_only_when_needed() {
        assert_eq!(shell_arg("local-2"), "local-2");
        assert_eq!(shell_arg("/Users/dev/app"), "/Users/dev/app");
        assert_eq!(shell_arg("/Users/dev/my app"), "'/Users/dev/my app'");
        assert_eq!(shell_arg("it's"), r"'it'\''s'");
        assert_eq!(shell_arg(""), "''");
        assert_eq!(shell_arg("$(rm -rf ~)"), "'$(rm -rf ~)'");
    }

    #[test]
    fn snippets_bind_the_exact_environment_and_workspace() {
        let snippets = terminal_snippets(
            "local-2",
            Some("/tmp/my project"),
            "http://127.0.0.1:8081/",
            1,
            true,
        );
        let commands = snippets
            .iter()
            .map(|(_, command)| command.as_str())
            .collect::<Vec<_>>();
        assert_eq!(commands[0], "curl -fsS http://127.0.0.1:8081/status");
        assert!(
            commands[1..]
                .iter()
                .all(|command| command.contains("local-2 --workspace '/tmp/my project'"))
        );
        assert!(commands[2].ends_with("--peer 1"));
        assert!(commands[3].contains("--context local-2"));
        let without_workspace = terminal_snippets("local", None, "http://127.0.0.1:8080/", 0, true);
        assert_eq!(without_workspace.len(), 1);
        assert!(without_workspace[0].1.starts_with("curl "));
        assert!(terminal_snippets("local", None, "http://127.0.0.1:8080/", 0, false).is_empty());
        assert!(
            terminal_snippets(
                "local",
                Some("/tmp/project"),
                "http://127.0.0.1:8080/",
                0,
                false
            )
            .iter()
            .all(|(_, command)| command.starts_with("kagami "))
        );
    }

    #[test]
    fn checking_a_stopped_environment_never_contacts_the_validator() {
        let (_temp, workspace, runtime) = super::super::attachment_tests::workspace();
        super::super::attachment_tests::prepare_selected(&workspace, &runtime);
        let mut desktop = Desktop::model(workspace.project_path().into());
        desktop.replace_workspace(super::super::inspect_workspace(workspace).unwrap());
        desktop.check_connection(0);
        assert!(!desktop.busy && desktop.connection.is_none());
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::Connection {
                    peer: 0,
                    result: Ok(31),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(
            desktop.connection.is_none(),
            "a stopped validator cannot gain a fresh status"
        );
    }
}
