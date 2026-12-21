//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
#[cfg(feature = "native-successor")]
#[path = "migration/commission.rs"]
mod commission;
#[path = "migration/producer.rs"]
mod producer;
use super::{File, Hash, OpenOptions, Path, Read, Result, Write, digest, proof};
use iroha_adoption_import::genesis_stakes::{
    BondedPrincipalV1, GenesisSelfStakeV1, reconcile_genesis_stakes, stage_genesis_stakes,
};
use iroha_adoption_import::issued_assets::migration::{IssueMigration, MigratedIssueV1};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_adoption_import::retained_history::producer::{OriginalBuilder, OriginalStore};
use iroha_adoption_import::transition_consensus::TransitionConsensus;
use iroha_crypto::{HashOf, Signature};
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1, TairaSourceAnchorV1, migration::FOUNDATION_HEIGHT,
};
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof,
    taira_history::migration::{
        TairaMigrationCertificateV1, TairaMigrationEvidenceV1, TairaMigrationPlanV1,
    },
};
use iroha_data_model::{account::AccountId, permission::Permission};
use sha2::{Digest, Sha256};
use std::io::BufReader;

const HISTORY_LIMIT: usize = 64 << 20;

fn directory(dir: &Path) -> Result<()> {
    if !dir.symlink_metadata()?.is_dir() || dir.join("INCOMPLETE").try_exists()? {
        return Err("expected complete proof directory".into());
    }
    Ok(())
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
    if let Some(store) = &mut originals {
        store.push(&inventory, &genesis)?;
    }
    for height in 2..last {
        let p = proof(root, height)?;
        audit
            .advance(&p)
            .map_err(|e| format!("height {height}: {e}"))?;
        if let Some(store) = &mut originals {
            store.push(&inventory, &p)?;
        }
    }
    let before_last = audit.history().clone();
    audit.advance(&tip)?;
    if let Some(store) = &mut originals {
        store.push(&inventory, &tip)?;
    }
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
const USAGE: &str = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv (stage-history NEW | stage-consensus NEW | stage-stakes PRINCIPALS SHA256 NEW | (produce-records|produce-escrow|produce-custody) LOCAL SNAPSHOT_SHA256 INPUT_SHA256 NEW_DIR | commission-source SNAPSHOT_SHA256 NEW_DIR | commission-request SNAPSHOT_SHA256 LOCAL PACKAGE NEXT_BLOCK NEXT_RESULT NEW_DIR | commission-approve SNAPSHOT_SHA256 LOCAL PACKAGE NEXT_BLOCK NEXT_RESULT SIGNATURES NEW_DIR | evidence LOCAL NEXT_BLOCK NEXT_RESULT NEW | statement LOCAL NEXT_BLOCK NEXT_RESULT NEW | assemble LOCAL NEXT_BLOCK NEXT_RESULT SIGNATURES NEW | boundary LOCAL NEXT_BLOCK NEXT_RESULT CURRENT CERTIFICATE NEW)";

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

fn signatures(dir: &Path) -> Result<[Signature; 4]> {
    directory(dir)?;
    let mut signatures = Vec::new();
    for slot in 0..4 {
        signatures.push(Signature::from_bytes(&read(
            &dir.join(format!("{slot}.sig")),
            256,
        )?));
    }
    signatures
        .try_into()
        .map_err(|_| "missing signatures".into())
}

pub(super) fn run(args: &[String]) -> Result<()> {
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
    let archive = Path::new(root);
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
    let source = authenticate(
        archive,
        last,
        digest(hash)?,
        digest(result)?,
        Path::new(table),
        produce,
    )?;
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
    let npos = consensus.projection_bytes()?;
    if action == "stage-consensus" {
        publish(path, &npos)?;
        println!("consensus_sha256={}", hex::encode(Sha256::digest(&npos)));
        return Ok(());
    }
    let [local, block, execution, inputs @ ..] = extras else {
        return Err(USAGE.into());
    };
    let local = Path::new(local);
    if read(&local.join("pre-execution-npos.norito"), HISTORY_LIMIT)? != npos {
        return Err("pre-execution consensus records differ from archive".into());
    }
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
