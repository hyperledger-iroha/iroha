//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
use super::{File, Hash, OpenOptions, Path, Read, Result, Write, digest, proof};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_crypto::{Algorithm, Signature};
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1,
    migration::{
        FOUNDATION_HEIGHT, TairaMigrationCertificateV1, TairaMigrationEvidenceV1,
        TairaMigrationPlanV1,
    },
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest as _, Sha256};
use std::io::BufReader;

#[path = "readback.rs"]
mod readback;

const HISTORY_LIMIT: usize = 64 << 20;

pub(super) fn directory(dir: &Path) -> Result<()> {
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
    before_last: TairaHistoryV1,
    tip: super::SumeragiFinalityProof,
    inventory: RetainedHistory,
}

fn authenticate(
    root: &Path,
    last: u64,
    block: [u8; 32],
    result: [u8; 32],
    table: &Path,
    inspect: &mut dyn FnMut(&super::SumeragiFinalityProof) -> Result<()>,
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
    // Inspect the same objects accepted by the contiguous audit. Reopening
    // files by name afterwards would lose their binding to this verification.
    let genesis = proof(root, 1)?;
    let mut audit = inventory.audit(&genesis)?;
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
    let anchor = audit.finish()?;
    if anchor.height() != last || anchor.result() != result {
        return Err("source execution result differs".into());
    }
    inspect(&tip)?;
    directory(root)?;
    Ok(Source {
        before_last,
        tip,
        inventory,
    })
}

fn check_complete(inputs: &PrivateDirectory) -> Result<()> {
    if inputs.read_optional("INCOMPLETE", 1)?.is_some() {
        return Err("incomplete handoff inputs".into());
    }
    inputs.revalidate()?;
    Ok(())
}

// The target export must come from a new scan of the restored store. This
// comparison checks equality, not the operator's custody of that separate scan.
fn local_evidence(
    inventory: &RetainedHistory,
    inputs: &PrivateDirectory,
) -> Result<TairaMigrationEvidenceV1> {
    check_complete(inputs)?;
    inventory.verify_readback(&inputs.read("history-readback.norito", HISTORY_LIMIT)?)?;
    let bytes = inputs.read("migration-evidence.norito", 8192)?;
    let evidence: TairaMigrationEvidenceV1 =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    if norito::encode_canonical(&evidence)? != bytes.as_slice()
        || [
            evidence.external_index,
            evidence.external_receipts,
            evidence.all_index,
            evidence.all_receipts,
        ] != inventory.commitments()
    {
        return Err("local migration evidence differs from retained history".into());
    }
    Ok(evidence)
}

fn verify_handoff(source: &Source, current: &Path, inputs: &PrivateDirectory) -> Result<()> {
    let last = source.inventory.through();
    // authenticate bounded A+2 and retained this exact last proof from the archive walk.
    let evidence = local_evidence(&source.inventory, inputs)?;
    let certificate = inputs.read("migration-certificate.norito", 8192)?;
    let boundary = TairaMigrationCertificateV1::verify_handoff(
        &certificate,
        &source.before_last,
        &source.tip,
        &proof(current, last + 1)?,
        &proof(current, last + 2)?,
        evidence,
    )?;
    if norito::encode_canonical(&boundary)?
        != inputs.read("taira-encoding.norito", 8192)?.as_slice()
    {
        return Err("certified handoff differs from the independently pinned boundary".into());
    }
    directory(current)?;
    check_complete(inputs)
}

// Digest arguments come from independent, local review. Neither the plan nor the
// signature collector can choose the source, the restored tables or the boundary.
struct Export<'a> {
    evidence: [u8; 32],
    encoding: [u8; 32],
    signatures: Option<&'a Path>,
    output: &'a Path,
}

impl<'a> Export<'a> {
    fn new(
        evidence: &str,
        encoding: &str,
        signatures: Option<&'a str>,
        output: &'a str,
    ) -> Result<Self> {
        let pin = |text: &str| -> Result<[u8; 32]> {
            let value = digest(text)?;
            if value == [0; 32] || hex::encode(value) != text {
                return Err("expected a nonzero lowercase SHA-256 pin".into());
            }
            Ok(value)
        };
        if evidence == encoding {
            return Err("expected distinct evidence and encoding pins".into());
        }
        Ok(Self {
            evidence: pin(evidence)?,
            encoding: pin(encoding)?,
            signatures: signatures.map(Path::new),
            output: Path::new(output),
        })
    }

