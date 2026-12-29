//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
#[cfg(feature = "native-successor")]
#[path = "migration/commission.rs"]
mod commission;
#[path = "migration/producer.rs"]
mod producer;
#[path = "readback.rs"]
mod readback;
// `taira-cut-run` includes this module tree. It converts the State at A again and repeats the
// check of the offline money with the signed list.
#[cfg(feature = "cut-run")]
pub(crate) use producer::native::node_settings;
#[cfg(feature = "native-successor")]
pub(crate) use producer::native::{convert, offline_money};
// Exercise signed change-set and undo checks in the lightweight verifier tests too.
#[cfg(all(test, not(feature = "native-successor")))]
#[path = "migration/producer/native/runtime.rs"]
mod runtime;
use super::{
    File, Hash, OpenOptions, Path, Read, Result, SumeragiFinalityProof, Write, digest, proof,
};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_adoption_import::genesis_stakes::GenesisSelfStakeV1;
use iroha_adoption_import::issued_assets::migration::MigratedIssueV1;
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_adoption_import::retained_history::producer::{OriginalBuilder, OriginalStore};
use iroha_adoption_import::taira_cut::{
    AllowedTransactions, CHOICES_FILE, CarriedState, Choices, FACTS_FILE, NamedTransaction,
    OriginalAddresses, RunBlock, RunFacts, SignedChoices, SourceCut,
    replaced::{EVIDENCE_FILE, EVIDENCE_LIMIT, Earlier, Programs},
};
use iroha_adoption_import::transition_consensus::{SeatObligations, TransitionConsensus};
use iroha_crypto::Signature;
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaEncodingBoundaryV1, TairaHistoryV1, TairaSourceAnchorV1,
    migration::{
        FOUNDATION_HEIGHT, TairaMigrationCertificateV1, TairaMigrationEvidenceV1,
        TairaMigrationPlanV1,
    },
};
use iroha_data_model::{
    account::AccountId, block::SignedBlock, parameter::system::ConsensusMode,
    permission::Permission, sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::io::BufReader;

/// The files about every transaction and about the consensus records of the old network. They grow
/// with the chain, so a stranger must not reach their limit before the one of the State.
const HISTORY_LIMIT: usize = OLD_SNAPSHOT_LIMIT;

/// Rows of the old State without a use in the converted one, as the comparison found them.
#[cfg(feature = "native-successor")]
type ArchivedRows = std::collections::BTreeSet<producer::native::inventory::ArchivedRow>;
/// A build that cannot compare the States has no such row.
#[cfg(not(feature = "native-successor"))]
type ArchivedRows = std::collections::BTreeSet<std::convert::Infallible>;

pub(super) fn directory(dir: &Path) -> Result<()> {
    let found = dir
        .symlink_metadata()
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    if !found.is_dir() || dir.join("INCOMPLETE").try_exists()? {
        return Err("expected complete proof directory".into());
    }
    Ok(())
}

fn check_complete(inputs: &PrivateDirectory) -> Result<()> {
    if inputs.read_optional("INCOMPLETE", 1)?.is_some() {
        return Err("incomplete handoff inputs".into());
    }
    inputs.revalidate()?;
    Ok(())
}

pub(super) fn destination<'a>(
    output: &'a Path,
    sources: &[&Path],
) -> Result<(PrivateDirectory, &'a std::ffi::OsStr)> {
    let name = output.file_name().ok_or("expected a new output name")?;
    let parent = output.parent().ok_or("missing output parent")?;
    let parent = PrivateDirectory::open(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?;
    let root = parent.path().canonicalize()?;
    for source in sources {
        if root.starts_with(source.canonicalize()?) {
            return Err("handoff output must be separate from inputs".into());
        }
    }
    Ok((parent, name))
}

fn regular(path: &Path, limit: usize) -> Result<File> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || !(1..=limit as u64).contains(&meta.len()) {
        return Err("expected bounded regular migration input".into());
    }
    Ok(File::open(path)?)
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = regular(path, limit)?;
    let size = file.metadata()?.len();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size || bytes.len() > limit {
        return Err("migration input changed".into());
    }
    Ok(bytes)
}

fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(path)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    if read(path, bytes.len())? != bytes {
        return Err("staged file differs on read-back".into());
    }
    Ok(())
}

struct Source {
    originals: Option<OriginalStore>,
    consensus: TransitionConsensus,
    tip: SumeragiFinalityProof,
    before_last: TairaHistoryV1,
    anchor: TairaSourceAnchorV1,
    inventory: RetainedHistory,
}

fn authenticate(
    root: &Path,
    last: u64,
    block: [u8; 32],
    result: [u8; 32],
    table: &Path,
    retain: bool,
    mut readback: Option<&mut readback::Scan>,
) -> Result<Source> {
    directory(root)?;
    if last < 2 || last.checked_add(2).is_none() {
        return Err("invalid predecessor height".into());
    }
    let tip = proof(root, last)?;
    if <[u8; 32]>::from(Hash::from(tip.block_header.hash())) != block {
        return Err("wrong source block".into());
    }
    let inventory = RetainedHistory::read(BufReader::new(regular(table, HISTORY_LIMIT)?), last)?;
    let genesis = proof(root, 1)?;
    let mut audit = inventory.audit(&genesis)?;
    let mut originals = retain.then(OriginalBuilder::default);
    // Inspect exactly the proofs accepted by the contiguous audit. Reopening
    // files after the walk would lose the binding to those verified bytes.
    let mut inspect = |proof: &SumeragiFinalityProof| -> Result<()> {
        if let Some(store) = &mut originals {
            store.push(&inventory, proof)?;
        }
        if let Some(scan) = &mut readback {
            scan.collect(proof)?;
        }
        Ok(())
    };
    inspect(&genesis)?;
    drop(genesis);
    for height in 2..last {
        let p = proof(root, height)?;
        audit
            .advance(&p)
            .map_err(|e| format!("height {height}: {e}"))?;
        inspect(&p)?;
    }
    let before_last = audit.history().clone();
    audit.advance(&tip)?;
    inspect(&tip)?;
    #[cfg(feature = "native-successor")]
    let (anchor, consensus) = if last > FOUNDATION_HEIGHT {
        use iroha_core::{state::AllocationBudget, sumeragi::certified_chain::ArchivedTairaParent};
        let (predecessor, anchor, consensus) = audit.finish_with_archive_parent()?;
        // The independently selected ledger hash was checked against this
        // exact tip before the walk. No second walk or local signer is needed.
        let signers = ArchivedTairaParent::check(
            &predecessor,
            &anchor,
            (last, tip.block_header.hash(), result),
            &AllocationBudget::new(32 << 20),
        )
        .map_err(|_| "native Taira archive parent admission refused")?;
        println!("verified_parent_height={last} verified_parent_signers={signers}");
        (anchor, consensus)
    } else {
        audit.finish_with_consensus()?
    };
    #[cfg(not(feature = "native-successor"))]
    let (anchor, consensus) = audit.finish_with_consensus()?;
    if anchor.height() != last || anchor.result() != result {
        return Err("source execution result differs".into());
    }
    directory(root)?;
    Ok(Source {
        originals: originals
            .map(|builder| builder.finish(&inventory))
            .transpose()?,
        consensus,
        tip,
        before_last,
        anchor,
        inventory,
    })
}

