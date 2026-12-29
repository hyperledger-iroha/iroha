//! Read the settings of the seat's node that enter value 3, and nothing else of its file.
//!
//! Five cells of the State root come from the node's configuration file. Only the tables that
//! decide them are read. Keys, addresses and paths of key files are replaced by placeholders
//! before the node's own parser runs. `taira-verify-history` never needs a key of the seat.
//! The command `policy-sections` of the PQ launcher reads the file by the same rule.

use super::{Path, Result};
use iroha_config::{
    node_config::{NodeConfigOptions, PROFILE_KEY, open_node_config_source},
    parameters::{actual::Root, user},
    sora_profile::SoraProfileSelection,
};
use iroha_config_base::toml::TomlSource;
use iroha_core::state::taira_successor::node_folders::{self, COMPLIANCE_FOLDER};
use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair};
use iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1;

/// Everything that decides the five cells. `crypto` holds no key: it selects the retired
/// staking terms that `[nexus.staking]` of the original network still carries.
const POLICIES: [&str; 6] = [
    "chain",
    "chain_discriminant",
    "crypto",
    "gov",
    "nexus",
    "oracle",
];

/// Read the policy settings of one node file, as a node started with `--sora` does.
///
/// `node_directory` is the folder in which that node is started. A relative policy folder counts
/// from there, and from nowhere else: see [`node_folders::resolve`]. A manifest or cache folder
/// that is not there is named on stderr, because the node starts without it.
///
/// The keys and addresses in the result are placeholders. It must start no node.
///
/// # Errors
///
/// Refuses a file that is not self-contained, another chain, a relative policy folder without
/// `node_directory`, an empty folder setting, a missing compliance folder, and settings that the
/// node refuses. No message repeats a setting.
pub(crate) fn read(path: &Path, node_directory: Option<&Path>) -> Result<Root> {
    let (config, missing) = read_and_name_missing(path, node_directory)?;
    for name in missing {
        eprintln!(
            "Note: {name} names no folder here. The node starts without it and reads no file there"
        );
    }
    Ok(config)
}

fn read_and_name_missing(
    path: &Path,
    node_directory: Option<&Path>,
) -> Result<(Root, Vec<&'static str>)> {
    let mut seat = TomlSource::from_file(path)
        .map_err(|_| "the node configuration is not a readable TOML file")?;
    if seat.table().contains_key("extends") || seat.table().contains_key(PROFILE_KEY) {
        return Err("the node configuration uses `extends` or a profile".into());
    }
    let mut source = TomlSource::inline(
        placeholder()?
            .parse()
            .map_err(|_| "no placeholder configuration")?,
    );
    for name in POLICIES {
        if let Some(value) = seat.table_mut().remove(name) {
            source.table_mut().insert(name.to_owned(), value);
        }
    }
    // Storage budgets differ between the seats and enter no cell.
    if let Some(nexus) = source
        .table_mut()
        .get_mut("nexus")
        .and_then(|value| value.as_table_mut())
    {
        nexus.remove("storage");
    }
    let invalid = || "the node refuses a policy setting; its --check-config says which";
    let (reader, _) = open_node_config_source(source, NodeConfigOptions { sora: true })
        .map_err(|_| invalid())?
        .into_parts();
    let profile = SoraProfileSelection::from_reader(&reader);
    let mut config = reader
        .read_and_complete::<user::Root>()
        .map_err(|_| invalid())?
        .parse()
        .map_err(|_| invalid())?;
    profile.apply(&mut config);
    if config.common.chain.as_str() != TAIRA_CHAIN_ID_V1 {
        return Err("the node configuration is for another chain".into());
    }
    let missing = node_folders::resolve(&mut config.nexus, node_directory)?.missing;
    if missing.contains(&COMPLIANCE_FOLDER) {
        return Err(format!(
            "{COMPLIANCE_FOLDER} names no folder here, and the node does not start without it"
        )
        .into());
    }
    Ok((config, missing))
}

