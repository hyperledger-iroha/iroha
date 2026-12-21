//! Offline one-time migration checks. Files are inputs from the local operator,
//! never trust roots supplied by a party collecting signatures.
use super::{File, Hash, OpenOptions, Path, Read, Result, Write, digest, proof};
use iroha_adoption_import::retained_history::RetainedHistory;
use iroha_data_model::sumeragi_finality::taira_history::{
    TairaHistoryV1, TairaSourceAnchorV1, migration::FOUNDATION_HEIGHT,
};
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
        before_last,
        anchor,
        inventory,
    })
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let usage = "usage: taira-verify-history --migration ARCHIVE A A_BLOCK A_RESULT RECEIPTS.tsv stage-history NEW_FILE";
    let [root, height, hash, result, table, action, output] = args else {
        return Err(usage.into());
    };
    if action != "stage-history" {
        return Err(usage.into());
    }
    let last = height.parse()?;
    let source = authenticate(
        Path::new(root),
        last,
        digest(hash)?,
        digest(result)?,
        Path::new(table),
    )?;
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