const ISSUE_LIMIT: usize = 16 << 20;
const USAGE: &str = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv \
    (stage-history NEW | readback-history RESTORED_DIR NEW | \
    stage-consensus NEW | \
    (produce-records|produce-escrow|produce-custody) LOCAL SNAPSHOT_SHA256 INPUT_SHA256 NEW_DIR | \
    (evidence|statement) LOCAL PINS CURRENT NEW | assemble LOCAL PINS CURRENT SIGNATURES NEW | \
    boundary LOCAL PINS CURRENT CERTIFICATE NEW | \
    ACTION CURRENT_DIR PINS LOCAL_EVIDENCE LOCAL_EVIDENCE_SHA256 TARGET_HISTORY TAIL)\n\
    PINS: A1_BLOCK A1_RESULT A2_BLOCK A2_RESULT, the two blocks that this seat's own run made\n\
    Every command with PINS belongs to operation 4 and needs a build with native-successor.\n\
    ACTION and TAIL: prepare-handoff NEW_SIGNING_BYTES | assemble-handoff SIG1 SIG2 SIG3 SIG4 NEW_CERTIFICATE | verify-handoff CERTIFICATE\n\
    With native-successor, commissioning actions also accept the following arguments.\n\
    native-boundary-review SNAPSHOT SOURCE_REVIEW_HEX SOURCE_REVIEW_SHA256 | \
    commission-source SNAPSHOT_SHA256 NEW_DIR | \
    commission-runtime-request SOURCE_REVIEW_SHA256 LOCAL PACKAGE NEW_DIR | \
    commission-runtime-assemble SOURCE_REVIEW_SHA256 LOCAL PACKAGE SIGNATURES NEW_DIR | \
    commission-consent-request SOURCE_REVIEW_SHA256 LOCAL PACKAGE FIRST LAST UNTIL_MS NEW_DIR | \
    commission-consent-assemble SOURCE_REVIEW_SHA256 LOCAL PACKAGE FIRST LAST UNTIL_MS SIGNATURES NEW_DIR | \
    commission-consent-review SOURCE_REVIEW_SHA256 LOCAL PACKAGE CONSENTS NEW_DIR | \
    commission-dispositions SOURCE_REVIEW_SHA256 LOCAL PACKAGE NEW_DIR | \
    commission-lanes SOURCE_REVIEW_SHA256 LOCAL STORE_ROOT LANE_STORES NEW_DIR | \
    commission-request SOURCE_REVIEW_SHA256 LOCAL PACKAGE NEW_DIR | \
    commission-approve SOURCE_REVIEW_SHA256 LOCAL PACKAGE SIGNATURES NEW_DIR | \
    commission-facts SOURCE_REVIEW_SHA256 LOCAL CURRENT_DIR NEW_DIR\n\
    Order: operation 1 (runtime), 3 (consent), 2 (request, approve), the trial and the run by \
    taira-cut-run, then operation 4 (facts, assemble-handoff).\n\
    A later release on the adopted network needs no archive:\n\
    taira-verify-history --migration \
    (commission-successor-request RUNNING APPROVAL_SHA256 RUNNING_PACKAGE PACKAGE NEW_DIR | \
    commission-successor-approve RUNNING APPROVAL_SHA256 RUNNING_PACKAGE PACKAGE SIGNATURES NEW_DIR | \
    offline-money SNAPSHOT SNAPSHOT_SHA256 | \
    convert-state [--node-directory FOLDER] ARCHIVE A A_BLOCK A_RESULT SNAPSHOT_DIR LOCAL \
    RELEASE NODE_CONFIG NEW_DIR [SIGNED_CHOICES])";

fn file_digest(path: &Path, limit: usize) -> Result<[u8; 32]> {
    let mut file = regular(path, limit)?;
    let size = file.metadata()?.len();
    let mut bytes = [0u8; 32768];
    let mut n = 0u64;
    let mut hash = Sha256::new();
    loop {
        let read = file.read(&mut bytes)?;
        if read == 0 {
            break;
        }
        n += read as u64;
        if n > size {
            return Err("changed migration input".into());
        }
        hash.update(&bytes[..read]);
    }
    if n == 0 || n != size || n > limit as u64 {
        return Err("invalid migration file size".into());
    }
    Ok(hash.finalize().into())
}

// LOCAL belongs to a single verifier. The operator independently verifies
// the signed choices and the release and restores both Worlds in isolation.
// A certificate never supplies or selects these local pins.
//
// The choices were signed before the run. The facts say what the run made. Both must belong
// to this seat's own archive, conversion and snapshot before they become one evidence object.
struct Local {
    signed: SignedChoices,
    facts: RunFacts,
    evidence: TairaMigrationEvidenceV1,
    allowed: AllowedTransactions,
}

// Operation 4 checks the offline money of the State at A against the signed choices. Only the
// node engine reads that State. A build without it refuses, instead of skipping the check.
fn operation_4(engine: bool) -> Result<()> {
    if engine {
        return Ok(());
    }
    Err("operation 4 needs a build with native-successor, which checks the offline money".into())
}

const ENGINE: bool = cfg!(feature = "native-successor");

fn local_evidence(dir: &Path, source: &Source) -> Result<Local> {
    let (carried, ..) = reconcile(dir, &source.inventory, &source.consensus)?;
    let cut = SourceCut::from_anchor(
        &source.anchor,
        source.inventory.commitments(),
        carried.source_snapshot,
        &source.consensus.projection_bytes()?,
    )?;
    let release = file_digest(&dir.join("release.norito"), ISSUE_LIMIT)?;
    let mine = signed_evidence(dir, &cut, &carried, release)?;
    // The four sign the digest of the State at A+1. So every command of operation 4 first opens
    // that State and compares its contents, and none trusts equal digests alone.
    #[cfg(feature = "native-successor")]
    commission::verify_new_state(dir, &cut, &mine)?;
    directory(dir)?;
    Ok(mine)
}

