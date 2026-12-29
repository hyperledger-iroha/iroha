//! `finish`: from the two certified blocks to a store that an ordinary node can open.
//!
//! No part of it uses a key or signs. `finish facts` runs before operation 4 and gives the four
//! validators the same facts. `finish store` runs after it, on the seat's own store.
//!
//! Both parts give the same bytes on every seat and in every run, if all of them use one PAIR
//! folder. Two seats can hold different valid certificates of one block, so the facts name no
//! byte of a certificate. Both parts print the digests of the two files, and the four operators
//! compare them.

use super::{
    Path, Result, block_hash,
    fits::{self, RELEASE_LIMIT, Size},
    limits::{Limits, RecordPlaces},
    network_id,
    pair::{Pair, made, open_folder},
    proof, same_value, sha256,
    signed::{self, Signed},
    source::{HISTORY, Places, Source, archived_inputs, node_directory, run_folder, settings},
};
use crate::migration::destination;
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_adoption_import::taira_cut::{FACTS_FILE, RunBlock, RunFacts, SignedChoices};
use iroha_config::{
    kura::{FsyncMode, InitMode},
    parameters::{actual::Root, defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES},
};
use iroha_config_base::{WithOrigin, util::Bytes};
use iroha_core::{
    kura::{
        Kura, TairaArchiveV1,
        taira_append::{
            TairaCutFacts, TairaCutInputs, VerifiedTairaCut, append_cut_blocks,
            check_archived_contexts, write_cut_boundary, write_cut_context,
        },
    },
    query::native_context_archive::NativeContextArchive,
    snapshot::{
        taira_candidate::{
            TairaCandidateError, TairaCandidateInputs, capture, verify_source_signatures,
        },
        taira_cut_write::{TairaCutSnapshotBounds, UnsignedTairaSnapshot, write_cut_snapshot},
    },
    state::{AllocationBudget, taira_successor::cold, upgrade_checkpoint::UpgradeCheckpointV1},
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    block::{SharedSignedBlock, decode_framed_signed_block},
    sumeragi_finality::{
        KeyedStateRoot, SumeragiFinalityProof,
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::{
            TairaEncodingBoundaryV1, TairaOriginV1, TairaSourceAnchorV1,
            migration::{
                TairaMigrationCertificateV1, TairaMigrationEvidenceV1, TairaMigrationPlanV1,
            },
        },
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{io::Write as _, num::NonZeroUsize, sync::Arc};

pub(super) const TARGET_SNAPSHOT: &str = "target.snapshot";
const TARGET_WORLD: &str = "target.world";
/// The canonical native-context record of A+1. The append needs it for the seat's own store.
pub(super) const TARGET_CONTEXT: &str = "target.context";
const CONVERTED: &str = "converted.snapshot";
/// Names and limits with which a start reads the two files of operation 4.
pub(super) const EVIDENCE: (&str, usize) = ("taira-migration-evidence.norito", 2048);
pub(super) const CERTIFICATE: (&str, usize) = ("taira-migration-certificate.norito", 8192);
/// The statement that the four validators signed, from `commission-facts`.
pub(super) const REQUEST: (&str, usize) = ("migration-request.bin", 16 << 10);
const FACTS_LIMIT: usize = 4096;
/// The largest record of A+1 that `finish store` can add to a store.
const CONTEXT_LIMIT: NonZeroUsize = NATIVE_CONTEXT_ARCHIVE_MAX_BYTES;
const SIGNATURE_BYTES: usize = 96;

/// Execute A+1 again without a vote, and write what the validators certify in operation 4.
pub(super) fn facts(
    places: &Places<'_>,
    pair: &Path,
    signatures: &Path,
    output: &Path,
) -> Result<()> {
    node_directory(places.node, places.archive)?;
    let local = PrivateDirectory::open(places.local)
        .map_err(|error| format!("cannot open LOCAL as a private folder: {error}"))?;
    let signed = Signed::open(&local, places.archive, signed::own_program()?)?;
    let choices = signed.choices();
    let live = RecordPlaces::read(places.config)?;
    let limits = Limits::of_seat(places.config, places.store)?;
    let run = run_folder(places, &live, &[("SIGNATURES", signatures)])?;
    let (parent, name) = destination(
        output,
        &[places.local, places.archive, places.store, pair, signatures],
    )?;
    refuse_existing(output)?;
    let pair = Pair::open(open_folder(pair)?, &signed);
    // Each block carries exactly one transaction of the signed chain, and A+2 follows this A+1.
    let both = pair.both()?;
    for line in pair_lines(&pair, &both)? {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    own_run(&run, &signed, &both)?;
    let source_signatures = snapshot_signatures(signatures)?;
    let converted = local
        .read(CONVERTED, OLD_SNAPSHOT_LIMIT)
        .map_err(|error| format!("cannot read {CONVERTED} in LOCAL: {error}"))?;
    let mut source = Source::open(places, &signed, &converted)?;
    drop(converted);
    verify_signatures(&source_signatures, &signed, &source.archived()?)?;
    execute(&mut source, &both[0])?;

    let archive = PrivateDirectory::open(places.archive)?.open_child(HISTORY)?;
    let (first, second) = (made(&both[0])?, made(&both[1])?);
    let cut = &choices.source;
    // This verifies the certificates of both blocks from the signed genesis on.
    let candidate = capture(
        &source.state,
        &TairaCandidateInputs {
            pins: TairaEncodingBoundaryV1 {
                network: network_id(cut.network),
                foundation_height: cut.foundation_height,
                foundation_block: block_hash(cut.foundation_block),
                last_archived: cut.height,
                archived_block: block_hash(cut.block),
                archived_result: cut.result,
                current_block: block_hash(first.block),
                current_result: first.result,
            },
            archive: &archive,
            current: pair.folder(),
            source_payload: signed.source().bytes(),
            source_sha256: choices.carried.source_snapshot,
            source_signatures: &source_signatures,
            source_world: KeyedStateRoot(choices.carried.published_source),
        },
        // The same limits as those of the node that will read this State. `check` and `vote`
        // asked for them before the order.
        limits.payload,
        limits.resources,
    )
    .map_err(|error| {
        format!(
            "{error}. Compare PAIR with the other seats: all four use the same files. If they are \
             equal, snapshot.max_payload_bytes or snapshot.resources in \
             SEAT_CONFIG of this seat can be too small for the State after A+1. Raise them and run \
             this step again. The release takes at most {RELEASE_LIMIT} bytes"
        )
    })?;
    let context = context_record(&source, &both[0])?;
    require_context(context.len(), CONTEXT_LIMIT.min(limits.context))?;
    let facts = RunFacts {
        choices_sha256: signed.sha256(),
        first,
        second,
        target_snapshot: candidate.sha256(),
        published_target: candidate.published().0,
        // The certified result fixes the last write of every key, not the bytes of the record.
        // The four validators sign this digest, so all four stores hold the same record.
        target_context: sha256(&context),
    };
    // Also refuses facts that contradict the choices.
    signed.signed_choices().evidence(&facts)?;
    let facts_bytes = facts.to_bytes()?;
    let files: [(&str, &[u8]); 4] = [
        (TARGET_SNAPSHOT, candidate.payload()),
        (TARGET_WORLD, &facts.published_target),
        (TARGET_CONTEXT, &context),
        (FACTS_FILE, &facts_bytes),
    ];
    // The importer reads them in LOCAL for operation 4. NEW_DIR comes last, so a run that was
    // interrupted here is repeated with the same arguments.
    hand_over(&local, &files)?;
    let written = parent
        .publish_private_child(name, &files)
        .map_err(|error| format!("cannot write NEW_DIR: {error}"))?;
    parent.sync()?;
    written.revalidate()?;
    for line in facts.lines() {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    writeln!(
        std::io::stdout().lock(),
        "facts={} written to NEW_DIR and LOCAL. All four seats must print the same lines",
        hex::encode(sha256(&facts_bytes))
    )?;
    Ok(())
}

/// The digests of the two files of PAIR, and which block carries an old transaction.
///
/// Every certificate in them is valid by itself, so no other line shows that two seats use
/// different files. Then their stores would differ in the bytes of A+1 and A+2.
pub(super) fn pair_lines(pair: &Pair, both: &[SumeragiFinalityProof; 2]) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for proof in both {
        lines.push(format!(
            "PAIR {}.norito sha256={}",
            proof.height(),
            hex::encode(sha256(&norito::encode_canonical(proof)?))
        ));
        lines.extend(pair.old_transaction(proof)?);
    }
    Ok(lines)
}

/// Compare PAIR with the blocks that `vote` left in RUN of this seat, if it left any.
///
/// Another certificate of the same block is no fault. This goes to standard error, because it
/// differs between the seats.
fn own_run(
    run: &PrivateDirectory,
    signed: &Signed,
    both: &[SumeragiFinalityProof; 2],
) -> Result<()> {
    let own = run
        .open_child_optional("pair")
        .map_err(|error| format!("cannot open RUN/pair: {error}"))?
        .map(|own| Pair::open(own, signed));
    for proof in both {
        let found = own
            .as_ref()
            .map(|own| own.read(proof.height()))
            .transpose()?;
        let Some(found) = found.flatten() else {
            diagnostic!(
                "RUN of this seat does not hold block {}, so PAIR was compared only with the \
                 signed genesis and the choices.",
                proof.height()
            );
            continue;
        };
        same_made(&made(&found)?, &made(proof)?)
            .map_err(|error| format!("RUN/pair of this seat: {error}"))?;
        if found != *proof {
            diagnostic!(
                "PAIR has another valid certificate of block {} than RUN/pair of this seat. That \
                 is no fault. All four seats go on with the one PAIR folder.",
                proof.height()
            );
        }
    }
    Ok(())
}

/// Refuse a record that `finish store` could not add, before four validators sign its digest.
pub(super) fn require_context(bytes: usize, limit: NonZeroUsize) -> Result<()> {
    if bytes <= limit.get() {
        return Ok(());
    }
    Err(format!(
        "the record of A+1 ({TARGET_CONTEXT}) has {bytes} bytes. A store takes at most {limit}. \
         Sign nothing. The limit must be raised in the release and on all four seats first"
    )
    .into())
}

/// Put the files of the run into LOCAL. An earlier file with the same bytes stays. If any of
/// them has other bytes, nothing is written.
pub(super) fn hand_over(local: &PrivateDirectory, files: &[(&str, &[u8])]) -> Result<()> {
    let mut missing = Vec::with_capacity(files.len());
    for &(name, bytes) in files {
        // A longer file is refused by the limit of the read.
        match local.read_optional(name, bytes.len()) {
            Ok(None) => missing.push((name, bytes)),
            Ok(Some(found)) if found.as_slice() == bytes => {}
            _ => {
                return Err(format!(
                    "LOCAL holds another {name}. It comes from another run. Nothing was written"
                )
                .into());
            }
        }
    }
    for (name, bytes) in missing {
        local.write_atomic(name, bytes, PublishMode::CreateNew)?;
    }
    local.sync()?;
    Ok(())
}

pub(super) fn refuse_existing(output: &Path) -> Result<()> {
    match output.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot look at NEW_DIR: {error}").into()),
        Ok(_) => Err(
            "NEW_DIR exists already. Compare it with the other seats, or give a new name. \
             Nothing was changed"
                .into(),
        ),
    }
}

/// Execute A+1 on the State at A. The State refuses another result than the certified one.
fn execute(source: &mut Source, proof: &SumeragiFinalityProof) -> Result<()> {
    let block =
        decode_framed_signed_block(&proof.block_wire).map_err(|_| "A+1 in PAIR does not decode")?;
    let block = SharedSignedBlock::try_new(block, &source.budget)
        .map_err(|_| "no memory for A+1. Run the step again")?;
    source.prepared.replay_certified(block)?;
    Ok(())
}

/// The canonical bytes of A+1's record. A stored file can be packed, so it is not copied.
fn context_record(source: &Source, proof: &SumeragiFinalityProof) -> Result<Vec<u8>> {
    let kura = source.state.kura();
    let archive = NativeContextArchive::open(
        kura,
        source.budget.clone(),
        kura.native_context_archive_max_bytes(),
    )?;
    let record = archive.read_exact(proof.height(), proof.block_header.hash())?;
    Ok(record.as_slice().to_vec())
}

/// The signatures of the four validators over the old snapshot at A.
///
/// `1.sig` to `4.sig` are copies of the files `snapshot.sig` of the old release, in the order
/// of the signed choices. [`verify_signatures`] tells whether they are the right ones.
pub(super) fn snapshot_signatures(folder: &Path) -> Result<[[u8; SIGNATURE_BYTES]; 4]> {
    let folder = PrivateDirectory::open(folder)
        .map_err(|error| format!("cannot open SIGNATURES as a private folder: {error}"))?;
    let mut signatures = [[0; SIGNATURE_BYTES]; 4];
    for (index, signature) in signatures.iter_mut().enumerate() {
        let name = format!("{}.sig", index + 1);
        let text = folder
            .read(&name, 2 * SIGNATURE_BYTES + 2)
            .map_err(|error| format!("cannot read {name} in SIGNATURES: {error}"))?;
        hex::decode_to_slice(text.trim_ascii(), signature)
            .map_err(|_| format!("{name} in SIGNATURES is no `snapshot.sig` of a validator"))?;
    }
    folder.revalidate()?;
    Ok(signatures)
}

/// Require that the four signatures belong to the snapshot at A that the choices name.
///
/// `capture` asks the same after A+1, when nothing cures a wrong one. So `check` and `vote` ask it
/// before the order, on the last old block that the opened State has verified.
pub(super) fn verify_signatures(
    signatures: &[[u8; SIGNATURE_BYTES]; 4],
    signed: &Signed,
    last: &TairaSourceAnchorV1,
) -> Result<()> {
    verify_source_signatures(
        last,
        signed.source().bytes().len(),
        signed.choices().carried.source_snapshot,
        signatures,
    )
    .map_err(|error| wrong_signature(error).into())
}

/// What an operator does about a file of SIGNATURES that is wrong.
pub(super) fn wrong_signature(error: TairaCandidateError) -> String {
    let TairaCandidateError::SourceSignature { seat } = error else {
        return format!("SIGNATURES cannot be compared with the snapshot at A: {error}");
    };
    format!(
        "{seat}.sig in SIGNATURES is not the signature of validator {seat} over the snapshot at A \
         that the signed choices name. Copy it again: it is the file `snapshot.sig` that the old \
         release of this validator wrote for A, and the numbers follow the order of the signed \
         choices. If it is that file, this validator signed another snapshot at A. Then compare \
         its `snapshot.data` with the other seats, and do not give the order"
    )
}

/// The arguments of `finish store`.
pub(super) struct StoreStep<'a> {
    pub(super) local: &'a Path,
    pub(super) archive: &'a Path,
    pub(super) store: &'a Path,
    pub(super) config: &'a Path,
    pub(super) node: &'a Path,
    pub(super) pair: &'a Path,
    pub(super) facts: &'a Path,
    pub(super) commission: &'a Path,
    pub(super) snapshots: &'a Path,
}

/// Complete the seat's own store and write the snapshot at A+1 without its signature.
///
/// Every step can be repeated. A crash leaves the state before or after a step, and the next
/// call goes on from there with the same bytes.
pub(super) fn store(step: &StoreStep<'_>) -> Result<()> {
    node_directory(step.node, step.archive)?;
    let local = PrivateDirectory::open(step.local)
        .map_err(|error| format!("cannot open LOCAL as a private folder: {error}"))?;
    let signed = Signed::open(&local, step.archive, signed::own_program()?)?;
    let limits = Limits::read(step.config, step.store, step.snapshots)?;
    let settings = settings(step.config, step.node)?;
    let made_here = Facts::open(step.facts, &signed.sha256())?;
    // First of all, so that a small setting does not show after the blocks are in the store.
    let size = Size {
        snapshot: cold::needs(&made_here.snapshot, limits.resources).map_err(|error| {
            format!(
                "{error}. snapshot.resources in SEAT_CONFIG of this seat does not take \
                 {TARGET_SNAPSHOT}, which `finish facts` took. Were the settings changed since?"
            )
        })?,
        memory: 0,
        transactions: fits::transactions(&made_here.snapshot)?,
    };
    fits::state(&size, &limits)?;
    let pair = Pair::open(open_folder(step.pair)?, &signed);
    let both = pair.both()?;
    for line in pair_lines(&pair, &both)? {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    same_blocks(&both, &made_here.facts)?;
    let archive = PrivateDirectory::open(step.archive)
        .map_err(|error| format!("cannot open ARCHIVE: {error}"))?;
    let commission = Commission::open(step.commission, signed.signed_choices(), &made_here.facts)?;
    commission.install(&archive)?;

    let budget = AllocationBudget::new(settings.pipeline.ivm_execution_max_bytes);
    let cut = &signed.choices().source;
    let origin = TairaOriginV1::authenticate(&proof(&step.archive.join(HISTORY), 1)?)?;
    let archived = archived_inputs(cut, origin.authority(), &archive);
    let verified = VerifiedTairaCut::verify(&TairaCutInputs {
        archived,
        current: pair.folder(),
        evidence: commission.evidence,
        certificate: &commission.certificate,
    })?;
    same_facts(&verified.facts(), &made_here.facts)?;
    check_archived_contexts(step.store, &archived, limits.context, &budget)?;
    // A failed progress write must not interrupt installation between durable steps.
    let blocks = append_cut_blocks(step.store, &verified)?;
    let _ = writeln!(std::io::stdout().lock(), "blocks A+1 and A+2: {blocks:?}");
    let context = write_cut_context(
        step.store,
        &verified,
        &made_here.context,
        limits.context,
        &budget,
    )?;
    let _ = writeln!(std::io::stdout().lock(), "record of A+1: {context:?}");
    let boundary = write_cut_boundary(step.store, &verified, limits.context, &budget)?;
    let _ = writeln!(std::io::stdout().lock(), "boundary: {boundary:?}");

    let kura = own_store(
        step,
        &settings,
        limits,
        &archive,
        origin.authority(),
        archived.checkpoint,
    )?;
    let snapshot = write_cut_snapshot(
        &kura,
        &verified,
        &made_here.snapshot,
        step.snapshots,
        TairaCutSnapshotBounds {
            merkle_chunk_size_bytes: limits.chunk,
            max_payload_bytes: limits.payload,
            resource_policy: limits.resources,
        },
        &budget,
    )?;
    drop(kura);
    next_commands(&snapshot, step.node)
}

/// The seat's own store with A+1 and A+2, opened as a start opens it.
fn own_store(
    step: &StoreStep<'_>,
    settings: &Root,
    limits: Limits,
    archive: &PrivateDirectory,
    authority: &PublicKey,
    checkpoint: UpgradeCheckpointV1,
) -> Result<Arc<Kura>> {
    let audited = TairaArchiveV1::open(
        network_id(iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1),
        TAIRA_CHAIN_ID_V1,
        authority,
        checkpoint,
        archive,
    )?;
    let mut config = settings.kura.clone();
    config.store_dir = WithOrigin::inline(step.store.canonicalize()?);
    config.init_mode = InitMode::Strict;
    config.fsync_mode = FsyncMode::Always;
    // Nothing may leave the store while only this program uses it.
    config.max_disk_usage_bytes = Bytes(0);
    config.debug_output_new_blocks = false;
    config.native_context_archive_max_bytes = limits.context;
    let (kura, _) = Kura::new_with_taira_history(
        &config,
        &settings.nexus.lane_config,
        &settings.nexus.configured_lane_catalog,
        audited,
    )?;
    kura.set_upgrade_checkpoint(&checkpoint)?;
    Ok(kura)
}

fn next_commands(snapshot: &UnsignedTairaSnapshot, node: &Path) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "snapshot at A+1: {:?}", snapshot.step)?;
    writeln!(out, "GENERATION     {}", snapshot.directory.display())?;
    writeln!(
        out,
        "SIGNING_DIGEST {}",
        hex::encode(snapshot.signing_digest)
    )?;
    writeln!(
        out,
        "The store is complete. It cannot start yet, because the snapshot has no signature.\n\
         1. Compare SIGNING_DIGEST with the other three seats. All four are equal.\n\
         2. Sign with `taira-seat-sign snapshot` and the two values above.\n\
         3. In NODE_DIRECTORY {} run `iroha3d_taira --check-storage`, then \
         `iroha3d_taira --check-replay`.",
        node.display()
    )?;
    Ok(())
}

