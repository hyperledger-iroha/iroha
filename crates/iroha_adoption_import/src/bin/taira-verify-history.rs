//! Audit a contiguous Taira adoption export against an independently selected
//! header and execution result. No snapshot, signature or runtime is produced.
//! Inputs are public, read-only files. No node depends on this import tool.

use std::{error::Error, fs::File, io::Read, path::Path};

use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof, taira_history::TairaOriginV1,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;

fn proof(root: &Path, height: u64) -> Result<SumeragiFinalityProof> {
    let path = root.join(format!("{height}.norito"));
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || !(1..=LIMIT as u64).contains(&metadata.len()) {
        return Err("expected bounded regular proof file".into());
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

fn audit(root: &Path, last: u64, hash: [u8; 32], result: [u8; 32]) -> Result<String> {
    if last < 2 || !root.symlink_metadata()?.is_dir() || root.join("INCOMPLETE").try_exists()? {
        return Err("expected a complete archive with a genesis successor".into());
    }
    let origin = TairaOriginV1::authenticate(&proof(root, 1)?)?;
    let configuration = origin.config_fingerprint()?;
    origin.signing_policy()?;
    origin.fee_policy()?;
    let mut history = origin.into_history();
    for height in 2..last {
        let block = proof(root, height).map_err(|e| format!("read height {height}: {e}"))?;
        history
            .advance(&block)
            .map_err(|e| format!("verify height {height}: {e}"))?;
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

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [root, height, hash, result] = args.as_slice() else {
        return Err(
            "usage: taira-verify-history DIRECTORY HEIGHT BLOCK_HASH_HEX RESULT_HEX".into(),
        );
    };
    let mut selected_hash = [0; 32];
    let mut selected_result = [0; 32];
    hex::decode_to_slice(hash, &mut selected_hash)?;
    hex::decode_to_slice(result, &mut selected_result)?;
    let report = audit(
        Path::new(root),
        height.parse()?,
        selected_hash,
        selected_result,
    )?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_both_external_pins_and_rejects_gaps() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sumeragi/taira-adoption");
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
        let report = audit(&path, 2, hash, result).unwrap();
        assert!(report.contains(" predecessor_height=1 "));
        assert!(report.ends_with(
            "published_world_root=7b9af64ee4a7e46f8df637de6a14c7698015a4c888a60ff5535ac8b8415f32f5"
        ));
        assert!(audit(&path, 2, hash, [0; 32]).is_err());
        assert!(audit(&path, 2, [0; 32], result).is_err());
        assert!(audit(&path, 31, hash, result).is_err());
    }

    #[test]
    fn binds_published_world_to_the_verified_predecessor() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sumeragi/taira-adoption");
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
        let report = audit(&path, 3, hash, result).unwrap();
        assert!(report.ends_with(concat!(
            "predecessor_height=2 ",
            "predecessor_block=e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd ",
            "predecessor_result=49b89168da28902aaa0cbef25949b8d406d9d446ebbca4cd8279b54f12207fab ",
            "published_world_root=e53f91b49a3f3f6255d9377da8a4662021d581d42d27caccc6367da652ad5fbf"
        )));
    }
}