fn signed_evidence(
    dir: &Path,
    cut: &SourceCut,
    carried: &CarriedState,
    release: [u8; 32],
) -> Result<Local> {
    operation_4(ENGINE)?;
    let signed = read(&dir.join(CHOICES_FILE), ISSUE_LIMIT)
        .map_err(|error| format!("operation 2 comes first, {CHOICES_FILE}: {error}"))?;
    let signed = SignedChoices::open(&signed)?;
    let choices = signed.choices();
    if choices.source != *cut || choices.carried != *carried || choices.release_sha256 != release {
        return Err("the signed choices differ from this seat's archive, State or release".into());
    }
    // Working choice, owner decision 21. Only the signed rows count here, never a file.
    #[cfg(feature = "native-successor")]
    offline_money::check_signed(
        &read(&dir.join("source.snapshot"), OLD_SNAPSHOT_LIMIT)?,
        &signed,
    )?;
    let facts = read(&dir.join(FACTS_FILE), 4096)
        .map_err(|error| format!("the run has written no facts, {FACTS_FILE}: {error}"))?;
    let facts = RunFacts::open(&facts)?;
    if file_digest(&dir.join("target.snapshot"), OLD_SNAPSHOT_LIMIT)? != facts.target_snapshot
        || root(dir, "target.world")? != facts.published_target
    {
        return Err("the facts of the run name another snapshot or State at A+1".into());
    }
    if file_digest(&dir.join("target.context"), OLD_SNAPSHOT_LIMIT)? != facts.target_context {
        return Err("the facts of the run name another context record of A+1".into());
    }
    let evidence = signed.evidence(&facts)?;
    let allowed = allowed(dir, signed.choices())?;
    Ok(Local {
        signed,
        facts,
        evidence,
        allowed,
    })
}

/// The transactions that may stand in A+1 and in A+2, from the signed choices and from every
/// earlier link in the folder of this seat. The chain is checked here, link by link.
fn allowed(dir: &Path, choices: &Choices) -> Result<AllowedTransactions> {
    let descriptor = read(&dir.join("release.norito"), ISSUE_LIMIT)?;
    let evidence = read(&dir.join(EVIDENCE_FILE), EVIDENCE_LIMIT)
        .map_err(|error| format!("{EVIDENCE_FILE}: {error}"))?;
    let programs = Programs {
        descriptor: &descriptor,
        evidence: &evidence,
    };
    let earlier = Earlier::read(&PrivateDirectory::open(dir)?)?;
    Ok(AllowedTransactions::of(choices, programs, &earlier)?)
}

fn root(dir: &Path, name: &str) -> Result<[u8; 32]> {
    read(&dir.join(name), 32)?
        .try_into()
        .map_err(|_| "expected a 32-byte published World root".into())
}

// Hash and result of A+1 and A+2, selected by the operator from this seat's own run.
fn pins(args: &[String]) -> Result<[([u8; 32], [u8; 32]); 2]> {
    let [first, first_result, second, second_result] = args else {
        return Err(USAGE.into());
    };
    Ok([
        (digest(first)?, digest(first_result)?),
        (digest(second)?, digest(second_result)?),
    ])
}

fn check_pins(facts: &RunFacts, pins: [([u8; 32], [u8; 32]); 2]) -> Result<()> {
    if [facts.first, facts.second].map(|made| (made.block, made.result)) != pins {
        return Err("the facts of the run differ from the independently selected pins".into());
    }
    Ok(())
}

/// Require that one certified new block is the reported one and carries what the four chose.
/// Returns its transaction, and which choices named it.
///
/// The votes do not compare a block with the signed choices: any valid transaction makes an
/// ordinary block. So a run that did not follow the choices is found here, before anyone signs.
/// The block is final, so the transaction of an earlier link of the chain is right too.
fn check_made(
    block: &SignedBlock,
    result: [u8; 32],
    reported: RunBlock,
    allowed: &AllowedTransactions,
) -> Result<NamedTransaction> {
    let made = RunBlock {
        height: block.header().height().get(),
        block: Hash::from(block.header().hash()).into(),
        result,
    };
    if made != reported {
        return Err("a certified new block differs from the facts of the run".into());
    }
    Ok(allowed.carried_by(block)?)
}

/// What both certified blocks prove.
struct Certified {
    plan: TairaMigrationPlanV1,
    boundary: TairaEncodingBoundaryV1,
    /// The transactions of A+1 and A+2.
    carried: [NamedTransaction; 2],
}

/// The transaction of each new block in plain words. The signed values fix it only by digests
/// that nobody can read: the hash of the block covers what the transaction says, and the
/// certified result covers the complete block with every signature in it.
fn carried_lines(carried: &[NamedTransaction; 2]) -> Vec<String> {
    carried.iter().flat_map(NamedTransaction::lines).collect()
}

/// Read both certified blocks. Require that they are exactly the blocks in the facts, that each
/// one carries a transaction that the four chose for it, no other one and no lane merge, and
/// that the statement repeats the signed choices.
fn certified(source: &Source, current: &Path, local: &Local) -> Result<Certified> {
    directory(current)?;
    let last = source.anchor.height();
    let first = proof(current, last + 1)?;
    let second = proof(current, last + 2)?;
    source.consensus.verify_successors(&first, &second)?;
    let mut history = source.before_last.clone();
    history.advance_with_source_anchor(&source.tip)?;
    let mut made = |proof: &SumeragiFinalityProof, reported: RunBlock| -> Result<_> {
        let decision = history.advance_current(proof)?;
        let result = decision.result().0;
        check_made(decision.block(), result, reported, &local.allowed)
    };
    let carried = [
        made(&first, local.facts.first)?,
        made(&second, local.facts.second)?,
    ];
    // This checks the parents, the published roots and the hash and result of A+2 again.
    let (plan, boundary) = TairaMigrationPlanV1::prepare_handoff(
        &source.before_last,
        &source.tip,
        &first,
        &second,
        local.evidence,
    )?;
    // The seat signer repeats this comparison before it opens the key.
    local.signed.check_statement(&plan)?;
    directory(current)?;
    Ok(Certified {
        plan,
        boundary,
        carried,
    })
}

/// Read both complete States at A from the private folder and compare them. Return what the
/// conversion carries over, and the counts of the comparison in plain words.
///
/// Every command of operation 2 and of operation 4 goes through here. The two digests about
/// money and obligations come from the comparison itself. No prepared file supplies a row, so
/// none can be copied, forgotten or exchanged. The value names no block after A: the choices
/// are signed before one exists.
fn reconcile(
    dir: &Path,
    inventory: &RetainedHistory,
    consensus: &TransitionConsensus,
) -> Result<(CarriedState, Vec<String>, ArchivedRows)> {
    directory(dir)?;
    // Two facts of the archive. The files let the operator review them, and a stale one is
    // found here.
    let npos = consensus.projection_bytes()?;
    if read(&dir.join("pre-execution-npos.norito"), HISTORY_LIMIT)? != npos {
        return Err("pre-execution consensus records differ from archive".into());
    }
    inventory.verify_readback(&read(&dir.join("target-history.norito"), HISTORY_LIMIT)?)?;
    let found = compared(
        dir,
        inventory.commitments(),
        &consensus.obligations()?,
        &npos,
    )?;
    directory(dir)?;
    Ok(found)
}

