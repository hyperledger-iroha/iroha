//! The last check of a finished seat file: would this release's node start with it?
//!
//! The whole file goes through the node's own reader and parser, then through the checks that
//! the node and the Taira launcher make before they open anything. No key file is opened. Where
//! the file names one, a fixed public placeholder stands for the key, and the setting that must
//! belong to that key gets the placeholder's public half in the copy that is checked. So this
//! check cannot tell whether a key FILE belongs to its setting. The node's `--check-config`
//! opens the key files and does. A key inside the file is checked as it is.
//!
//! The folders for lane manifests are looked at too: [`check_folders`].
//!
//! No message repeats a value. A refusal of the node names only settings that the file has.

use super::{
    super::policy_sections::{account_scope, check_folders},
    accounts::{DISCRIMINANT, setting_names},
    *,
};
#[cfg(unix)]
use crate::taira_runtime_signer::validate_taira_launcher_config_v1;
use iroha_config::{
    node_config::{NodeConfigOptions, PROFILE_KEY, open_node_config_source},
    parameters::user,
    sora_profile::SoraProfileSelection,
};
use iroha_config_base::{
    file_source::{ConfigFileAccess, ConfigFileRequest, ConfigFileSource},
    toml::TomlSource,
    util::Emitter,
};
use iroha_crypto::{ExposedPrivateKey, PrivateKey, consensus_pop_prove, consensus_pop_verify};
use iroha_data_model::account::{AccountId, AccountIdBytes};
use std::{collections::BTreeSet, io::Read as _};

/// What must belong to a key.
#[derive(Clone, Copy)]
enum Public {
    /// This node's own key, which also stands in the lists of the validators.
    Node(&'static [&'static str]),
    /// A public key. If it is left out, the node takes it from the private one.
    Key(&'static [&'static str]),
    /// A one-key account.
    Account(&'static [&'static str]),
}

/// Every setting that names a file with a private key for the parser.
const KEY_FILES: [(&[&str], Public); 6] = [
    (&["private_key_file"], Public::Node(&["public_key"])),
    (
        &["soranet_transport_private_key_file"],
        Public::Key(&["soranet_transport_public_key"]),
    ),
    (
        &["streaming", "identity_private_key_file"],
        Public::Key(&["streaming", "identity_public_key"]),
    ),
    (
        &["network", "soranet_vpn", "operator_private_key_file"],
        Public::Account(&["network", "soranet_vpn", "operator_account_id"]),
    ),
    (
        &["torii", "account_onboarding", "private_key_file"],
        Public::Account(&["torii", "account_onboarding", "authority"]),
    ),
    (
        &["torii", "faucet", "private_key_file"],
        Public::Account(&["torii", "faucet", "authority"]),
    ),
];

/// The ISO bridge. The parser takes any text for its accounts, and Torii reads them when it starts.
const BRIDGE: [&str; 2] = ["torii", "iso_bridge"];

/// Accounts whose private key can stand in the file itself.
const SIGNERS: [(&[&str], &[&str]); 2] = [
    (
        &["network", "soranet_vpn", "operator_account_id"],
        &["network", "soranet_vpn", "operator_private_key"],
    ),
    (
        &["torii", "iso_bridge", "signer", "account_id"],
        &["torii", "iso_bridge", "signer", "private_key"],
    ),
];

/// Read a public file up to the limit of the parser, which then refuses a longer one.
fn read_public(path: &Path, maximum: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let limit = u64::try_from(maximum).map_err(io::Error::other)?;
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The launcher whose rules these are exists only on Unix hosts.
#[cfg(not(unix))]
fn validate_taira_launcher_config_v1(
    _: &iroha_config::parameters::actual::Root,
) -> Result<(), String> {
    Err("the rules of the Taira launcher are known on Unix hosts only".to_owned())
}

/// The placeholder keys, by the name that the checked copy has for their files.
struct Placeholders(BTreeMap<PathBuf, Zeroizing<String>>);

impl ConfigFileSource for Placeholders {
    fn read(&self, path: &Path, request: ConfigFileRequest) -> io::Result<Zeroizing<Vec<u8>>> {
        if request.access == ConfigFileAccess::Public {
            return read_public(path, request.maximum);
        }
        self.0
            .get(path)
            .map(|key| Zeroizing::new(key.as_bytes().to_vec()))
            .ok_or_else(|| refused("no key file is opened"))
    }
}

fn get<'a>(table: &'a toml::Table, path: &[&str]) -> Option<&'a toml::Value> {
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(table.get(*first)?, |value, name| value.get(*name))
}

