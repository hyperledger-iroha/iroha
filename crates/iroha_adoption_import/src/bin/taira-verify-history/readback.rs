//! Compare an independently restored replay index and the original Kura
//! executions. The operator remains responsible for the provenance of both
//! physical scans and the separate validator journal audit.
use super::{
    HISTORY_LIMIT, Path, PrivateDirectory, Result, check_complete, destination, directory,
};
use iroha_adoption_import::retained_history::{
    MAX_ENTRIES, RetainedHistory, RetainedReceiptV1, RetainedReplayEntryV1, restored_receipts,
};
use iroha_data_model::sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof};
use iroha_fs::PublishMode;

const MEMBERSHIP: &str = "membership.norito";

pub(super) struct Scan {
    dir: PrivateDirectory,
    through: u64,
    membership: Vec<RetainedReplayEntryV1>,
    receipts: Vec<RetainedReceiptV1>,
}

fn inventory(dir: &PrivateDirectory, last: u64) -> Result<()> {
    check_complete(dir)?;
    let count = usize::try_from(last)?
        .checked_add(1)
        .ok_or("invalid scan length")?;
    let entries = dir.entries(count)?;
    // Count and canonical spelling together require every height exactly
    // once, including decisions without any network transaction.
    if entries.len() != count || !entries.iter().any(|name| name == MEMBERSHIP) {
        return Err("incomplete restored history scan".into());
    }
    for name in &entries {
        if name == MEMBERSHIP {
            continue;
        }
        let height: u64 = name
            .to_str()
            .and_then(|s| s.strip_suffix(".wire"))
            .ok_or("invalid restored frame name")?
            .parse()?;
        if !(1..=last).contains(&height) || name != std::ffi::OsStr::new(&format!("{height}.wire"))
        {
            return Err("unexpected restored frame name".into());
        }
    }
    Ok(())
}

impl Scan {
    pub(super) fn open(path: &Path, last: u64) -> Result<Self> {
        let dir = PrivateDirectory::open(path)?;
        inventory(&dir, last)?;
        let bytes = dir.read(MEMBERSHIP, HISTORY_LIMIT)?;
        let bounds = norito::canonical_decode_limits(bytes.len());
        let limits = norito::core::DecodeLimits::new(
            MAX_ENTRIES,
            bounds.max_field_bytes(),
            bounds.max_total_elements(),
            bounds.max_total_allocated_bytes(),
            bounds.max_nesting_depth(),
        );
        let pairs: Vec<([u8; 32], u64)> = norito::decode_canonical_with_limits(&bytes, limits)?;
        if pairs.len() > MAX_ENTRIES || norito::encode_canonical(&pairs)? != bytes.as_slice() {
            return Err("invalid restored membership encoding".into());
        }
        // Keep physical order and all duplicates. from_target must check the
        // original index, never a version sorted or rebuilt from receipts.
        let membership = pairs
            .into_iter()
            .map(|(entrypoint, height)| RetainedReplayEntryV1 { entrypoint, height })
            .collect();
        Ok(Self {
            dir,
            through: 0,
            membership,
            receipts: Vec::new(),
        })
    }

    pub(super) fn collect(&mut self, proof: &SumeragiFinalityProof) -> Result<()> {
        let height = proof.height();
        if self.through.checked_add(1) != Some(height) {
            return Err("nonconsecutive restored Kura frame".into());
        }
        let wire = self
            .dir
            .read(format!("{height}.wire"), MAX_FINALITY_BLOCK_BYTES)?;
        let rows = restored_receipts(proof, &wire)
            .map_err(|e| format!("restored height {height}: {e}"))?;
        if rows.len() > MAX_ENTRIES - self.receipts.len() {
            return Err("restored receipt count exceeds import bound".into());
        }
        self.receipts.extend(rows);
        self.through = height;
        Ok(())
    }

