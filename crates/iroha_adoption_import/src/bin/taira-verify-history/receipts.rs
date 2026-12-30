//! Export the predecessor receipt table without reading or writing validator state.
use super::{Path, Result, digest, migration, proof};
use iroha_adoption_import::retained_history::{HistoryError, RetainedHistory};
use iroha_fs::PublishMode;

pub(super) fn run(args: &[String]) -> Result<()> {
    let [root, height, hash, result, output] = args else {
        return Err(
            "usage: taira-verify-history --export-receipts ARCHIVE A A_BLOCK A_RESULT NEW_TSV"
                .into(),
        );
    };
    let root = Path::new(root);
    migration::directory(root)?;
    let (parent, name) = migration::destination(Path::new(output), &[root])?;
    // The library knows only that a block could not be read. Keep which one, and why.
    let mut unread = None;
    let inventory =
        RetainedHistory::from_archive(height.parse()?, digest(hash)?, digest(result)?, |h| {
            proof(root, h).map_err(|error| {
                unread = Some(error);
                HistoryError::Read
            })
        });
    let inventory = match (inventory, unread) {
        (Ok(inventory), _) => inventory,
        (Err(_), Some(error)) => return Err(error),
        (Err(error), None) => return Err(error.into()),
    };
    let bytes = inventory.to_tsv()?;
    if RetainedHistory::read(bytes.as_slice(), inventory.through())? != inventory {
        return Err("predecessor receipt projection did not round-trip".into());
    }
    migration::directory(root)?;
    parent.write_atomic(name, &bytes, PublishMode::CreateNew)?;
    if parent.read(name, bytes.len())?.as_slice() != bytes {
        return Err("receipt export differs on read-back".into());
    }
    println!(
        "source_height={} external={} all={} commitments={:?}",
        inventory.through(),
        inventory.external_index().len(),
        inventory.receipts().len(),
        inventory.commitments().map(hex::encode)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_fs::PrivateDirectory;

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn export_requires_the_pinned_source_and_a_new_output() {
        let root = crate::archive_fixture::directory().to_path_buf();
        let work = tempfile::tempdir().unwrap();
        let private = PrivateDirectory::open_or_create(work.path().join("private")).unwrap();
        let output = private.path().join("receipts.tsv");
        let args = [
            root.to_str().unwrap().to_owned(),
            "3".to_owned(),
            "8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113".to_owned(),
            "6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e".to_owned(),
            output.to_str().unwrap().to_owned(),
        ];
        assert!(run(&args[..4]).is_err());
        // The folder above the right one: the first run of the day must say so.
        let mut above = args.clone();
        let empty = tempfile::tempdir().unwrap();
        above[0] = empty.path().to_str().unwrap().to_owned();
        let error = run(&above).unwrap_err().to_string();
        assert!(error.contains("1.norito"), "{error}");
        assert!(error.contains("`pq-finality/taira-history`"), "{error}");
        assert!(!output.exists());
        for (index, replacement) in [
            (1, "1".to_owned()),
            (1, "4".to_owned()),
            (2, "00".repeat(32)),
            (3, "00".repeat(32)),
        ] {
            let mut changed = args.clone();
            changed[index] = replacement;
            assert!(run(&changed).is_err());
            assert!(!output.exists());
        }
        let archive = private.create_child("archive").unwrap();
        for height in 1..=3 {
            let name = format!("{height}.norito");
            archive
                .write_atomic(
                    &name,
                    &std::fs::read(root.join(&name)).unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
        }
        let mut nested = args.clone();
        nested[0] = archive.path().display().to_string();
        nested[4] = archive.path().join("INCOMPLETE").display().to_string();
        assert!(run(&nested).unwrap_err().to_string().contains("separate"));
        assert!(!archive.path().join("INCOMPLETE").exists());
        run(&args).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        let history = RetainedHistory::read(bytes.as_slice(), 3).unwrap();
        assert_eq!(history.receipts().len(), 13);
        assert_eq!(
            hex::encode(history.commitments()[1]),
            "ae51933b0cb2d623fc156841d908d23be3f0c541ffdf5fac2637491e7d8e0c50"
        );
        assert!(run(&args).is_err());
        assert_eq!(bytes, std::fs::read(output).unwrap());
    }
}
