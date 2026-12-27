//! Application-owned Arena payloads for exact deposits and allocation commitments.
//!
//! These are compact Norito values, separate from the installed game interfaces
//! and storage. They carry no authority to register an adapter or move assets.

use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    game::{GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1, GAME_MAX_PARTICIPANTS_V1},
};
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

const APPLICATION_LIMIT: usize = 65_536;

/// Immutable application terms. A zero minimum permits zero deposits.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonDeserialize,
    DeriveJsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::arena::ArenaTermsV1")]
pub struct ArenaTermsV1 {
    /// Lowest exact entry amount in the session's designated asset.
    pub minimum_deposit: Quantity,
    /// Canonical application parameters covered by the manifest commitment.
    pub parameters: Vec<u8>,
}

/// Immutable wallet-approved participant payload, including the exact debit.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonDeserialize,
    DeriveJsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::arena::ArenaParticipantV1")]
pub struct ArenaParticipantV1 {
    /// Exact deposit committed in the permanent roster.
    pub deposit: Quantity,
    /// Canonical application participant data.
    pub data: Vec<u8>,
}

/// One positive award for an original participant slot.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonDeserialize,
    DeriveJsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::arena::GamePayoutAllocationV1")]
pub struct GamePayoutAllocationV1 {
    /// Permanent participant slot, assigned in admission order.
    pub slot: u8,
    /// Exact amount at the frozen asset precision.
    pub amount: Quantity,
}

/// Terminal application payload. Verification must derive the entire value from play.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonDeserialize,
    DeriveJsonSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::arena::ArenaResultV1")]
pub struct ArenaResultV1 {
    /// Positive awards in strictly increasing original slot order.
    pub allocations: Vec<GamePayoutAllocationV1>,
    /// Canonical application result committed alongside the awards.
    pub result: Vec<u8>,
}

fn decode_exact<T: Decode + Encode>(bytes: &[u8], limit: usize) -> Result<T, &'static str> {
    if bytes.is_empty() || bytes.len() > limit {
        return Err("Arena payload outside its byte limit");
    }
    let mut rest = bytes;
    let value = T::decode(&mut rest).map_err(|_| "invalid Arena payload")?;
    if !rest.is_empty() || value.encode() != bytes {
        return Err("noncanonical Arena payload");
    }
    Ok(value)
}

impl ArenaTermsV1 {
    /// Decode the exact compact payload committed in the application manifest.
    ///
    /// # Errors
    /// Rejects malformed, noncanonical or oversized terms.
    pub fn decode_exact(bytes: &[u8]) -> Result<Self, &'static str> {
        decode_exact(bytes, APPLICATION_LIMIT)
    }
}

impl ArenaParticipantV1 {
    /// Decode the exact compact payload committed in the admission body.
    ///
    /// # Errors
    /// Rejects malformed, noncanonical or oversized participant data.
    pub fn decode_exact(bytes: &[u8]) -> Result<Self, &'static str> {
        decode_exact(bytes, GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1)
    }
}

impl GamePayoutAllocationV1 {
    fn valid(&self) -> bool {
        usize::from(self.slot) < GAME_MAX_PARTICIPANTS_V1 && !self.amount.is_zero()
    }

    /// Decode one compact award independently of the enclosing result.
    ///
    /// # Errors
    /// Rejects noncanonical bytes, out-of-range slots and empty awards.
    pub fn decode_exact(bytes: &[u8]) -> Result<Self, &'static str> {
        let award: Self = decode_exact(bytes, APPLICATION_LIMIT)?;
        if !award.valid() {
            return Err("Arena award requires a valid slot and positive amount");
        }
        Ok(award)
    }
}