    fn check_pins(&self, evidence: &[u8], encoding: &[u8]) -> Result<()> {
        let hash = |bytes: &[u8]| <[u8; 32]>::from(Sha256::digest(bytes));
        if hash(evidence) != self.evidence || hash(encoding) != self.encoding {
            return Err("handoff inputs differ from independent SHA-256 pins".into());
        }
        Ok(())
    }
}

// Detached files are canonical Signature frames in finalizing committee order.
// Decoding grants no authority. The reconstructed plan verifies each seat.
fn detached(dir: &PrivateDirectory) -> Result<[Signature; 4]> {
    let read_seat = |seat: u8| -> Result<Signature> {
        let bytes = dir.read(format!("signature-{seat}.norito"), 256)?;
        let sig: Signature = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )?;
        if sig.payload().len() != Algorithm::BlsNormal.signature_payload_len()
            || norito::encode_canonical(&sig)? != bytes.as_slice()
        {
            return Err("expected one canonical detached BLS signature".into());
        }
        Ok(sig)
    };
    let slots = [read_seat(1)?, read_seat(2)?, read_seat(3)?, read_seat(4)?];
    if dir.entries(4)?.len() != 4 {
        return Err("expected exactly four detached signature files".into());
    }
    Ok(slots)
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

fn publish_handoff(output: &Path, sources: &[&Path], files: &[(&str, &[u8])]) -> Result<()> {
    let (parent, name) = destination(output, sources)?;
    // No incomplete plan/message pair is ever visible under the requested name.
    let published = parent.publish_private_child(name, files)?;
    if published.entries(files.len())?.len() != files.len() {
        return Err("unexpected handoff output inventory".into());
    }
    for &(name, bytes) in files {
        if published.read(name, bytes.len())?.as_slice() != bytes {
            return Err("handoff output differs on read-back".into());
        }
    }
    published.revalidate()?;
    Ok(())
}

