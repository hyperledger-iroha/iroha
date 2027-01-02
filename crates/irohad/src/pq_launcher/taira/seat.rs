//! Deployment startup for original Taira migration seats and newly founded validators.
//!
//! The configured network selects the enrollment profile. Only the original Taira
//! migration can register a generated successor key. A new network uses its existing
//! validator key and the same ordinary PQ runtime as `iroha3d_pq`.

use super::*;
use iroha_config::parameters::actual::{NodeRole, Root as Config};
use iroha_core::sumeragi::{
    crypto::core_key,
    driver::traits::{LogEntry, RecordStore},
    finality::pq::service::PqFinalityRuntimeV1,
    records::{FileRecordStore, register_generated_key},
};
use iroha_crypto::ExposedPrivateKey;
use std::{
    fs::{File, TryLockError},
    path::PathBuf,
    sync::Arc,
};

#[path = "seat_pins.rs"]
mod pins;

/// The seat's next node key, in the format that `private_key_file` accepts.
const NODE_KEY: &str = "validator.key";
/// Names the node key while this seat has never started with it.
const FRESH_KEY: &str = "validator-fresh.norito";
const CUSTODY: &str = "custody";
const INTENT: &str = "intent";
const REPLICAS: &str = "replicas";
const EXPORT: &str = "export";
const TRANSITIONS: &str = "transitions.norito";
/// Entries that only an enrollment creates or uses. The staged archive is not one.
const COMMISSIONED: [&str; 10] = [
    CUSTODY,
    REPLICAS,
    EXPORT,
    PINS,
    "pins.norito",
    TRANSITIONS,
    SESSIONS,
    "beacon-custody",
    "beacon-inbox",
    "beacon-committed",
];
const MAX_ENTRIES: usize = 4096;
/// Epoch length in the original signed genesis. No instruction changes it.
const EPOCH_BLOCKS: u64 = 3600;

#[derive(Parser)]
#[command(
    name = "enroll-taira",
    about = "Generate this original Taira seat's ML-DSA-65 node and execution keys once, \
             under ./pq-finality. Supply only public keys."
)]
struct SeatEnrollment {
    /// Original Taira network ID derived from the signed genesis.
    #[arg(long)]
    network_id: NetworkId,
    /// Independently authenticated genesis authority public key.
    #[arg(long)]
    genesis_authority: PublicKey,
    /// This seat's current BLS-normal validator public key.
    #[arg(long)]
    predecessor: PublicKey,
    /// Number of separate local input directories for remote votes (2..=31).
    #[arg(long)]
    replicas: u8,
    /// Automatically export public Stock session proofs. Retention alone grants
    /// no settlement eligibility.
    #[arg(long)]
    retain_public_stock: bool,
}

#[derive(Parser)]
#[command(
    name = "build-manifest",
    about = "Write this executable's canonical BuildStatus to standard output."
)]
struct BuildManifest {}

#[derive(Parser)]
#[command(
    name = "execution-boundaries",
    about = "Print how many epoch boundaries this seat's transitions.norito still provides. \
             Each one needs an entry, or execution certificates stop there."
)]
struct ExecutionBoundaries {
    /// Present block height.
    #[arg(long)]
    height: u64,
    /// The seat's pq-finality/transitions.norito. It holds public keys only.
    transitions: PathBuf,
}

/// What the parsed configuration says about the starting node.
struct Node<'a> {
    network: NetworkId,
    chain: &'a str,
    authority: &'a PublicKey,
    key: &'a PublicKey,
    validator: bool,
}

/// A seat whose configured node key is its enrolled ML-DSA-65 key.
#[derive(Debug)]
struct Successor {
    cwd: PathBuf,
    key: PublicKey,
    /// Last height voted with the BLS-normal keys.
    last_predecessor: u64,
}

/// Outcome of the one-time admission of a node key generated on this seat.
#[derive(Debug, PartialEq, Eq)]
enum FreshKey {
    /// No marker: the key was admitted by an earlier start.
    Unmarked,
    /// Recorded as generated here, so the seat may sign without anchoring.
    Registered,
    /// Not trusted as unused. The seat signs only after live peers anchor it.
    MustAnchor,
}

pub(in crate::pq_launcher) fn is_original(network: NetworkId) -> bool {
    network.as_bytes() == &TAIRA_NETWORK_ID_V1
}