/// The folder that `finish facts` wrote, bound to the signed choices.
#[derive(Debug)]
pub(super) struct Facts {
    facts: RunFacts,
    snapshot: Vec<u8>,
    context: Vec<u8>,
}

impl Facts {
    pub(super) fn open(folder: &Path, choices: &[u8; 32]) -> Result<Self> {
        let folder = PrivateDirectory::open(folder)
            .map_err(|error| format!("cannot open FACTS as a private folder: {error}"))?;
        let read = |name: &str, limit| {
            folder
                .read(name, limit)
                .map(|bytes| bytes.to_vec())
                .map_err(|error| format!("cannot read {name} in FACTS: {error}"))
        };
        let facts = RunFacts::open(&read(FACTS_FILE, FACTS_LIMIT)?)?;
        same_value(
            "the choices that FACTS names",
            choices,
            &facts.choices_sha256,
            "Use the FACTS folder of this run",
        )?;
        let snapshot = read(TARGET_SNAPSHOT, OLD_SNAPSHOT_LIMIT)?;
        let context = read(TARGET_CONTEXT, CONTEXT_LIMIT.get())?;
        for (name, signed, found) in [
            (TARGET_SNAPSHOT, &facts.target_snapshot, &snapshot),
            (TARGET_CONTEXT, &facts.target_context, &context),
        ] {
            if sha256(found) != *signed {
                return Err(format!(
                    "{name} in FACTS is not the file that the facts of the run name. Take the \
                     complete folder that `finish facts` wrote on this seat"
                )
                .into());
            }
        }
        folder.revalidate()?;
        Ok(Self {
            facts,
            snapshot,
            context,
        })
    }
}

