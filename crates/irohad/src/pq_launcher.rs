//! Fixed-layout launcher for native ML-DSA-65 validators.
//!
//! Enrollment requires only public inputs. The daemon never creates or
//! repairs signing custody and opens it only after authenticated recovery.
//! See `docs/source/sumeragi_pq_archive.md` for provisioning and replication.

use std::{collections::BTreeMap, io, path::Path, process::ExitCode};

use clap::Parser;
use iroha_core::{
    release_identity::CompiledBuildMetadata,
    state::GameSessionProofRetentionV1,
    sumeragi::{
        finality::pq::{
            PqFinalitySignerV1,
            archive::{PqArchivedDecisionV1, PqFinalityArchiveV1},
            publisher::PqFinalityPublisherV1,
            service::RecoveredGenesisV1,
        },
        node::NodeIdentity,
    },
};
use iroha_crypto::{Algorithm, Hash, KeyPair, ML_DSA_65_PUBLIC_KEY_BYTES, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::decode_framed_signed_block,
    sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, pq::SumeragiPqVerifierV1},
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_model_base::topology::MAX_VALIDATORS_PER_HEIGHT;
use norito::{NoritoDeserialize, NoritoSerialize};
use rand::TryRng as _;
use zeroize::Zeroizing;

mod taira;

const ROOT: &str = "pq-finality";
const SESSIONS: &str = "sessions.norito";
const LOCAL: &str = "local.norito";
const OMIT_DECISIONS: &str = "omit-decision-export.norito";
const ENROLLMENT: &str = "enrollment.norito";
const PROOF: &str = "genesis-proof.norito";
const SEED: &str = "execution.seed";
const PIN_LIMIT: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;
const ROSTER_LIMIT: usize = 128 * 1024;

type Pins = (Vec<u8>, NetworkId, String, Vec<PublicKey>);
type Plan = BTreeMap<u64, Vec<PublicKey>>;

#[derive(Parser)]
#[command(
    name = "enroll",
    about = "Create fresh execution custody under ./pq-finality once. Supply only public keys."
)]
struct EnrollCommand {
    #[command(flatten)]
    local: Enrollment,
    /// Keep votes, quorums and beacon evidence here. Requires another seat
    /// to export the full public decision history for proof consumers.
    #[arg(long)]
    omit_decision_export: bool,
}

// The export choice is local and does not alter the enrollment wire format.
#[derive(Clone, clap::Args, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "irohad::pq_launcher::EnrollmentV1")]
struct Enrollment {
    /// Original Global network ID derived from the signed genesis.
    #[arg(long)]
    network_id: NetworkId,
    /// Independently authenticated genesis authority public key.
    #[arg(long)]
    genesis_authority: PublicKey,
    /// This node's native ML-DSA-65 validator public key.
    #[arg(long)]
    validator: PublicKey,
    /// Number of separate local input directories for remote votes (2..=31).
    #[arg(long)]
    replicas: u8,
    /// Automatically export public Stock session proofs. Retention alone grants
    /// no settlement eligibility.
    #[arg(long)]
    retain_public_stock: bool,
}

