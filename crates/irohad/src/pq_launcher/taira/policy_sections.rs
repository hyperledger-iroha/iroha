//! Name the policy sections in which the seats' configuration files differ.
//!
//! Five sections of the State root come from each seat's own configuration file. One
//! different number on one seat gives another root at the encoding cut, and then nobody can
//! sign. `policy-sections CONFIG` computes the five policies as the node does, defaults and
//! manifest files included, and writes one digest for each. Two more digests hold the chain and
//! the crypto terms of the file. `policy-sections --compare` names what differs between four
//! such outputs.
//!
//! Only the tables of the five policies, the chain, the crypto terms and the public key are read
//! from the file. The parser of the node gets a placeholder for everything else, above all for
//! private keys and the paths of key files, and it gets no access to files. No message repeats
//! a setting, an address or a key.
//!
//! The node reads a relative manifest or compliance folder from the folder in which it is
//! started. This command does not know that folder, so `--node-directory` must name it then. The
//! output says which one was used.
//!
//! A file of the old release names accounts in a form that this release refuses. With
//! `--addresses` the command reads such a file as `seat-config` will write it, so the outputs
//! before and after that change are equal. The lane manifests name accounts too: with
//! `--renewed-manifests` it writes one new folder with the new addresses for all seats and reads
//! that ([`manifests`]). `--account-settings` names the account settings of a file, without a value.

use super::{
    seat_config::{
        about,
        accounts::{self, Addresses},
        locate,
    },
    *,
};
use iroha_config::{
    node_config::{NodeConfigOptions, PROFILE_KEY, open_node_config_source},
    parameters::{
        actual::{
            Governance, LegacyGenesisCryptoV1, Nexus, Oracle, Root as Config,
            execution_policy_digest_v1, nexus_consensus_policy_digest_with_runtime_policies,
        },
        user,
    },
    sora_profile::SoraProfileSelection,
};
use iroha_config_base::{
    file_source::{ConfigFileRequest, ConfigFileSource},
    toml::TomlSource,
};
use iroha_crypto::ExposedPrivateKey;
use iroha_data_model::account::address::ChainDiscriminantGuard;
use iroha_model_base::chain::ChainId;
use std::{collections::BTreeSet, ffi::OsString, fs, io::Write as _, path::PathBuf};

#[path = "policy_sections_manifests.rs"]
mod manifests;

pub(super) use manifests::{Renewal, check_folders};

/// First line of every output. Another format needs another number.
const HEADER: &str = "policy-sections v1";

/// What is compared, in the order of the output. The first five are sections of the State root.
/// The last two are no section, but the seats must agree on them too: with another value a seat
/// does not start, or computes another execution policy digest than the others.
const SECTIONS: [&str; 7] = [
    "state.oracle",
    "state.gov",
    "state.nexus",
    "state.lane_manifests",
    "state.lane_compliance",
    "config.chain",
    "config.crypto",
];

/// What address literals depend on.
const NETWORK: [&str; 2] = ["chain", "chain_discriminant"];

/// Everything that decides the five sections. `crypto` holds no key: it selects the retired
/// staking terms that `[nexus.staking]` of the original network still carries.
pub(super) const POLICIES: [&str; 6] = [
    "chain",
    "chain_discriminant",
    "crypto",
    "gov",
    "nexus",
    "oracle",
];

/// What an output says in place of a folder if no setting is relative. A folder is in quotes.
const UNUSED: &str = "unused";

/// An output has eleven lines. One of them can hold a path.
const OUTPUT_LIMIT: u64 = 16_384;

