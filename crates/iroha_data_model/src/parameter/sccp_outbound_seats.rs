//! Genesis-only BLS keys of a committee that votes with ML-DSA-65 (`specs/sccp.md` §4.2.2 G0).
//!
//! Destinations verify the BLS-normal aggregate of a committee generation. A seat that votes
//! with ML-DSA-65 has no such key in its consensus identity, so signed genesis binds one to it.

use std::sync::LazyLock;

use iroha_crypto::{Algorithm, KeyPair};
use iroha_model_base::{peer::PeerId, topology::is_valid_committee_size};
use iroha_primitives::json::Json;
use norito::json;

use super::{CustomParameter, CustomParameterId};

/// Reserved identifier of the seats. Only signed genesis writes it.
pub const PARAMETER_ID_STR: &str = "sccp_outbound_seats_v1";

/// One seat and the BLS-normal key that destinations verify for it.
#[derive(Clone, Debug, Eq, PartialEq, crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SccpOutboundSeatV1 {
    /// Consensus identity of the seat, an ML-DSA-65 key.
    pub validator: PeerId,
    /// Compressed BLS-normal public key of the seat.
    pub key: [u8; 48],
    /// BLS-normal proof of possession of `key`.
    pub proof_of_possession: [u8; 96],
}

impl SccpOutboundSeatV1 {
    /// Bind the BLS-normal `key` to the seat of `validator` and prove its possession.
    ///
    /// # Errors
    /// Rejects a key of another algorithm, and returns a failed proof.
    pub fn new(validator: PeerId, key: &KeyPair) -> Result<Self, iroha_crypto::Error> {
        let refused = || iroha_crypto::Error::BadSignature;
        let (Algorithm::BlsNormal, bytes) = key.public_key().try_to_bytes()? else {
            return Err(refused());
        };
        let proof = iroha_crypto::consensus_pop_prove(key.private_key())?;
        Ok(Self {
            validator,
            key: bytes.try_into().map_err(|_| refused())?,
            proof_of_possession: proof.try_into().map_err(|_| refused())?,
        })
    }
}

/// The custom-parameter key that holds the seats, in ascending order of their BLS keys.
pub fn parameter_id() -> &'static CustomParameterId {
    static ID: LazyLock<CustomParameterId> =
        LazyLock::new(|| PARAMETER_ID_STR.parse().expect("static parameter identity"));
    &ID
}

fn is_canonical(seats: &[SccpOutboundSeatV1]) -> bool {
    is_valid_committee_size(seats.len())
        && seats.is_sorted_by(|a, b| a.key < b.key)
        && seats.iter().enumerate().all(|(index, seat)| {
            seat.validator.public_key().try_algorithm() == Ok(Algorithm::MlDsa)
                && seats[..index]
                    .iter()
                    .all(|other| other.validator != seat.validator)
        })
}

/// Author the genesis parameter. The caller may list the seats in any order.
///
/// Core checks each proof of possession, and that the seats are those of the signed committee,
/// when genesis executes.
///
/// # Errors
/// Rejects an invalid committee size, a repeated validator or key and a validator without an
/// ML-DSA-65 key; returns the original checked JSON encoding or allocation error.
pub fn custom_parameter(
    mut seats: Vec<SccpOutboundSeatV1>,
) -> Result<CustomParameter, norito::Error> {
    seats.sort_unstable_by_key(|seat| seat.key);
    if !is_canonical(&seats) {
        return Err(norito::Error::Message(format!(
            "{PARAMETER_ID_STR} needs one ML-DSA-65 validator and one BLS key per seat"
        )));
    }
    Ok(CustomParameter::new(
        parameter_id().clone(),
        Json::try_new(seats)?,
    ))
}