impl ArenaResultV1 {
    /// Decode the complete compact result and check its allocation geometry.
    /// Roster membership, precision and conservation additionally require the pool.
    ///
    /// # Errors
    /// Rejects malformed, noncanonical or oversized results and invalid awards.
    pub fn decode_exact(bytes: &[u8]) -> Result<Self, &'static str> {
        let value: Self = decode_exact(bytes, APPLICATION_LIMIT)?;
        if value.allocations.len() > GAME_MAX_PARTICIPANTS_V1
            || !value.allocations.iter().all(GamePayoutAllocationV1::valid)
            || value
                .allocations
                .windows(2)
                .any(|pair| pair[0].slot >= pair[1].slot)
        {
            return Err("Arena awards require strictly ordered slots and positive amounts");
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::json;

    #[test]
    fn compact_arena_payloads_match_shared_javascript_vectors() {
        let fixture: json::Value = json::from_str(include_str!(
            "../../../javascript/iroha_js/test/fixtures/arena-v1-codec.json"
        ))
        .unwrap();
        assert_eq!(fixture["version"].as_u64(), Some(1));
        let mut covered = std::collections::BTreeSet::new();
        for row in fixture["vectors"].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            let bytes = hex::decode(row["encoded_hex"].as_str().unwrap()).unwrap();
            macro_rules! check {
                ($ty:ty) => {{
                    let value: $ty = json::from_value(row["value"].clone()).unwrap();
                    assert_eq!(value.encode(), bytes, "{name}");
                    assert_eq!(<$ty>::decode_exact(&bytes).unwrap(), value);
                    let mut rest = bytes.as_slice();
                    assert_eq!(<$ty>::decode(&mut rest).unwrap(), value);
                    assert!(rest.is_empty());
                    let frame = norito::to_bytes(&value).unwrap();
                    assert_eq!(norito::decode_from_bytes::<$ty>(&frame).unwrap(), value);
                }};
            }
            match name {
                "ArenaTermsV1" => check!(ArenaTermsV1),
                "ArenaParticipantV1" => check!(ArenaParticipantV1),
                "GamePayoutAllocationV1" => check!(GamePayoutAllocationV1),
                "ArenaResultV1" => check!(ArenaResultV1),
                other => panic!("unexpected Arena payload {other}"),
            }
            covered.insert(name);
        }
        assert_eq!(covered.len(), 4);
    }

    #[test]
    fn exact_compact_payload_limits_include_norito_framing() {
        let mut terms = ArenaTermsV1 {
            minimum_deposit: Quantity::zero(),
            parameters: vec![42],
        };
        let mut seat = ArenaParticipantV1 {
            deposit: Quantity::one(),
            data: vec![1, 2],
        };
        let mut outcome = ArenaResultV1 {
            allocations: Vec::new(),
            result: vec![3],
        };
        macro_rules! check {
            ($ty:ty, $value:ident, $data:ident, $bound:expr) => {{
                let mut bytes = $value.encode();
                assert_eq!(<$ty>::decode_exact(&bytes).unwrap(), $value);
                assert!(<$ty>::decode_exact(&bytes[..bytes.len() - 1]).is_err());
                bytes.push(0);
                assert!(<$ty>::decode_exact(&bytes).is_err());
                let mut json = json::to_value(&$value).unwrap();
                json.as_object_mut()
                    .unwrap()
                    .insert("unexpected".into(), json::Value::Null);
                assert!(json::from_value::<$ty>(json).is_err());
                $value.$data = vec![0; $bound];
                assert!(<$ty>::decode_exact(&$value.encode()).is_err());
            }};
        }
        check!(ArenaTermsV1, terms, parameters, APPLICATION_LIMIT);
        check!(
            ArenaParticipantV1,
            seat,
            data,
            GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1
        );
        check!(ArenaResultV1, outcome, result, APPLICATION_LIMIT);
    }

    #[test]
    fn standalone_award_obeys_the_same_slot_and_quantity_limits_as_a_result() {
        let mut award = GamePayoutAllocationV1 {
            slot: 31,
            amount: Quantity::one(),
        };
        let mut bytes = award.encode();
        assert_eq!(GamePayoutAllocationV1::decode_exact(&bytes).unwrap(), award);
        bytes.push(0);
        assert!(GamePayoutAllocationV1::decode_exact(&bytes).is_err());
        award.slot = 32;
        assert!(GamePayoutAllocationV1::decode_exact(&award.encode()).is_err());
        award.slot = 0;
        award.amount = Quantity::zero();
        assert!(GamePayoutAllocationV1::decode_exact(&award.encode()).is_err());
    }

    #[test]
    fn allocation_geometry_requires_positive_unique_ordered_original_slots() {
        let mut result = ArenaResultV1 {
            allocations: (0..32)
                .map(|slot| GamePayoutAllocationV1 {
                    slot,
                    amount: Quantity::one(),
                })
                .collect(),
            result: vec![],
        };
        assert_eq!(
            ArenaResultV1::decode_exact(&result.encode()).unwrap(),
            result
        );
        result.allocations.push(GamePayoutAllocationV1 {
            slot: 32,
            amount: Quantity::one(),
        });
        assert!(ArenaResultV1::decode_exact(&result.encode()).is_err());
        result.allocations.remove(0);
        assert!(ArenaResultV1::decode_exact(&result.encode()).is_err());
        result.allocations.pop();
        result.allocations.swap(0, 1);
        assert!(ArenaResultV1::decode_exact(&result.encode()).is_err());
        result.allocations[0].slot = 1;
        assert!(ArenaResultV1::decode_exact(&result.encode()).is_err());
        result.allocations[0].slot = 0;
        result.allocations[0].amount = Quantity::zero();
        assert!(ArenaResultV1::decode_exact(&result.encode()).is_err());
    }
}