/// Admit a start of the original network, whose validator keys have signed. Every other
/// network returns before any file access.
///
/// The start may not call such a key unused, and it locks the signing records until this
/// process ends. The store's own `.kura.lock` does not cover them: `sumeragi.records_dir` may
/// be configured apart from the store, so two nodes with their own stores could share records.
///
/// # Errors
/// The fresh-key assertion, or another process that holds the records.
pub(crate) fn admit_start(
    network: NetworkId,
    records: &Path,
    assert_fresh: bool,
) -> io::Result<()> {
    if !is_original(network) {
        return Ok(());
    }
    if assert_fresh {
        return Err(refused(
            "--sumeragi-assert-fresh-key is forbidden here: this network's keys have signed",
        ));
    }
    // The system releases the lock when the process ends. A declared restoration that follows
    // renames the folder, and the lock stays with the renamed one.
    std::mem::forget(lock_records(records)?);
    Ok(())
}

/// Lock the records folder itself without waiting. A seat without one has nothing to lock.
fn lock_records(records: &Path) -> io::Result<Option<File>> {
    if !records.is_dir() {
        return Ok(None);
    }
    let folder = File::open(records)?;
    match folder.try_lock() {
        Ok(()) => Ok(Some(folder)),
        Err(TryLockError::WouldBlock) => Err(refused(
            "another process uses the signing records of this seat; stop it first",
        )),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn contains_all(directory: &PrivateDirectory, names: &[&str]) -> io::Result<bool> {
    let entries = directory.entries(MAX_ENTRIES)?;
    Ok(names
        .iter()
        .all(|name| entries.iter().any(|entry| entry == name)))
}

/// Open the root that may already hold the staged archive, or create it. Refuse the
/// remains of any earlier enrollment, because they may include a used key.
pub(in crate::pq_launcher) fn unenrolled_root(
    parent: &OwnerDirectory,
) -> io::Result<PrivateDirectory> {
    let Some(root) = parent.open_private_child_optional(ROOT)? else {
        return parent.create_private_child(ROOT);
    };
    if is_commissioned(&root)? {
        return Err(refused("pq-finality already holds an enrollment"));
    }
    Ok(root)
}

fn is_commissioned(root: &PrivateDirectory) -> io::Result<bool> {
    let entries = root.entries(MAX_ENTRIES)?;
    Ok(COMMISSIONED
        .iter()
        .any(|name| entries.iter().any(|entry| entry == name)))
}

/// Generate both keys beside the staged archive and return the new node public key.
/// The running predecessor daemon reads none of these files.
fn enroll(cwd: &Path, request: SeatEnrollment) -> io::Result<PublicKey> {
    let mut seed = Zeroizing::new([0_u8; 32]);
    rand::rngs::SysRng
        .try_fill_bytes(seed.as_mut())
        .map_err(|_| refused("entropy unavailable"))?;
    let node = KeyPair::try_from_seed(seed.to_vec(), Algorithm::MlDsa)
        .map_err(|_| refused("cannot generate the validator key"))?;
    drop(seed);
    let validator = node.public_key().clone();
    let local = Enrollment {
        network_id: request.network_id,
        genesis_authority: request.genesis_authority,
        validator: validator.clone(),
        replicas: request.replicas,
        retain_public_stock: request.retain_public_stock,
    };
    let encoded = encode_enrollment(&local, &request.predecessor)?;
    let fresh = encode(&validator, 8192)?;
    let mut literal = Zeroizing::new(
        ExposedPrivateKey(node.private_key().clone())
            .try_to_multihash_string()
            .map_err(|_| refused("cannot encode the validator key"))?,
    );
    drop(node);
    literal.push('\n');
    initialize(
        cwd,
        &local,
        LOCAL_TAIRA,
        &encoded,
        &[(NODE_KEY, literal.as_bytes()), (FRESH_KEY, &fresh)],
    )?;
    Ok(validator)
}

/// Run the offline `enroll-taira` command in `cwd`.
pub(in crate::pq_launcher) fn enroll_command(cwd: &Path) -> ExitCode {
    offline(|request: SeatEnrollment| {
        let validator = enroll(cwd, request)?;
        println!("Created Taira pq-finality/export/enrollment.norito");
        println!("Validator public key {validator}");
        Ok(())
    })
}

/// Canonical `BuildStatus` of this executable: the release's `source.manifest`. It
/// states what was compiled in. Only the reviewed image digest binds the binary.
fn build_manifest(build: CompiledBuildMetadata) -> io::Result<Vec<u8>> {
    let identity = build
        .identity()
        .map_err(|_| refused("this executable has no valid build identity"))?;
    identity
        .release_source_commit()
        .map_err(|_| refused("a development build has no release manifest"))?;
    encode(&identity.status(), 64 << 10)
}

/// Count the epoch boundaries from `height` on that have an entry, up to the first gap.
fn execution_boundaries(plan: &Plan, height: u64) -> io::Result<String> {
    let first = height
        .checked_next_multiple_of(EPOCH_BLOCKS)
        .filter(|first| *first > 0)
        .ok_or_else(|| refused("invalid height"))?;
    let missing = (first..)
        .step_by(usize::try_from(EPOCH_BLOCKS).map_err(io::Error::other)?)
        .find(|boundary| !plan.contains_key(boundary))
        .ok_or_else(|| refused("invalid height"))?;
    let left = (missing - first) / EPOCH_BLOCKS;
    Ok(format!(
        "boundaries-left={left} first-missing={missing} entries={}",
        plan.len()
    ))
}

/// Run an offline command when the first argument names one. None starts a node or
/// reads an inherited descriptor.
pub(crate) fn dispatch_command_if_requested(build: CompiledBuildMetadata) -> Option<ExitCode> {
    let command = std::env::args_os().nth(1)?;
    if command == "build-manifest" {
        return Some(offline(|_: BuildManifest| {
            io::Write::write_all(&mut io::stdout().lock(), &build_manifest(build)?)
        }));
    }
    if command == "execution-boundaries" {
        return Some(offline(|request: ExecutionBoundaries| {
            let limit = PqFinalityPublisherV1::MAX_TRANSITIONS * ROSTER_LIMIT;
            let bytes = std::fs::read(&request.transitions)?;
            if bytes.len() > limit {
                return Err(refused("the file is too large"));
            }
            let plan: Plan = decode(&bytes)?;
            println!("{}", execution_boundaries(&plan, request.height)?);
            Ok(())
        }));
    }
    if command == "policy-sections" {
        return Some(super::policy_sections::command(build));
    }
    if command == "seat-config" {
        return Some(super::seat_config::command());
    }
    if command != "enroll"
        && command != "enroll-taira"
        && command != "sessions"
        && command != "pins"
    {
        return None;
    }
    let Ok(cwd) = std::env::current_dir() else {
        eprintln!("Cannot select the validator working directory");
        return Some(ExitCode::FAILURE);
    };
    if command == "pins" {
        return Some(offline(|request: pins::Request| {
            request.install(&cwd)?;
            println!("Verified and installed pq-finality/pins.norito");
            Ok(())
        }));
    }
    if command == "enroll" {
        return Some(enroll_ordinary_command(&cwd));
    }
    if command == "enroll-taira" {
        return Some(enroll_command(&cwd));
    }
    Some(offline(|request: Sessions| {
        select_sessions(&cwd, request)?;
        println!("Published pq-finality/sessions.norito for live export");
        Ok(())
    }))
}

/// Without an enrollment only an ML-DSA-65 validator is refused: it would vote but
/// publish no execution certificate.
fn unenrolled(node: &Node<'_>) -> io::Result<Option<Successor>> {
    if node.validator && is_mldsa(node.key) {
        return Err(refused(
            "this ML-DSA-65 validator key has no enrollment in the working directory",
        ));
    }
    Ok(None)
}

/// Decide the role of a starting node. `cwd` is asked only for the original network.
fn successor(
    node: &Node<'_>,
    cwd: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<Option<Successor>> {
    if !is_original(node.network) {
        return Ok(None);
    }
    let cwd = cwd()?;
    // Configuration checks run from arbitrary directories. Admit custody only when
    // the entry exists, whatever its type.
    match std::fs::symlink_metadata(cwd.join(ROOT)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return unenrolled(node),
        found => found?,
    };
    let root = OwnerDirectory::open(&cwd)?.open_private_child(ROOT)?;
    let Some(custody) = root.open_child_optional(CUSTODY)? else {
        if is_commissioned(&root)? {
            return Err(refused("this seat's enrollment is incomplete"));
        }
        return unenrolled(node);
    };
    let (local, predecessor) = load(&root, &custody)?;
    let predecessor = predecessor.ok_or_else(|| refused("expected a Taira seat enrollment"))?;
    if local.network_id != node.network
        || node.chain != TAIRA_CHAIN_ID_V1
        || &local.genesis_authority != node.authority
    {
        return Err(refused("the enrollment belongs to another genesis"));
    }
    let execution = complete_execution_key(&root, &custody, &local)?;
    if node.key == &predecessor {
        return Ok(None);
    }
    if node.key != &local.validator {
        return Err(refused(
            "the node key is not one of this seat's enrolled keys",
        ));
    }
    let last_predecessor = assigned_boundary(&root, &local, &execution)?;
    Ok(Some(Successor {
        cwd,
        key: local.validator,
        last_predecessor,
    }))
}

/// Require every private object of a finished enrollment by name, reading no secret.
fn complete_execution_key(
    root: &PrivateDirectory,
    custody: &PrivateDirectory,
    local: &Enrollment,
) -> io::Result<PublicKey> {
    let incomplete = || refused("this seat's enrollment is incomplete");
    let export = root.open_child_optional(EXPORT)?.ok_or_else(incomplete)?;
    let replicas = root.open_child_optional(REPLICAS)?.ok_or_else(incomplete)?;
    let slots = (0..local.replicas)
        .map(|slot| slot.to_string())
        .collect::<Vec<_>>();
    let slots = slots.iter().map(String::as_str).collect::<Vec<_>>();
    let required = if is_original(local.network_id) {
        &[SEED, NODE_KEY, INTENT][..]
    } else {
        &[SEED, INTENT][..]
    };
    if !contains_all(custody, required)?
        || !contains_all(&export, &[ENROLLMENT, "archive", "sessions"])?
        || !contains_all(&replicas, &slots)?
    {
        return Err(incomplete());
    }
    let (validator, execution): (PublicKey, PublicKey) = decode(&export.read(ENROLLMENT, 8192)?)?;
    if validator != local.validator || !is_mldsa(&execution) || execution == validator {
        return Err(refused("the public enrollment names other keys"));
    }
    Ok(execution)
}

/// Require pins that assign this seat's execution key, and return the last BLS height.
/// Startup authenticates the archive and the runtime checks the pins against it.
fn assigned_boundary(
    root: &PrivateDirectory,
    local: &Enrollment,
    execution: &PublicKey,
) -> io::Result<u64> {
    let pins = root
        .read_optional(PINS, PIN_LIMIT)?
        .ok_or_else(|| refused("the voting change is not commissioned on this seat"))?;
    let (_, network, chain, height, _, keys, seats): TairaPins = decode(&pins)?;
    let encoding = iroha_core::kura::TairaArchiveV1::read_boundary(root)
        .map_err(|_| refused("missing or invalid Taira encoding boundary"))?;
    let slot = seats
        .iter()
        .position(|(native, _)| native == &local.validator);
    let assigned = match slot {
        Some(slot) => keys.get(slot) == Some(execution),
        None => match root.read_optional(
            TRANSITIONS,
            PqFinalityPublisherV1::MAX_TRANSITIONS * ROSTER_LIMIT,
        )? {
            Some(bytes) => decode::<Plan>(&bytes)?
                .values()
                .any(|roster| roster.contains(execution)),
            None => false,
        },
    };
    if network != local.network_id
        || chain != TAIRA_CHAIN_ID_V1
        || encoding.network != local.network_id
        || height <= encoding.last_archived
        || root.open_child_optional("taira-history")?.is_none()
        || !assigned
    {
        return Err(refused("the voting change pins do not assign this seat"));
    }
    Ok(height)
}

impl Successor {
    fn custody(&self) -> io::Result<PrivateDirectory> {
        OwnerDirectory::open(&self.cwd)?
            .open_private_child(ROOT)?
            .open_child(CUSTODY)
    }

    /// Defer custody access until authenticated native recovery, as every launcher does.
    fn runtime(&self) -> Arc<dyn PqFinalityRuntimeV1> {
        let history_root = self.cwd.clone();
        let cwd = self.cwd.clone();
        PqFinalityArchiveV1::deferred_with_public_sources(
            // This network keeps its threshold BLS beacon for the life of the chain.
            |_| Err(refused("the original Taira network has no PQ beacon")),
            move || history(&history_root),
            move |genesis, identity| {
                commission(&cwd, genesis, identity).inspect_err(|error| {
                    eprintln!("PQ publication refused ({error})");
                })
            },
        )
    }

    /// Record the key generated on this seat before the node can sign with it. The
    /// marker is consumed whatever the outcome, so freshness is claimed at most once.
    fn admit_fresh_key(
        &self,
        store: &FileRecordStore,
        tip: u64,
        restored: bool,
    ) -> io::Result<FreshKey> {
        let custody = self.custody()?;
        let Some(marker) = custody.read_optional(FRESH_KEY, 8192)? else {
            return Ok(FreshKey::Unmarked);
        };
        if decode::<PublicKey>(&marker)? != self.key {
            return Err(refused("the fresh key marker names another key"));
        }
        let key = core_key(&self.key).map_err(|_| refused("unsupported validator key"))?;
        let log = store.log()?;
        // The predecessor key was installed here, so an empty log is a lost log.
        if log.is_empty() {
            return Err(refused("this seat's installation log is missing"));
        }
        let mut known = log.iter().filter(|entry| entry.key() == &key).peekable();
        let outcome = if restored || tip > self.last_predecessor {
            FreshKey::MustAnchor
        } else if known.peek().is_none() {
            register_generated_key(store, &key)?;
            FreshKey::Registered
        } else if known.all(|entry| {
            matches!(
                entry,
                LogEntry::Key {
                    generated: true,
                    ..
                }
            )
        }) {
            // An interruption came between the log entry and the marker removal.
            FreshKey::Registered
        } else {
            FreshKey::MustAnchor
        };
        custody.remove_private(FRESH_KEY)?;
        Ok(outcome)
    }
}

/// A newly founded validator already has a node key. Never run migration key
/// admission for it. The identity comes from the configuration and signed genesis,
/// not an untrusted replica or a public export. The publisher rechecks the full
/// pins and roster against recovered native history before issuing any vote.
fn ordinary(
    node: &Node<'_>,
    cwd: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<Option<crate::enrolled_seat::EnrolledSeat>> {
    if !node.validator || !is_mldsa(node.key) || is_original(node.network) {
        return Ok(None);
    }
    let cwd = cwd()?;
    match std::fs::symlink_metadata(cwd.join(ROOT)) {
        // An absent enrollment is legitimate on other beacon policies. Strict
        // startup independently refuses a signed PQ epoch without its runtime.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        found => found?,
    };
    let root = OwnerDirectory::open(&cwd)?.open_private_child(ROOT)?;
    let custody = root.open_child(CUSTODY)?;
    let (local, predecessor) = load(&root, &custody)?;
    if predecessor.is_some()
        || local.network_id != node.network
        || &local.genesis_authority != node.authority
        || &local.validator != node.key
    {
        return Err(refused(
            "the PQ enrollment belongs to another genesis or validator",
        ));
    }
    let _ = complete_execution_key(&root, &custody, &local)?;
    let (_, network, chain, _): Pins = decode(&root.read("pins.norito", PIN_LIMIT)?)?;
    if network != node.network || chain != node.chain {
        return Err(refused("the PQ pins belong to another network or chain"));
    }
    Ok(Some(crate::enrolled_seat::EnrolledSeat {
        runtime: ordinary_runtime(cwd),
        // Ordinary enrollment creates only the execution key. The normal
        // Sumeragi records and original validator startup checks still apply.
        before_start: Box::new(|_, _, _| Ok(())),
    }))
}

/// Select the supervised execution vote role for this deployment.
///
/// # Errors
/// Refuses an incomplete or foreign enrollment, a node key that it does not name, and
/// an enrolled ML-DSA-65 seat without its commissioned pins.
pub(crate) fn select(config: &Config) -> io::Result<Option<crate::enrolled_seat::EnrolledSeat>> {
    let node = Node {
        network: NetworkId::from_genesis_hash(config.genesis.expected_hash),
        chain: config.common.chain.as_ref(),
        authority: &config.genesis.public_key,
        key: config.common.key_pair.public_key(),
        validator: config.sumeragi.role == NodeRole::Validator,
    };
    if !is_original(node.network) {
        return ordinary(&node, std::env::current_dir);
    }
    Ok(
        successor(&node, std::env::current_dir)?.map(|seat| crate::enrolled_seat::EnrolledSeat {
            runtime: seat.runtime(),
            before_start: Box::new(move |config, tip, restored| {
                let store = FileRecordStore::open(
                    &config.sumeragi.records_dir,
                    &config.sumeragi.installation_log,
                )?;
                match seat.admit_fresh_key(&store, tip, restored)? {
                    FreshKey::Unmarked => {}
                    FreshKey::Registered => iroha_logger::info!(
                        key = %seat.key,
                        "registered the validator key generated on this seat"
                    ),
                    FreshKey::MustAnchor => iroha_logger::warn!(
                        key = %seat.key,
                        "the validator key cannot be proven unused; it signs only after live \
                         peers anchor it"
                    ),
                }
                Ok(())
            }),
        }),
    )
}

#[cfg(test)]
#[path = "seat_tests.rs"]
mod tests;
