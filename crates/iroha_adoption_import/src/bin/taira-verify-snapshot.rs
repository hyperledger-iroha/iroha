//! Offline, read-only Taira adoption check for the four original validators'
//! snapshot attestations and Kura markers. This never installs a snapshot,
//! verifies application balances or grants the manifest authority over State.
//! Remove this predecessor-format tool after the one-time adoption.
//!
//! Pass `HEIGHT BLOCK_HEX PAYLOAD_SHA256 BYTES [SNAPSHOT_DATA]`. Supply four
//! ASCII rows on stdin, in deployment seat order, each containing the seat
//! number, Kura marker hex, fast manifest hex and signature hex.

use std::{
    error::Error,
    fs::File,
    io::{Read, stdin},
    path::Path,
};

use iroha_crypto::{Hash, HashOf, Signature};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};
use iroha_primitives::chain_id::TAIRA_CHAIN_ID;
use norito::codec::Encode;
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const GENESIS: &[u8] = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito");
const DOMAIN: &[u8] = b"iroha:snapshot-bundle:v1\0";
const MAX_ROWS_BYTES: u64 = 4096;
// These are the controller's historical seat assignments, one-based in
// the signed-genesis electorate. The mapping never selects a public key.
const SIGNERS: [usize; 4] = [2, 4, 3, 1];
// Frozen SCCP policy of both selected Taira snapshot generations.
const SCCP_POLICY: &str = "0c55e052733d028f5452a1f5c1ece4a74ed9db76051d7f2a9a91033f3dcf4fb7";

// Only encode the fixed historical tuple. Never decode a variable-length
// chain label chosen by a snapshot, and never use the label as the network ID.
#[derive(norito::NoritoSchema, norito::Encode)]
#[norito_schema(name = "iroha_data_model::id::model::ChainId")]
struct ChainLabel(String);

#[derive(norito::NoritoSchema, norito::Encode)]
#[norito_schema(name = "iroha_core::snapshot::EmergencyFastSnapshotManifestV1")]
struct Manifest {
    version: u8,
    payload_len: u64,
    chain_id: ChainLabel,
    network_id: NetworkId,
    committed_height: u64,
    tip_hash: Option<HashOf<BlockHeader>>,
    sccp_policy_hash: [u8; 32],
}

#[derive(norito::NoritoSchema, norito::Encode)]
#[norito_schema(name = "iroha_core::kura::BlockStoreCommitMarker")]
struct Marker {
    version: u32,
    count: u64,
    tip_hash: Option<HashOf<BlockHeader>>,
}

struct Pins {
    height: u64,
    block: [u8; 32],
    payload_sha256: [u8; 32],
    size: u64,
}

fn fixed<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != 2 * N
        || text
            .bytes()
            .any(|b| !matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("expected fixed-width lowercase hexadecimal".into());
    }
    let mut result = [0; N];
    hex::decode_to_slice(text, &mut result)?;
    Ok(result)
}

fn authenticate(genesis: &[u8]) -> Result<TairaOriginV1> {
    let proof: SumeragiFinalityProof = norito::decode_canonical_with_limits(
        genesis,
        norito::canonical_decode_limits(genesis.len()),
    )?;
    if norito::encode_canonical(&proof)? != genesis {
        return Err("noncanonical Taira genesis proof".into());
    }
    Ok(TairaOriginV1::authenticate(&proof)?)
}