/// Values that the node requires and no cell depends on. The keys come from fixed public
/// seeds, so they protect nothing and must sign nothing.
fn placeholder() -> Result<String> {
    let pair = |seed: u8, algorithm| -> Result<(String, String)> {
        let (public, private) = KeyPair::try_from_seed(vec![seed; 32], algorithm)
            .map_err(|_| "no placeholder key")?
            .into_parts();
        let private = ExposedPrivateKey(private)
            .try_to_multihash_string()
            .map_err(|_| "no placeholder key")?;
        Ok((public.to_string(), private))
    };
    let (node, node_private) = pair(1, Algorithm::BlsNormal)?;
    let (transport, transport_private) = pair(2, Algorithm::Ed25519)?;
    let (streaming, streaming_private) = pair(3, Algorithm::Ed25519)?;
    Ok(format!(
        r#"
public_key = "{node}"
private_key = "{node_private}"
soranet_transport_public_key = "{transport}"
soranet_transport_private_key = "{transport_private}"
[network]
address = "addr:127.0.0.1:1337#8F78"
public_address = "addr:127.0.0.1:1337#8F78"
[torii]
address = "addr:127.0.0.1:8080#8942"
[genesis]
public_key = "{transport}"
expected_hash = "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
[streaming]
identity_public_key = "{streaming}"
identity_private_key = "{streaming_private}"
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn settings(text: &str) -> Result<Root> {
        read_for(text, None).map(|(config, _)| config)
    }

    fn read_for(text: &str, node_directory: Option<&Path>) -> Result<(Root, Vec<&'static str>)> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(&file, text).unwrap();
        read_and_name_missing(&file, node_directory)
    }

    fn file(more: &str) -> String {
        format!("chain = \"{TAIRA_CHAIN_ID_V1}\"\nchain_discriminant = 369\n{more}")
    }

    /// The key values are no keys and the key file does not exist. The parser would refuse
    /// both if it saw them.
    #[test]
    fn the_keys_of_the_seat_are_not_read() {
        let own = settings(&file(
            "private_key = \"no key\"\nprivate_key_file = \"/absent/key\"\n\
             [torii]\naddress = \"no address\"\n",
        ))
        .unwrap();
        let plain = settings(&file("")).unwrap();
        assert_eq!(
            own.common.key_pair.public_key(),
            plain.common.key_pair.public_key()
        );
    }

    #[test]
    fn another_chain_a_profile_or_a_relative_folder_is_refused() {
        for (text, reason) in [
            (file("extends = \"base.toml\"\n"), "extends"),
            (
                "chain = \"another-chain\"\n".to_owned(),
                "for another chain",
            ),
            (
                file("[nexus.registry]\nmanifest_directory = \"manifests\"\n"),
                "nexus.registry.manifest_directory is a relative folder",
            ),
            ("chain = ".to_owned(), "readable TOML"),
        ] {
            let refusal = settings(&text).err().unwrap().to_string();
            assert!(refusal.contains(reason), "{reason}: {refusal}");
        }
    }

    /// The repository's template names relative folders. They count from the folder in which the
    /// node is started, and nothing else is assumed when nobody names it.
    #[test]
    fn the_folders_of_the_template_count_from_the_named_node_directory() {
        let template = TomlSource::inline(
            include_str!("../../../../../../../../configs/soranexus/taira/config.toml")
                .parse()
                .unwrap(),
        );
        let registry = &template.table()["nexus"]["registry"];
        let [manifests, cache] = ["manifest_directory", "cache_directory"]
            .map(|name| registry[name].as_str().expect("the template sets both"));
        assert!(Path::new(manifests).is_relative() && Path::new(cache).is_relative());
        let text = file(&format!(
            "[nexus.registry]\nmanifest_directory = '{manifests}'\ncache_directory = '{cache}'\n"
        ));
        let refusal = settings(&text).err().unwrap().to_string();
        assert!(refusal.ends_with("--node-directory"), "{refusal}");

        let home = tempfile::tempdir().unwrap();
        let start = home.path();
        let missing = read_for(&text, Some(start)).unwrap().1;
        assert_eq!(
            missing,
            [
                "nexus.registry.manifest_directory",
                "nexus.registry.cache_directory"
            ]
        );
        for folder in [manifests, cache] {
            fs::create_dir_all(start.join(folder)).unwrap();
        }
        let (config, missing) = read_for(&text, Some(start)).unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        let registry = &config.nexus.registry;
        assert_eq!(registry.manifest_directory, Some(start.join(manifests)));
        assert_eq!(registry.cache_directory, Some(start.join(cache)));
        assert!(read_for(&text, Some(Path::new("configs"))).is_err());
    }

    /// With an empty cache folder the node reads `governance_catalog.json` from its working
    /// directory. This program cannot know that file, so it computes no value.
    #[test]
    fn an_empty_manifest_or_cache_folder_is_refused_by_name() {
        let home = tempfile::tempdir().unwrap();
        for name in ["manifest_directory", "cache_directory"] {
            let text = file(&format!("[nexus.registry]\n{name} = \"\"\n"));
            for start in [None, Some(home.path())] {
                let refusal = read_for(&text, start).err().unwrap().to_string();
                assert_eq!(
                    refusal,
                    format!("nexus.registry.{name} is empty; it must name a folder or be left out")
                );
            }
        }
    }

    /// The node does not start without its compliance folder, so no value is computed then.
    #[test]
    fn a_missing_compliance_folder_is_refused_only_if_the_node_needs_it() {
        let home = tempfile::tempdir().unwrap();
        let text = |enabled: bool| {
            file(&format!(
                "[nexus.compliance]\nenabled = {enabled}\npolicy_dir = 'policies'\n"
            ))
        };
        let refusal = read_for(&text(true), Some(home.path())).err().unwrap();
        assert!(
            refusal.to_string().contains("does not start without it"),
            "{refusal}"
        );
        assert!(settings(&text(true)).is_err());
        settings(&text(false)).unwrap();
        fs::create_dir(home.path().join("policies")).unwrap();
        read_for(&text(true), Some(home.path())).unwrap();
    }
}
