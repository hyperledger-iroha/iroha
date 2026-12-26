//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
#[cfg(feature = "native-successor")]
#[path = "migration/commission.rs"]
mod commission;
#[path = "migration/producer.rs"]
mod producer;
#[path = "readback.rs"]
mod readback;
// Exercise signed change-set and undo checks in the lightweight verifier tests too.
#[cfg(all(test, not(feature = "native-successor")))]
#[path = "migration/producer/native/runtime.rs"]
mod runtime;
use super::{
    File, Hash, OpenOptions, Path, Read, Result, SumeragiFinalityProof, Write, digest, proof,
};
use iroha_adoption_import::genesis_stakes::{
    BondedPrincipalV1, GenesisSelfStakeV1, reconcile_genesis_stakes, stage_genesis_stakes,
};
use iroha_adoption_import::issued_assets::migration::{IssueMigration, MigratedIssueV1};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_adoption_import::retained_history::producer::{OriginalBuilder, OriginalStore};
use iroha_adoption_import::transition_consensus::TransitionConsensus;
use iroha_crypto::{HashOf, Signature};
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1, TairaSourceAnchorV1,
    migration::{
        FOUNDATION_HEIGHT, TairaMigrationCertificateV1, TairaMigrationEvidenceV1,
        TairaMigrationPlanV1,
    },
};
use iroha_data_model::{
    account::AccountId, parameter::system::ConsensusMode, permission::Permission,
    sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::io::BufReader;

const HISTORY_LIMIT: usize = 64 << 20;

pub(super) fn directory(dir: &Path) -> Result<()> {
    if !dir.symlink_metadata()?.is_dir() || dir.join("INCOMPLETE").try_exists()? {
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
    stage-consensus NEW | stage-stakes PRINCIPALS SHA256 NEW | \
    (produce-records|produce-escrow|produce-custody) LOCAL SNAPSHOT_SHA256 INPUT_SHA256 NEW_DIR | \
    evidence LOCAL NEXT_BLOCK NEXT_RESULT NEW | statement LOCAL NEXT_BLOCK NEXT_RESULT NEW | \
    assemble LOCAL NEXT_BLOCK NEXT_RESULT SIGNATURES NEW | \
    boundary LOCAL NEXT_BLOCK NEXT_RESULT CURRENT CERTIFICATE NEW | \
    ACTION CURRENT_DIR A1_BLOCK A1_RESULT A2_BLOCK A2_RESULT LOCAL_EVIDENCE LOCAL_EVIDENCE_SHA256 TARGET_HISTORY TAIL)\n\
    ACTION and TAIL: prepare-handoff NEW_SIGNING_BYTES | assemble-handoff SIG1 SIG2 SIG3 SIG4 NEW_CERTIFICATE | verify-handoff CERTIFICATE\n\
    With native-successor, commissioning actions also accept the following arguments.\n\
    native-boundary-review SNAPSHOT SOURCE_REVIEW_HEX | \
    commission-source SNAPSHOT_SHA256 NEW_DIR | \
    commission-runtime-request SNAPSHOT_SHA256 LOCAL PACKAGE NEW_DIR | \
    commission-runtime-assemble SNAPSHOT_SHA256 LOCAL PACKAGE SIGNATURES NEW_DIR | \
    commission-author-request SNAPSHOT_SHA256 LOCAL NEW_DIR | \
    commission-author-verify SNAPSHOT_SHA256 LOCAL APPROVALS NEW_DIR | \
    commission-request SNAPSHOT_SHA256 LOCAL PACKAGE NEXT_BLOCK NEXT_RESULT NEW_DIR | \
    commission-approve SNAPSHOT_SHA256 LOCAL PACKAGE NEXT_BLOCK NEXT_RESULT SIGNATURES NEW_DIR";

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
// authorization and release manifests and restores both Worlds in isolation.
// A certificate never supplies or selects these local pins.
fn local_evidence(
    dir: &Path,
    inventory: &RetainedHistory,
    consensus: &TransitionConsensus,
) -> Result<TairaMigrationEvidenceV1> {
    let evidence = reconcile(dir, inventory, consensus)?;
    let authorization = file_digest(&dir.join("authorization.norito"), ISSUE_LIMIT)?;
    let release = file_digest(&dir.join("release.norito"), ISSUE_LIMIT)?;
    directory(dir)?;
    Ok(evidence.bind(authorization, release))
}

// An unsigned reconciliation is never a migration evidence object. Separate
// the reconciled bytes from the two independently approved file digests.
#[cfg_attr(feature = "native-successor", derive(norito::Encode, norito::Decode))]
struct Reconciliation {
    source_snapshot: [u8; 32],
    published_source: [u8; 32],
    monetary_rows: [u8; 32],
    external_index: [u8; 32],
    external_receipts: [u8; 32],
    all_index: [u8; 32],
    all_receipts: [u8; 32],
    obligations: [u8; 32],
    target_snapshot: [u8; 32],
    published_target: [u8; 32],
}

impl Reconciliation {
    fn bind(self, authorization: [u8; 32], release: [u8; 32]) -> TairaMigrationEvidenceV1 {
        TairaMigrationEvidenceV1 {
            source_snapshot: self.source_snapshot,
            published_source: self.published_source,
            monetary_rows: self.monetary_rows,
            external_index: self.external_index,
            external_receipts: self.external_receipts,
            all_index: self.all_index,
            all_receipts: self.all_receipts,
            obligations: self.obligations,
            target_snapshot: self.target_snapshot,
            published_target: self.published_target,
            authorization,
            release,
        }
    }
}

fn reconcile(
    dir: &Path,
    inventory: &RetainedHistory,
    consensus: &TransitionConsensus,
) -> Result<Reconciliation> {
    directory(dir)?;
    // Every path that uses a migration statement must reconstruct the local
    // obligations, including the exact archive-derived NPoS projection.
    if read(&dir.join("pre-execution-npos.norito"), HISTORY_LIMIT)?
        != consensus.projection_bytes()?
    {
        return Err("pre-execution consensus records differ from archive".into());
    }
    inventory.verify_readback(&read(&dir.join("target-history.norito"), HISTORY_LIMIT)?)?;
    let rows = read(&dir.join("source-issue.norito"), ISSUE_LIMIT)?;
    let target = read(&dir.join("target-issue.norito"), ISSUE_LIMIT)?;
    let issue: MigratedIssueV1 =
        norito::decode_canonical_with_limits(&rows, norito::canonical_decode_limits(rows.len()))?;
    let target_issue: MigratedIssueV1 = norito::decode_canonical_with_limits(
        &target,
        norito::canonical_decode_limits(target.len()),
    )?;
    let monetary_rows = IssueMigration::from_projection(&issue)?.compare(&target_issue)?;
    if norito::encode_canonical(&issue)? != rows || target != rows {
        return Err("noncanonical issue inventory".into());
    }
    for (name, expected) in [
        ("movements", issue.controls.movements),
        ("authorities", issue.controls.authorities),
        ("wallet-rows", issue.controls.wallet_rows),
        ("wallet-actions", issue.controls.wallet_actions),
    ] {
        for side in ["source", "target"] {
            if file_digest(&dir.join(format!("{side}-{name}.bin")), HISTORY_LIMIT)? != expected {
                return Err("local retained control data differs".into());
            }
        }
    }
    let [external_index, external_receipts, all_index, all_receipts] = inventory.commitments();
    let root = |name: &str| -> Result<[u8; 32]> {
        read(&dir.join(name), 32)?
            .try_into()
            .map_err(|_| "expected a 32-byte published World root".into())
    };
    let evidence = Reconciliation {
        source_snapshot: file_digest(&dir.join("source.snapshot"), 1 << 30)?,
        target_snapshot: file_digest(&dir.join("target.snapshot"), 1 << 30)?,
        published_source: root("source.world")?,
        published_target: root("target.world")?,
        monetary_rows,
        external_index,
        external_receipts,
        all_index,
        all_receipts,
        obligations: obligations(dir, &issue, consensus)?,
    };
    directory(dir)?;
    Ok(evidence)
}

// Reconstruct the liability start for each independently authenticated genesis
// principal. The target export includes the actual current stake-share lots.
fn obligations(
    dir: &Path,
    issue: &MigratedIssueV1,
    consensus: &TransitionConsensus,
) -> Result<[u8; 32]> {
    let registrations = read(&dir.join("source-principals.norito"), ISSUE_LIMIT)?;
    let source: Vec<GenesisSelfStakeV1> = norito::decode_canonical_with_limits(
        &registrations,
        norito::canonical_decode_limits(registrations.len()),
    )?;
    let stakes = read(&dir.join("target-stakes.norito"), ISSUE_LIMIT)?;
    let target: Vec<BondedPrincipalV1> = norito::decode_canonical_with_limits(
        &stakes,
        norito::canonical_decode_limits(stakes.len()),
    )?;
    reconcile_genesis_stakes(&source, &consensus.obligations()?, &target)?;
    let grants = read(&dir.join("source-grants.norito"), ISSUE_LIMIT)?;
    let permissions: Vec<(AccountId, Permission)> = norito::decode_canonical_with_limits(
        &grants,
        norito::canonical_decode_limits(grants.len()),
    )?;
    if permissions.is_empty()
        || permissions.windows(2).any(|w| w[0] >= w[1])
        || permissions
            .iter()
            .any(|(id, _)| !issue.accounts.iter().any(|a| &a.account == id))
        || read(&dir.join("target-grants.norito"), ISSUE_LIMIT)? != grants
        || norito::encode_canonical(&permissions)? != grants
        || norito::encode_canonical(&source)? != registrations
        || norito::encode_canonical(&target)? != stakes
    {
        return Err("invalid financial obligations or grant read-back".into());
    }
    Ok(Sha256::new()
        .chain_update(b"iroha:taira:monetary-obligations:v1\0")
        .chain_update(issue.controls.digest()?)
        .chain_update(Sha256::digest(&grants))
        .chain_update(Sha256::digest(&registrations))
        .chain_update(Sha256::digest(&stakes))
        .chain_update(Sha256::digest(consensus.projection_bytes()?))
        .finalize()
        .into())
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
    block: [[u8; 32]; 2],
    result: [[u8; 32]; 2],
    evidence: &'a Path,
    evidence_digest: [u8; 32],
    readback: &'a Path,
    action: Action<'a>,
}

impl<'a> Handoff<'a> {
    fn parse(action: &str, args: &'a [String]) -> Result<Self> {
        let [
            current,
            first,
            first_result,
            next,
            next_result,
            evidence,
            pin,
            readback,
            tail @ ..,
        ] = args
        else {
            return Err(USAGE.into());
        };
        Ok(Self {
            current: Path::new(current),
            block: [digest(first)?, digest(next)?],
            result: [digest(first_result)?, digest(next_result)?],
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
        let local = local_evidence(self.export_dir()?, &source.inventory, &source.consensus)?;
        if supplied != local {
            return Err(
                "pinned migration evidence differs from the independent local export".into(),
            );
        }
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
        for (i, decision) in [&a1, &a2].into_iter().enumerate() {
            if <[u8; 32]>::from(Hash::from(decision.header().hash())) != self.block[i]
                || decision.result().0 != self.result[i]
            {
                return Err("current decision differs from independently selected pins".into());
            }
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
        let plan =
            TairaMigrationPlanV1::prepare(&anchor, a1.header().hash(), a1.result().0, local)?;
        self.check_paths(archive, last)?;
        let certificate = match self.action {
            Action::Prepare(output) => {
                let bytes = plan.signing_bytes()?;
                publish(output, &bytes)?;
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
    #[cfg(feature = "native-successor")]
    if let [flag, donor, review] = args
        && flag == "native-boundary-review"
    {
        let report = commission::review_boundary(Path::new(donor), review)
            .map_err(|code| format!("boundary_refused={code}"))?;
        println!("{report}");
        return Ok(());
    }
    #[cfg(feature = "native-successor")]
    if let [flag, rest @ ..] = args
        && matches!(flag.as_str(), "native-components" | "native-state")
    {
        return producer::native::run(rest, flag == "native-state");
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
        return pins.run(archive, load(false, None)?);
    }
    let (output, extras) = options.split_last().ok_or(USAGE)?;
    #[cfg(feature = "native-successor")]
    let commissioning = commission::accepts(action, extras.len());
    #[cfg(not(feature = "native-successor"))]
    let commissioning = false;
    if !commissioning
        && !matches!(
            (action.as_str(), extras.len()),
            ("stage-history" | "stage-consensus", 0)
                | ("produce-records" | "produce-escrow" | "produce-custody", 3)
                | ("stage-stakes", 2)
                | ("statement" | "evidence", 3)
                | ("assemble", 4)
                | ("boundary", 5)
        )
    {
        return Err(USAGE.into());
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
        return commission::run(&source, action, extras, path);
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
    if action == "stage-stakes" {
        let [registrations, pin] = extras else {
            return Err(USAGE.into());
        };
        let raw = read(Path::new(registrations), ISSUE_LIMIT)?;
        if <[u8; 32]>::from(Sha256::digest(&raw)) != digest(pin)? {
            return Err(
                "genesis principal export differs from the independently authenticated pin".into(),
            );
        }
        let registered: Vec<GenesisSelfStakeV1> =
            norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))?;
        if norito::encode_canonical(&registered)? != raw {
            return Err("noncanonical registration export".into());
        }
        let image = stage_genesis_stakes(&registered, &obligations)?;
        let staged = norito::encode_canonical(&image)?;
        publish(path, &staged)?;
        let check = read(path, ISSUE_LIMIT)?;
        let decoded: Vec<BondedPrincipalV1> = norito::decode_canonical_with_limits(
            &check,
            norito::canonical_decode_limits(check.len()),
        )?;
        reconcile_genesis_stakes(&registered, &obligations, &decoded)?;
        println!(
            "stakes={} sha256={}",
            image.len(),
            hex::encode(Sha256::digest(&check))
        );
        return Ok(());
    }
    if action == "stage-consensus" {
        let npos = consensus.projection_bytes()?;
        publish(path, &npos)?;
        println!("consensus_sha256={}", hex::encode(Sha256::digest(&npos)));
        return Ok(());
    }
    let [local, block, execution, inputs @ ..] = extras else {
        return Err(USAGE.into());
    };
    let local = Path::new(local);
    let evidence = local_evidence(local, inventory, consensus)?;
    let hash = Hash::from_marked_bytes(digest(block)?).ok_or("invalid block hash marker")?;
    let current = HashOf::from_untyped_unchecked(hash);
    let result = digest(execution)?;
    let plan = TairaMigrationPlanV1::prepare(&source.anchor, current, result, evidence)?;
    let bytes = match (action.as_str(), inputs) {
        ("evidence", []) => norito::encode_canonical(&evidence)?,
        ("statement", []) => plan.signing_bytes()?,
        ("assemble", [dir]) => plan.assemble(signatures(Path::new(dir))?)?.to_bytes()?,
        ("boundary", [dir, cert]) => {
            let here = Path::new(dir);
            directory(here)?;
            if here.canonicalize()? == archive.canonicalize()? {
                return Err("expected a separate current proof source".into());
            }
            let certificate = read(Path::new(cert), 8192)?;
            TairaMigrationCertificateV1::verify_bytes(&certificate, &plan)?;
            let first = proof(here, last + 1)?;
            let second = proof(here, last + 2)?;
            consensus.verify_successors(&first, &second)?;
            let boundary = TairaMigrationCertificateV1::verify_handoff(
                &certificate,
                &source.before_last,
                &source.tip,
                &first,
                &second,
                evidence,
            )?;
            directory(here)?;
            norito::encode_canonical(&boundary)?
        }
        _ => return Err(USAGE.into()),
    };
    directory(archive)?;
    directory(local)?;
    publish(path, &bytes)?;
    println!(
        "height={last} artifact={action} sha256={}",
        hex::encode(Sha256::digest(bytes))
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(p.block, [[1; 32], [3; 32]]);
        assert_eq!(p.result, [[2; 32], [4; 32]]);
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