fn verify_rows(pins: &Pins, rows: &str) -> Result<String> {
    if pins.height < 2 || pins.size == 0 || pins.block[31] & 1 != 1 {
        return Err("invalid original Taira height, payload length or block hash".into());
    }
    let origin = authenticate(GENESIS)?;
    let validators = origin.validators();
    if validators.len() != 4 {
        return Err("expected the original four Taira validators".into());
    }
    let tip_hash = Some(HashOf::from_untyped_unchecked(Hash::prehashed(pins.block)));
    let marker = norito::encode_canonical(&Marker {
        version: 1,
        count: pins.height,
        tip_hash,
    })?;
    // Generate both canonical byte strings from pins. Reject every other
    // encoding before handling signatures, even if a decoder would accept it.
    let expected = Manifest {
        version: 1,
        payload_len: pins.size,
        chain_id: ChainLabel(TAIRA_CHAIN_ID.into()),
        network_id: origin.initial_epoch().network_id,
        committed_height: pins.height,
        tip_hash,
        sccp_policy_hash: fixed(SCCP_POLICY)?,
    }
    .encode();
    let manifest_sha256: [u8; 32] = Sha256::digest(&expected).into();
    let digest = Sha256::new()
        .chain_update(DOMAIN)
        .chain_update(pins.payload_sha256)
        .chain_update(manifest_sha256)
        .finalize();
    let mut lines = rows.lines();
    for (seat, expected_signer) in SIGNERS.iter().copied().enumerate() {
        let mut fields = lines.next().ok_or("missing seat")?.split(' ');
        if fields.next() != Some((seat + 1).to_string().as_str()) {
            return Err("misordered or duplicated seat".into());
        }
        let kura = fixed::<89>(fields.next().ok_or("missing marker")?)?;
        let manifest = fixed::<160>(fields.next().ok_or("missing manifest")?)?;
        let signature = fixed::<96>(fields.next().ok_or("missing BLS signature")?)?;
        if fields.next().is_some() || marker != kura {
            return Err("unexpected data or noncanonical Kura marker at selected block".into());
        }
        if expected != manifest {
            return Err("manifest differs from canonical Taira pins or another seat".into());
        }
        let signature = Signature::try_from_bytes(&signature)?;
        let mut matches = validators
            .iter()
            .enumerate()
            .filter(|(_, validator)| signature.verify(&validator.public_key, &digest).is_ok());
        let signer = matches.next().ok_or("invalid Taira snapshot signature")?.0 + 1;
        if matches.next().is_some() || signer != expected_signer {
            return Err("ambiguous or wrong snapshot signer for this seat".into());
        }
    }
    if lines.next().is_some() {
        return Err("unexpected extra snapshot seat".into());
    }
    Ok(format!(
        "signers={},{},{},{} sccp_policy_hash={} manifest_sha256={}",
        SIGNERS[0],
        SIGNERS[1],
        SIGNERS[2],
        SIGNERS[3],
        SCCP_POLICY,
        hex::encode(manifest_sha256)
    ))
}