pub(super) fn same_blocks(pair: &[SumeragiFinalityProof; 2], facts: &RunFacts) -> Result<()> {
    for (proof, expected) in pair.iter().zip([facts.first, facts.second]) {
        same_made(&made(proof)?, &expected).map_err(|error| {
            format!("FACTS and PAIR: {error}. Use the PAIR folder of `finish facts`")
        })?;
    }
    Ok(())
}

/// Two blocks are the same if height, hash and certified result are equal.
pub(super) fn same_made(one: &RunBlock, other: &RunBlock) -> Result<()> {
    if one == other {
        return Ok(());
    }
    Err(format!(
        "they hold different blocks at height {}. Stop all four seats and compare their files",
        other.height
    )
    .into())
}

fn same_facts(verified: &TairaCutFacts, facts: &RunFacts) -> Result<()> {
    let found = [
        (verified.first, verified.first_result, facts.first.height),
        (verified.second, verified.second_result, facts.second.height),
    ]
    .map(|(block, result, height)| RunBlock {
        height,
        block: super::raw(block),
        result,
    });
    if found == [facts.first, facts.second] {
        return Ok(());
    }
    Err("operation 4 covers other blocks than this seat's own run".into())
}

/// The two files of operation 4 that every later start of this seat reads.
#[derive(Debug)]
pub(super) struct Commission {
    evidence: TairaMigrationEvidenceV1,
    evidence_bytes: Vec<u8>,
    certificate: Vec<u8>,
}

