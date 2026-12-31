//! Contract inputs found in the open project, offered so a path rarely needs typing.
//!
//! The search only reads directory listings. It is bounded in depth, entries and results, so a
//! workspace opened on a home folder or a large repository stays quick.

use super::{
    Desktop, Message,
    widgets::{self, icon},
};
use eframe::egui::{self, RichText, Ui};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

/// Directories below the project searched for contracts.
const DEPTH: usize = 5;
/// Directory entries read before the search stops.
const ENTRIES: usize = 4000;
/// Contracts kept; the nearest to the project folder come first.
const RESULTS: usize = 24;
/// Contracts shown as buttons; the rest sit in a menu.
const SHOWN: usize = 6;
/// Build products and dependencies, which hold copies rather than a developer's own sources.
const SKIPPED: [&str; 4] = ["target", "node_modules", "build", "dist"];

/// Contract sources, bytecode and package manifests below `root`, nearest first.
pub(super) fn contracts_below(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut entries = 0;
    let mut pending = VecDeque::from([(root.to_owned(), 0)]);
    while let Some((directory, depth)) = pending.pop_front() {
        let Ok(listing) = std::fs::read_dir(&directory) else {
            continue;
        };
        let mut listing = listing
            .flatten()
            .take(ENTRIES.saturating_sub(entries))
            .filter_map(|entry| Some((entry.path(), entry.file_type().ok()?)))
            .collect::<Vec<_>>();
        entries += listing.len();
        listing.sort_by(|left, right| left.0.cmp(&right.0));
        for (path, kind) in listing {
            let name = path.file_name().and_then(|name| name.to_str());
            let Some(name) = name.filter(|name| !name.starts_with('.')) else {
                continue;
            };
            // Links are not followed: a cycle would otherwise search the same folder again.
            if kind.is_dir() {
                if depth < DEPTH && !SKIPPED.contains(&name) {
                    pending.push_back((path, depth + 1));
                }
            } else if kind.is_file()
                && (name == "Musubi.toml"
                    || path
                        .extension()
                        .is_some_and(|extension| extension == "ko" || extension == "to"))
            {
                found.push(path);
                if found.len() == RESULTS {
                    return found;
                }
            }
        }
        if entries >= ENTRIES {
            break;
        }
    }
    found
}

/// How a found contract is named: its path below the project.
pub(super) fn label(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

impl Desktop {
    /// Search the project once per opened workspace, away from the window's thread.
    pub(super) fn find_contracts(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if self.project_pending || self.project_contracts.is_some() {
            return;
        }
        let root = workspace.project_path().to_owned();
        self.project_pending = true;
        self.sender
            .spawn(self.epoch, move || Message::ProjectContracts {
                found: contracts_below(&root),
                root,
            });
    }

    pub(super) fn record_project_contracts(&mut self, root: &Path, found: Vec<PathBuf>) {
        self.project_pending = false;
        if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.project_path() == root)
        {
            self.project_contracts = Some(found);
        }
    }

    /// Offer the project's own contracts; choosing one fills the path exactly like a drop.
    pub(super) fn project_contract_picker(&mut self, ui: &mut Ui) {
        self.find_contracts();
        let (Some(workspace), Some(found)) = (&self.workspace, &self.project_contracts) else {
            return;
        };
        if found.is_empty() {
            return;
        }
        let palette = widgets::palette(ui);
        let root = workspace.project_path();
        let mut chosen = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(widgets::field_label(palette, "In this project"));
            for path in found.iter().take(SHOWN) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let picked = path.as_os_str() == self.contract_path.as_str();
                if ui
                    .add(egui::Button::new(name.into_owned()).selected(picked))
                    .on_hover_text(label(root, path))
                    .clicked()
                {
                    chosen = Some(path.clone());
                }
            }
            if found.len() > SHOWN {
                let more = format!("{} more {}", found.len() - SHOWN, icon::MENU);
                ui.menu_button(more, |ui| {
                    for path in &found[SHOWN..] {
                        if ui.button(label(root, path)).clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                });
            }
            refresh = ui
                .add(egui::Button::new(RichText::new(icon::REFRESH).small()).frame(false))
                .on_hover_text("Search this project again")
                .clicked();
        });
        if refresh {
            self.project_contracts = None;
        }
        if let Some(path) = chosen {
            self.choose_project_contract(&path);
        }
    }

    /// Stage a found contract for review, exactly like dropping it on the window.
    pub(super) fn choose_project_contract(&mut self, path: &Path) {
        if let Some(path) = path.to_str() {
            self.stage_contract(path);
        } else {
            self.error = Some("This contract's path cannot be shown as Unicode.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_finds_sources_and_skips_build_products() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        for path in [
            "shop.ko",
            "contracts/coffee.ko",
            "contracts/Musubi.toml",
            "contracts/coffee.to",
            "contracts/readme.md",
            "target/copy.ko",
            ".hidden/secret.ko",
            "a/b/c/d/e/deepest.ko",
            "a/b/c/d/e/f/beyond.ko",
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let found = contracts_below(root)
            .iter()
            .map(|path| label(root, path))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                "shop.ko",
                "contracts/Musubi.toml",
                "contracts/coffee.ko",
                "contracts/coffee.to",
                "a/b/c/d/e/deepest.ko",
            ]
        );
        assert!(contracts_below(&root.join("missing")).is_empty());
    }

    #[test]
    fn the_search_stops_at_its_result_limit() {
        let project = tempfile::tempdir().unwrap();
        for index in 0..RESULTS + 5 {
            std::fs::write(project.path().join(format!("{index:03}.ko")), "").unwrap();
        }
        assert_eq!(contracts_below(project.path()).len(), RESULTS);
    }

    #[test]
    fn a_search_of_another_workspace_is_not_shown() {
        let mut desktop = Desktop::model("unused".into());
        desktop.project_pending = true;
        desktop.record_project_contracts(Path::new("elsewhere"), vec!["a.ko".into()]);
        assert!(!desktop.project_pending);
        assert!(desktop.project_contracts.is_none());
    }

    #[test]
    fn go_to_stages_a_contract_file_without_deploying_it() {
        use crate::gui::{View, attachment_tests, inspect_workspace, jump::Target};
        let (_temporary, workspace, _runtime) = attachment_tests::workspace();
        let file = workspace.project_path().join("contracts").join("coffee.ko");
        let mut desktop = Desktop::model(workspace.project_path().into());
        desktop.replace_workspace(inspect_workspace(workspace).unwrap());
        assert!(desktop.jump_results("coffee").is_empty());
        desktop.project_contracts = Some(vec![file.clone()]);
        let results = desktop.jump_results("coffee");
        assert_eq!(results.len(), 1);
        assert_eq!(
            Path::new(&results[0].title),
            Path::new("contracts").join("coffee.ko")
        );
        assert_eq!(results[0].target, Target::Contract(file.clone()));
        desktop.jump_to(&egui::Context::default(), results[0].target.clone());
        assert_eq!(desktop.view, View::Contracts);
        assert_eq!(Path::new(&desktop.contract_path), file);
        assert!(!desktop.busy && desktop.review.is_none());
    }
}