fn check_payload(path: &Path, pins: &Pins) -> Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err("expected a regular snapshot.data file".into());
    }
    let mut input = File::open(path)?;
    let meta = input.metadata()?;
    if !meta.is_file() || meta.len() != pins.size {
        return Err("snapshot.data length differs from pin".into());
    }
    let mut remaining = pins.size;
    let mut bytes = vec![0; 64 * 1024];
    let mut digest = Sha256::new();
    while remaining != 0 {
        let n = remaining.min(bytes.len() as u64) as usize;
        input.read_exact(&mut bytes[..n])?;
        digest.update(&bytes[..n]);
        remaining -= n as u64;
    }
    if input.read(&mut bytes[..1])? != 0
        || meta.modified()? != input.metadata()?.modified()?
        || <[u8; 32]>::from(digest.finalize()) != pins.payload_sha256
    {
        return Err("snapshot.data changed or its digest differs from the signed pin".into());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !matches!(args.len(), 4 | 5) {
        return Err("usage: taira-verify-snapshot HEIGHT BLOCK_HEX PAYLOAD_SHA256 BYTES [SNAPSHOT_DATA] < FOUR_ROWS".into());
    }
    let pins = Pins {
        height: args[0].parse()?,
        block: fixed(&args[1])?,
        payload_sha256: fixed(&args[2])?,
        size: args[3].parse()?,
    };
    let mut rows = String::new();
    stdin().take(MAX_ROWS_BYTES + 1).read_to_string(&mut rows)?;
    if rows.len() as u64 > MAX_ROWS_BYTES {
        return Err("snapshot evidence exceeds input limit".into());
    }
    let checked = verify_rows(&pins, &rows)?;
    if let Some(file) = args.get(4) {
        check_payload(Path::new(file), &pins)?;
    }
    println!(
        "height={} block={} payload_sha256={} payload_bytes={} {} payload_verified={}",
        pins.height,
        hex::encode(pins.block),
        hex::encode(pins.payload_sha256),
        pins.size,
        checked,
        args.len() == 5
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Public four-seat metadata captured at the retained backup height.
    // The independently certified successor commits to this header.
    const MARKER: &str = "4e525430000030fb99a8d82ca1a1d21622f9b22e9a16003100000000000000faf039b48d99940e020401000000087d57000000000000220120748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239";
    const MANIFEST: &str = "0101085122bb0b0000000026252466633536393834622d326265372d343331642d383430652d323135313464313838336630204978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91087d57000000000000220120748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239200c55e052733d028f5452a1f5c1ece4a74ed9db76051d7f2a9a91033f3dcf4fb7";
    const SIGNATURES: [&str; 4] = [
        "a5a0b18da7933c3908188444dbdca53c9a002784a11a98b59b244edd97f2ea3c622ebcc2d6af7657fc9cf8ac08aa4b2b0fe0337089daa185e5aaac6e23f834f41a3d96730d51f11e0387cdd14a27d36c09246b99e9be2459a3e16da86b3a1a6b",
        "808c94a0e65809c2b542e9621b0587f5fd7d0aacabeb6e2268ec1166ee286f6a6c717e407e11c7cdd7f2155a4788050b1440a1879b30b472fa0d691e59c74ec2223f922db0da47a82fd12c8f622407b942b5b17eae602699e94acf5055008871",
        "b2d6344e3f5f1d61ae1d419d09307cac3ee2dc70b0898070cfeb397a3e9fe05a039c5a782b95bd405062fc6403f44e270db2d491326ca5c4808729e2b5f9a1c3d042a3732ff2b82d3f5c494fd13117c39f72d92ece84c35cf41e2414427f0683",
        "843eb292777fc588c160b4a63c0fedc4ec24cf9dbda692146523d070c1970b50da8409e00504912aa9856d9dd5c028891354a20f15285fa6000b0719cac1a3cc2a0506e4ec2ab4aafdaab09fe36cc7c1dc7e032c0e8a01f7e0509d893b471c9e",
    ];

    fn pins() -> Pins {
        Pins {
            height: 22_397,
            block: fixed("748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239")
                .unwrap(),
            payload_sha256: fixed(
                "b33bbeeabd5d06039cca135351500d489812ba76086f15bc821db22a6a25e070",
            )
            .unwrap(),
            size: 196_813_393,
        }
    }

    fn rows() -> String {
        use std::fmt::Write as _;
        let mut rows = String::new();
        for (i, signature) in SIGNATURES.iter().enumerate() {
            writeln!(rows, "{} {MARKER} {MANIFEST} {signature}", i + 1).unwrap();
        }
        rows
    }

    #[test]
    fn exact_taira_generation_and_fixed_origin() {
        assert!(
            verify_rows(&pins(), &rows())
                .unwrap()
                .contains("signers=2,4,3,1")
        );
        let mut corrupted = GENESIS.to_vec();
        corrupted[100] ^= 1;
        assert!(authenticate(&corrupted).is_err());
        assert!(fixed::<1>("FF").is_err());
        assert!(fixed::<1>("0").is_err());
    }

    #[test]
    fn reject_substituted_manifest_marker_and_missing_or_reused_signer() {
        let valid = rows();
        let truncated = valid.lines().take(3).collect::<Vec<_>>().join("\n");
        for altered in [
            valid.replacen(MARKER, &"00".repeat(89), 1),
            valid.replacen(MANIFEST, &"00".repeat(160), 1),
            valid.replace(SIGNATURES[1], SIGNATURES[0]),
            valid.replace(SIGNATURES[0], &"00".repeat(96)),
            truncated,
            format!("{valid}5\n"),
        ] {
            assert!(verify_rows(&pins(), &altered).is_err());
        }
    }

    #[test]
    fn reject_unrelated_checkpoint_pins() {
        let mut changed = pins();
        changed.height += 1;
        assert!(verify_rows(&changed, &rows()).is_err());
        changed = pins();
        changed.block[0] ^= 1;
        assert!(verify_rows(&changed, &rows()).is_err());
        changed = pins();
        changed.size += 1;
        assert!(verify_rows(&changed, &rows()).is_err());
        changed = pins();
        changed.payload_sha256[0] ^= 1;
        assert!(verify_rows(&changed, &rows()).is_err());
    }

    #[test]
    fn stream_local_payload_across_buffers_and_reject_mismatch() {
        // Exercise the streaming check on an existing read-only file >64 KiB.
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sumeragi/taira-adoption/1.norito");
        let mut pin = pins();
        pin.size = GENESIS.len() as u64;
        pin.payload_sha256 = Sha256::digest(GENESIS).into();
        check_payload(&file, &pin).unwrap();
        pin.payload_sha256[0] ^= 1;
        assert!(check_payload(&file, &pin).is_err());
        pin.size += 1;
        assert!(check_payload(&file, &pin).is_err());
        assert!(check_payload(file.parent().unwrap(), &pin).is_err());
    }
}