/// The comparison of both States, with what only the archive knows as arguments. The lines are
/// for a person. The rows are those that the converted State does not hold or keeps without a use.
#[cfg(feature = "native-successor")]
fn compared(
    dir: &Path,
    history: [[u8; 32]; 4],
    required: &SeatObligations,
    npos: &[u8],
) -> Result<(CarriedState, Vec<String>, ArchivedRows)> {
    // Each file is read once, so its SHA-256 belongs to exactly the bytes that are compared.
    // `verify_target` reads both files again and requires the same two values.
    let state = |name: &str| {
        read(&dir.join(name), OLD_SNAPSHOT_LIMIT)
            .map_err(|error| format!("a State at A, {name}: {error}"))
    };
    let source = state("source.snapshot")?;
    let target = state("converted.snapshot")?;
    let rows = producer::native::inventory::compare(
        std::str::from_utf8(&source)?,
        std::str::from_utf8(&target)?,
        required,
        npos,
    )?;
    let [external_index, external_receipts, all_index, all_receipts] = history;
    Ok((
        CarriedState {
            source_snapshot: Sha256::digest(&source).into(),
            converted_state: Sha256::digest(&target).into(),
            published_source: root(dir, "source.world")?,
            monetary_rows: rows.money,
            external_index,
            external_receipts,
            all_index,
            all_receipts,
            obligations: rows.obligations,
        },
        rows.lines,
        rows.archived,
    ))
}

/// Only the full build can read both States. Without it no value exists that a seat could sign.
#[cfg(not(feature = "native-successor"))]
fn compared(
    _dir: &Path,
    _history: [[u8; 32]; 4],
    _required: &SeatObligations,
    _npos: &[u8],
) -> Result<(CarriedState, Vec<String>, ArchivedRows)> {
    Err("the comparison of both States needs a build with native-successor".into())
}

// Statements always follow the finalizing committee of A. Neither names nor
// transport order can supply the committee, assign a signer or change a pin.
#[derive(Clone, Copy)]
enum Action<'a> {
    Prepare(&'a Path),
    Assemble(&'a [String; 4], &'a Path),
    Verify(&'a Path),
}

fn read_signatures(paths: [&Path; 4]) -> Result<[Signature; 4]> {
    // Raw BLS-normal signatures alone. Accept no collector-supplied keys,
    // alternate messages, partial roster or signature container.
    let read_one = |path: &Path| -> Result<Signature> {
        let raw = read(path, 96)?;
        if raw.len() != 96 {
            return Err("expected a 96-byte Taira migration signature".into());
        }
        Ok(Signature::try_from_bytes(&raw)?)
    };
    let signatures = [
        read_one(paths[0])?,
        read_one(paths[1])?,
        read_one(paths[2])?,
        read_one(paths[3])?,
    ];
    for (i, signature) in signatures.iter().enumerate() {
        if signatures[..i]
            .iter()
            .any(|prior| prior.payload() == signature.payload())
        {
            return Err("duplicate migration signature".into());
        }
    }
    Ok(signatures)
}

impl<'a> Action<'a> {
    fn parse(action: &str, tail: &'a [String]) -> Result<Self> {
        match (action, tail) {
            ("prepare-handoff", [out]) => Ok(Self::Prepare(Path::new(out))),
            ("assemble-handoff", [paths @ .., out]) => Ok(Self::Assemble(
                paths.try_into().map_err(|_| USAGE)?,
                Path::new(out),
            )),
            ("verify-handoff", [certificate]) => Ok(Self::Verify(Path::new(certificate))),
            _ => Err(USAGE.into()),
        }
    }

    // Never add a tool output to a proof directory. Publishing uses create_new
    // and reads the bytes back even after this inexpensive preflight.
    fn check_output(self, archive: &Path, current: &Path) -> Result<()> {
        let (Self::Prepare(out) | Self::Assemble(_, out)) = self else {
            return Ok(());
        };
        let parent = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?;
        if out.file_name().is_none()
            || out.try_exists()?
            || parent.starts_with(archive.canonicalize()?)
            || parent.starts_with(current.canonicalize()?)
        {
            return Err("use a new migration output outside both proof directories".into());
        }
        Ok(())
    }
}

// A collector's certificate must never be the source of the local plan.
// Every independent digest is required, including the separate BLS decisions.
struct Handoff<'a> {
    current: &'a Path,
    pins: [([u8; 32], [u8; 32]); 2],
    evidence: &'a Path,
    evidence_digest: [u8; 32],
    readback: &'a Path,
    action: Action<'a>,
}

impl<'a> Handoff<'a> {
    fn parse(action: &str, args: &'a [String]) -> Result<Self> {
        let [current, rest @ ..] = args else {
            return Err(USAGE.into());
        };
        let (made, rest) = rest.split_at_checked(4).ok_or(USAGE)?;
        let [evidence, pin, readback, tail @ ..] = rest else {
            return Err(USAGE.into());
        };
        Ok(Self {
            current: Path::new(current),
            pins: pins(made)?,
            evidence: Path::new(evidence),
            evidence_digest: digest(pin)?,
            readback: Path::new(readback),
            action: Action::parse(action, tail)?,
        })
    }

    fn check_paths(&self, archive: &Path, last: u64) -> Result<()> {
        if last <= FOUNDATION_HEIGHT || last.checked_add(2).is_none() {
            return Err("migration requires a source above the original foundation".into());
        }
        directory(archive)?;
        directory(self.current)?;
        let archive = archive.canonicalize()?;
        let current = self.current.canonicalize()?;
        if archive.starts_with(&current) || current.starts_with(&archive) {
            return Err("use disjoint predecessor and current proof directories".into());
        }
        self.action.check_output(&archive, &current)
    }

    fn export_dir(&self) -> Result<&Path> {
        if self.readback.file_name() != Some(std::ffi::OsStr::new("target-history.norito")) {
            return Err(
                "expected LOCAL/target-history.norito from independently restored storage".into(),
            );
        }
        let dir = self
            .readback
            .parent()
            .ok_or("missing local export directory")?;
        directory(dir)?;
        Ok(dir)
    }

    // Report unavailable inputs before spending minutes authenticating the whole
    // predecessor chain. The full verification reads and checks them again.
    fn preflight(&self, archive: &Path, last: u64) -> Result<()> {
        self.check_paths(archive, last)?;
        for height in [last + 1, last + 2] {
            regular(&self.current.join(format!("{height}.norito")), super::LIMIT)
                .map_err(|e| format!("current proof at height {height}: {e}"))?;
        }
        match self.action {
            Action::Verify(path) => {
                regular(path, 8192).map_err(|e| format!("migration certificate: {e}"))?;
            }
            Action::Assemble(paths, _) => {
                read_signatures(paths.each_ref().map(Path::new))
                    .map_err(|e| format!("migration signatures: {e}"))?;
            }
            Action::Prepare(_) => {}
        }
        regular(self.readback, HISTORY_LIMIT).map_err(|e| format!("target history: {e}"))?;
        let dir = self.export_dir()?;
        regular(&dir.join("pre-execution-npos.norito"), HISTORY_LIMIT)
            .map_err(|e| format!("local pre-execution NPoS schedule: {e}"))?;
        let evidence = read(self.evidence, 4096)?;
        if <[u8; 32]>::from(Sha256::digest(evidence)) != self.evidence_digest {
            return Err("independent migration inventory pin differs".into());
        }
        Ok(())
    }

