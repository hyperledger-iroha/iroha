//! Governed SCCP exposure accounting. Each deployment revision has its own counters.

use super::{light_client::SccpLcPointV1, reconciliation::SccpReconciliationRatioV1};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize, bridge::SccpNetworkV1};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

/// Injective, numeric snapshot key for a destination and its immutable revision.
pub const fn risk_key(network: SccpNetworkV1, revision: u32) -> u64 {
    ((network.domain_id() as u64) << 32) | revision as u64
}

/// The authenticated source frontier and liability-clock challenge period.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(no_fast_from_json)]
#[norito(decode_from_slice)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sccp::risk::SccpProofWindowV1")]
pub struct SccpProofWindowV1 {
    /// Finalized source point used to bound proof admission.
    pub source: SccpLcPointV1,
    /// Reinitialization invalidates a pending challenge period.
    pub light_client_revision: u64,
    /// Liability time when this point was fixed.
    pub start_lc: u64,
    /// Required proof submission interval in liability milliseconds.
    pub window_ms: u64,
    /// Independent refund rate only if even priority claims exceed backing.
    #[norito(required)]
    pub refund_shortfall: Option<SccpReconciliationRatioV1>,
}

/// Per-deployment obligations and conservative trailing-day release accounting.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(no_fast_from_json)]
#[norito(decode_from_slice)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sccp::risk::SccpRiskV1")]
pub struct SccpRiskV1 {
    /// Highest rotation proven on the deployment and matched to Taira's original result.
    /// A clean-history decision still governs any increase of the forgery floor.
    #[norito(required)]
    pub proven_rotation: Option<super::deployment::SccpCommitteePinV1>,
    /// Light-client governance revision that authenticated this rotation, or zero without a pin.
    /// A replacement must authenticate its own evidence before any live progress review.
    pub rotation_client_revision: u64,
    /// Light-client revision that last proved a frozen void. Zero until proved.
    /// Reauthentication after recovery never credits another refund.
    pub frozen_void_client_revision: u64,
    /// Sum of unpaid, authenticated burn claims in Taira units.
    #[norito(json = "crate::json_helpers::u128_string")]
    pub pending_inbound_amount: u128,
    /// Latest deadline of any outbound, including a bounce.
    pub latest_deadline_ms: u64,
    /// Highest authenticated event finality height, including proofs ahead of the local head.
    pub latest_verified_height: u64,
    /// The challenge period, if a finalized frontier has been observed.
    #[norito(required)]
    pub proof_window: Option<SccpProofWindowV1>,
    /// Liability day of the latest release.
    pub release_day: u64,
    /// Gross released value this day, without netting deposits.
    #[norito(json = "crate::json_helpers::u128_string")]
    pub released_today: u128,
    /// Gross value for the entire preceding day, conservatively counted.
    #[norito(json = "crate::json_helpers::u128_string")]
    pub released_previous: u128,
}

/// JSON codec for the optional, exact pending refund row in the authenticated read API.
pub mod pending_refund_json {
    use crate::json_helpers::u128_string;
    use norito::json::{self, BoundedJsonError, JsonWriteSink, Parser};

    /// Emit a decimal string when the row is present, or literal null for absence.
    #[allow(clippy::ref_option)] // Norito supplies a reference to the complete field.
    pub fn serialize(value: &Option<u128>, out: &mut String) {
        match value {
            Some(amount) => u128_string::serialize(amount, out),
            None => out.push_str("null"),
        }
    }

    /// Emit exactly the same representation on the bounded query path.
    #[allow(clippy::ref_option)] // Norito supplies a reference to the complete field.
    pub fn serialize_bounded(
        value: &Option<u128>,
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        match value {
            Some(amount) => u128_string::serialize_bounded(amount, out),
            None => out.push_str("null"),
        }
    }

    /// Reject noncanonical spellings, including JSON numbers and leading zeroes.
    /// # Errors
    /// Returns the original JSON error on malformed or out-of-range amounts.
    pub fn deserialize(parser: &mut Parser<'_>) -> Result<Option<u128>, json::Error> {
        parser.skip_ws();
        if parser.try_consume_null()? {
            return Ok(None);
        }
        u128_string::deserialize(parser).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn risk_keys_and_accounting_roundtrip() {
        assert_ne!(
            risk_key(SccpNetworkV1::EthereumMainnet, u32::MAX),
            risk_key(SccpNetworkV1::TonMainnet, u32::MAX)
        );
        let value = SccpRiskV1 {
            proven_rotation: Some(super::super::deployment::SccpCommitteePinV1 {
                generation: 2,
                committee_root: [8; 32],
                start_height: 77,
                until_ms: 1_000_000,
            }),
            rotation_client_revision: 1,
            frozen_void_client_revision: 3,
            pending_inbound_amount: u128::MAX,
            latest_deadline_ms: 44,
            latest_verified_height: 1,
            proof_window: Some(SccpProofWindowV1 {
                source: SccpLcPointV1 {
                    source_height: 1,
                    block_hash: [7; 32],
                    source_time_ms: 50,
                },
                light_client_revision: 1,
                start_lc: 2,
                window_ms: 7,
                refund_shortfall: None,
            }),
            release_day: 1,
            released_today: 3,
            released_previous: 4,
        };
        let bytes = value.encode();
        assert_eq!(SccpRiskV1::decode(&mut &bytes[..]).unwrap(), value);
        assert_eq!(
            norito::json::from_str::<SccpRiskV1>(&norito::json::to_json(&value).unwrap()).unwrap(),
            value
        );
    }
}
