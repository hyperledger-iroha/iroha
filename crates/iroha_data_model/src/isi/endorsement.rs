use super::*;
/// Register a domain endorsement committee.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    getset::Getters,
    Decode,
    Encode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[getset(get = "pub")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::endorsement::RegisterDomainCommittee")]
pub struct RegisterDomainCommittee {
    /// Committee configuration to register.
    pub committee: crate::nexus::DomainCommittee,
}
/// Set or replace the endorsement policy for a domain.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    getset::Getters,
    Decode,
    Encode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[getset(get = "pub")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::endorsement::SetDomainEndorsementPolicy")]
pub struct SetDomainEndorsementPolicy {
    /// Domain requiring endorsements.
    pub domain: iroha_model_base::domain::DomainId,
    /// Policy to apply.
    pub policy: crate::nexus::DomainEndorsementPolicy,
}
/// Submit an endorsement for a protected domain.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    getset::Getters,
    Decode,
    Encode,
    IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[getset(get = "pub")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::endorsement::SubmitDomainEndorsement")]
pub struct SubmitDomainEndorsement {
    /// Endorsement to validate and record.
    pub endorsement: crate::nexus::DomainEndorsement,
}
impl crate::seal::Instruction for RegisterDomainCommittee {}
impl crate::seal::Instruction for SetDomainEndorsementPolicy {}
impl crate::seal::Instruction for SubmitDomainEndorsement {}
super::impl_aos_decode_from_slice!(RegisterDomainCommittee {
    committee: crate::nexus::DomainCommittee,
});
super::impl_aos_decode_from_slice!(SetDomainEndorsementPolicy {
    domain: iroha_model_base::domain::DomainId,
    policy: crate::nexus::DomainEndorsementPolicy,
});
super::impl_aos_decode_from_slice!(SubmitDomainEndorsement {
    endorsement: crate::nexus::DomainEndorsement,
});
#[cfg(test)]
mod tests {
    use super::*;
    use crate::isi::test_support::{assert_registry_decodes, assert_slice_roundtrip};
    use crate::nexus::{
        DOMAIN_ENDORSEMENT_VERSION_V1, DomainCommittee, DomainEndorsement, DomainEndorsementPolicy,
        DomainEndorsementScope, DomainEndorsementSignature,
    };
    use iroha_crypto::{Algorithm, Hash, KeyPair, PublicKey};
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::metadata::Metadata;
    fn key_pair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked endorsement ISI fixture keypair")
    }
    fn public_key(seed: u8) -> PublicKey {
        key_pair(seed).public_key().clone()
    }
    fn domain_id() -> DomainId {
        DomainId::try_new("wonderland", "universal").expect("domain id")
    }
    fn committee() -> DomainCommittee {
        DomainCommittee {
            committee_id: "retail".to_owned(),
            members: vec![public_key(0x91), public_key(0x92)],
            quorum: 2,
            metadata: Metadata::default(),
        }
    }
    fn policy() -> DomainEndorsementPolicy {
        DomainEndorsementPolicy {
            committee_id: "retail".to_owned(),
            max_endorsement_age: 100,
            required: true,
        }
    }
    fn endorsement() -> DomainEndorsement {
        let signer = key_pair(0x93);
        let mut endorsement = DomainEndorsement {
            version: DOMAIN_ENDORSEMENT_VERSION_V1,
            domain_id: domain_id(),
            committee_id: "retail".to_owned(),
            statement_hash: Hash::new(b"wonderland@universal"),
            issued_at_height: 10,
            expires_at_height: 110,
            scope: DomainEndorsementScope {
                dataspace: None,
                block_start: Some(10),
                block_end: Some(110),
            },
            signatures: Vec::new(),
            metadata: Metadata::default(),
        };
        let body_hash = endorsement.body_hash();
        endorsement.signatures.push(DomainEndorsementSignature {
            signer: signer.public_key().clone(),
            signature: iroha_crypto::Signature::try_new(signer.private_key(), body_hash.as_ref())
                .expect("checked domain endorsement ISI fixture signature"),
        });
        endorsement
    }
    #[test]
    fn endorsement_decode_from_slice_roundtrips() {
        assert_slice_roundtrip(RegisterDomainCommittee {
            committee: committee(),
        });
        assert_slice_roundtrip(SetDomainEndorsementPolicy {
            domain: domain_id(),
            policy: policy(),
        });
        assert_slice_roundtrip(SubmitDomainEndorsement {
            endorsement: endorsement(),
        });
    }
    #[test]
    fn endorsement_registry_decodes_stable_ids() {
        let registry = crate::isi::InstructionRegistry::new()
            .register_with_id_slice::<RegisterDomainCommittee>("nexus::RegisterDomainCommittee")
            .register_with_id_slice::<SetDomainEndorsementPolicy>(
                "nexus::SetDomainEndorsementPolicy",
            )
            .register_with_id_slice::<SubmitDomainEndorsement>("nexus::SubmitDomainEndorsement");
        assert_registry_decodes(
            &registry,
            "nexus::RegisterDomainCommittee",
            RegisterDomainCommittee {
                committee: committee(),
            },
        );
        assert_registry_decodes(
            &registry,
            "nexus::SetDomainEndorsementPolicy",
            SetDomainEndorsementPolicy {
                domain: domain_id(),
                policy: policy(),
            },
        );
        assert_registry_decodes(
            &registry,
            "nexus::SubmitDomainEndorsement",
            SubmitDomainEndorsement {
                endorsement: endorsement(),
            },
        );
    }
}

#[cfg(test)]
mod frame_owner_identity_tests {
    //! Frame roots observed in the original codec before the identity cutover.

    #[test]
    fn captured_frame_owner_identities() {
        crate::frame_owner_identity_tests::assert_bidirectional::<super::RegisterDomainCommittee>(
            "iroha_data_model::isi::endorsement::RegisterDomainCommittee",
        );
        crate::frame_owner_identity_tests::assert_bidirectional::<super::SetDomainEndorsementPolicy>(
            "iroha_data_model::isi::endorsement::SetDomainEndorsementPolicy",
        );
        crate::frame_owner_identity_tests::assert_bidirectional::<super::SubmitDomainEndorsement>(
            "iroha_data_model::isi::endorsement::SubmitDomainEndorsement",
        );
    }
}
