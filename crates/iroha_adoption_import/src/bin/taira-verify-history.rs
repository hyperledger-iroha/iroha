//! Audit a contiguous Taira adoption export against an independently selected
//! header and execution result. No snapshot, signature or runtime is produced.
//! Migration mode also consumes private local receipt and inventory exports.
//! The optional encoding mode verifies
//! a full successor from a separate source before writing a new, offline pin
//! file. The operator commissions it separately. No voting height is selected.

use std::{
    error::Error,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof,
    taira_history::{TairaEncodingBoundaryV1, TairaOriginV1},
};

#[cfg(test)]
use iroha_data_model::archive_fixture;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[path = "taira-verify-history/migration.rs"]
mod migration;
#[path = "taira-verify-history/receipts.rs"]
mod receipts;
const LIMIT: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;

/// Name what cannot be read. The usual cause is the folder above the right one, because
/// `taira-cut-run` takes that one.
fn unreadable(path: &Path, reason: impl std::fmt::Display) -> String {
    format!(
        "{}: {reason}. The folder must hold the numbered proof files itself, 1.norito and \
         on. For the old blocks this is `pq-finality/taira-history`, not `pq-finality`",
        path.display()
    )
}

fn proof(root: &Path, height: u64) -> Result<SumeragiFinalityProof> {
    let path = root.join(format!("{height}.norito"));
    let metadata = path
        .symlink_metadata()
        .map_err(|error| unreadable(&path, error))?;
    if !metadata.is_file() || !(1..=LIMIT as u64).contains(&metadata.len()) {
        return Err(unreadable(&path, "expected bounded regular proof file").into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err("proof size changed".into());
    }
    let value: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    if value.height() != height {
        return Err("misdirected proof".into());
    }
    Ok(value)
}

struct Crossing<'a> {
    foundation: u64,
    foundation_hash: [u8; 32],
    current: &'a Path,
    current_hash: [u8; 32],
    current_result: [u8; 32],
    output: &'a Path,
}

fn audit(
    root: &Path,
    last: u64,
    hash: [u8; 32],
    result: [u8; 32],
    crossing: Option<&Crossing<'_>>,
) -> Result<String> {
    let folder = root
        .symlink_metadata()
        .map_err(|error| unreadable(root, error))?;
    if last < 2 || !folder.is_dir() || root.join("INCOMPLETE").try_exists()? {
        return Err("expected a complete archive with a genesis successor".into());
    }
    if let Some(pin) = crossing
        && (pin.foundation < 2
            || pin.foundation >= last
            || last.checked_add(2).is_none()
            || !pin.current.symlink_metadata()?.is_dir()
            || pin.current.canonicalize()? == root.canonicalize()?
            || pin.current.join("INCOMPLETE").try_exists()?)
    {
        return Err("expected an earlier foundation and separate current proof source".into());
    }
    let origin = TairaOriginV1::authenticate(&proof(root, 1)?)?;
    let network = origin.initial_epoch().network_id;
    let mut foundation = None;
    let configuration = origin.config_fingerprint()?;
    origin.signing_policy()?;
    origin.fee_policy()?;
    let mut history = origin.into_history();
    for height in 2..last {
        let block = proof(root, height).map_err(|e| format!("read height {height}: {e}"))?;
        history
            .advance(&block)
            .map_err(|e| format!("verify height {height}: {e}"))?;
        if let Some(pin) = crossing
            && height == pin.foundation
        {
            if <[u8; 32]>::from(Hash::from(block.block_header.hash())) != pin.foundation_hash {
                return Err("original foundation checkpoint differs".into());
            }
            foundation = Some(block.block_header.hash());
        }
    }
    // Only the authenticated successor commits to the World *after* the
    // predecessor's publication. Its own execution root names a different state.
    let (parent_height, _, parent_result) = history.tip();
    let tip = proof(root, last).map_err(|e| format!("read height {last}: {e}"))?;
    let commitment = history
        .advance_with_commitment(&tip)
        .map_err(|e| format!("verify height {last}: {e}"))?;
    let parent = tip
        .block_header
        .prev_block_hash()
        .ok_or("missing predecessor")?;
    if <[u8; 32]>::from(Hash::from(tip.block_header.hash())) != hash {
        return Err("selected Taira tip hash differs".into());
    }
    let (verified, core_hash, execution) = history.tip();
    if verified != last || execution != result || root.join("INCOMPLETE").try_exists()? {
        return Err("selected execution result or archive differs".into());
    }
    if let Some(pin) = crossing {
        let foundation_block = foundation.ok_or("missing original foundation checkpoint")?;
        let next = proof(pin.current, last + 1)?;
        if <[u8; 32]>::from(Hash::from(next.block_header.hash())) != pin.current_hash
            || root.join("INCOMPLETE").try_exists()?
            || pin.current.join("INCOMPLETE").try_exists()?
        {
            return Err("first current decision differs from independent pins".into());
        }
        let boundary = TairaEncodingBoundaryV1 {
            network,
            foundation_height: pin.foundation,
            foundation_block,
            last_archived: last,
            archived_block: tip.block_header.hash(),
            archived_result: execution,
            current_block: next.block_header.hash(),
            current_result: pin.current_result,
        };
        boundary.advance_first_current(&mut history, &next)?;
        let bytes = norito::encode_canonical(&boundary)?;
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(pin.output)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
    }
    Ok(format!(
        "height={verified} block={} consensus={} result={} configuration={configuration} \
         predecessor_height={parent_height} predecessor_block={} predecessor_result={} \
         published_world_root={}",
        hex::encode(hash),
        hex::encode(core_hash),
        hex::encode(execution),
        hex::encode(<[u8; 32]>::from(Hash::from(parent))),
        hex::encode(parent_result),
        hex::encode(commitment.execution.parent_world_state_root.0),
    ))
}