fn get_mut<'a>(table: &'a mut toml::Table, path: &[&str]) -> Option<&'a mut toml::Value> {
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(table.get_mut(*first)?, |value, name| value.get_mut(*name))
}

/// A refusal that names one setting.
fn refuse(path: &[&str], why: &str) -> io::Error {
    io::Error::other(format!("{} {why}", path.join(".")))
}

/// The algorithm of the key of a one-key account in the text of this release.
fn account_algorithm(text: &str) -> Option<Algorithm> {
    let id = AccountIdBytes::from_i105_for_discriminant(text, DISCRIMINANT).ok()?;
    id.single_key_algorithm()
        .ok()
        .filter(|_| id.to_i105(DISCRIMINANT) == text)
}

/// Put the placeholder of this node into the lists of the validators, in place of its own key.
/// The proof that goes away is checked before.
fn replace_node(table: &mut toml::Table, own: &PublicKey, node: &KeyPair) -> io::Result<()> {
    let is_own = |key: &str| key.parse::<PublicKey>().is_ok_and(|key| key == *own);
    let list = |table: &toml::Table, name: &str| -> Vec<toml::Value> {
        let list = table.get(name).and_then(toml::Value::as_array);
        list.cloned().unwrap_or_default()
    };
    let mut peers = list(table, "trusted_peers");
    for peer in &mut peers {
        if let Some((key, address)) = peer.as_str().and_then(|peer| peer.split_once('@'))
            && is_own(key)
        {
            *peer = format!("{}@{address}", node.public_key()).into();
        }
    }
    let mut proofs = list(table, "trusted_peers_pop");
    for proof in &mut proofs {
        let text = |name: &str| proof.get(name).and_then(toml::Value::as_str);
        if !text("public_key").is_some_and(is_own) {
            continue;
        }
        let valid = text("pop_hex")
            .and_then(|proof| hex::decode(proof.trim_start_matches("0x")).ok())
            .is_some_and(|proof| consensus_pop_verify(own, &proof).is_ok());
        if !valid {
            return Err(refuse(
                &["trusted_peers_pop"],
                "has a wrong proof for this seat's own key",
            ));
        }
        let new =
            consensus_pop_prove(node.private_key()).map_err(|_| refused("no placeholder key"))?;
        if let Some(entry) = proof.as_table_mut() {
            entry.insert(
                "public_key".to_owned(),
                node.public_key().to_string().into(),
            );
            entry.insert("pop_hex".to_owned(), hex::encode(new).into());
        }
    }
    for (name, list) in [("trusted_peers", peers), ("trusted_peers_pop", proofs)] {
        if table.contains_key(name) {
            table.insert(name.to_owned(), list.into());
        }
    }
    Ok(())
}

