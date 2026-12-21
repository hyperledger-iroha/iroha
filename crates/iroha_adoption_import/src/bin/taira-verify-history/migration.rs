//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
use super::{
    File, Hash, OpenOptions, Path, Read, Result, SumeragiFinalityProof, Write, digest, proof,
};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_crypto::Signature;
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1, TairaSourceAnchorV1,
    migration::{
        FOUNDATION_HEIGHT, TairaMigrationCertificateV1, TairaMigrationEvidenceV1,
        TairaMigrationPlanV1,
    },
};
use iroha_data_model::{
    parameter::system::ConsensusMode, sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};
use sha2::{Digest as _, Sha256};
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
    let mut audit = inventory.audit(&proof(root, 1)?)?;
    for height in 2..last {
        let p = proof(root, height)?;
        audit
            .advance(&p)
            .map_err(|e| format!("height {height}: {e}"))?;
    }
    let before_last = audit.history().clone();
    audit.advance(&tip)?;
    let anchor = audit.finish()?;
    if anchor.height() != last || anchor.result() != result {
        return Err("source execution result differs".into());
    }
    directory(root)?;
    Ok(Source {
        tip,
        before_last,
        anchor,
        inventory,
    })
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
        let local = self.local_evidence(source.inventory.commitments())?;
        source
            .inventory
            .verify_readback(&read(self.readback, HISTORY_LIMIT)?)?;
        let first = proof(self.current, last + 1)?;
        let second = proof(self.current, last + 2)?;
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
            let schedule = &decision.commitment().schedule;
            if schedule.current.mode != ConsensusMode::Npos
                || schedule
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

const USAGE: &str = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv (stage-history NEW_FILE | ACTION CURRENT_DIR A1_BLOCK A1_RESULT A2_BLOCK A2_RESULT LOCAL_EVIDENCE LOCAL_EVIDENCE_SHA256 TARGET_HISTORY TAIL)\nACTION and TAIL: prepare-handoff NEW_SIGNING_BYTES | assemble-handoff SIG1 SIG2 SIG3 SIG4 NEW_CERTIFICATE | verify-handoff CERTIFICATE";

pub(super) fn run(args: &[String]) -> Result<()> {
    let [root, height, hash, result, table, action, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let root = Path::new(root);
    let last = height.parse()?;
    let load = || authenticate(root, last, digest(hash)?, digest(result)?, Path::new(table));
    match (action.as_str(), options) {
        ("stage-history", [output]) => {
            let source = load()?;
            let inventory = &source.inventory;
            let path = Path::new(output);
            publish(path, &inventory.to_bytes()?)?;
            inventory.verify_readback(&read(path, HISTORY_LIMIT)?)?;
            println!(
                "height={} external={} all={} commitments={:?}",
                last,
                inventory.external_index().len(),
                inventory.receipts().len(),
                inventory.commitments().map(hex::encode)
            );
            Ok(())
        }
        (action @ ("prepare-handoff" | "assemble-handoff" | "verify-handoff"), args) => {
            let pins = Handoff::parse(action, args)?;
            pins.preflight(root, last)?;
            pins.run(root, load()?)
        }
        _ => Err(USAGE.into()),
    }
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
        let names = ["one", "two", "three", "four"].map(|s| tmp.path().join(s));
        let paths = names.each_ref().map(|s| s.as_path());
        for (i, path) in paths.iter().enumerate() {
            assert!(read_signatures(paths).is_err());
            // Framing only. None of these bytes authorizes a migration.
            fs::write(path, [u8::try_from(i + 1).unwrap(); 96]).unwrap();
        }
        let framed = read_signatures(paths).unwrap();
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
        }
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
}
