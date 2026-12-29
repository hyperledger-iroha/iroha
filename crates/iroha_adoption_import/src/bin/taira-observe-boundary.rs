//! Observe the two surviving public attestations at the Taira foundation.
//!
//! No install path. These two attestations are not the four-seat backup
//! certificate. Check the full archive separately with taira-verify-history.
//! Pass `PROOF_DIR` containing the original `1.norito`. Supply stdin with
//! the 4 identical Kura marker lines then the active and pre-upgrade
//! manifest/signature pairs in hex. Nothing here selects a signing key or
//! overrides Kura's durable floor or a node's native snapshot checks.

use iroha_crypto::{HashOf, Signature};
use iroha_data_model::{block::BlockHeader, sumeragi_finality::taira_history::TairaOriginV1};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    io::{Read, stdin},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[path = "support/taira_genesis.rs"]
mod taira_genesis;
use taira_genesis::ORIGIN;
const BLOCK: &str = "9a8febac85ddc17b5d13dac92ffacec7e40544839b461a551d095aeade7e6229";
const MARKER: &str = "3211e7edd243e1359ef486ac5a0254dbba6b0ae8514a73ef2aeafecc61d26b3a";
const MANIFEST: &str = "9246adf506119240016194c04272e4d067286f63142780a4c2a293ef089116c0";
const PAYLOAD: &str = "bb61dea4d64103614a38f46b131dfafbddc0181539ebd2d45e6ef48d0f083bf7";
const SIGNATURES: [&str; 2] = [
    "631cff9fcd5d494d94b8a35e0a476b0cd3edd2f2ce0e618b67d94e877d00f122",
    "087feb337769edc4ca5cdcad9a9134b5ee2cc11124793f10b27d2286219b3584",
];

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_core::kura::RuntimeHistoryBoundaryV1")]
struct RuntimeHistoryBoundaryV1 {
    version: u32,
    genesis: HashOf<BlockHeader>,
    height: u64,
    block_hash: HashOf<BlockHeader>,
}

fn pinned<const N: usize>(line: Option<&str>, expected: &str) -> Result<[u8; N]> {
    let mut value = [0u8; N];
    hex::decode_to_slice(line.ok_or("incomplete input")?, &mut value)?;
    if hex::encode(Sha256::digest(value)) != expected {
        return Err("different retained evidence".into());
    }
    Ok(value)
}

fn attestations(text: &str) -> Result<[(Signature, [u8; 32]); 2]> {
    let mut lines = text.lines();
    for _ in 0..4 {
        let marker = pinned::<120>(lines.next(), MARKER)?;
        let boundary: RuntimeHistoryBoundaryV1 = norito::decode_canonical_with_limits(
            &marker,
            norito::canonical_decode_limits(marker.len()),
        )?;
        if norito::encode_canonical(&boundary)? != marker
            || boundary.version != 1
            || boundary.height != 5527
            || hex::encode(boundary.genesis.as_ref()) != ORIGIN
            || hex::encode(boundary.block_hash.as_ref()) != BLOCK
        {
            return Err("different Kura boundary".into());
        }
    }
    let mut next = |expected: &str| -> Result<(Signature, [u8; 32])> {
        let manifest = pinned::<160>(lines.next(), MANIFEST)?;
        if hex::encode(&manifest[51..83]) != ORIGIN
            || manifest[84..92] != 5527u64.to_le_bytes()
            || hex::encode(&manifest[95..127]) != BLOCK
            || manifest[3..11] != 54_838_605u64.to_le_bytes()
        {
            return Err("different foundation manifest".into());
        }
        let signature = Signature::try_from_bytes(&pinned::<96>(lines.next(), expected)?)?;
        let digest = Sha256::new()
            .chain_update(b"iroha:snapshot-bundle:v1\0")
            .chain_update(hex::decode(PAYLOAD)?)
            .chain_update(Sha256::digest(manifest))
            .finalize();
        Ok((signature, digest.into()))
    };
    let attestations = [next(SIGNATURES[0])?, next(SIGNATURES[1])?];
    if lines.next().is_some() {
        return Err("unexpected trailing evidence".into());
    }
    Ok(attestations)
}

