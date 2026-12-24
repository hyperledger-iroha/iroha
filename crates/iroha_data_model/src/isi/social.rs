use super::*;
isi! {
    /// Claim a promotional reward for an active Twitter follow binding.
    #[norito_schema(name = "iroha_data_model::isi::social::ClaimTwitterFollowReward")]
    pub struct ClaimTwitterFollowReward {
        /// Binding hash (keyed) proven by the soracles feed.
        pub binding_hash: crate::oracle::KeyedHash,
    }
}
isi! {
    /// Send a reward to a Twitter handle; funds are escrowed until the binding appears.
    #[norito_schema(name = "iroha_data_model::isi::social::SendToTwitter")]
    pub struct SendToTwitter {
        /// Binding hash (keyed) for the target handle.
        pub binding_hash: crate::oracle::KeyedHash,
        /// Amount to escrow or deliver immediately.
        pub amount: iroha_primitives::numeric::Quantity,
    }
}
isi! {
    /// Cancel an existing escrow created by [`SendToTwitter`].
    #[norito_schema(name = "iroha_data_model::isi::social::CancelTwitterEscrow")]
    pub struct CancelTwitterEscrow {
        /// Binding hash (keyed) for the escrow.
        pub binding_hash: crate::oracle::KeyedHash,
    }
}
impl crate::seal::Instruction for ClaimTwitterFollowReward {}
impl crate::seal::Instruction for SendToTwitter {}
impl crate::seal::Instruction for CancelTwitterEscrow {}
super::impl_aos_decode_from_slice!(ClaimTwitterFollowReward {
    binding_hash: crate::oracle::KeyedHash,
});
super::impl_aos_decode_from_slice!(SendToTwitter {
    binding_hash: crate::oracle::KeyedHash,
    amount: iroha_primitives::numeric::Quantity,
});
super::impl_aos_decode_from_slice!(CancelTwitterEscrow {
    binding_hash: crate::oracle::KeyedHash,
});
#[cfg(test)]
mod tests {
    use super::*;
    use crate::isi::test_support::{
        assert_registry_decodes_registered_type as assert_registry_decodes, assert_slice_roundtrip,
    };
    use iroha_primitives::numeric::{Numeric, Quantity};
    use norito::core::DecodeFromSlice;
    #[derive(norito::codec::Encode)]
    struct ForgedSendToTwitter {
        binding_hash: crate::oracle::KeyedHash,
        amount: Numeric,
    }
    fn binding_hash() -> crate::oracle::KeyedHash {
        crate::oracle::KeyedHash::new("pepper-social-v1", b"pepper", b"twitter_user_123")
    }
    #[test]
    fn social_decode_from_slice_roundtrips() {
        assert_slice_roundtrip(ClaimTwitterFollowReward {
            binding_hash: binding_hash(),
        });
        assert_slice_roundtrip(SendToTwitter {
            binding_hash: binding_hash(),
            amount: Quantity::from(12_u64),
        });
        assert_slice_roundtrip(CancelTwitterEscrow {
            binding_hash: binding_hash(),
        });
    }
    #[test]
    fn negative_numeric_payload_cannot_decode_as_social_escrow_quantity() {
        let forged = ForgedSendToTwitter {
            binding_hash: binding_hash(),
            amount: Numeric::new(-1_i32, 0),
        };
        assert!(
            SendToTwitter::decode_from_slice(&forged.encode()).is_err(),
            "a negative signed payload must not decode as a social escrow quantity"
        );
    }
    #[test]
    fn social_registry_decodes_canonical_wire_ids() {
        let registry = crate::isi::InstructionRegistry::new()
            .register_with_id_slice::<ClaimTwitterFollowReward>(
                "iroha.instruction.v1::social::ClaimTwitterFollowReward",
            )
            .register_with_id_slice::<SendToTwitter>("iroha.instruction.v1::social::SendToTwitter")
            .register_with_id_slice::<CancelTwitterEscrow>(
                "iroha.instruction.v1::social::CancelTwitterEscrow",
            );
        assert_registry_decodes(
            &registry,
            ClaimTwitterFollowReward {
                binding_hash: binding_hash(),
            },
        );
        assert_registry_decodes(
            &registry,
            SendToTwitter {
                binding_hash: binding_hash(),
                amount: Quantity::from(12_u64),
            },
        );
        assert_registry_decodes(
            &registry,
            CancelTwitterEscrow {
                binding_hash: binding_hash(),
            },
        );
    }
}