    fn local_evidence(&self, roots: [[u8; 32]; 4]) -> Result<TairaMigrationEvidenceV1> {
        let bytes = read(self.evidence, 4096)?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != self.evidence_digest {
            return Err("independent migration inventory pin differs".into());
        }
        let evidence: TairaMigrationEvidenceV1 = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )?;
        if norito::encode_canonical(&evidence)? != bytes {
            return Err("noncanonical migration inventory".into());
        }
        if [
            evidence.external_index,
            evidence.external_receipts,
            evidence.all_index,
            evidence.all_receipts,
        ] != roots
        {
            return Err("migration inventory differs from authenticated receipts".into());
        }
        Ok(evidence)
    }

    fn run(&self, archive: &Path, source: Source) -> Result<()> {
        let last = source.anchor.height();
        self.check_paths(archive, last)?;
        let supplied = self.local_evidence(source.inventory.commitments())?;
        let Local {
            facts,
            evidence: local,
            allowed,
            ..
        } = local_evidence(self.export_dir()?, &source)?;
        if supplied != local {
            return Err(
                "pinned migration evidence differs from the independent local export".into(),
            );
        }
        check_pins(&facts, self.pins)?;
        let first = proof(self.current, last + 1)?;
        let second = proof(self.current, last + 2)?;
        source.consensus.verify_successors(&first, &second)?;
        // These are ordinary, independently certified decisions. The migration
        // statements cannot produce either decision or replace their quorums.
        let mut history = source.before_last.clone();
        let anchor = history.advance_with_source_anchor(&source.tip)?;
        let a1 = history.advance_current(&first)?;
        let a2 = history.advance_current(&second)?;
        a2.verify_immediate_global_successor_of(&a1, anchor.network_id(), TAIRA_CHAIN_ID_V1)?;
        let reported = [facts.first, facts.second];
        let mut carried = Vec::new();
        for (i, decision) in [&a1, &a2].into_iter().enumerate() {
            let made: [u8; 32] = Hash::from(decision.header().hash()).into();
            if (made, decision.result().0) != self.pins[i] {
                return Err("current decision differs from independently selected pins".into());
            }
            let named = check_made(decision.block(), decision.result().0, reported[i], &allowed)?;
            carried.extend(named.lines());
            let outcome = &decision.commitment().schedule;
            if outcome.current.mode != ConsensusMode::Npos
                || outcome
                    .boundary
                    .as_ref()
                    .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
            {
                return Err("migration requires the original NPoS handoff".into());
            }
        }
        if a1.header().prev_block_hash() != Some(anchor.block_hash())
            || a1.commitment().execution.parent_world_state_root.0 != local.published_source
            || a2.commitment().execution.parent_world_state_root.0 != local.published_target
        {
            return Err("successor or published World differs from the migration cut".into());
        }
        // Two seats could hold different valid blocks A+2. The statement names exactly one.
        local.check_successor(a2.header().hash(), a2.result().0)?;
        let plan =
            TairaMigrationPlanV1::prepare(&anchor, a1.header().hash(), a1.result().0, local)?;
        self.check_paths(archive, last)?;
        let certificate = match self.action {
            Action::Prepare(output) => {
                let bytes = plan.signing_bytes()?;
                publish(output, &bytes)?;
                println!("{}", carried.join("\n"));
                println!(
                    "statement_sha256={} signed=false verified_handoff=false installed=false",
                    hex::encode(Sha256::digest(&bytes))
                );
                return Ok(());
            }
            Action::Assemble(paths, _) => plan
                .assemble(read_signatures(paths.each_ref().map(Path::new))?)?
                .to_bytes()?,
            Action::Verify(path) => read(path, 8192)?,
        };
        // A file is published only after the complete native handoff verifier
        // has checked its canonical bytes against the two original decisions.
        let boundary = TairaMigrationCertificateV1::verify_handoff(
            &certificate,
            &source.before_last,
            &source.tip,
            &first,
            &second,
            local,
        )?;
        self.check_paths(archive, last)?;
        let pin = Sha256::digest(norito::encode_canonical(&boundary)?);
        if let Action::Assemble(_, output) = self.action {
            publish(output, &certificate)?;
        }
        println!("{}", carried.join("\n"));
        println!(
            "verified_handoff=true last_archived={last} current_through={} boundary_sha256={} installed=false",
            last + 2,
            hex::encode(pin)
        );
        Ok(())
    }
}

fn signatures(dir: &Path) -> Result<[Signature; 4]> {
    directory(dir)?;
    let paths = [0, 1, 2, 3].map(|slot| dir.join(format!("{slot}.sig")));
    read_signatures(paths.each_ref().map(|path| path.as_path()))
}

pub(super) fn run(args: &[String]) -> Result<()> {
    command(args, &OriginalAddresses::enter())
}