impl Commission {
    /// Read the evidence and the certificate, and compare both with this seat's own facts.
    ///
    /// The certificate must carry the signatures of all four validators over exactly the
    /// statement that follows from the signed choices and from these facts.
    pub(super) fn open(folder: &Path, choices: &SignedChoices, facts: &RunFacts) -> Result<Self> {
        let folder = PrivateDirectory::open(folder)
            .map_err(|error| format!("cannot open COMMISSION as a private folder: {error}"))?;
        let read = |(name, limit): (&str, usize)| {
            folder
                .read(name, limit)
                .map(|bytes| bytes.to_vec())
                .map_err(|error| format!("cannot read {name} in COMMISSION: {error}"))
        };
        let plan = TairaMigrationPlanV1::from_signing_bytes(&read(REQUEST)?)?;
        choices.check_statement(&plan)?;
        let evidence = choices.evidence(facts)?;
        if RunFacts::of(&plan) != *facts || *plan.evidence() != evidence {
            return Err(
                "operation 4 certifies other facts than this seat's own run. Nothing was \
                 installed. Compare `run-facts.norito` on all four seats"
                    .into(),
            );
        }
        let evidence_bytes = read(EVIDENCE)?;
        if evidence_bytes != norito::encode_canonical(&evidence)? {
            return Err("the evidence in COMMISSION is not the one of operation 4".into());
        }
        let certificate = read(CERTIFICATE)?;
        TairaMigrationCertificateV1::verify_bytes(&certificate, &plan)?;
        Ok(Self {
            evidence,
            evidence_bytes,
            certificate,
        })
    }

    /// Put both files into `pq-finality`. A file with other content is never replaced.
    pub(super) fn install(&self, archive: &PrivateDirectory) -> Result<()> {
        for ((name, limit), bytes) in [
            (EVIDENCE, &self.evidence_bytes),
            (CERTIFICATE, &self.certificate),
        ] {
            match archive.read_optional(name, limit)? {
                Some(found) if found.as_slice() == bytes.as_slice() => {}
                Some(_) => {
                    return Err(
                        format!("ARCHIVE holds another {name}. Nothing was replaced").into(),
                    );
                }
                None => archive.write_atomic(name, bytes, PublishMode::CreateNew)?,
            }
        }
        archive.sync()?;
        Ok(())
    }
}