fn export_handoff(
    root: &Path,
    source: &Source,
    current: &Path,
    inputs: &PrivateDirectory,
    export: Export<'_>,
) -> Result<()> {
    let last = source.inventory.through();
    let evidence = local_evidence(&source.inventory, inputs)?;
    let encoding = inputs.read("taira-encoding.norito", 8192)?;
    export.check_pins(&norito::encode_canonical(&evidence)?, &encoding)?;
    let first = proof(current, last + 1)?;
    let second = proof(current, last + 2)?;
    let (plan, boundary) = TairaMigrationPlanV1::prepare_handoff(
        &source.before_last,
        &source.tip,
        &first,
        &second,
        evidence,
    )?;
    if norito::encode_canonical(&boundary)? != encoding.as_slice() {
        return Err("certified decisions differ from the pinned encoding boundary".into());
    }

    let publish = |files: &[(&str, &[u8])]| -> Result<()> {
        directory(root)?;
        directory(current)?;
        check_complete(inputs)?;
        let mut sources = vec![root, current, inputs.path()];
        if let Some(signatures) = export.signatures {
            sources.push(signatures);
        }
        publish_handoff(export.output, &sources, files)
    };
    if let Some(path) = export.signatures {
        let signatures = PrivateDirectory::open(path)?;
        let cert = plan.assemble(detached(&signatures)?)?.to_bytes()?;
        let checked = TairaMigrationCertificateV1::verify_handoff(
            &cert,
            &source.before_last,
            &source.tip,
            &first,
            &second,
            evidence,
        )?;
        if checked != boundary {
            return Err("assembled certificate differs from the pinned boundary".into());
        }
        signatures.revalidate()?;
        publish(&[("migration-certificate.norito", &cert)])?;
        println!("assembled_migration_certificate_through={}", last + 2);
    } else {
        publish(&[
            ("plan.norito", &norito::encode_canonical(&plan)?),
            ("signing.bin", &plan.signing_bytes()?),
        ])?;
        println!("exported_unsigned_plan_through={}", last + 2);
    }
    Ok(())
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let usage = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv (stage-history NEW_FILE | readback-history RESTORED_DIR NEW_FILE | verify-handoff CURRENT_DIR INPUTS_DIR | export-plan CURRENT_DIR INPUTS_DIR EVIDENCE_SHA256 ENCODING_SHA256 NEW_PLAN_DIR | assemble-certificate CURRENT_DIR INPUTS_DIR EVIDENCE_SHA256 ENCODING_SHA256 SIGNATURES_DIR NEW_CERT_DIR)";
    let [root, height, hash, result, table, action, paths @ ..] = args else {
        return Err(usage.into());
    };
    let root = Path::new(root);
    let last = height.parse()?;
    let load = |inspect: &mut dyn FnMut(&super::SumeragiFinalityProof) -> Result<()>| {
        authenticate(
            root,
            last,
            digest(hash)?,
            digest(result)?,
            Path::new(table),
            inspect,
        )
    };
    let source = match (action.as_str(), paths) {
        ("stage-history", [output]) => {
            let source = load(&mut |_| Ok(()))?;
            let path = Path::new(output);
            publish(path, &source.inventory.to_bytes()?)?;
            source
                .inventory
                .verify_readback(&read(path, HISTORY_LIMIT)?)?;
            source
        }
        ("readback-history", [restored, output]) => {
            let mut restored = readback::Scan::open(Path::new(restored), last)?;
            let source = load(&mut |p| restored.collect(p))?;
            restored.publish(root, &source.inventory, Path::new(output))?;
            source
        }
        (_, [current, inputs, extra @ ..]) => {
            let export = match (action.as_str(), extra) {
                ("verify-handoff", []) => None,
                ("export-plan", [evidence, encoding, output]) => {
                    Some(Export::new(evidence, encoding, None, output)?)
                }
                ("assemble-certificate", [evidence, encoding, signatures, output]) => {
                    Some(Export::new(evidence, encoding, Some(signatures), output)?)
                }
                _ => return Err(usage.into()),
            };
            let current = Path::new(current);
            directory(current)?;
            if last <= FOUNDATION_HEIGHT || current.canonicalize()? == root.canonicalize()? {
                return Err("expected a cut after the original foundation and a separate current proof directory".into());
            }
            let inputs = PrivateDirectory::open(inputs)?;
            let source = load(&mut |_| Ok(()))?;
            if let Some(export) = export {
                export_handoff(root, &source, current, &inputs, export)?;
            } else {
                verify_handoff(&source, current, &inputs)?;
                directory(root)?;
                println!("verified_handoff_through={}", last + 2);
            }
            source
        }
        _ => return Err(usage.into()),
    };
    let inventory = &source.inventory;
    println!(
        "height={} external={} all={} commitments={:?}",
        last,
        inventory.external_index().len(),
        inventory.receipts().len(),
        inventory.commitments().map(hex::encode)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;
    use iroha_fs::PublishMode;

    fn inventory(through: u64) -> RetainedHistory {
        let rows = format!(
            "entrypoint_hex\theight\tposition\tanonymous\trejected\tinput_sha256\toutput_sha256\n\
             {}\t1\t0\t0\t0\t{}\t{}\n{}\t2\t0\t1\t0\t{}\t{}\n",
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "05".repeat(32),
            "06".repeat(32),
            "07".repeat(32),
        );
        RetainedHistory::read(rows.as_bytes(), through).unwrap()
    }

    fn evidence(history: &RetainedHistory) -> TairaMigrationEvidenceV1 {
        let [external_index, external_receipts, all_index, all_receipts] = history.commitments();
        TairaMigrationEvidenceV1 {
            external_index,
            external_receipts,
            all_index,
            all_receipts,
            source_snapshot: [1; 32],
            published_source: [2; 32],
            monetary_rows: [3; 32],
            obligations: [4; 32],
            authorization: [5; 32],
            release: [6; 32],
            target_snapshot: [7; 32],
            published_target: [8; 32],
        }
    }

    #[test]
    fn readback_checks_both_tables_cut_and_all_four_commitments() {
        let tmp = tempfile::tempdir().unwrap();
        let history = inventory(3);
        let original = evidence(&history);
        for case in 0..=7 {
            let inputs =
                PrivateDirectory::open_or_create(tmp.path().join(case.to_string())).unwrap();
            let mut changed = original;
            match case {
                1 => changed.external_index[0] ^= 1,
                2 => changed.external_receipts[0] ^= 1,
                3 => changed.all_index[0] ^= 1,
                4 => changed.all_receipts[0] ^= 1,
                _ => {}
            }
            let mut wire = norito::encode_canonical(&changed).unwrap();
            if case == 5 {
                wire.push(0);
            }
            let target = inventory(if case == 6 { 4 } else { 3 });
            inputs
                .write_atomic("migration-evidence.norito", &wire, PublishMode::CreateNew)
                .unwrap();
            inputs
                .write_atomic(
                    "history-readback.norito",
                    &target.to_bytes().unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
            if case == 7 {
                inputs
                    .write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
                    .unwrap();
            }
            let checked = local_evidence(&history, &inputs);
            if case == 0 {
                assert_eq!(checked.unwrap(), original);
            } else {
                assert!(checked.is_err(), "accepted case {case}");
            }
        }
    }

    #[test]
    fn archive_only_inputs_never_verify_or_publish_a_handoff() {
        let tmp = tempfile::tempdir().unwrap();
        let inputs = PrivateDirectory::open_or_create(tmp.path().join("inputs")).unwrap();
        let archive =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sumeragi/taira-adoption");
        let origin = TairaOriginV1::authenticate(&proof(&archive, 1).unwrap()).unwrap();
        let source = Source {
            before_last: origin.into_history(),
            tip: proof(&archive, 2).unwrap(),
            inventory: inventory(2),
        };
        for (name, bytes) in [
            (
                "migration-evidence.norito",
                norito::encode_canonical(&evidence(&source.inventory)).unwrap(),
            ),
            (
                "history-readback.norito",
                source.inventory.to_bytes().unwrap(),
            ),
            ("migration-certificate.norito", vec![1, 2, 3]),
        ] {
            inputs
                .write_atomic(name, &bytes, PublishMode::CreateNew)
                .unwrap();
        }
        assert!(verify_handoff(&source, &archive, &inputs).is_err());
        let args = [
            archive.display().to_string(),
            "2".into(),
            "00".repeat(32),
            "00".repeat(32),
            "receipts.tsv".into(),
            "verify-handoff".into(),
            tmp.path().display().to_string(),
            inputs.path().display().to_string(),
        ];
        assert!(run(&args).unwrap_err().to_string().contains("foundation"));
        let mut later = args.clone();
        later[1] = (FOUNDATION_HEIGHT + 1).to_string();
        later[6] = later[0].clone();
        assert!(run(&later).unwrap_err().to_string().contains("separate"));
        assert!(run(&args[..7]).is_err());
        assert!(!inputs.path().join("taira-encoding.norito").exists());
    }

    #[test]
    fn export_requires_distinct_canonical_artifact_pins() {
        let original = b"independently checked evidence";
        let boundary = b"independently checked boundary";
        let first = hex::encode(Sha256::digest(original));
        let second = hex::encode(Sha256::digest(boundary));
        let export = Export::new(&first, &second, None, "new-plan").unwrap();
        export.check_pins(original, boundary).unwrap();
        assert!(export.check_pins(boundary, original).is_err());
        assert!(export.check_pins(b"changed", boundary).is_err());
        assert!(export.check_pins(original, b"changed").is_err());
        for invalid in [
            &first[..63],
            &first.to_uppercase(),
            &"00".repeat(32),
            &second,
        ] {
            assert!(Export::new(invalid, &second, None, "new-plan").is_err());
        }
    }

    #[test]
    fn detached_frames_require_all_four_positions_and_exact_framing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = PrivateDirectory::open_or_create(tmp.path().join("slots")).unwrap();
        let width = Algorithm::BlsNormal.signature_payload_len();
        // Test framing only. The data-model tests exercise verification in seat order.
        let frame = |value, length| {
            norito::encode_canonical(&Signature::try_from_bytes(&vec![value; length]).unwrap())
                .unwrap()
        };
        for seat in 1..=4u8 {
            assert!(detached(&dir).is_err());
            dir.write_atomic(
                format!("signature-{seat}.norito"),
                &frame(seat, width),
                PublishMode::CreateNew,
            )
            .unwrap();
        }
        let signatures = detached(&dir).unwrap();
        assert_eq!(signatures.map(|sig| sig.payload()[0]), [1, 2, 3, 4]);
        let mut trailing = frame(4, width);
        trailing.push(1);
        for malformed in [trailing, frame(4, width - 1), vec![1; 257]] {
            dir.write_atomic("signature-4.norito", &malformed, PublishMode::Replace)
                .unwrap();
            assert!(detached(&dir).is_err());
        }
        dir.write_atomic("signature-4.norito", &frame(4, width), PublishMode::Replace)
            .unwrap();
        dir.write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
            .unwrap();
        assert!(detached(&dir).is_err());
    }

    #[test]
    fn publication_preserves_input_and_never_exposes_a_partial_pair() {
        let temp = tempfile::tempdir().unwrap();
        let root = PrivateDirectory::open_or_create(temp.path().join("private")).unwrap();
        let source = root.create_child("inputs").unwrap();
        let pair = [
            ("plan.norito", &b"plan"[..]),
            ("signing.bin", &b"message"[..]),
        ];
        let inputs = [source.path()];
        let output = root.path().join("published");
        assert!(publish_handoff(&source.path().join("bad"), &inputs, &pair).is_err());
        assert!(publish_handoff(&output, &inputs, &[pair[0], pair[0]]).is_err());
        assert!(!output.exists());
        publish_handoff(&output, &inputs, &pair).unwrap();
        assert!(publish_handoff(&output, &inputs, &[("changed", b"no")]).is_err());
        let published = root.open_child("published").unwrap();
        for (name, expected) in pair {
            assert_eq!(published.read(name, 32).unwrap().as_slice(), expected);
        }
        assert!(source.entries(1).unwrap().is_empty());
    }

    #[test]
    fn neither_plan_nor_assembly_can_use_an_archive_without_current_decisions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = PrivateDirectory::open_or_create(tmp.path().join("private")).unwrap();
        let output = root.path().join("out");
        let current = root.create_child("current").unwrap();
        let inputs = root.create_child("inputs").unwrap();
        let signatures = root.create_child("signatures").unwrap();
        let archived =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sumeragi/taira-adoption");
        let origin = TairaOriginV1::authenticate(&proof(&archived, 1).unwrap()).unwrap();
        let source = Source {
            before_last: origin.into_history(),
            tip: proof(&archived, 2).unwrap(),
            inventory: inventory(2),
        };
        let evidence = norito::encode_canonical(&evidence(&source.inventory)).unwrap();
        let encoding = b"pinned for missing-decision test";
        for (name, bytes) in [
            ("migration-evidence.norito", evidence.as_slice()),
            ("taira-encoding.norito", encoding.as_slice()),
            (
                "history-readback.norito",
                source.inventory.to_bytes().unwrap().as_slice(),
            ),
        ] {
            inputs
                .write_atomic(name, bytes, PublishMode::CreateNew)
                .unwrap();
        }
        let mut args = vec![
            archived.display().to_string(),
            "3".into(),
            "01".repeat(32),
            "02".repeat(32),
            "receipts.tsv".into(),
            "export-plan".into(),
            current.path().display().to_string(),
            inputs.path().display().to_string(),
            "03".repeat(32),
            "04".repeat(32),
            output.display().to_string(),
        ];
        for assembly in [false, true] {
            if assembly {
                args[5] = "assemble-certificate".into();
                args.insert(10, signatures.path().display().to_string());
            }
            assert!(run(&args).unwrap_err().to_string().contains("foundation"));
            assert!(run(&args[..args.len() - 1]).is_err());
            // Exercise both reconstruction paths beyond the argument and foundation guards.
            let export = Export {
                evidence: Sha256::digest(&evidence).into(),
                encoding: Sha256::digest(encoding).into(),
                signatures: assembly.then_some(signatures.path()),
                output: &output,
            };
            let refusal =
                export_handoff(&archived, &source, current.path(), &inputs, export).unwrap_err();
            assert_eq!(
                refusal.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::NotFound
            );
            assert!(!output.exists());
        }
    }

    #[test]
    fn staged_history_is_create_only_and_refuses_the_wrong_source() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.norito");
        let bytes = inventory(3).to_bytes().unwrap();
        publish(&path, &bytes).unwrap();
        assert!(publish(&path, b"replacement").is_err());
        assert_eq!(read(&path, HISTORY_LIMIT).unwrap(), bytes);
        let args = [
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sumeragi/taira-adoption")
                .display()
                .to_string(),
            "2".into(),
            "00".repeat(32),
            "00".repeat(32),
            "receipts.tsv".into(),
            "stage-history".into(),
            tmp.path().join("new.norito").display().to_string(),
        ];
        assert!(
            run(&args)
                .unwrap_err()
                .to_string()
                .contains("wrong source block")
        );
        assert!(!tmp.path().join("new.norito").exists());
    }
}
