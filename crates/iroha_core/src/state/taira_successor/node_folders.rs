//! The folders of lane policy files that a seat's configuration names, as its node reads them.
//!
//! The files in them decide two cells of the State root. Two offline programs read them for a
//! seat: `policy-sections` of the PQ launcher and the conversion of the last State of the original
//! Taira network. Both must follow the rule of the node, so the rule is written once.

use iroha_config::parameters::actual::Nexus;
use std::{fs, io, path::Path};

/// Names the folder without which a node with lane compliance does not start.
pub const COMPLIANCE_FOLDER: &str = "nexus.compliance.policy_dir";

/// What [`resolve`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Folders {
    /// The settings that name no folder here.
    pub missing: Vec<&'static str>,
    /// Whether a setting was relative, so that the folder of the node decides what is read.
    pub relative: bool,
}

/// Point the settings at the folders that the node of this seat reads.
///
/// The configuration parser hands these paths on unchanged, and the node gives them to the
/// system as they are and never changes its working directory. So a relative one counts from
/// `node_directory`, the folder in which the node is started: `WorkingDirectory` of its systemd
/// unit. It never counts from the folder of the configuration file or from that of the caller.
///
/// A node without its manifest or cache folder logs that and reads no file there. It starts
/// unless a governed lane then has no manifest. It does not start without the folder that
/// [`COMPLIANCE_FOLDER`] names. The caller must refuse in both cases in which the node does.
///
/// An empty setting is refused, although the node starts with it: it would find no manifest, but
/// would read `governance_catalog.json` from its working directory
/// (`LaneManifestRegistry::governance_overlay_path`). No folder can stand for that here.
///
/// # Errors
/// Refuses a `node_directory` that is no absolute path of a folder, an empty setting, a relative
/// folder without a `node_directory`, and a folder that this user may not list.
pub fn resolve(nexus: &mut Nexus, node_directory: Option<&Path>) -> io::Result<Folders> {
    if node_directory.is_some_and(|start| !start.is_absolute() || !start.is_dir()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "--node-directory must be the absolute path of a folder",
        ));
    }
    let mut folders = vec![
        (
            "nexus.registry.manifest_directory",
            &mut nexus.registry.manifest_directory,
        ),
        (
            "nexus.registry.cache_directory",
            &mut nexus.registry.cache_directory,
        ),
    ];
    if nexus.compliance.enabled {
        folders.push((COMPLIANCE_FOLDER, &mut nexus.compliance.policy_dir));
    }
    let mut found = Folders {
        missing: Vec::new(),
        relative: false,
    };
    for (name, folder) in folders {
        let Some(folder) = folder else { continue };
        if folder.as_os_str().is_empty() {
            return Err(io::Error::other(format!(
                "{name} is empty; it must name a folder or be left out"
            )));
        }
        if folder.is_relative() {
            let start = node_directory.ok_or_else(|| {
                io::Error::other(format!(
                    "{name} is a relative folder, which the node reads from the folder in which it is started; name that one with --node-directory"
                ))
            })?;
            *folder = start.join(folder.as_path());
            found.relative = true;
        }
        match fs::read_dir(folder.as_path()) {
            Ok(_) => {}
            // The node may have the right that this user lacks, so its view is not known here.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(io::Error::other(format!(
                    "this user cannot list the folder of {name}; run the command as the user of the node"
                )));
            }
            Err(_) => found.missing.push(name),
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const MANIFESTS: &str = "nexus.registry.manifest_directory";
    const CACHE: &str = "nexus.registry.cache_directory";

    fn nexus(manifests: &str, cache: &str, policies: &str) -> Nexus {
        let mut nexus = Nexus::default();
        nexus.registry.manifest_directory = Some(PathBuf::from(manifests));
        nexus.registry.cache_directory = Some(PathBuf::from(cache));
        nexus.compliance.enabled = true;
        nexus.compliance.policy_dir = Some(PathBuf::from(policies));
        nexus
    }

    fn refusal(nexus: &Nexus, node_directory: Option<&Path>) -> String {
        resolve(&mut nexus.clone(), node_directory)
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_relative_folder_counts_from_the_named_node_directory_only() {
        let home = tempfile::tempdir().unwrap();
        let start = home.path();
        for folder in ["m", "c", "p"] {
            fs::create_dir(start.join(folder)).unwrap();
        }
        let absolute = |name: &str| start.join(name).display().to_string();
        let [m, c, p] = ["m", "c", "p"].map(absolute);
        for (relative, name) in [
            (nexus("m", &c, &p), MANIFESTS),
            (nexus(&m, "c", &p), CACHE),
            (nexus(&m, &c, "p"), COMPLIANCE_FOLDER),
        ] {
            let text = refusal(&relative, None);
            assert!(
                text.starts_with(&format!("{name} is a relative folder"))
                    && text.ends_with("--node-directory"),
                "{text}"
            );
            let mut resolved = relative;
            let found = resolve(&mut resolved, Some(start)).unwrap();
            assert!(found.missing.is_empty() && found.relative);
            assert_eq!(resolved.registry.manifest_directory, Some(start.join("m")));
            assert_eq!(resolved.registry.cache_directory, Some(start.join("c")));
            assert_eq!(resolved.compliance.policy_dir, Some(start.join("p")));
        }
        let plain = nexus(&m, &c, &p);
        let found = resolve(&mut plain.clone(), None).unwrap();
        assert!(found.missing.is_empty() && !found.relative);
        fs::write(start.join("file"), "").unwrap();
        for wrong in [PathBuf::from("m"), start.join("absent"), start.join("file")] {
            assert_eq!(
                refusal(&plain, Some(&wrong)),
                "--node-directory must be the absolute path of a folder"
            );
        }
    }

    #[test]
    fn a_missing_folder_is_named_and_one_that_the_node_ignores_is_not() {
        let home = tempfile::tempdir().unwrap();
        let start = Some(home.path());
        let all = [MANIFESTS, CACHE, COMPLIANCE_FOLDER];
        let missing = |nexus: &mut Nexus, start| resolve(nexus, start).unwrap().missing;
        assert_eq!(missing(&mut nexus("m", "c", "p"), start), all);
        // Without lane compliance the node never looks at its folder.
        let mut off = nexus("m", "c", "p");
        off.compliance.enabled = false;
        assert_eq!(missing(&mut off, start), all[..2]);
        assert_eq!(off.compliance.policy_dir, Some(PathBuf::from("p")));
        off.registry.manifest_directory = None;
        off.registry.cache_directory = None;
        assert!(missing(&mut off, None).is_empty());
    }

    /// With an empty cache folder the node reads one file from its working directory. Neither
    /// "no folder" nor the node directory would give the same policies.
    #[test]
    fn an_empty_folder_setting_is_refused_by_name() {
        let home = tempfile::tempdir().unwrap();
        let full = home.path().display().to_string();
        for (empty, name) in [
            (nexus("", &full, &full), MANIFESTS),
            (nexus(&full, "", &full), CACHE),
            (nexus(&full, &full, ""), COMPLIANCE_FOLDER),
        ] {
            for start in [None, Some(home.path())] {
                assert_eq!(
                    refusal(&empty, start),
                    format!("{name} is empty; it must name a folder or be left out")
                );
            }
        }
        // The node never looks at the compliance folder of a seat without lane compliance.
        let mut off = nexus(&full, &full, "");
        off.compliance.enabled = false;
        assert!(resolve(&mut off, None).unwrap().missing.is_empty());
    }
}