fn digest(value: &str) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    hex::decode_to_slice(value, &mut out)?;
    Ok(out)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, rest @ ..] = args.as_slice() {
        match flag.as_str() {
            "--migration" => return migration::run(rest),
            "--export-receipts" => return receipts::run(rest),
            _ => {}
        }
    }
    let usage = "usage: taira-verify-history DIRECTORY HEIGHT BLOCK_HASH_HEX RESULT_HEX [--encoding-boundary FOUNDATION_HEIGHT FOUNDATION_HASH CURRENT_DIRECTORY CURRENT_HASH CURRENT_RESULT NEW_FILE]\n       taira-verify-history --export-receipts ...\n       taira-verify-history --migration ...";
    let [root, height, hash, result, options @ ..] = args.as_slice() else {
        return Err(usage.into());
    };
    let crossing = match options {
        [] => None,
        [
            flag,
            foundation,
            checkpoint,
            current,
            block,
            execution,
            output,
        ] if flag == "--encoding-boundary" => Some(Crossing {
            foundation: foundation.parse()?,
            foundation_hash: digest(checkpoint)?,
            current: Path::new(current),
            current_hash: digest(block)?,
            current_result: digest(execution)?,
            output: Path::new(output),
        }),
        _ => return Err(usage.into()),
    };
    let report = audit(
        Path::new(root),
        height.parse()?,
        digest(hash)?,
        digest(result)?,
        crossing.as_ref(),
    )?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn checks_both_external_pins_and_rejects_gaps() {
        let path = crate::archive_fixture::directory().to_path_buf();
        let mut hash = [0; 32];
        let mut result = [0; 32];
        hex::decode_to_slice(
            "e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd",
            &mut hash,
        )
        .unwrap();
        hex::decode_to_slice(
            "49b89168da28902aaa0cbef25949b8d406d9d446ebbca4cd8279b54f12207fab",
            &mut result,
        )
        .unwrap();
        let report = audit(&path, 2, hash, result, None).unwrap();
        assert!(report.contains(" predecessor_height=1 "));
        assert!(report.ends_with(
            "published_world_root=7b9af64ee4a7e46f8df637de6a14c7698015a4c888a60ff5535ac8b8415f32f5"
        ));
        assert!(audit(&path, 2, hash, [0; 32], None).is_err());
        assert!(audit(&path, 2, [0; 32], result, None).is_err());
        assert!(audit(&path, 31, hash, result, None).is_err());
    }

    /// Two programs take two folders of the same seat, one inside the other.
    #[test]
    fn a_wrong_archive_is_named_with_the_right_one() {
        let parent = tempfile::tempdir().unwrap();
        let above = parent.path();
        let archive = above.join("taira-history");
        std::fs::create_dir(&archive).unwrap();
        let missing = archive.join("no-such-folder");
        for (error, named) in [
            (
                audit(above, 2, [0; 32], [0; 32], None).unwrap_err(),
                above.join("1.norito"),
            ),
            (
                audit(&missing, 2, [0; 32], [0; 32], None).unwrap_err(),
                missing.clone(),
            ),
            (
                proof(&archive, 999).unwrap_err(),
                archive.join("999.norito"),
            ),
        ] {
            let text = error.to_string();
            assert!(text.contains(named.to_str().unwrap()), "{text}");
            assert!(text.contains("`pq-finality/taira-history`"), "{text}");
        }
        let error = migration::directory(&missing).unwrap_err().to_string();
        assert!(error.contains(missing.to_str().unwrap()), "{error}");
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn binds_published_world_to_the_verified_predecessor() {
        let path = crate::archive_fixture::directory().to_path_buf();
        let mut hash = [0; 32];
        let mut result = [0; 32];
        hex::decode_to_slice(
            "8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113",
            &mut hash,
        )
        .unwrap();
        hex::decode_to_slice(
            "6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e",
            &mut result,
        )
        .unwrap();
        let report = audit(&path, 3, hash, result, None).unwrap();
        assert!(report.ends_with(concat!(
            "predecessor_height=2 ",
            "predecessor_block=e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd ",
            "predecessor_result=49b89168da28902aaa0cbef25949b8d406d9d446ebbca4cd8279b54f12207fab ",
            "published_world_root=e53f91b49a3f3f6255d9377da8a4662021d581d42d27caccc6367da652ad5fbf"
        )));
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn encoding_requires_separate_successor_and_exact_foundation() {
        let archive = crate::archive_fixture::directory().to_path_buf();
        let mut builder = tempfile::Builder::new();
        builder.prefix("taira-encoding-test-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let tmp = builder.tempdir().unwrap();
        let out = tmp.path().join("pins.norito");
        let mut pin = Crossing {
            foundation: 2,
            foundation_hash: digest(
                "e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd",
            )
            .unwrap(),
            current: &archive,
            current_hash: [4; 32],
            current_result: [5; 32],
            output: &out,
        };
        let hash =
            digest("8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113").unwrap();
        let result =
            digest("6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e").unwrap();
        assert!(audit(&archive, 3, hash, result, Some(&pin)).is_err());
        pin.current = tmp.path();
        pin.foundation_hash[0] ^= 1;
        assert!(
            audit(&archive, 3, hash, result, Some(&pin))
                .unwrap_err()
                .to_string()
                .contains("foundation checkpoint differs")
        );
        pin.foundation_hash[0] ^= 1;
        assert!(audit(&archive, 3, hash, result, Some(&pin)).is_err());
        std::fs::copy(archive.join("3.norito"), tmp.path().join("4.norito")).unwrap();
        assert!(audit(&archive, 3, hash, result, Some(&pin)).is_err());
        assert!(!out.exists());
        tmp.close().unwrap();
    }
}