#[derive(Parser)]
#[command(
    name = "policy-sections",
    about = "Write or compare digests of the five policies that a seat's configuration file puts into the State root. Reads the manifest and compliance folders that the file names. Prints no setting and opens no key file."
)]
struct Request {
    /// Compare four outputs of this command, one per seat. Prints `same`, or the name of
    /// everything that differs.
    #[arg(long, num_args = 4, value_name = "OUTPUT", conflicts_with = "config")]
    compare: Option<Vec<PathBuf>>,
    /// The absolute path of the folder in which this seat's node is started: `WorkingDirectory`
    /// of its systemd unit. The node reads a relative folder in `nexus.registry` or
    /// `nexus.compliance` from there. Needed only if the file has such a relative folder.
    #[arg(long, value_name = "FOLDER", conflicts_with = "compare")]
    node_directory: Option<PathBuf>,
    /// The converter's table `addresses.tsv`, with the old and the new text of every account.
    /// Needed for a file of the old release that names an account.
    #[arg(long, value_name = "TABLE", conflicts_with = "compare")]
    addresses: Option<PathBuf>,
    /// The new folder for the lane manifests with the new addresses. Needed if a manifest names
    /// an account of the old release. It is one folder with the same absolute path for all seats:
    /// if it is not there, the command writes it, and if it is there, the manifests of this seat
    /// must be exactly those in it. If the cache folder of the file is another folder than that
    /// of the manifests, the same holds for a second folder with `.cache` at the end of the name.
    /// The command says which setting of the policy file must name which folder. The old folders
    /// stay for a rollback.
    #[arg(long, value_name = "NEW_FOLDER", requires = "addresses")]
    renewed_manifests: Option<PathBuf>,
    /// Print only the names of the settings that hold an account, each with the form of the
    /// account: `old`, `new`, `unreadable`, or `other` for a setting without an address. An
    /// address in an unexpected setting is `unlisted`, a setting that this release reads in
    /// another way is `changed`, and a manifest that was not read is `unread`. A setting that
    /// names files with accounts that no command converts is `not-converted`.
    #[arg(long, conflicts_with_all = ["compare", "addresses"])]
    account_settings: bool,
    /// Write every old address of the file and its lane manifests to this new file, one in each
    /// line, for the converter. The file must not be there, also when the command is repeated.
    #[arg(long, value_name = "NEW_FILE", requires = "account_settings")]
    old_addresses: Option<PathBuf>,
    /// The configuration file of one seat.
    #[arg(required_unless_present = "compare")]
    config: Option<PathBuf>,
}

/// The parser asks for no file here, and gets none if it does.
struct NoFiles;

impl ConfigFileSource for NoFiles {
    fn read(&self, _: &Path, _: ConfigFileRequest) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(refused("no file that the configuration names is read"))
    }
}

/// Values that the node requires and no section depends on. The keys come from fixed public
/// seeds, so they protect nothing and must sign nothing.
fn placeholder() -> io::Result<toml::Table> {
    let pair = |seed: u8, algorithm| -> io::Result<(String, String)> {
        let (public, private) = KeyPair::try_from_seed(vec![seed; 32], algorithm)
            .map_err(|_| refused("no placeholder key"))?
            .into_parts();
        let private = ExposedPrivateKey(private)
            .try_to_multihash_string()
            .map_err(|_| refused("no placeholder key"))?;
        Ok((public.to_string(), private))
    };
    let (node, node_private) = pair(1, Algorithm::BlsNormal)?;
    let (transport, transport_private) = pair(2, Algorithm::Ed25519)?;
    let (streaming, streaming_private) = pair(3, Algorithm::Ed25519)?;
    format!(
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
    )
    .parse()
    .map_err(|_| refused("no placeholder configuration"))
}

/// Read the named top-level settings of a seat's file with the node's own functions, as a node
/// started with `--sora`. Everything else is a placeholder.
///
/// # Errors
/// A file that is not self-contained, and settings that the node refuses. The node may also
/// panic on a setting: see [`withhold_panic_message`].
pub(super) fn node_view(path: &Path, seat: &toml::Table, names: &[&str]) -> io::Result<Config> {
    if seat.contains_key("extends") || seat.contains_key(PROFILE_KEY) {
        return Err(refused("the file uses `extends` or a profile"));
    }
    let mut table = placeholder()?;
    for name in names {
        if let Some(value) = seat.get(*name) {
            table.insert((*name).to_owned(), value.clone());
        }
    }
    // Storage budgets differ between the seats and enter no section.
    if let Some(nexus) = table.get_mut("nexus").and_then(toml::Value::as_table_mut) {
        nexus.remove("storage");
    }
    let invalid = || refused("the node refuses a policy setting; its --check-config says which");
    let source = TomlSource::new(path.to_path_buf(), table);
    let (reader, _) = open_node_config_source(source, NodeConfigOptions { sora: true })
        .map_err(|_| invalid())?
        .into_parts();
    let profile = SoraProfileSelection::from_reader(&reader);
    let mut config = reader
        .read_and_complete::<user::Root>()
        .map_err(|_| invalid())?
        .parse_with_file_source(&NoFiles)
        .map_err(|_| invalid())?;
    profile.apply(&mut config);
    Ok(config)
}

