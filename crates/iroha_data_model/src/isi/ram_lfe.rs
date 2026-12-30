//! Hidden-program RAM-LFE program-policy instructions.
use super::*;
use crate::ram_lfe::{RamLfeProgramId, RamLfeProgramPolicy};
isi! {
    /// Register a new generic RAM-LFE program policy.
    #[norito_schema(name = "iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy")]
    pub struct RegisterRamLfeProgramPolicy {
        /// Program policy record to register.
        pub policy: RamLfeProgramPolicy,
    }
}
impl crate::seal::Instruction for RegisterRamLfeProgramPolicy {}
isi! {
    /// Activate an existing RAM-LFE program policy.
    #[norito_schema(name = "iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy")]
    pub struct ActivateRamLfeProgramPolicy {
        /// Program policy identifier to activate.
        pub program_id: RamLfeProgramId,
    }
}
impl crate::seal::Instruction for ActivateRamLfeProgramPolicy {}
isi! {
    /// Deactivate an existing RAM-LFE program policy.
    #[norito_schema(name = "iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy")]
    pub struct DeactivateRamLfeProgramPolicy {
        /// Program policy identifier to deactivate.
        pub program_id: RamLfeProgramId,
    }
}
impl crate::seal::Instruction for DeactivateRamLfeProgramPolicy {}
super::impl_aos_decode_from_slice!(RegisterRamLfeProgramPolicy {
    policy: RamLfeProgramPolicy,
});
super::impl_aos_decode_from_slice!(ActivateRamLfeProgramPolicy {
    program_id: RamLfeProgramId,
});
super::impl_aos_decode_from_slice!(DeactivateRamLfeProgramPolicy {
    program_id: RamLfeProgramId,
});
#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use crate::isi::test_support::{assert_registry_decodes, assert_slice_roundtrip};
    use iroha_crypto::{
        Algorithm, Hash, KeyPair, PolicyCommitment, PublicKey, RamLfeBackend,
        RamLfeVerificationMode,
    };
    fn public_key(seed: u8) -> PublicKey {
        let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked RAM-LFE fixture keypair");
        key_pair.public_key().clone()
    }
    fn account(seed: u8) -> AccountId {
        AccountId::new(public_key(seed))
    }
    fn program_id() -> RamLfeProgramId {
        "email_retail".parse().expect("program id")
    }
    fn policy() -> RamLfeProgramPolicy {
        RamLfeProgramPolicy::new(
            program_id(),
            account(0xE1),
            RamLfeBackend::BfvProgrammedV1,
            RamLfeVerificationMode::Signed,
            PolicyCommitment {
                backend: RamLfeBackend::BfvProgrammedV1,
                policy_hash: Hash::new(b"policy"),
                public_parameters: vec![0x01, 0x02],
            },
            public_key(0xE2),
        )
        .with_note("identifier resolver")
    }
    #[test]
    fn ram_lfe_policy_decode_from_slice_roundtrips() {
        assert_slice_roundtrip(RegisterRamLfeProgramPolicy { policy: policy() });
        assert_slice_roundtrip(ActivateRamLfeProgramPolicy {
            program_id: program_id(),
        });
        assert_slice_roundtrip(DeactivateRamLfeProgramPolicy {
            program_id: program_id(),
        });
    }
    #[test]
    fn ram_lfe_policy_registry_decodes_stable_ids() {
        let registry = crate::isi::InstructionRegistry::new()
            .register_with_id_slice::<RegisterRamLfeProgramPolicy>(
                "identity::RegisterRamLfeProgramPolicy",
            )
            .register_with_id_slice::<ActivateRamLfeProgramPolicy>(
                "identity::ActivateRamLfeProgramPolicy",
            )
            .register_with_id_slice::<DeactivateRamLfeProgramPolicy>(
                "identity::DeactivateRamLfeProgramPolicy",
            );
        assert_registry_decodes(
            &registry,
            "identity::RegisterRamLfeProgramPolicy",
            RegisterRamLfeProgramPolicy { policy: policy() },
        );
        assert_registry_decodes(
            &registry,
            "identity::ActivateRamLfeProgramPolicy",
            ActivateRamLfeProgramPolicy {
                program_id: program_id(),
            },
        );
        assert_registry_decodes(
            &registry,
            "identity::DeactivateRamLfeProgramPolicy",
            DeactivateRamLfeProgramPolicy {
                program_id: program_id(),
            },
        );
    }
}