fn refused(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn decode<T>(bytes: &[u8]) -> io::Result<T>
where
    T: NoritoSerialize + for<'a> NoritoDeserialize<'a>,
{
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .map_err(|_| refused("invalid PQ commissioning frame"))
}

fn encode(value: &impl NoritoSerialize, limit: usize) -> io::Result<Vec<u8>> {
    norito::encode_canonical(value)
        .ok()
        .filter(|frame| frame.len() <= limit)
        .ok_or_else(|| refused("cannot encode bounded PQ commissioning frame"))
}

fn is_mldsa(key: &PublicKey) -> bool {
    key.try_to_bytes().is_ok_and(|(algorithm, bytes)| {
        algorithm == Algorithm::MlDsa
            && bytes.len() == ML_DSA_65_PUBLIC_KEY_BYTES
            && bytes.iter().any(|&byte| byte != 0)
    })
}

fn validate_local(local: &Enrollment) -> io::Result<()> {
    if seat::is_original(local.network_id) {
        return Err(refused("the original Taira network requires enroll-taira"));
    }
    let Enrollment {
        genesis_authority: authority,
        validator,
        replicas,
        ..
    } = local;
    if !is_mldsa(authority)
        || !is_mldsa(validator)
        || authority == validator
        || !(2..=PqFinalityArchiveV1::MAX_MIRRORS).contains(&usize::from(*replicas))
    {
        return Err(refused(
            "expected distinct ML-DSA-65 keys and 2..=31 replicas",
        ));
    }
    Ok(())
}

fn signing_key(custody: &PrivateDirectory) -> io::Result<KeyPair> {
    let seed = custody.read(SEED, 32)?;
    if seed.len() != 32 {
        return Err(refused("incomplete execution key"));
    }
    KeyPair::try_from_seed(seed.to_vec(), Algorithm::MlDsa)
        .map_err(|_| refused("execution key unavailable"))
}

// Create every private object before publishing the public enrollment.
// An interruption leaves no implicit path to a newly initialized signer.
fn enroll(cwd: &Path, local: Enrollment, omit_decision_export: bool) -> io::Result<()> {
    validate_local(&local)?;
    let encoded = encode(&local, 8192)?;
    // Publish the local choice atomically alongside the original enrollment.
    // Its contents bind the choice to this network, seat and public settings.
    let marker = [(OMIT_DECISIONS, encoded.as_slice())];
    let files = if omit_decision_export {
        &marker[..]
    } else {
        &[]
    };
    initialize(cwd, &local, LOCAL, &encoded, files)
}

fn omit_decisions(
    custody: &PrivateDirectory,
    local: &Enrollment,
    migration: bool,
) -> io::Result<bool> {
    match custody.read_optional(OMIT_DECISIONS, 8192)? {
        None => Ok(false),
        Some(bytes) if !migration && bytes.as_slice() == encode(local, 8192)?.as_slice() => {
            Ok(true)
        }
        Some(_) => Err(refused("conflicting PQ decision export policy")),
    }
}

fn initialize(
    cwd: &Path,
    local: &Enrollment,
    name: &str,
    encoded: &[u8],
    keys: &[(&str, &[u8])],
) -> io::Result<()> {
    let Enrollment {
        network_id: network,
        validator,
        replicas,
        ..
    } = local;
    let mut seed = Zeroizing::new([0_u8; 32]);
    rand::rngs::SysRng
        .try_fill_bytes(seed.as_mut())
        .map_err(|_| refused("entropy unavailable"))?;
    let parent = OwnerDirectory::open(cwd)?;
    let root = if name == LOCAL {
        parent.create_private_child(ROOT)?
    } else {
        seat::unenrolled_root(&parent)?
    };
    let mut files = vec![(SEED, seed.as_slice()), (name, encoded)];
    files.extend_from_slice(keys);
    let custody = root.publish_private_child("custody", &files)?;
    drop(files);
    drop(seed);
    let intent = custody.create_child("intent")?;
    let key = signing_key(&custody)?;
    let enrollment = encode(&(validator.clone(), key.public_key().clone()), 8192)?;
    let _signer = PqFinalitySignerV1::create_for_validator(intent.path(), *network, validator, key)
        .map_err(|_| refused("cannot initialize durable signing record"))?;
    if name == LOCAL {
        iroha_core::sumeragi::pq_beacon::live::provision(&root.create_child("beacon-custody")?)?;
        root.create_child("beacon-inbox")?;
        root.create_child("beacon-committed")?;
    }
    let inputs = root.create_child("replicas")?;
    for index in 0..*replicas {
        inputs.create_child(index.to_string())?;
    }
    let export = root.create_child("export")?;
    export.create_child("archive")?;
    export.create_child("sessions")?;
    intent.revalidate()?;
    custody.revalidate()?;
    root.revalidate()?;
    parent.sync()?;
    export.write_atomic(ENROLLMENT, &enrollment, PublishMode::CreateNew)
}

// Take only a height-one proof from recovered local State. The pins and the
// authority chosen at enrollment are both independent of archive replicas.
fn verify(
    recovered: &RecoveredGenesisV1,
    local: &Enrollment,
    pins: Pins,
    execution: &PublicKey,
    plan: &Plan,
) -> io::Result<SumeragiPqVerifierV1> {
    let Enrollment {
        network_id: network,
        genesis_authority: authority,
        validator,
        ..
    } = local;
    let (wire, selected, chain, keys) = pins;
    if *network != recovered.network
        || selected != recovered.network
        || chain != recovered.chain
        || wire.len() > MAX_FINALITY_BLOCK_BYTES
        || keys.len() > MAX_VALIDATORS_PER_HEIGHT
        || plan.len() > PqFinalityPublisherV1::MAX_TRANSITIONS
    {
        return Err(refused("wrong PQ network, chain or roster bounds"));
    }
    let genesis =
        decode_framed_signed_block(&wire).map_err(|_| refused("invalid pinned genesis frame"))?;
    if genesis
        .external_transactions()
        .next()
        .and_then(|tx| {
            tx.bound_authority_witness()
                .ok()?
                .view()
                .single_public_key()
                .ok()
        })
        .as_ref()
        != Some(authority)
    {
        return Err(refused("unexpected genesis authority"));
    }
    let committee = &recovered.proof.committee;
    let active = committee.iter().position(|v| &v.public_key == validator);
    let eligible = match keys.iter().position(|key| key == execution) {
        Some(slot) => active == Some(slot),
        // A successor key replays historical epochs as an observer. Its
        // actual native slot is checked by the publisher before any vote.
        None => plan.values().any(|roster| roster.contains(execution)),
    };
    if !eligible
        || committee.iter().any(|v| &v.public_key == authority)
        || std::iter::once(&keys).chain(plan.values()).any(|roster| {
            roster.len() > MAX_VALIDATORS_PER_HEIGHT
                || roster.iter().any(|key| {
                    !is_mldsa(key)
                        || key == authority
                        || key == validator
                        || committee.iter().any(|v| v.public_key == *key)
                })
        })
    {
        return Err(refused("wrong execution assignment or reused key"));
    }
    let mut verifier =
        SumeragiPqVerifierV1::new(&genesis, selected, &chain, committee.clone(), keys)
            .map_err(|_| refused("invalid pinned genesis or execution roster"))?;
    if !verifier.native_is_mldsa() {
        return Err(refused("native ML-DSA-65 validator committee required"));
    }
    if local.retain_public_stock {
        verifier
            .require_native_mldsa_without_bls_beacon()
            .map_err(|_| refused("strict Stock enrollment requires a BLS-free signed schedule"))?;
    }
    verifier
        .verify_genesis(&recovered.proof)
        .map_err(|_| refused("local height-one execution failed verification"))?;
    Ok(verifier)
}

fn commission(
    cwd: &Path,
    recovered: &RecoveredGenesisV1,
    identity: &NodeIdentity,
) -> io::Result<PqFinalityArchiveV1> {
    let root = OwnerDirectory::open(cwd)?.open_private_child(ROOT)?;
    let custody = root.open_child("custody")?;
    let (local, migration) = taira::load_enrollment(&root, &custody)?;
    let omit_export = omit_decisions(&custody, &local, migration)?;
    let export = root.open_child("export")?;
    let (validator, execution): (PublicKey, PublicKey) = decode(&export.read(ENROLLMENT, 8192)?)?;
    if local.validator != validator || identity.node_id.public_key() != &validator {
        return Err(refused("wrong native validator identity"));
    }
    let raw_plan = root.read_optional(
        "transitions.norito",
        PqFinalityPublisherV1::MAX_TRANSITIONS * ROSTER_LIMIT,
    )?;
    let plan: Plan = match raw_plan.as_deref() {
        None => Plan::new(),
        Some(bytes) if migration => decode(bytes)?,
        Some(bytes) => {
            let approvals: BTreeMap<u64, Vec<(PublicKey, PublicKey)>> = decode(bytes)?;
            // The publisher reopens the private source and checks both roles
            // against each actual certified successor before any vote.
            approvals
                .into_iter()
                .map(|(height, seats)| {
                    (
                        height,
                        seats.into_iter().map(|(_, execution)| execution).collect(),
                    )
                })
                .collect()
        }
    };
    let (verifier, seats) = if migration {
        let pins = decode(&root.read(taira::PINS, PIN_LIMIT)?)?;
        let encoding = iroha_core::kura::TairaArchiveV1::read_boundary(&root)
            .map_err(|_| refused("missing or invalid Taira encoding boundary"))?;
        let (verifier, seats) = taira::verify(recovered, &local, pins, encoding)?;
        (verifier, Some(seats))
    } else {
        let pins: Pins = decode(&root.read("pins.norito", PIN_LIMIT)?)?;
        (verify(recovered, &local, pins, &execution, &plan)?, None)
    };
    let output = export.open_child("archive")?;
    let inputs = root.open_child("replicas")?;
    let mirrors = (0..local.replicas)
        .map(|index| {
            inputs
                .open_child(index.to_string())
                .map(|dir| dir.path().to_owned())
        })
        .collect::<io::Result<Vec<_>>>()?;
    let intent = custody.open_child("intent")?;
    let key = signing_key(&custody)?;
    if key.public_key() != &execution {
        return Err(refused("unrecognized execution signing key"));
    }
    let signer = PqFinalitySignerV1::open(intent.path(), identity, key)
        .map_err(|_| refused("missing, busy or inconsistent durable signing record"))?;
    let publisher = match seats {
        Some(roles) => PqFinalityPublisherV1::new_taira(
            signer,
            verifier,
            plan,
            &local.genesis_authority,
            roles,
        ),
        None => PqFinalityPublisherV1::new(signer, verifier, plan),
    }
    .map_err(|_| refused("invalid local execution key plan"))?;
    if !publisher.matches(recovered.network, identity) {
        return Err(refused("signer network or validator changed"));
    }
    if mirrors.len() < publisher.minimum_vote_replicas() {
        return Err(refused("insufficient independent vote replica slots"));
    }
    let publisher = if migration {
        publisher
    } else {
        let mut reserved = recovered
            .proof
            .committee
            .iter()
            .map(|v| v.public_key.clone())
            .collect::<Vec<_>>();
        reserved.extend([local.genesis_authority.clone(), local.validator.clone()]);
        publisher
            .with_live_transitions(root.retain()?, reserved, mirrors.len())
            .map_err(|_| refused("invalid local execution handoff source"))?
    };
    let mut archive = PqFinalityArchiveV1::new(publisher, output.path(), &mirrors)?;
    if omit_export {
        archive = archive.without_decision_export();
    }
    let proof = encode(&recovered.proof, PqArchivedDecisionV1::MAX_NATIVE_BYTES)?;
    for directory in [&intent, &custody, &output, &inputs, &root] {
        directory.revalidate()?;
    }
    match export.read_optional(PROOF, PqArchivedDecisionV1::MAX_NATIVE_BYTES)? {
        Some(existing) if existing.as_slice() == proof => export.revalidate()?,
        Some(_) => return Err(refused("original genesis execution proof changed")),
        None => export.write_atomic(PROOF, &proof, PublishMode::CreateNew)?,
    }
    // Session capture is an optional evidence export. A rejected manifest
    // must never change the signing policy or disable independent PQ votes.
    let retention = export
        .open_child("sessions")
        .and_then(|dir| GameSessionProofRetentionV1::watch(dir, root));
    Ok(match retention {
        Ok(plan) => archive.with_game_session_retention(if local.retain_public_stock {
            plan.with_public_stock_retention()
        } else {
            plan
        }),
        Err(error) => {
            eprintln!("Session proof export disabled until a corrected restart ({error})");
            archive
        }
    })
}

#[derive(Parser)]
#[command(
    name = "iroha3d_pq sessions",
    about = "Select 1..=64 game sessions for live keyed proof export."
)]
struct Sessions {
    /// Replace the full existing selection, retaining already exported proofs.
    #[arg(long)]
    replace: bool,
    /// Precomputed 64-hex-digit game session IDs.
    #[arg(required = true)]
    sessions: Vec<Hash>,
}

