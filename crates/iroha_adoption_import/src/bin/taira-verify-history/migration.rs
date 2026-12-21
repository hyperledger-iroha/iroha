//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
use super::{
    File, Hash, OpenOptions, Path, Read, Result, SumeragiFinalityProof, Write, digest, proof,
};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1, TairaSourceAnchorV1,
    migration::{FOUNDATION_HEIGHT, TairaMigrationCertificateV1, TairaMigrationEvidenceV1},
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

// A collector's certificate must never be the source of the local plan.
// Every independent digest is required, including the separate BLS decisions.
struct Handoff<'a> {
    current: &'a Path,
    block: [[u8; 32]; 2],
    result: [[u8; 32]; 2],
    evidence: &'a Path,
    evidence_digest: [u8; 32],
    readback: &'a Path,
    certificate: &'a Path,
}

impl<'a> Handoff<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        let [
            current,
            first,
            first_result,
            next,
            next_result,
            evidence,
            pin,
            readback,
            certificate,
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
            certificate: Path::new(certificate),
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
        Ok(())
    }

    // Report unavailable inputs before spending minutes authenticating the whole
    // predecessor chain. The full verification reads and checks them again.
    fn preflight(&self, archive: &Path, last: u64) -> Result<()> {
        self.check_paths(archive, last)?;
        for height in [last + 1, last + 2] {
            regular(&self.current.join(format!("{height}.norito")), super::LIMIT)
                .map_err(|e| format!("current proof at height {height}: {e}"))?;
        }
        regular(self.certificate, 8192).map_err(|e| format!("migration certificate: {e}"))?;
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

    // Read only. No output pin, install, signing or fallback to archive-mode validation.
    fn verify(&self, archive: &Path, source: Source) -> Result<()> {
        let last = source.anchor.height();
        self.check_paths(archive, last)?;
        let local = self.local_evidence(source.inventory.commitments())?;
        source
            .inventory
            .verify_readback(&read(self.readback, HISTORY_LIMIT)?)?;
        let certificate = read(self.certificate, 8192)?;
        let first = proof(self.current, last + 1)?;
        let second = proof(self.current, last + 2)?;
        // The certificate binds the first current block. Independently pin both
        // complete decisions and both results from the reviewed cutover.
        let mut history = source.before_last.clone();
        history.advance_with_source_anchor(&source.tip)?;
        for (i, item) in [&first, &second].into_iter().enumerate() {
            let decision = history.advance_current(item)?;
            if <[u8; 32]>::from(Hash::from(decision.header().hash())) != self.block[i]
                || decision.result().0 != self.result[i]
            {
                return Err("current decision differs from independently selected pins".into());
            }
        }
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
        println!(
            "verified_handoff=true last_archived={last} current_through={} boundary_sha256={} installed=false",
            last + 2,
            hex::encode(pin)
        );
        Ok(())
    }
}

const USAGE: &str = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv (stage-history NEW_FILE | verify-handoff CURRENT_DIR A1_BLOCK A1_RESULT A2_BLOCK A2_RESULT LOCAL_EVIDENCE LOCAL_EVIDENCE_SHA256 TARGET_HISTORY CERTIFICATE)";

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
        ("verify-handoff", args) => {
            let pins = Handoff::parse(args)?;
            pins.preflight(root, last)?;
            pins.verify(root, load()?)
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
    fn refuses_optional_pins_and_wrong_action_shapes() {
        let mut valid = args(Path::new("."));
        assert!(Handoff::parse(&valid[..8]).is_err());
        let p = Handoff::parse(&valid).unwrap();
        assert_eq!(p.block, [[1; 32], [3; 32]]);
        assert_eq!(p.result, [[2; 32], [4; 32]]);
        valid[6].pop();
        assert!(Handoff::parse(&valid).is_err());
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
        let check = Handoff::parse(&a).unwrap();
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
        let mut request = Handoff::parse(&a).unwrap();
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
        fs::write(request.certificate, [1]).unwrap();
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
        let mut check = Handoff::parse(&a).unwrap();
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
        assert!(!check.certificate.exists());
        assert!(!check.readback.exists());
    }
}