/// Let a placeholder stand for every key file that the file names.
fn put_placeholders(table: &mut toml::Table) -> io::Result<Placeholders> {
    let mut keys = BTreeMap::new();
    for (seed, (file, public)) in (1_u8..).zip(KEY_FILES) {
        // The parser reads nothing for a faucet that is switched off.
        let enabled = get(table, &["torii", "faucet", "enabled"]).and_then(toml::Value::as_bool);
        if get(table, file).is_none()
            || (file[1..].first() == Some(&"faucet") && enabled == Some(false))
        {
            continue;
        }
        let (Public::Node(path) | Public::Key(path) | Public::Account(path)) = public;
        let text = get(table, path).map(|value| value.as_str().unwrap_or_default().to_owned());
        let algorithm = match (public, text.as_deref()) {
            (Public::Account(_), text) => text
                .and_then(account_algorithm)
                .ok_or_else(|| refuse(path, "is no one-key account in the form of this release"))?,
            (Public::Node(_), None) => Algorithm::BlsNormal,
            (Public::Key(_), None) => Algorithm::Ed25519,
            (_, Some(text)) => text
                .parse::<PublicKey>()
                .ok()
                .and_then(|key| key.try_algorithm().ok())
                .ok_or_else(|| refuse(path, "is no public key"))?,
        };
        let pair = KeyPair::try_from_seed(vec![seed; 32], algorithm)
            .map_err(|_| refused("no placeholder key"))?;
        let private = ExposedPrivateKey(pair.private_key().clone())
            .try_to_multihash_string()
            .map_err(|_| refused("no placeholder key"))?;
        let name = format!("/seat-config/placeholder-{seed}");
        keys.insert(PathBuf::from(&name), Zeroizing::new(private));
        if let Some(file) = get_mut(table, file) {
            *file = name.into();
        }
        let own = text
            .as_deref()
            .and_then(|text| text.parse::<PublicKey>().ok());
        if let (Public::Node(_), Some(own)) = (public, own) {
            replace_node(table, &own, &pair)?;
        }
        if let Some(place) = get_mut(table, path) {
            *place = match public {
                Public::Account(_) => AccountId::new(pair.public_key().clone())
                    .id_bytes()
                    .to_i105(DISCRIMINANT),
                Public::Node(_) | Public::Key(_) => pair.public_key().to_string(),
            }
            .into();
        }
    }
    Ok(Placeholders(keys))
}

/// Check the accounts that the parser takes as they are, or answers with a panic: one whose
/// private key stands in the file and is another one, and those of the ISO bridge.
fn check_accounts(table: &toml::Table) -> io::Result<()> {
    let account = |value: &toml::Value| {
        let text = value.as_str()?;
        AccountIdBytes::from_i105_for_discriminant(text, DISCRIMINANT).ok()
    };
    let bridge = get(table, &BRIDGE)
        .filter(|bridge| bridge.get("enabled").and_then(toml::Value::as_bool) == Some(true));
    for (path, key) in SIGNERS {
        if path.starts_with(&BRIDGE) && bridge.is_none() {
            continue;
        }
        let [Some(id), Some(private)] = [path, key].map(|path| get(table, path)) else {
            continue;
        };
        let pair = private
            .as_str()
            .and_then(|key| key.parse::<PrivateKey>().ok())
            .and_then(|key| KeyPair::from_private_key(key).ok())
            .ok_or_else(|| refuse(key, "is no private key"))?;
        let owner = AccountId::new(pair.public_key().clone());
        if account(id).as_ref() != Some(owner.id_bytes()) {
            return Err(refuse(path, "does not belong to the private key beside it"));
        }
    }
    let aliases = bridge
        .and_then(|bridge| bridge.get("account_aliases"))
        .and_then(toml::Value::as_array);
    let known = |alias: &toml::Value| alias.get("account_id").and_then(account).is_some();
    if !aliases.is_none_or(|aliases| aliases.iter().all(known)) {
        return Err(refuse(
            &["torii", "iso_bridge", "account_aliases[]", "account_id"],
            "is no account in the form of this release",
        ));
    }
    Ok(())
}