fn select_sessions(cwd: &Path, mut request: Sessions) -> io::Result<()> {
    let root = OwnerDirectory::open(cwd)?.open_private_child(ROOT)?;
    request.sessions.sort_unstable();
    let frame = encode(&request.sessions, 8192)?;
    // Apply the same ordered, unique and bounded admission as the runtime.
    GameSessionProofRetentionV1::new(
        root.open_child("export")?.open_child("sessions")?,
        request.sessions,
    )?;
    let mode = if request.replace {
        PublishMode::Replace
    } else {
        PublishMode::CreateNew
    };
    root.write_atomic(SESSIONS, &frame, mode)
}

fn offline<C: Parser>(operation: impl FnOnce(C) -> io::Result<()>) -> ExitCode {
    let args = match C::try_parse_from(std::env::args_os().skip(1)) {
        Ok(request) => request,
        Err(help) if !help.use_stderr() => {
            let _ = help.print();
            return ExitCode::SUCCESS;
        }
        Err(_) => {
            // Do not echo unrecognized command-line material.
            eprintln!("Invalid public inputs. See the requested command with --help");
            return ExitCode::FAILURE;
        }
    };
    match operation(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("PQ provisioning refused ({error})");
            ExitCode::FAILURE
        }
    }
}

/// Run the shared offline enrollment for an original ML-DSA-65 network.
fn enroll_ordinary_command(cwd: &Path) -> ExitCode {
    offline(|request: EnrollCommand| {
        enroll(cwd, request.local, request.omit_decision_export)?;
        println!("Created pq-finality/export/enrollment.norito");
        Ok(())
    })
}