/// Read the seats.
///
/// # Errors
/// Rejects a different parameter, malformed JSON, and seats that [`custom_parameter`] would
/// refuse or would write in another order.
pub fn seats(parameter: &CustomParameter) -> Result<Vec<SccpOutboundSeatV1>, json::Error> {
    if parameter.id() != parameter_id() {
        return Err(json::Error::Message(format!("expected {PARAMETER_ID_STR}")));
    }
    let seats: Vec<SccpOutboundSeatV1> = json::from_str(parameter.payload().get())?;
    if !is_canonical(&seats) {
        return Err(json::Error::Message(format!(
            "{PARAMETER_ID_STR} is not canonical"
        )));
    }
    Ok(seats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validator(seed: u8, algorithm: Algorithm) -> PeerId {
        PeerId::new(
            KeyPair::from_seed(vec![seed; 32], algorithm)
                .public_key()
                .clone(),
        )
    }

    /// Structural rows: these tests read no BLS point and no proof.
    fn rows() -> Vec<SccpOutboundSeatV1> {
        [3_u8, 1, 4, 2]
            .into_iter()
            .map(|seed| SccpOutboundSeatV1 {
                validator: validator(seed, Algorithm::MlDsa),
                key: [seed; 48],
                proof_of_possession: [seed; 96],
            })
            .collect()
    }

    fn written(rows: Vec<SccpOutboundSeatV1>) -> CustomParameter {
        CustomParameter::new(parameter_id().clone(), Json::try_new(rows).unwrap())
    }

    #[test]
    fn authored_seats_read_back_in_the_order_of_their_bls_keys() {
        let parameter = custom_parameter(rows()).unwrap();
        assert_eq!(parameter.id().name().as_ref(), PARAMETER_ID_STR);
        let mut expected = rows();
        expected.sort_by_key(|row| row.key);
        assert_eq!(seats(&parameter).unwrap(), expected);
        let foreign = CustomParameter::new("other".parse().unwrap(), parameter.payload().clone());
        assert!(seats(&foreign).is_err());
    }

    #[test]
    fn a_seat_carries_the_public_key_and_its_own_proof() {
        let key = KeyPair::from_seed(vec![7; 32], Algorithm::BlsNormal);
        let seat = SccpOutboundSeatV1::new(validator(1, Algorithm::MlDsa), &key).unwrap();
        assert_eq!(seat.key, key.public_key().try_to_bytes().unwrap().1);
        iroha_crypto::consensus_pop_verify(key.public_key(), &seat.proof_of_possession).unwrap();
        for other in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let key = KeyPair::from_seed(vec![7; 32], other);
            assert!(SccpOutboundSeatV1::new(seat.validator.clone(), &key).is_err());
        }
    }

    #[test]
    fn only_one_canonical_form_of_distinct_ml_dsa_seats_is_read() {
        let canonical = seats(&custom_parameter(rows()).unwrap()).unwrap();
        let mut same_key = canonical.clone();
        same_key[1].key = same_key[0].key;
        let mut same_validator = canonical.clone();
        same_validator[1].validator = same_validator[0].validator.clone();
        let mut bls_validator = canonical.clone();
        bls_validator[1].validator = validator(9, Algorithm::BlsNormal);
        for broken in [
            canonical[..3].to_vec(),
            Vec::new(),
            same_key,
            same_validator,
            bls_validator,
        ] {
            assert!(custom_parameter(broken.clone()).is_err(), "{broken:?}");
            assert!(seats(&written(broken)).is_err());
        }
        let mut reversed = canonical.clone();
        reversed.reverse();
        assert!(
            seats(&written(reversed)).is_err(),
            "another order is another text"
        );
        let text = written(canonical).payload().get().clone();
        for invalid in [
            "null".to_owned(),
            "{}".to_owned(),
            text.replacen("\"key\"", "\"extra\":1,\"key\"", 1),
        ] {
            let parameter =
                CustomParameter::new(parameter_id().clone(), invalid.parse::<Json>().unwrap());
            assert!(seats(&parameter).is_err(), "{invalid}");
        }
    }
}