/// Every command reads, compares or prints account IDs of the original network, so none can be
/// called without the form of that network.
fn command(args: &[String], addresses: &OriginalAddresses) -> Result<()> {
    #[cfg(feature = "native-successor")]
    if let [flag, donor, review, pin] = args
        && flag == "native-boundary-review"
    {
        let report = commission::review_boundary(Path::new(donor), review, pin)
            .map_err(|code| format!("boundary_refused={code}"))?;
        println!("{report}");
        return Ok(());
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && commission::accepts_successor(flag, rest.len())
    {
        return commission::run_successor(flag, rest);
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && matches!(flag.as_str(), "native-components" | "native-state")
    {
        return producer::native::run(rest, flag == "native-state");
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && flag == "address-table"
    {
        return producer::native::address_table::run(rest);
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && flag == "offline-money"
    {
        return offline_money::run(rest);
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && flag == "convert-state"
    {
        // Each seat compares this line with the row of this program in the build record, because
        // the validators sign the values that follow.
        let program = iroha_adoption_import::taira_cut::release::own_program()?;
        println!("program_sha256={}", hex::encode(program));
        return convert::run(rest);
    }
    if let [flag, rest @ ..] = args
        && flag == "lane-table"
    {
        return producer::lane_table::run(rest);
    }
    let [root, height, hash, result, table, action, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let last = height.parse::<u64>()?;
    let archive = Path::new(root);
    let load = |retain, readback: Option<&mut readback::Scan>| {
        authenticate(
            archive,
            last,
            digest(hash)?,
            digest(result)?,
            Path::new(table),
            retain,
            readback,
        )
    };
    if action == "readback-history" {
        let [restored, output] = options else {
            return Err(USAGE.into());
        };
        let mut scan = readback::Scan::open(Path::new(restored), last)?;
        let source = load(false, Some(&mut scan))?;
        scan.publish(archive, &source.inventory, Path::new(output))?;
        println!("verified_readback_through={last}");
        return Ok(());
    }
    // Handoff verification consumes an existing certificate. Only the artifact
    // commands below always end in a new output path.
    if matches!(
        action.as_str(),
        "prepare-handoff" | "assemble-handoff" | "verify-handoff"
    ) {
        let pins = Handoff::parse(action, options)?;
        pins.preflight(archive, last)?;
        operation_4(ENGINE)?;
        return pins.run(archive, load(false, None)?);
    }
    let (output, extras) = options.split_last().ok_or(USAGE)?;
    #[cfg(feature = "native-successor")]
    let commissioning = commission::accepts(action, extras.len());
    #[cfg(not(feature = "native-successor"))]
    let commissioning = {
        // Only the commissioning passes the value on.
        let _ = addresses;
        false
    };
    if !commissioning
        && !matches!(
            (action.as_str(), extras.len()),
            ("stage-history" | "stage-consensus", 0)
                | ("produce-records" | "produce-escrow" | "produce-custody", 3)
                | ("statement" | "evidence", 6)
                | ("assemble" | "boundary", 7)
        )
    {
        return Err(USAGE.into());
    }
    if matches!(
        action.as_str(),
        "statement" | "evidence" | "assemble" | "boundary"
    ) {
        operation_4(ENGINE)?;
    }
    if last <= FOUNDATION_HEIGHT {
        return Err("selected height does not follow the original foundation".into());
    }
    let path = Path::new(output);
    if path.try_exists()? {
        return Err("expected a new output".into());
    }
    let produce = matches!(
        action.as_str(),
        "produce-records" | "produce-escrow" | "produce-custody"
    );
    let production = if produce {
        let [local, snapshot, inputs] = extras else {
            return Err(USAGE.into());
        };
        Some(producer::Inputs::new(
            Path::new(local),
            digest(snapshot)?,
            digest(inputs)?,
            action,
            (last, digest(hash)?, digest(result)?),
        )?)
    } else {
        None
    };
    let source = load(produce, None)?;
    let inventory = &source.inventory;
    let consensus = &source.consensus;
    let next = consensus.next()?;
    let obligations = consensus.obligations()?;
    println!(
        "verified_source={} next={} seats={} pulses={} preparations={} live_obligations={} historical_obligations={}",
        source.anchor.height(),
        next.height,
        next.epoch.committee.len(),
        consensus.pulses().len(),
        consensus.preparations().len(),
        obligations.live.len(),
        obligations.historical.len()
    );
    if let Some(inputs) = production {
        return producer::run(source, inputs, path);
    }
    #[cfg(feature = "native-successor")]
    if commissioning {
        return commission::run(&source, archive, action, extras, path, addresses);
    }
    if action == "stage-history" {
        publish(path, &inventory.to_bytes()?)?;
        inventory.verify_readback(&read(path, HISTORY_LIMIT)?)?;
        println!(
            "height={} external={} all={} commitments={:?}",
            last,
            inventory.external_index().len(),
            inventory.receipts().len(),
            inventory.commitments().map(hex::encode)
        );
        return Ok(());
    }
    if action == "stage-consensus" {
        let npos = consensus.projection_bytes()?;
        publish(path, &npos)?;
        println!("consensus_sha256={}", hex::encode(Sha256::digest(&npos)));
        return Ok(());
    }
    let [local, rest @ ..] = extras else {
        return Err(USAGE.into());
    };
    let (made, rest) = rest.split_at_checked(4).ok_or(USAGE)?;
    let [current, inputs @ ..] = rest else {
        return Err(USAGE.into());
    };
    let local = Path::new(local);
    let current = Path::new(current);
    directory(current)?;
    if current.canonicalize()? == archive.canonicalize()? {
        return Err("expected a separate current proof source".into());
    }
    // Every one of these artifacts comes from both certified blocks, not only from the facts.
    let mine = local_evidence(local, &source)?;
    check_pins(&mine.facts, pins(made)?)?;
    let Certified {
        plan,
        boundary,
        carried,
    } = certified(&source, current, &mine)?;
    let bytes = match (action.as_str(), inputs) {
        ("evidence", []) => norito::encode_canonical(&mine.evidence)?,
        ("statement", []) => plan.signing_bytes()?,
        ("assemble", [dir]) => plan.assemble(signatures(Path::new(dir))?)?.to_bytes()?,
        ("boundary", [cert]) => {
            let certificate = read(Path::new(cert), 8192)?;
            TairaMigrationCertificateV1::verify_bytes(&certificate, &plan)?;
            norito::encode_canonical(&boundary)?
        }
        _ => return Err(USAGE.into()),
    };
    directory(archive)?;
    directory(local)?;
    publish(path, &bytes)?;
    println!("{}", carried_lines(&carried).join("\n"));
    println!(
        "height={last} artifact={action} sha256={}",
        hex::encode(Sha256::digest(bytes))
    );
    Ok(())
}

#[cfg(all(test, feature = "native-successor"))]
#[path = "migration/compared_tests.rs"]
mod compared_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::HashOf;
    use std::fs;

    fn args(root: &Path) -> Vec<String> {
        let path = |name| root.join(name).to_str().unwrap().to_owned();
        vec![
            path("current"),
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "04".repeat(32),
            path("local.norito"),
            "05".repeat(32),
            path("target-history.norito"),
            path("certificate.norito"),
        ]
    }

    #[test]
    fn action_shapes_are_disjoint_and_outputs_are_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("archive");
        let a = args(tmp.path());
        let preparer = Handoff::parse("prepare-handoff", &a).unwrap();
        let Action::Prepare(output) = preparer.action else {
            panic!("unexpected action")
        };
        fs::create_dir(&archive).unwrap();
        fs::create_dir(preparer.current).unwrap();
        preparer.check_paths(&archive, 5528).unwrap();
        assert!(!output.exists());
        fs::write(output, [1]).unwrap();
        assert!(preparer.check_paths(&archive, 5528).is_err());
        assert_eq!(fs::read(output).unwrap(), [1]);
        for parent in [&*archive, preparer.current] {
            let nested = parent.join("out");
            assert!(
                Action::Prepare(&nested)
                    .check_output(&archive, preparer.current)
                    .is_err()
            );
        }
        assert!(Handoff::parse("assemble-handoff", &a).is_err());
        assert!(Handoff::parse("sign", &a).is_err());
        let mut complete = a[..8].to_vec();
        complete.extend(["one", "two", "three", "four", "out"].map(String::from));
        let collector = Handoff::parse("assemble-handoff", &complete).unwrap();
        let Action::Assemble(paths, out) = collector.action else {
            panic!("unexpected action")
        };
        assert_eq!(
            paths.each_ref().map(String::as_str),
            ["one", "two", "three", "four"]
        );
        assert_eq!(out, Path::new("out"));
        assert!(Handoff::parse("verify-handoff", &complete).is_err());
        assert!(Handoff::parse("prepare-handoff", &complete).is_err());
        complete.push("extra".into());
        assert!(Handoff::parse("assemble-handoff", &complete).is_err());
        for n in 8..13 {
            assert!(Handoff::parse("assemble-handoff", &complete[..n]).is_err());
        }
    }

    #[test]
    fn only_four_distinct_fixed_width_raw_payloads_reach_native_verification() {
        let tmp = tempfile::tempdir().unwrap();
        let names = ["0.sig", "1.sig", "2.sig", "3.sig"].map(|s| tmp.path().join(s));
        let paths = names.each_ref().map(|s| s.as_path());
        for (i, path) in paths.iter().enumerate() {
            assert!(read_signatures(paths).is_err());
            // Framing only. None of these bytes authorizes a migration.
            fs::write(path, [u8::try_from(i + 1).unwrap(); 96]).unwrap();
        }
        let framed = read_signatures(paths).unwrap();
        assert_eq!(signatures(tmp.path()).unwrap(), framed);
        for (i, sig) in framed.iter().enumerate() {
            assert_eq!(sig.payload(), [u8::try_from(i + 1).unwrap(); 96]);
        }
        for malformed in [
            vec![],
            vec![0; 96],
            vec![4; 96],
            vec![1; 95],
            vec![1; 97],
            vec![b'f'; 192],
        ] {
            fs::write(paths[0], malformed).unwrap();
            assert!(read_signatures(paths).is_err());
            assert!(signatures(tmp.path()).is_err());
        }
    }

    #[test]
    fn verification_treats_an_existing_certificate_as_input_before_scanning_history() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("archive");
        let options = args(tmp.path());
        fs::create_dir(&archive).unwrap();
        fs::create_dir(&options[0]).unwrap();
        let certificate = &options[8];
        fs::write(certificate, [1]).unwrap();
        let mut command = vec![
            archive.to_str().unwrap().to_owned(),
            "5528".into(),
            "01".repeat(32),
            "02".repeat(32),
            "receipts.tsv".into(),
        ];
        command.extend(["stage-history".to_owned(), certificate.clone()]);
        assert_eq!(
            run(&command).unwrap_err().to_string(),
            "expected a new output"
        );
        command.truncate(5);
        command.push("verify-handoff".into());
        command.extend_from_slice(&options);
        assert!(
            run(&command)
                .unwrap_err()
                .to_string()
                .contains("current proof at height 5529")
        );
        assert_eq!(fs::read(certificate).unwrap(), [1]);
    }

    #[test]
    fn new_actions_never_publish_on_missing_decisions_or_bad_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("archive");
        let a = args(tmp.path());
        let mut collect = a[..8].to_vec();
        for index in 1..=4 {
            collect.push(
                tmp.path()
                    .join(format!("sig-{index}"))
                    .to_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        collect.push(a[8].clone());
        let prepare = Handoff::parse("prepare-handoff", &a).unwrap();
        let assemble = Handoff::parse("assemble-handoff", &collect).unwrap();
        fs::create_dir(&archive).unwrap();
        fs::create_dir(prepare.current).unwrap();
        for check in [&prepare, &assemble] {
            assert!(
                check
                    .preflight(&archive, 5528)
                    .unwrap_err()
                    .to_string()
                    .contains("5529")
            );
        }
        for h in [5529, 5530] {
            fs::write(prepare.current.join(format!("{h}.norito")), [1]).unwrap();
        }
        assert!(assemble.preflight(&archive, 5528).is_err());
        assert!(
            prepare
                .preflight(&archive, 5528)
                .unwrap_err()
                .to_string()
                .contains("target history")
        );
        assert!(!Path::new(&a[8]).exists());
    }

    #[test]
    fn refuses_optional_pins_and_wrong_action_shapes() {
        let mut valid = args(Path::new("."));
        assert!(Handoff::parse("verify-handoff", &valid[..8]).is_err());
        let p = Handoff::parse("verify-handoff", &valid).unwrap();
        assert_eq!(p.pins, [([1; 32], [2; 32]), ([3; 32], [4; 32])]);
        valid[6].pop();
        assert!(Handoff::parse("verify-handoff", &valid).is_err());
        let mut base = ["a", "5528", "b", "r", "t", "verify-handoff"].map(String::from);
        assert!(run(&base).is_err());
        base[5] = "stage-history".to_owned();
        assert!(run(&base).is_err());
        base[5] = "sign".to_owned();
        assert!(run(&base).is_err());
    }

    #[test]
    fn requires_separate_complete_sources_and_space_for_two_successors() {
        let tmp = tempfile::tempdir().unwrap();
        let a = args(tmp.path());
        let check = Handoff::parse("verify-handoff", &a).unwrap();
        let archive = tmp.path().join("archive");
        fs::create_dir(&archive).unwrap();
        fs::create_dir(check.current).unwrap();
        check.check_paths(&archive, FOUNDATION_HEIGHT + 1).unwrap();
        assert!(check.check_paths(&archive, FOUNDATION_HEIGHT).is_err());
        assert!(check.check_paths(&archive, u64::MAX - 1).is_err());
        assert!(
            check
                .check_paths(check.current, FOUNDATION_HEIGHT + 1)
                .is_err()
        );
        assert!(
            check
                .check_paths(tmp.path(), FOUNDATION_HEIGHT + 1)
                .is_err()
        );
        fs::write(check.current.join("INCOMPLETE"), []).unwrap();
        assert!(check.check_paths(&archive, FOUNDATION_HEIGHT + 1).is_err());
    }

    /// The lightweight build cannot check the offline money, so it refuses instead of leaving
    /// the check out. The full build gets past this point and misses the archive.
    #[test]
    fn operation_4_needs_the_build_that_checks_the_offline_money() {
        operation_4(true).unwrap();
        let refusal = operation_4(false).unwrap_err().to_string();
        assert!(refusal.contains("native-successor"));
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("archive");
        fs::create_dir(&archive).unwrap();
        let path = |name| tmp.path().join(name).to_str().unwrap().to_owned();
        let command = |action: &str, inputs: &[String]| {
            let mut command = vec![
                path("archive"),
                "5528".into(),
                "01".repeat(32),
                "02".repeat(32),
                path("receipts.tsv"),
                action.to_owned(),
            ];
            command.extend_from_slice(inputs);
            run(&command).unwrap_err().to_string()
        };
        let mut inputs = vec![path("local")];
        inputs.extend((3..7).map(|pin| format!("{pin:02}").repeat(32)));
        inputs.extend([path("current"), path("new")]);
        let mut longer = inputs.clone();
        longer.insert(6, path("more"));
        for (action, inputs) in [
            ("evidence", &inputs),
            ("statement", &inputs),
            ("assemble", &longer),
            ("boundary", &longer),
        ] {
            let said = command(action, inputs);
            assert_eq!(said == refusal, !ENGINE, "{action}: {said}");
            assert_ne!(said, USAGE);
            // Without the folder of the certified blocks no command starts at all.
            let mut short = inputs.clone();
            short.remove(5);
            assert_eq!(command(action, &short), USAGE);
        }
        assert!(!tmp.path().join("new").exists());

        // The same for the three commands that end the operation, with inputs of the right form.
        let mut options = args(tmp.path());
        fs::create_dir(&options[0]).unwrap();
        for height in [5529, 5530] {
            fs::write(Path::new(&options[0]).join(format!("{height}.norito")), [1]).unwrap();
        }
        for name in [
            "local.norito",
            "target-history.norito",
            "pre-execution-npos.norito",
        ] {
            fs::write(tmp.path().join(name), [1]).unwrap();
        }
        options[6] = hex::encode(Sha256::digest([1]));
        let said = command("prepare-handoff", &options);
        assert_eq!(said == refusal, !ENGINE, "{said}");
        assert!(!Path::new(&options[8]).exists());
    }

    /// The lightweight build cannot read a State. It refuses instead of taking the two digests
    /// from anywhere else. The full build looks for the first State.
    #[test]
    fn the_comparison_of_both_states_needs_the_full_build() {
        let tmp = tempfile::tempdir().unwrap();
        let said = compared(tmp.path(), [[1; 32]; 4], &SeatObligations::default(), &[1])
            .unwrap_err()
            .to_string();
        let expected = if ENGINE {
            "a State at A, source.snapshot: "
        } else {
            "the comparison of both States needs a build with native-successor"
        };
        assert!(said.starts_with(expected), "{said}");
    }

    #[test]
    fn handoff_requires_the_complete_local_export() {
        let tmp = tempfile::tempdir().unwrap();
        let a = args(tmp.path());
        let other = tmp.path().join("stage-history.norito");
        for mode in ["prepare-handoff", "verify-handoff"] {
            let mut request = Handoff::parse(mode, &a).unwrap();
            assert_eq!(request.export_dir().unwrap(), tmp.path());
            fs::write(tmp.path().join("INCOMPLETE"), []).unwrap();
            assert!(request.export_dir().is_err());
            fs::remove_file(tmp.path().join("INCOMPLETE")).unwrap();
            request.readback = &other;
            assert!(request.export_dir().is_err());
        }
    }

    #[test]
    fn missing_handoff_inputs_fail_before_history_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("history");
        fs::create_dir(&archive).unwrap();
        let a = args(tmp.path());
        let mut request = Handoff::parse("verify-handoff", &a).unwrap();
        fs::create_dir(request.current).unwrap();
        for height in [5529, 5530] {
            assert!(
                request
                    .preflight(&archive, 5528)
                    .unwrap_err()
                    .to_string()
                    .contains(&height.to_string())
            );
            fs::write(request.current.join(format!("{height}.norito")), [1]).unwrap();
        }
        assert!(
            request
                .preflight(&archive, 5528)
                .unwrap_err()
                .to_string()
                .contains("certificate")
        );
        fs::write(Path::new(&a[8]), [1]).unwrap();
        assert!(
            request
                .preflight(&archive, 5528)
                .unwrap_err()
                .to_string()
                .contains("target history")
        );
        fs::write(request.readback, [1]).unwrap();
        assert!(
            request
                .preflight(&archive, 5528)
                .unwrap_err()
                .to_string()
                .contains("NPoS")
        );
        fs::write(tmp.path().join("pre-execution-npos.norito"), [1]).unwrap();
        fs::write(request.evidence, [1]).unwrap();
        assert!(request.preflight(&archive, 5528).is_err());
        request.evidence_digest = Sha256::digest([1]).into();
        request.preflight(&archive, 5528).unwrap();
        assert!(request.local_evidence([[0; 32]; 4]).is_err());
    }

    #[test]
    fn canonical_local_input_requires_its_own_pin_and_all_four_roots() {
        // Codec and comparison only. This never constructs a migration certificate.
        let tmp = tempfile::tempdir().unwrap();
        let a = args(tmp.path());
        let mut check = Handoff::parse("verify-handoff", &a).unwrap();
        let evidence = TairaMigrationEvidenceV1 {
            source_snapshot: [1; 32],
            published_source: [2; 32],
            monetary_rows: [3; 32],
            external_index: [4; 32],
            external_receipts: [5; 32],
            all_index: [6; 32],
            all_receipts: [7; 32],
            obligations: [8; 32],
            authorization: [9; 32],
            release: [10; 32],
            target_snapshot: [11; 32],
            published_target: [12; 32],
            target_context: [16; 32],
            successor_block: HashOf::from_untyped_unchecked(Hash::prehashed([13; 32])),
            successor_result: [14; 32],
            reservations_count: 87,
            reservations_sha256: [15; 32],
        };
        let mut bytes = norito::encode_canonical(&evidence).unwrap();
        let roots = [[4; 32], [5; 32], [6; 32], [7; 32]];
        assert!(check.local_evidence(roots).is_err());
        fs::write(check.evidence, &bytes).unwrap();
        assert!(check.local_evidence(roots).is_err());
        check.evidence_digest = Sha256::digest(&bytes).into();
        assert_eq!(check.local_evidence(roots).unwrap(), evidence);
        for i in 0..4 {
            let mut changed = roots;
            changed[i][0] ^= 1;
            assert!(check.local_evidence(changed).is_err());
        }
        bytes.push(0);
        fs::write(check.evidence, &bytes).unwrap();
        check.evidence_digest = Sha256::digest(&bytes).into();
        assert!(check.local_evidence(roots).is_err());
        fs::write(check.evidence, [1u8; 4097]).unwrap();
        assert!(check.local_evidence(roots).is_err());
        assert!(!Path::new(&a[8]).exists());
        assert!(!check.readback.exists());
    }

    #[test]
    fn staging_is_exclusive_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test");
        publish(&path, b"original").unwrap();
        assert!(publish(&path, b"changed").is_err());
        assert_eq!(read(&path, 8).unwrap(), b"original");
        assert!(read(&path, 7).is_err());
        assert_eq!(
            file_digest(&path, 8).unwrap(),
            <[u8; 32]>::from(Sha256::digest(b"original"))
        );
        assert!(file_digest(&path, 7).is_err());
        assert!(signatures(root.path()).is_err());
        File::create(root.path().join("INCOMPLETE")).unwrap();
        assert!(directory(root.path()).is_err());
    }

    #[test]
    fn rejects_early_handoff_and_unknown_actions_before_writing() {
        for action in ["stage-history", "boundary", "sign", "assemble", "statement"] {
            let arguments =
                [".", "5527", "block", "result", "table", action, "out"].map(String::from);
            assert!(run(&arguments).is_err());
        }
    }
}
