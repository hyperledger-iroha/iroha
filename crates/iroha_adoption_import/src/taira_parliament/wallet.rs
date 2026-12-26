//! Check the two immutable originals from Taira blocks 47 and 48 at height 22,412.
//! The proof covers these records only. It cannot establish mutable wallet balances.

use iroha_data_model::{
    kagemusha::KagemushaWalletLedgerKeyV1 as Key, sumeragi_finality::keyed_state::StateKeyV1,
};
use norito::codec::{decode_adaptive, encode_adaptive};

use super::{Error, Result, hash, proofs};

const SCHEME: &str = "b4c7d928684aa6b9fb715f6e67615a251b6dc0b40befdafc473d7f2c1874cddc";
const ASSET: &str = "4370a5fdc090d96cb356b97ac5174fab3dd6e696baf946f1e5cb3a16fdff750a";
const REGISTER_SHA: &str = "36f7e8f4a06f2d4b23e9dad4c5bcd5c53441bc41f52e462202fc1dbd35a4531a";
const INSTALL_SHA: &str = "8444ebac9092da153e349a30c5dead9a990d74996876b96fade0d22dce55c627";

fn originals() -> Result<[(Key, usize, &'static str); 2]> {
    let (mut scheme, mut asset) = ([0; 32], [0; 32]);
    hex::decode_to_slice(SCHEME, &mut scheme).map_err(|_| Error::Record)?;
    hex::decode_to_slice(ASSET, &mut asset).map_err(|_| Error::Record)?;
    Ok([
        (
            Key::from_parts(1, scheme, asset, [0; 32]),
            370,
            REGISTER_SHA,
        ),
        (
            Key::from_parts(14, scheme, scheme, [0; 32]),
            479_509,
            INSTALL_SHA,
        ),
    ])
}

fn check_record(
    position: &StateKeyV1,
    value: &[u8],
    (key, len, digest): (Key, usize, &str),
) -> Result<()> {
    if position.table != "world.kagemusha_wallet_ledger" || position.key != encode_adaptive(&key) {
        return Err(Error::Selection);
    }
    let bytes: Vec<u8> = decode_adaptive(value).map_err(|_| Error::Record)?;
    if bytes.len() != len || hash(&bytes) != digest || encode_adaptive(&bytes) != value {
        return Err(Error::Record);
    }
    Ok(())
}

pub(super) fn verify(wire: &[u8]) -> Result<()> {
    let proof = proofs::WALLET.authenticate(wire)?;
    let expected = originals()?;
    if proof.rows.len() != expected.len() {
        return Err(Error::Selection);
    }
    for (row, original) in proof.rows.iter().zip(expected) {
        check_record(
            &row.position,
            row.value.as_deref().ok_or(Error::Record)?,
            original,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taira_parliament::ProofError;

    #[test]
    fn wallet_proof_requires_the_original_frame_and_both_ledger_keys() {
        let [registration, installation] = originals().unwrap();
        let (kind, scheme, asset, entry) = registration.0.components();
        assert_eq!((kind, entry), (1, [0; 32]));
        assert_eq!(hex::encode(scheme), SCHEME);
        assert_eq!(hex::encode(asset), ASSET);
        assert_eq!(installation.0.components(), (14, scheme, scheme, [0; 32]));
        assert_eq!(
            verify(&vec![0; 482_086]),
            Err(Error::Proof(ProofError::Original))
        );
    }

    #[test]
    fn wallet_records_bind_key_and_exact_canonical_value() {
        let [registration, installation] = originals().unwrap();
        let mut position = StateKeyV1 {
            table: "world.kagemusha_wallet_ledger".into(),
            key: encode_adaptive(&registration.0),
        };
        let bytes = vec![1_u8, 2, 3];
        let digest = hash(&bytes);
        let expected = (registration.0, bytes.len(), digest.as_str());
        let mut value = encode_adaptive(&bytes);
        assert_eq!(check_record(&position, &value, expected), Ok(()));
        assert_eq!(
            check_record(&position, &value, registration),
            Err(Error::Record)
        );
        assert_eq!(
            check_record(&position, &encode_adaptive(&vec![1_u8, 2, 4]), expected),
            Err(Error::Record)
        );
        value.push(0);
        assert_eq!(
            check_record(&position, &value, expected),
            Err(Error::Record)
        );
        position.key = encode_adaptive(&installation.0);
        assert_eq!(
            check_record(&position, &value, expected),
            Err(Error::Selection)
        );
    }
}