fn inspect(origin: &TairaOriginV1, text: &str) -> Result<[usize; 2]> {
    let mut signers = [0; 2];
    for (signer, (signature, digest)) in signers.iter_mut().zip(attestations(text)?) {
        let mut matches = origin
            .validators()
            .iter()
            .enumerate()
            .filter(|(_, v)| signature.verify(&v.public_key, &digest).is_ok());
        *signer = matches.next().ok_or("invalid foundation signature")?.0 + 1;
        if matches.next().is_some() {
            return Err("ambiguous foundation signer".into());
        }
    }
    if signers[0] == signers[1] {
        return Err("expected two distinct original signers".into());
    }
    Ok(signers)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(proof_dir), None) = (args.next(), args.next()) else {
        return Err("usage: taira-observe-boundary PROOF_DIR < EIGHT_ROWS".into());
    };
    let origin = taira_genesis::read(Path::new(&proof_dir))?;
    let mut rows = String::new();
    stdin().take(4097).read_to_string(&mut rows)?;
    if rows.len() > 4096 {
        return Err("oversized input".into());
    }
    let [current, retired] = inspect(&origin, &rows)?;
    println!(
        "height=5527 block={BLOCK} payload={PAYLOAD} markers=4 signer_active={current} signer_retired={retired} backup_quorum=false live_authority=false"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{attestations, inspect, taira_genesis};

    // Only the public canonical marker, manifest and two BLS attestations.
    const MARKER: &str = "4e5254300000f31206c2e69ecccd1000f6d8e90cc04a0050000000000000008765f8e4afa62ca5020401000000204978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91089715000000000000209a8febac85ddc17b5d13dac92ffacec7e40544839b461a551d095aeade7e6229";
    const MANIFEST: &str = "0101084dc544030000000026252466633536393834622d326265372d343331642d383430652d323135313464313838336630204978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d910897150000000000002201209a8febac85ddc17b5d13dac92ffacec7e40544839b461a551d095aeade7e6229200c55e052733d028f5452a1f5c1ece4a74ed9db76051d7f2a9a91033f3dcf4fb7";
    const ACTIVE: &str = "abc23740371b3df915490825dc4f69276799013771435e4a843f00bf6e70d60324ce33dcce5262762945cec36d82fe9a139897623448d6054495bb3720f002a62413c845c42e54d216b793aa87d06eedeb38e6a5ae195931b594eeca40375e75";
    const RETIRED: &str = "91716c5e25b1082ddb6f909cfb0d71896e0cbc2b6408e73b941bc6eca66e8c4bf9d6d342f2215726f253f0e59da0c3ca059fa21777eb2dd0e1e1118aac37cac2803371ef9d279083050893691474e85d73fa5da6a38695962e0accb534ac7a82";
    const LINES: [&str; 8] = [
        MARKER, MARKER, MARKER, MARKER, MANIFEST, ACTIVE, MANIFEST, RETIRED,
    ];

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn matches_original_roster_positions() {
        let origin = taira_genesis::read(&taira_genesis::archive()).unwrap();
        assert_eq!(inspect(&origin, &LINES.join("\n")).unwrap(), [2, 1]);
    }

    #[test]
    fn refuses_substitution_truncation_and_trailing_data() {
        assert!(attestations(&LINES.join("\n")).is_ok());
        for i in 0..LINES.len() {
            let mut rows = LINES;
            rows[i] = &rows[i][2..];
            assert!(attestations(&rows.join("\n")).is_err());
            let mut original = LINES;
            let modified = format!("ff{}", &original[i][2..]);
            original[i] = &modified;
            assert!(attestations(&original.join("\n")).is_err());
        }
        assert!(attestations(&LINES[..7].join("\n")).is_err());
        assert!(attestations(&format!("{}\n{}", LINES.join("\n"), ACTIVE)).is_err());
    }

    #[test]
    fn refuses_duplicate_or_reordered_signers() {
        let mut duplicate = LINES;
        duplicate[7] = ACTIVE;
        assert!(attestations(&duplicate.join("\n")).is_err());
        let mut swapped = LINES;
        swapped.swap(5, 7);
        assert!(attestations(&swapped.join("\n")).is_err());
    }
}