/// Taira deployment commands and validator startup selection.
pub(crate) use taira::seat;

/// Select the same ceremony sources and deferred publisher in both validator launchers.
/// Startup binds custody only after authenticating the network's signed beacon policy.
fn ordinary_runtime(
    cwd: std::path::PathBuf,
) -> std::sync::Arc<dyn iroha_core::sumeragi::finality::pq::service::PqFinalityRuntimeV1> {
    let inbox_root = cwd.clone();
    let history_root = cwd.clone();
    PqFinalityArchiveV1::deferred_with_public_sources(
        move |state| {
            // Replay can commit evidence before the first publisher has
            // bound its empty export archive. Keep both sources separate.
            let root = OwnerDirectory::open(&inbox_root)?.open_private_child(ROOT)?;
            let committed = root.open_child("beacon-committed")?;
            state.attach_pq_beacon_inbox(root.open_child("beacon-inbox")?, committed.retain()?)?;
            state.attach_pq_beacon_custody(root.open_child("beacon-custody")?)?;
            Ok(committed)
        },
        move || taira::history(&history_root),
        move |genesis, identity| {
            commission(&cwd, genesis, identity).inspect_err(|error| {
                eprintln!("PQ publication refused ({error})");
            })
        },
    )
}

/// Dispatch explicit offline commissioning or the native validator CLI.
pub fn main_entry(build: CompiledBuildMetadata) -> ExitCode {
    let Ok(cwd) = std::env::current_dir() else {
        eprintln!("Cannot select the validator working directory");
        return ExitCode::FAILURE;
    };
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
    {
        Some("enroll-taira") => return seat::enroll_command(&cwd),
        Some("enroll") => return enroll_ordinary_command(&cwd),
        Some("sessions") => {
            return offline(|request: Sessions| {
                select_sessions(&cwd, request)?;
                println!("Published pq-finality/sessions.norito for live export");
                Ok(())
            });
        }
        _ => {}
    }
    let runtime = ordinary_runtime(cwd);
    if let Err(report) = crate::run_with_sumeragi_pq_finality(build, None, runtime) {
        // Emit the fixed failure category only. Nested reports may contain
        // deployment-specific credential paths or configuration values.
        eprintln!("PQ validator stopped ({})", report.current_context());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