    pub(super) fn publish(
        mut self,
        root: &Path,
        source: &RetainedHistory,
        output: &Path,
    ) -> Result<()> {
        self.receipts.sort_unstable_by_key(|row| row.entrypoint);
        let target = RetainedHistory::from_target(self.through, self.membership, self.receipts)?;
        let bytes = target.to_bytes()?;
        source.verify_readback(&bytes)?;
        let (parent, name) = destination(output, &[root, self.dir.path()])?;
        directory(root)?;
        inventory(&self.dir, self.through)?;
        parent.write_atomic(name, &bytes, PublishMode::CreateNew)?;
        if parent.read(name, bytes.len())?.as_slice() != bytes {
            return Err("physical history export differs on read-back".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{digest, migration, proof};
    use iroha_adoption_import::retained_history::HistoryError;

    const TIP: &str = "8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113";
    const RESULT: &str = "6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e";

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn physical_readback_requires_both_scans_and_the_complete_pinned_archive() {
        let archive = crate::archive_fixture::directory().to_path_buf();
        let work = tempfile::tempdir().unwrap();
        let parent = PrivateDirectory::open_or_create(work.path().join("private")).unwrap();
        let dir = parent.create_child("scan").unwrap();
        let name = "history-readback.norito";
        let output = parent.path().join(name);
        let source =
            RetainedHistory::from_archive(3, digest(TIP).unwrap(), digest(RESULT).unwrap(), |h| {
                proof(&archive, h).map_err(|_| HistoryError::Read)
            })
            .unwrap();
        parent
            .write_atomic(
                "receipts.tsv",
                &source.to_tsv().unwrap(),
                PublishMode::CreateNew,
            )
            .unwrap();
        let args = [
            archive.display().to_string(),
            "3".into(),
            TIP.into(),
            RESULT.into(),
            parent.path().join("receipts.tsv").display().to_string(),
            "readback-history".into(),
            dir.path().display().to_string(),
            output.display().to_string(),
        ];
        let refuse = |args: &[String]| {
            assert!(migration::run(args).is_err());
            assert!(!output.exists());
        };
        // Stand-ins for the two physical scans, using the public H1-H3
        // decisions. The fixture does not establish restored-store custody.
        let frame = |h| proof(&archive, h).unwrap().block_wire;
        let write =
            |file: &str, bytes: &[u8]| dir.write_atomic(file, bytes, PublishMode::Replace).unwrap();
        write("1.wire", &frame(1));
        write("3.wire", &frame(3));
        let pairs: Vec<_> = source
            .external_index()
            .iter()
            .map(|r| (r.entrypoint, r.height))
            .collect();
        let membership = norito::encode_canonical(&pairs).unwrap();
        write(MEMBERSHIP, &membership);
        refuse(&args); // missing height two
        write("02.wire", &frame(2));
        refuse(&args);
        std::fs::remove_file(dir.path().join("02.wire")).unwrap();
        write("2.wire", &frame(3));
        refuse(&args);
        let mut corrupt = frame(2);
        corrupt.pop().unwrap();
        write("2.wire", &corrupt);
        refuse(&args);
        write("2.wire", &frame(2));
        for file in ["INCOMPLETE", "4.wire", "staged.norito"] {
            write(file, b"1");
            refuse(&args);
            std::fs::remove_file(dir.path().join(file)).unwrap();
        }
        std::fs::remove_file(dir.path().join(MEMBERSHIP)).unwrap();
        refuse(&args);
        let mut trailing = membership.clone();
        trailing.push(0);
        write(MEMBERSHIP, &trailing);
        refuse(&args);
        for case in 0..5 {
            let mut changed = pairs.clone();
            match case {
                0 => changed[0].0[1] ^= 1,
                1 => changed[0].1 += 1,
                2 => changed[1] = changed[0],
                3 => changed.swap(0, 1),
                _ => {
                    changed.pop().unwrap();
                }
            }
            write(MEMBERSHIP, &norito::encode_canonical(&changed).unwrap());
            refuse(&args);
        }
        write(MEMBERSHIP, &membership);
        for index in [2, 3] {
            let mut wrong = args.clone();
            wrong[index] = "00".repeat(32);
            refuse(&wrong);
        }
        let mut nested = args.clone();
        nested[7] = dir.path().join(name).display().to_string();
        refuse(&nested);
        assert!(!dir.path().join(name).exists());

        let mut missing = Scan::open(dir.path(), 3).unwrap();
        assert!(missing.collect(&proof(&archive, 2).unwrap()).is_err());
        let full_scan = || {
            let mut scan = Scan::open(dir.path(), 3).unwrap();
            for height in 1..=3 {
                scan.collect(&proof(&archive, height).unwrap()).unwrap();
            }
            scan
        };
        let interrupted = full_scan();
        write("INCOMPLETE", b"1");
        assert!(interrupted.publish(&archive, &source, &output).is_err());
        assert!(!output.exists());
        std::fs::remove_file(dir.path().join("INCOMPLETE")).unwrap();

        // Even a structurally valid but different image must fail before publication.
        let mut scan = full_scan();
        scan.receipts[0].output_sha256[0] ^= 1;
        let error = scan.publish(&archive, &source, &output).unwrap_err();
        assert_eq!(
            error.downcast_ref::<HistoryError>(),
            Some(&HistoryError::Readback)
        );
        assert!(!output.exists());

        migration::run(&args).unwrap();
        let bytes = parent.read(name, HISTORY_LIMIT).unwrap();
        assert_eq!(RetainedHistory::from_bytes(&bytes).unwrap(), source);
        assert_eq!(source.receipts().len(), 13);
        assert!(migration::run(&args).is_err());
        assert_eq!(
            parent.read(name, HISTORY_LIMIT).unwrap().as_slice(),
            bytes.as_slice()
        );
    }
}
