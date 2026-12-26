//! Instructions of the typed Kaigi session module (`crate::kaigi::session`).
//!
//! Creating, joining, leaving and ending a call keep their first instructions
//! ([`crate::isi::kaigi`]). The six here add what those do not cover: a media key per member,
//! payment for acknowledged service, and removal of closed calls.

use super::*;
use crate::kaigi::{
    KaigiId,
    session::{KaigiMediaKeyIdV1, KaigiTariffV1, KaigiUsageVoucherV1},
};
use iroha_crypto::Hash;
use iroha_primitives::numeric::Quantity;

isi! {
    /// Name, replace or withdraw the signer's media key in one call.
    ///
    /// The signer must hold a live seat or be the host. Every change starts a new roster epoch,
    /// so peers establish new media keys.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::SetKaigiMediaKeyV1")]
    pub struct SetKaigiMediaKeyV1 {
        /// Call in which the key signs media handshakes.
        pub call_id: KaigiId,
        /// Hash of the public key, or `None` to stop taking part in media.
        #[norito(required)]
        pub media_key: Option<KaigiMediaKeyIdV1>,
    }
}
impl crate::seal::Instruction for SetKaigiMediaKeyV1 {}
impl SetKaigiMediaKeyV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.media_key.set.v1";

    /// Vouch for `media_key` in `call_id`.
    #[must_use]
    pub fn install(call_id: KaigiId, media_key: &iroha_crypto::PublicKey) -> Self {
        Self {
            call_id,
            media_key: Some(KaigiMediaKeyIdV1::new(media_key)),
        }
    }

    /// Withdraw the signer's media key from `call_id`.
    #[must_use]
    pub const fn withdraw(call_id: KaigiId) -> Self {
        Self {
            call_id,
            media_key: None,
        }
    }
}

isi! {
    /// Set what the host charges for the call.
    ///
    /// Only the host can set it, and only once. Members agree to it one by one, when they pay a
    /// deposit that repeats it.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::SetKaigiTariffV1")]
    pub struct SetKaigiTariffV1 {
        /// Call that the tariff applies to.
        pub call_id: KaigiId,
        /// Price, asset and claim window.
        pub tariff: KaigiTariffV1,
    }
}
impl crate::seal::Instruction for SetKaigiTariffV1 {}
impl SetKaigiTariffV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.tariff.set.v1";
}

isi! {
    /// Set money aside to pay for service in one call.
    ///
    /// This is the member's payment authorization. The host can be paid at most `amount`, only
    /// at `tariff`, and only for service that `voucher_key` acknowledged. A second instruction
    /// with the same voucher key adds to the open deposit.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::FundKaigiUsageV1")]
    pub struct FundKaigiUsageV1 {
        /// Call the member takes part in.
        pub call_id: KaigiId,
        /// Run of the call the member means. A later run under the same name is refused.
        pub instance: Hash,
        /// Tariff the member agrees to. Any other stored tariff is refused.
        pub tariff: KaigiTariffV1,
        /// Ed25519 key that will sign the member's vouchers.
        #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
        pub voucher_key: [u8; 32],
        /// Amount to move from the signer into custody.
        pub amount: Quantity,
    }
}
impl crate::seal::Instruction for FundKaigiUsageV1 {}
impl FundKaigiUsageV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.usage.fund.v1";
}

isi! {
    /// Pay the host for service a member acknowledged.
    ///
    /// Anyone can submit it, because the voucher decides who is paid and how much. The payment
    /// is the price of the voucher's cumulative time, less what was paid before. It is limited
    /// by the deposit and by the time the ledger saw the member in the call.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::ClaimKaigiUsageV1")]
    pub struct ClaimKaigiUsageV1 {
        /// Call that holds the deposit.
        pub call_id: KaigiId,
        /// The member's newest acknowledgement.
        pub voucher: KaigiUsageVoucherV1,
    }
}
impl crate::seal::Instruction for ClaimKaigiUsageV1 {}
impl ClaimKaigiUsageV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.usage.claim.v1";
}

isi! {
    /// Send the rest of a deposit back to the member who paid it, and close the deposit.
    ///
    /// The host can do this at any time, which gives up later claims. Anyone can do it once the
    /// claim window has passed after the member left or the call closed.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::RefundKaigiUsageV1")]
    pub struct RefundKaigiUsageV1 {
        /// Call that holds the deposit.
        pub call_id: KaigiId,
        /// Original account of the member who paid.
        pub payer: crate::account::AccountId,
    }
}
impl crate::seal::Instruction for RefundKaigiUsageV1 {}
impl RefundKaigiUsageV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.usage.refund.v1";
}