/// The settings of a file that a text of the node names. A longer name hides its beginning.
fn named(text: &str, names: &BTreeSet<String>) -> Vec<String> {
    let mut candidates = BTreeSet::new();
    for name in names {
        // The node counts the places of a list, so only the part before the first one is looked
        // for. A single plain word is too common in a text.
        let name = name.split(['[', '*']).next().unwrap_or_default();
        let name = name.trim_end_matches('.');
        for (end, _) in name.match_indices('.').chain([(name.len(), "")]) {
            if name[..end].contains(['.', '_']) {
                candidates.insert(&name[..end]);
            }
        }
    }
    let in_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
    let occurs = |name: &str| {
        text.match_indices(name).any(|(start, _)| {
            let before = text[..start].chars().next_back();
            let mut after = text[start + name.len()..].chars();
            let next = after.next();
            before.is_none_or(|letter| !in_name(letter) && letter != '.')
                && next.is_none_or(|letter| !in_name(letter))
                && (next != Some('.') || after.next().is_none_or(|letter| !in_name(letter)))
        })
    };
    candidates
        .into_iter()
        .filter(|name| occurs(name))
        .map(str::to_owned)
        .collect()
}

/// What to say of a refusal of the node. Its own text can hold a value.
fn node_refusal(text: &str, names: &BTreeSet<String>) -> String {
    let found = named(text, names);
    let which = if found.is_empty() {
        "it names no setting of the file".to_owned()
    } else {
        format!("it names {}", found.join(", "))
    };
    format!(
        "the node of this release refuses the finished file: {which}; its --check-config says why"
    )
}

/// Say this if the parser panics while it reads the finished file. It does so for some settings,
/// with the value in its text.
pub(super) fn name_panics(table: &toml::Table) {
    let names = setting_names(table);
    std::panic::set_hook(Box::new(move |panic| {
        let reason = node_refusal(panic.payload_as_str().unwrap_or_default(), &names);
        say(&format!(
            "Seat configuration refused ({reason}). This command did not change the seat's file"
        ));
    }));
}

/// Read the finished file as the node does when it starts with `--sora`, without its key files,
/// and make the checks that the node and the Taira launcher make before they open anything.
///
/// # Errors
/// Names the settings that the node refuses. The parser may also panic: see [`name_panics`].
pub(super) fn check_finished(path: &Path, finished: &toml::Table) -> io::Result<()> {
    let mut table = finished.clone();
    for name in ["extends", PROFILE_KEY, "data_dir"] {
        if table.contains_key(name) {
            // Each of them brings settings from elsewhere.
            return Err(refuse(
                &[name],
                "is set, so the file does not hold everything",
            ));
        }
    }
    check_accounts(&table)?;
    let files = put_placeholders(&mut table)?;
    let names = setting_names(finished);
    let refusal = |report: &dyn std::fmt::Debug| {
        io::Error::other(node_refusal(&format!("{report:?}"), &names))
    };
    let _literals = account_scope(&table)?;
    let source = TomlSource::new(path.to_path_buf(), table);
    let (reader, _) = open_node_config_source(source, NodeConfigOptions { sora: true })
        .map_err(|report| refusal(&report))?
        .into_parts();
    let profile = SoraProfileSelection::from_reader(&reader);
    let mut config = reader
        .read_and_complete::<user::Root>()
        .map_err(|report| refusal(&report))?
        .parse_with_file_source(&files)
        .map_err(|report| refusal(&report))?;
    profile.apply(&mut config);
    config.apply_storage_budget();

    crate::validate_network_frame_runtime_limit(&config).map_err(|_| {
        refuse(
            &["network", "max_frame_bytes"],
            "is too small for the messages of this release; see the other max_frame_bytes settings too",
        )
    })?;
    let mut emitter = Emitter::new();
    crate::validate_config_runtime(&mut emitter, &config);
    crate::finish_config_validation(emitter).map_err(|report| refusal(&report))?;
    // These texts are fixed ones of the launcher and repeat no setting.
    validate_taira_launcher_config_v1(&config).map_err(io::Error::other)
}

/// Everything that must hold before a finished file replaces a seat's file. Returns what a
/// person must know of the folders that it names.
///
/// # Errors
/// As [`check_finished`] and [`check_folders`].
pub(super) fn check(request: &Request, finished: &toml::Table) -> io::Result<Vec<String>> {
    check_finished(&request.config, finished)?;
    check_folders(&request.config, finished, request.sections.as_deref())
}

#[cfg(all(test, unix))]
#[path = "seat_config_check_tests.rs"]
mod tests;