/// What [`resolve_folders`] found.
struct Folders {
    /// The settings that name no folder here.
    missing: Vec<&'static str>,
    /// Whether a setting was relative, so that the folder of the node decides what is read.
    relative: bool,
}

/// Point the settings at the folders that the node of this seat reads.
///
/// The configuration parser hands these paths on unchanged (`iroha_config`, `parameters/user.rs`,
/// `LaneRegistryConfig::parse`). The node gives them to `fs::read_dir` as they are
/// (`iroha_core`, `governance/manifest.rs`, `LaneManifestRegistry::collect_manifest_sources`,
/// and `compliance/mod.rs`, `LaneComplianceEngine::from_directory`) and never changes its working
/// directory. So a relative one counts from the folder in which the node is started, not from
/// that of the configuration file.
///
/// A node without its manifest or cache folder logs that and reads no file there. It starts
/// unless a governed lane then has no manifest, and [`digests`] refuses that. It does not start
/// without the compliance folder that it needs, and [`digests`] refuses that too.
///
/// An empty setting is refused, although the node starts with it: it would find no manifest, but
/// would read `governance_catalog.json` from its working directory
/// (`LaneManifestRegistry::governance_overlay_path`). No folder can stand for that here.
fn resolve_folders(nexus: &mut Nexus, start: Option<&Path>) -> io::Result<Folders> {
    if start.is_some_and(|start| !start.is_absolute() || !start.is_dir()) {
        return Err(refused(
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
        folders.push((
            "nexus.compliance.policy_dir",
            &mut nexus.compliance.policy_dir,
        ));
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
            let start = start.ok_or_else(|| {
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

/// Name the account settings of one file and of its lane manifests, without a value, and write
/// their old addresses to a new file if one is named. No parser of the node is used, so this
/// works for every file that is TOML.
fn survey(config: &Path, start: Option<&Path>, addresses: Option<&Path>) -> io::Result<String> {
    let source = read_source(config)?;
    let mut text = accounts::survey(source.table());
    let mut old = accounts::old_addresses(source.table());
    let registry = source
        .table()
        .get("nexus")
        .and_then(|nexus| nexus.get("registry"));
    for name in ["manifest_directory", "cache_directory"] {
        let Some(folder) = registry
            .and_then(|registry| registry.get(name))
            .and_then(toml::Value::as_str)
        else {
            continue;
        };
        // An absolute folder stays as it is here.
        let folder = start.map_or_else(|| PathBuf::from(folder), |start| start.join(folder));
        let files = if folder.is_absolute() {
            accounts::manifests(&folder).ok()
        } else {
            None
        };
        let Some(files) = files else {
            text.push_str(&format!("unread nexus.registry.{name}\n"));
            continue;
        };
        for (file, content) in files {
            let found = content.as_deref().map(accounts::old_words);
            let form = match &found {
                None => "unread",
                Some(words) if words.is_empty() => "other",
                Some(_) => "old",
            };
            text.push_str(&format!("{form} nexus.registry.{name}/{file:?}\n"));
            old.extend(found.unwrap_or_default());
        }
    }
    if let Some(path) = addresses {
        let mut list = old.into_iter().collect::<Vec<_>>().join("\n");
        if !list.is_empty() {
            list.push('\n');
        }
        let of_list = about("the new list of addresses", path);
        let (folder, name) = locate(path).map_err(&of_list)?;
        folder
            .write_atomic(name, list.as_bytes(), PublishMode::CreateNew)
            .map_err(&of_list)?;
    }
    Ok(text)
}

/// One digest per name in [`SECTIONS`]. A change in one source moves only its own digest:
/// `plain`, a view without any policy table, stands in for the other sources, and one constant
/// for the chain.
fn digests(seat: &Config, plain: &Config) -> io::Result<[[u8; 32]; 7]> {
    // Manifest files hold account literals of the seat's network.
    let _literals = ChainDiscriminantGuard::enter(*seat.common.chain_discriminant.value());
    let execution =
        |oracle: &Oracle, governance: &Governance, crypto: Option<&LegacyGenesisCryptoV1>| {
            execution_policy_digest_v1(
                &ChainId::from(TAIRA_CHAIN_ID_V1),
                &plain.pipeline,
                oracle,
                &plain.fraud_monitoring,
                governance,
                &plain.content,
                &plain.settlement,
                [0; 32],
                [0; 32],
                crypto,
            )
        };
    // The loaded compliance files are a section of their own; here a constant stands for them.
    let lanes = |nexus: &Nexus| {
        let compliance = nexus.compliance.enabled.then_some([0; 32]);
        nexus_consensus_policy_digest_with_runtime_policies(nexus, None, compliance, None)
            .map_err(|_| refused("the nexus settings have no canonical form"))
    };
    // The State section leaves out the retired staking terms, but the policy digest of the peer
    // handshake holds them. A difference there must be named too.
    let mut current = seat.nexus.clone();
    current.legacy_genesis = None;
    let nexus = [lanes(&current)?, lanes(&seat.nexus)?].concat();
    let manifests = crate::freeze_lane_manifests_for_startup_replay(&seat.nexus)
        .map_err(|_| refused("a governed lane has no valid manifest in the configured folders"))?
        .baseline_consensus_policy_digest();
    let compliance = crate::freeze_lane_compliance_for_startup_replay(&seat.nexus)
        .map_err(|_| refused("the lane compliance policies cannot be loaded or miss a lane"))?
        .map(|engine| engine.consensus_policy_digest().to_vec());
    let chain: &str = seat.common.chain.as_ref();
    let discriminant = seat.common.chain_discriminant.value().to_le_bytes();
    // The other two settings of `[crypto]` choose an implementation and change no result.
    let retired = seat.nexus.legacy_genesis.as_ref().map(|old| &old.crypto);
    let crypto = [
        execution(&plain.oracle, &plain.gov, retired).as_slice(),
        seat.crypto.default_hash.as_bytes(),
        seat.crypto.sm2_distid_default.as_bytes(),
    ]
    .join(&0_u8);
    let sources = [
        execution(&seat.oracle, &plain.gov, None).to_vec(),
        execution(&plain.oracle, &seat.gov, None).to_vec(),
        nexus,
        manifests.to_vec(),
        compliance.unwrap_or_default(),
        [discriminant.as_slice(), chain.as_bytes()].concat(),
        crypto,
    ];
    Ok(std::array::from_fn(|index| {
        Hash::new([SECTIONS[index].as_bytes(), sources[index].as_slice()].join(&0_u8)).into()
    }))
}

/// Tell one seat's output from another's without naming the seat: a digest of its public key.
fn seat_mark(seat: &toml::Table) -> io::Result<String> {
    let key: PublicKey = seat
        .get("public_key")
        .and_then(toml::Value::as_str)
        .and_then(|key| key.parse().ok())
        .ok_or_else(|| refused("public_key is missing or invalid"))?;
    let key = key.to_string();
    let mark = Hash::new([b"policy-sections seat".as_slice(), key.as_bytes()].join(&0_u8));
    Ok(hex::encode(mark.as_ref()))
}

fn read_source(path: &Path) -> io::Result<TomlSource> {
    TomlSource::from_file(path)
        .map_err(|_| refused("the file is missing, too large, a link or not TOML"))
}

/// Whether `seat-config` has written this file: it removes `genesis.file` and leaves no address
/// of the old release.
fn is_finished(seat: &toml::Table) -> bool {
    let genesis = seat.get("genesis").and_then(|genesis| genesis.get("file"));
    genesis.is_none() && accounts::old_addresses(seat).is_empty()
}

/// Compute the output for one seat, and name the settings whose folder is missing. `start` is
/// the folder in which the node of this seat is started, if it is known.
pub(super) fn describe(
    path: &Path,
    start: Option<&Path>,
    build: &str,
    renewal: &Renewal<'_>,
) -> io::Result<(String, Vec<&'static str>)> {
    describe_table(path, read_source(path)?.table(), start, build, renewal)
}

/// The work of [`describe`] for a file that is read already.
///
/// The new addresses must not be put into a finished file here: a setting that still names an
/// old folder would then look right, and no node would start.
// The path is escaped on purpose, so that it cannot add a line.
#[allow(clippy::unnecessary_debug_formatting)]
fn describe_table(
    path: &Path,
    source: &toml::Table,
    start: Option<&Path>,
    build: &str,
    renewal: &Renewal<'_>,
) -> io::Result<(String, Vec<&'static str>)> {
    let finished = is_finished(source);
    if finished && renewal.addresses.is_some() {
        return Err(refused(
            "the file has no genesis.file and no address of the old release, so seat-config has written it; read it as it is, without a table and without a new folder",
        ));
    }
    // The accounts in other tables do not matter here. `seat-config` looks at them.
    let policies = source
        .iter()
        .filter(|(name, _)| POLICIES.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let mut table = source.clone();
    table.extend(accounts::converted(&policies, renewal.addresses.as_ref())?);
    let mut seat = node_view(path, &table, &POLICIES)?;
    let folders = resolve_folders(&mut seat.nexus, start)?;
    manifests::renew(&mut seat.nexus, renewal, finished)?;
    let start = start
        .filter(|_| folders.relative)
        .map_or_else(|| UNUSED.to_owned(), |start| format!("{start:?}"));
    let plain = node_view(path, source, &NETWORK)?;
    let mut lines = vec![
        HEADER.to_owned(),
        format!("build {build}"),
        format!("node-directory {start}"),
        format!("seat {}", seat_mark(source)?),
    ];
    for (name, digest) in SECTIONS.iter().zip(digests(&seat, &plain)?) {
        lines.push(format!("{name} {}", hex::encode(digest)));
    }
    Ok((lines.join("\n") + "\n", folders.missing))
}

/// One output, checked line by line.
struct Output<'a> {
    build: &'a str,
    start: &'a str,
    seat: &'a str,
    digests: Vec<&'a str>,
}

/// Read one output. Anything else is refused as a whole.
fn parse_output(text: &str) -> Option<Output<'_>> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    if lines.next()? != HEADER {
        return None;
    }
    let build = lines.next()?.strip_prefix("build ")?;
    let start = lines.next()?.strip_prefix("node-directory ")?;
    if start != UNUSED && !(start.starts_with('"') && start.ends_with('"')) {
        return None;
    }
    let mut digest = |name: &str| {
        let digest = lines.next()?.strip_prefix(name)?.strip_prefix(' ')?;
        let hexadecimal = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        (digest.len() == 64 && digest.bytes().all(hexadecimal)).then_some(digest)
    };
    let seat = digest("seat")?;
    let digests = SECTIONS.into_iter().map(digest).collect::<Option<_>>()?;
    lines.next().is_none().then_some(Output {
        build,
        start,
        seat,
        digests,
    })
}

/// The names in [`SECTIONS`] whose digests are not the same in every output.
fn differing(outputs: &[String]) -> io::Result<Vec<&'static str>> {
    let seats = outputs
        .iter()
        .map(|output| parse_output(output))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(foreign)?;
    let Some((first, rest)) = seats.split_first() else {
        return Err(refused("there is nothing to compare"));
    };
    if rest.iter().any(|seat| seat.build != first.build) {
        return Err(refused("the outputs come from different builds"));
    }
    let differs = |index: usize| {
        rest.iter()
            .any(|seat| seat.digests[index] != first.digests[index])
    };
    let names = SECTIONS.iter().enumerate();
    Ok(names
        .filter(|(index, _)| differs(*index))
        .map(|(_, name)| *name)
        .collect())
}

fn foreign() -> io::Error {
    refused("one of the files is no policy-sections output")
}

fn read_output(path: &Path) -> io::Result<String> {
    if fs::metadata(path)?.len() > OUTPUT_LIMIT {
        return Err(foreign());
    }
    fs::read_to_string(path)
}

/// Read the outputs of the seats. A file or a seat that is there twice would hide the seat left
/// out. Each node is started in a folder of its own, where its enrollment lies, so a folder that
/// is there twice is wrong for one of the two seats.
fn read_outputs(paths: &[PathBuf]) -> io::Result<Vec<String>> {
    let mut files = BTreeSet::new();
    let mut seats = BTreeSet::new();
    let mut starts = BTreeSet::new();
    let mut outputs = Vec::new();
    for path in paths {
        if !files.insert(fs::canonicalize(path)?) {
            return Err(refused("one output is named twice"));
        }
        let text = read_output(path)?;
        let output = parse_output(&text).ok_or_else(foreign)?;
        if !seats.insert(output.seat.to_owned()) {
            return Err(refused("two outputs come from one seat"));
        }
        // Without repeated and trailing separators and `.` parts. This looks at the text only:
        // a folder that is written with `..` or through a link counts as another one.
        let start: PathBuf = Path::new(output.start.trim_matches('"'))
            .components()
            .collect();
        if output.start != UNUSED && !starts.insert(start) {
            return Err(refused(
                "two outputs were made with the same --node-directory, but each node has its own",
            ));
        }
        outputs.push(text);
    }
    Ok(outputs)
}

/// What to print, and whether the command succeeded.
fn run(request: &Request, build: &str) -> io::Result<(String, bool)> {
    if let Some(paths) = &request.compare {
        let names = differing(&read_outputs(paths)?)?;
        return Ok(if names.is_empty() {
            ("same\n".to_owned(), true)
        } else {
            (names.join("\n") + "\n", false)
        });
    }
    let config = request
        .config
        .as_deref()
        .ok_or_else(|| refused("no configuration file is named"))?;
    let start = request.node_directory.as_deref();
    if request.account_settings {
        return survey(config, start, request.old_addresses.as_deref()).map(|text| (text, true));
    }
    let addresses = request.addresses.as_deref().map(Addresses::read);
    let renewal = Renewal {
        addresses: addresses.transpose()?,
        manifests: request.renewed_manifests.as_deref(),
        ..Renewal::default()
    };
    let (output, missing) = describe(config, start, build, &renewal)?;
    let done = renewal.done.take();
    if done.is_empty() && renewal.manifests.is_some() {
        say(
            "Note: the file names no folder with lane manifests, so no new folder is needed for it",
        );
    }
    for line in &done {
        say(line);
    }
    for name in missing {
        say(&format!(
            "Note: {name} names no folder here. The node starts without it and reads no file there"
        ));
    }
    Ok((output, true))
}

/// The node's parser reports some invalid settings by a panic that repeats the value. Say this
/// text instead. The process still ends with a failure.
pub(super) fn withhold_panic_message(text: &'static str) {
    std::panic::set_hook(Box::new(move |_| say(text)));
}

/// Write one line for the operator. A closed stderr must not turn into a panic.
pub(super) fn say(line: &str) {
    let _ = writeln!(io::stderr().lock(), "{line}");
}

/// Write a result to stdout. `print!` would panic if nobody reads it.
pub(super) fn print_out(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

/// Read a command line. On an error, return what to say instead, and whether the caller asked
/// for it (`--help`). A wrong line is not repeated: a secret may have been pasted into it.
pub(super) fn arguments<C: Parser>(
    name: &str,
    line: impl IntoIterator<Item = OsString>,
) -> Result<C, (String, bool)> {
    C::try_parse_from(line).map_err(|message| {
        if message.use_stderr() {
            let help = format!("Invalid arguments. See iroha3d_taira {name} --help");
            (help, false)
        } else {
            (message.to_string(), true)
        }
    })
}

/// Read the command line of this process, or say why not and return the exit code.
pub(super) fn read_request<C: Parser>(name: &str) -> Result<C, ExitCode> {
    arguments(name, std::env::args_os().skip(1)).map_err(|(text, asked)| {
        if asked && print_out(&text).is_ok() {
            ExitCode::SUCCESS
        } else {
            say(&text);
            ExitCode::FAILURE
        }
    })
}

/// Run the offline `policy-sections` command.
pub(super) fn command(build: CompiledBuildMetadata) -> ExitCode {
    let request: Request = match read_request("policy-sections") {
        Ok(request) => request,
        Err(code) => return code,
    };
    withhold_panic_message(
        "Policy sections refused (the program stopped, most likely because the node refuses a policy setting; its --check-config says which)",
    );
    let result = run(&request, build.source_commit_label())
        .and_then(|(text, succeeded)| print_out(&text).map(|()| succeeded));
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            say(&format!("Policy sections refused ({error})"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "policy_sections_tests.rs"]
mod tests;