isi! {
    /// Remove a bounded part of a call that was closed at least
    /// [`KAIGI_CLOSED_RETENTION_MS_V1`](crate::kaigi::session::KAIGI_CLOSED_RETENTION_MS_V1) ago.
    ///
    /// Anyone can submit it. Each instruction removes at most
    /// [`KAIGI_PRUNE_SEATS_V1`](crate::kaigi::session::KAIGI_PRUNE_SEATS_V1) seat rows. The
    /// header goes last, once no seat and no open deposit is left.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::kaigi_session::PruneKaigiV1")]
    pub struct PruneKaigiV1 {
        /// Closed call to remove.
        pub call_id: KaigiId,
    }
}
impl crate::seal::Instruction for PruneKaigiV1 {}
impl PruneKaigiV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.kaigi.prune.v1";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{account::AccountId, kaigi::session::KaigiUsageVoucherBodyV1};
    use core::num::NonZeroU64;
    use iroha_crypto::{Algorithm, KeyPair};

    fn roundtrip<T>(instruction: T, wire_id: &str)
    where
        T: Instruction + Clone + PartialEq + core::fmt::Debug + Into<InstructionBox>,
        T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
        T: norito::json::JsonSerialize + norito::json::JsonDeserialize,
    {
        let boxed: InstructionBox = instruction.clone().into();
        assert_eq!(crate::isi::instruction_wire_id(&boxed), Some(wire_id));
        let bytes = norito::encode_canonical(&instruction).expect("encode");
        assert_eq!(
            norito::decode_canonical::<T>(&bytes).expect("decode"),
            instruction
        );
        let json = norito::json::to_json(&instruction).expect("JSON");
        assert_eq!(
            norito::json::from_str::<T>(&json).expect("JSON decode"),
            instruction
        );
    }

    #[test]
    fn session_instructions_roundtrip_through_their_wire_ids() {
        let key = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
        let payer = AccountId::new(key.public_key().clone());
        let call_id = KaigiId::new(
            iroha_model_base::domain::DomainId::try_new("kaigi", "universal").expect("domain"),
            "standup".parse().expect("name"),
        );
        let tariff = KaigiTariffV1 {
            asset: crate::asset::AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::try_new("kaigi", "universal").expect("domain"),
                "credit".parse().expect("name"),
            ),
            price_per_minute: Quantity::one(),
            claim_window_ms: 600_000,
        };
        let voucher = KaigiUsageVoucherBodyV1 {
            network: crate::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"network")),
            ),
            instance: Hash::new(b"instance"),
            payer: payer.clone(),
            serial: 0,
            cumulative_ms: NonZeroU64::MIN,
        }
        .sign(key.private_key())
        .expect("voucher");
        roundtrip(
            SetKaigiMediaKeyV1::install(call_id.clone(), key.public_key()),
            SetKaigiMediaKeyV1::WIRE_ID,
        );
        roundtrip(
            SetKaigiMediaKeyV1::withdraw(call_id.clone()),
            SetKaigiMediaKeyV1::WIRE_ID,
        );
        roundtrip(
            SetKaigiTariffV1 {
                call_id: call_id.clone(),
                tariff: tariff.clone(),
            },
            SetKaigiTariffV1::WIRE_ID,
        );
        roundtrip(
            FundKaigiUsageV1 {
                call_id: call_id.clone(),
                instance: Hash::new(b"instance"),
                tariff,
                voucher_key: [5; 32],
                amount: Quantity::one(),
            },
            FundKaigiUsageV1::WIRE_ID,
        );
        roundtrip(
            ClaimKaigiUsageV1 {
                call_id: call_id.clone(),
                voucher,
            },
            ClaimKaigiUsageV1::WIRE_ID,
        );
        roundtrip(
            RefundKaigiUsageV1 {
                call_id: call_id.clone(),
                payer,
            },
            RefundKaigiUsageV1::WIRE_ID,
        );
        roundtrip(PruneKaigiV1 { call_id }, PruneKaigiV1::WIRE_ID);
    }
}
