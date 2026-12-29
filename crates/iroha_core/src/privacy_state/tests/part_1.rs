use std::str::FromStr as _;

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::privacy::{
    BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1, BOOTLE_LANTERN_RING_DEGREE_V1,
    BootleLanternAllowedAttributeValuesV1, BootleLanternIssuerPolicyLifecycleV1,
    BootleLanternIssuerPublicMatrixV1, BootleLanternPolynomialV1, PrivacyActiveLifecycleV1,
    PrivacyAttributeDigestV1, PrivacyBootleLanternIssuerPolicyDigestV1,
    PrivacyCertificateKeyDigestV1, PrivacyChallengeV1, PrivacyCommitmentV1,
    PrivacyConsensusLimitsV1, PrivacyEngineManifestDigestV1, PrivacyIssuerIdV1,
    PrivacyIssuerRegistryPolicyNamespaceV1, PrivacyNamespaceScopeV1, PrivacyParameterDigestV1,
    PrivacyParameterIdV1, PrivacyParameterNamespaceV1, PrivacyPolicyDigestV1, PrivacyPolicyIdV1,
    PrivacyPoolIdV1, PrivacyPoolNamespaceV1, PrivacyProposedLifecycleV1,
    PrivacyProtocolLifecycleV1, PrivacyRetiredLifecycleV1, PrivacyRootV1,
    PrivacyStatementContextV1, PrivacyStatementSchemaDigestV1, PrivacySuspendedLifecycleV1,
    PrivacyTransactionIntentDigestV1, PrivacyTrustAnchorNamespaceV1,
    PrivacyTrustAnchorPolicyNamespaceV1, PrivacyVegaIssuerRecordDigestV1,
    PrivacyVegaMdlDigestAlgorithmV1, PrivacyVegaMdlNamespaceV1, PrivacyVegaMdlSignatureAlgorithmV1,
    PrivacyVerifierDigestV1, PrivacyX509CrlDerDigestV1, PrivacyX509CrlIssuerSpkiDigestV1,
    PrivacyX509ExtendedKeyUsageV1, PrivacyX509KeyUsageV1, PrivacyX509TrustStoreDigestV1,
    PrivacyZkAcePolicyLifecycleV1, PrivacyZkAcePolicyRecordDigestV1, PrivacyZkAcePolicyRecordV1,
    PrivacyZkAmsKeyImageV1, PrivacyZkAmsRegistryIdV1, PrivacyZkX509CertificatePolicyRecordDigestV1,
    PrivacyZkX509CrlRecordDigestV1, PrivacyZkX509CrlRecordV1, PrivacyZkX509DisclosedAttributeV1,
    PrivacyZkX509TrustAnchorRecordDigestV1,
};
use iroha_data_model::{
    ChainId, account::AccountId, asset::AssetDefinitionId, domain::DomainId, name::Name,
};
use mv::{json::JsonKeyCodec, storage::Storage};
use p256::{ProjectivePoint, Scalar, elliptic_curve::Group};

use super::*;

fn nonzero(byte: u8) -> [u8; 32] {
    [byte; 32]
}

fn p256_point(multiple: u64) -> PrivacyP256PointV1 {
    let compressed = crate::privacy_engines::p256::CompressedPointV1::from_projective(
        ProjectivePoint::generator() * Scalar::from(multiple),
    )
    .expect("non-zero generator multiple");
    PrivacyP256PointV1::new(*compressed.as_bytes())
}

fn vega_issuer_record(
    issuer_id: PrivacyIssuerIdV1,
    epoch: u64,
    key_multiple: u64,
    previous_record_digest: Option<PrivacyVegaIssuerRecordDigestV1>,
    lifecycle: PrivacyVegaIssuerRecordLifecycleV1,
) -> PrivacyVegaIssuerRecordV1 {
    PrivacyVegaIssuerRecordV1::new(
        issuer_id,
        epoch,
        p256_point(key_multiple),
        iroha_data_model::privacy::PrivacyCredentialDocumentTypeV1::Iso18013_5Mdl,
        PrivacyVegaMdlNamespaceV1::OrgIso18013_5_1,
        PrivacyVegaMdlDigestAlgorithmV1::Sha256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        previous_record_digest,
        lifecycle,
    )
    .expect("canonical Vega issuer record")
}

fn account(seed: u8) -> AccountId {
    let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture seed derives Ed25519 keypair");
    AccountId::new(key_pair.public_key().clone())
}

fn zk_ace_policy_id(index: u64) -> PrivacyPolicyIdV1 {
    let mut bytes = [0; 32];
    bytes[..8].copy_from_slice(&index.to_le_bytes());
    bytes[8] = 1;
    PrivacyPolicyIdV1::new(bytes)
}

fn zk_ace_policy_record(policy_id: PrivacyPolicyIdV1) -> PrivacyZkAcePolicyRecordV1 {
    let mut allowlist = vec![account(11), account(12)];
    allowlist.sort_unstable();
    PrivacyZkAcePolicyRecordV1::new(
        policy_id,
        PrivacyCommitmentV1::new(nonzero(13)),
        PrivacyPolicyDigestV1::new(nonzero(14)),
        1,
        AssetDefinitionId::new(
            DomainId::try_new("privacy", "universal").expect("domain"),
            Name::from_str("asset").expect("asset name"),
        ),
        allowlist,
        PrivacyZkAcePolicyLifecycleV1::Active,
    )
    .expect("canonical ZK-ACE policy")
}

fn bootle_lantern_issuer_policy(
    issuer_byte: u8,
    policy_byte: u8,
    epoch: u64,
    lifecycle: BootleLanternIssuerPolicyLifecycleV1,
) -> BootleLanternIssuerPolicyV1 {
    let fixture_seed = usize::from(issuer_byte) + usize::from(policy_byte);
    let first_column = core::array::from_fn(|block| BootleLanternPolynomialV1 {
        coefficients: (0..BOOTLE_LANTERN_RING_DEGREE_V1)
            .map(|coefficient| {
                u16::try_from(
                    (fixture_seed + block * BOOTLE_LANTERN_RING_DEGREE_V1 + coefficient) % 12_288
                        + 1,
                )
                .expect("fixture residue fits u16")
            })
            .collect(),
    });
    let issuer_public_matrix =
        BootleLanternIssuerPublicMatrixV1::from_r512_first_column_blocks_v1(first_column)
            .expect("canonical degree-512 multiplication matrix");
    let mut policy = BootleLanternIssuerPolicyV1 {
        issuer_id: PrivacyIssuerIdV1::new(nonzero(issuer_byte)),
        policy_id: PrivacyPolicyIdV1::new(nonzero(policy_byte)),
        epoch,
        lifecycle,
        issuer_parameter_id: PrivacyParameterIdV1::new(nonzero(0xB3)),
        issuer_parameter_digest: PrivacyParameterDigestV1::new([0; 32]),
        issuer_public_matrix,
        required_disclosure_bitmap: 0,
        allowed_values: vec![
            BootleLanternAllowedAttributeValuesV1 { values: Vec::new() };
            BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1
        ],
        record_digest: PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]),
    };
    policy.issuer_parameter_digest = policy
        .computed_issuer_parameter_digest()
        .expect("canonical Bootle/Lantern issuer matrix encoding");
    policy.record_digest = policy
        .computed_record_digest()
        .expect("canonical Bootle/Lantern policy encoding");
    policy
        .validate()
        .expect("canonical Bootle/Lantern issuer policy");
    policy
}

fn validate_persisted_commitments(
    commitments: &Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
) -> Result<(), String> {
    let activations = Storage::<PrivacyActivationKeyV1, PrivacyProtocolActivationRecordV1>::new();
    let pgc_accounts = Storage::<PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1>::new();
    let pgc_pool_invariants =
        Storage::<PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1>::new();
    let nullifiers = Storage::<PrivacyNullifierKeyV1, PrivacyStateItemRecordV1>::new();
    let roots = Storage::<PrivacyRootKeyV1, PrivacyRootProvenanceV1>::new();
    let root_heads = Storage::<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>::new();
    validate_privacy_persisted_state_v1(
        &PrivacyConsensusPolicyV1::taira_default(),
        &activations.view(),
        &pgc_accounts.view(),
        &pgc_pool_invariants.view(),
        &nullifiers.view(),
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
}

fn pgc_namespace(pool_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(pool_byte)),
        }),
    )
}

fn vega_namespace() -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::VegaExistingCredentialZkV0,
        PrivacyNamespaceScopeV1::Parameter(PrivacyParameterNamespaceV1 {
            parameter_id: PrivacyParameterIdV1::new(nonzero(40)),
        }),
    )
}

fn zk_ams_namespace(registry_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkAmsV1,
        PrivacyNamespaceScopeV1::IssuerRegistryPolicy(PrivacyIssuerRegistryPolicyNamespaceV1 {
            issuer_id: PrivacyIssuerIdV1::new(nonzero(0x91)),
            registry_id: PrivacyZkAmsRegistryIdV1::new(nonzero(registry_byte)),
            policy_id: PrivacyPolicyIdV1::new(nonzero(0x92)),
        }),
    )
}

fn orchard_namespace(pool_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(pool_byte)),
        }),
    )
}

fn append_orchard_fixture(
    state: &PrivacyOrchardPoolStateV1,
    output_commitments: &[[u8; 32]],
    expectation: &str,
) -> crate::privacy_engines::orchard::OrchardFrontierPartsV1 {
    crate::privacy_engines::orchard::append_orchard_commitments_v1(
        state.tree_size(),
        state.leaf(),
        state.ommers(),
        state.root().into_bytes(),
        output_commitments,
    )
    .expect(expectation)
}

fn fcmp_namespace(pool_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(pool_byte)),
        }),
    )
}

fn fcmp_output_tuple(seed: u64) -> PrivacyFcmpOutputTupleV1 {
    use curve25519_dalek::{constants::ED25519_BASEPOINT_POINT, scalar::Scalar};

    let point = |multiple| {
        (ED25519_BASEPOINT_POINT * Scalar::from(multiple))
            .compress()
            .to_bytes()
    };
    PrivacyFcmpOutputTupleV1 {
        output_key: point(seed),
        linking_tag_generator: point(seed.checked_add(1).expect("test scalar")),
        amount_commitment: point(seed.checked_add(2).expect("test scalar")),
    }
}

fn sorted_fcmp_output_tuples(seeds: &[u64]) -> Vec<PrivacyFcmpOutputTupleV1> {
    let mut outputs = seeds
        .iter()
        .copied()
        .map(fcmp_output_tuple)
        .collect::<Vec<_>>();
    outputs.sort_unstable_by_key(|output| output.output_id());
    outputs
}

fn ivm_private_note_namespace(pool_byte: u8, program_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(
            iroha_data_model::privacy::PrivacyPoolProgramNamespaceV1 {
                pool_id: PrivacyPoolIdV1::new(nonzero(pool_byte)),
                program_id: iroha_data_model::privacy::PrivacyProgramIdV1::new(nonzero(
                    program_byte,
                )),
            },
        ),
    )
}

fn pq_masp_namespace(pool_byte: u8) -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::PqMaspStarkV0,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(pool_byte)),
        }),
    )
}

fn x509_namespace() -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0,
        PrivacyNamespaceScopeV1::TrustAnchorPolicy(PrivacyTrustAnchorPolicyNamespaceV1 {
            trust_anchor_id: PrivacyIssuerIdV1::new(nonzero(41)),
            policy_id: PrivacyPolicyIdV1::new(nonzero(42)),
        }),
    )
}

fn x509_ca_namespace() -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0,
        PrivacyNamespaceScopeV1::TrustAnchor(PrivacyTrustAnchorNamespaceV1 {
            trust_anchor_id: PrivacyIssuerIdV1::new(nonzero(41)),
        }),
    )
}

fn x509_root_key(role: PrivacyRootRoleV1, epoch: u64, root_byte: u8) -> PrivacyRootKeyV1 {
    assert_eq!(role, PrivacyRootRoleV1::CertificateAuthorityMembership);
    let namespace = x509_ca_namespace();
    PrivacyRootKeyV1::new(
        namespace,
        role,
        epoch,
        PrivacyRootV1::new(nonzero(root_byte)),
    )
    .expect("valid root key")
}

fn indexed_nonzero(domain: u8, index: u64) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[0] = domain;
    bytes[1..9].copy_from_slice(&index.to_le_bytes());
    bytes
}

fn x509_trust_anchor_record(
    trust_anchor_id: PrivacyIssuerIdV1,
    epoch: u64,
    trust_store_byte: u8,
    previous_record_digest: Option<PrivacyZkX509TrustAnchorRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509TrustAnchorRecordV1 {
    let ca_membership_root_epoch = match lifecycle {
        PrivacyZkX509RecordLifecycleV1::Active => epoch,
        PrivacyZkX509RecordLifecycleV1::Revoked => epoch.saturating_sub(1),
    };
    PrivacyZkX509TrustAnchorRecordV1::new(
        trust_anchor_id,
        epoch,
        PrivacyX509TrustStoreDigestV1::new(nonzero(trust_store_byte)),
        PrivacyRootV1::new(nonzero(trust_store_byte.wrapping_add(1))),
        ca_membership_root_epoch,
        previous_record_digest,
        lifecycle,
    )
    .expect("canonical X.509 trust-anchor record")
}

fn x509_certificate_policy_record(
    trust_anchor_id: PrivacyIssuerIdV1,
    policy_id: PrivacyPolicyIdV1,
    epoch: u64,
    policy_byte: u8,
    disclosures: Vec<u8>,
    previous_record_digest: Option<PrivacyZkX509CertificatePolicyRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509CertificatePolicyRecordV1 {
    PrivacyZkX509CertificatePolicyRecordV1::new(
        trust_anchor_id,
        policy_id,
        epoch,
        PrivacyPolicyDigestV1::new(nonzero(policy_byte)),
        PrivacyX509KeyUsageV1 {
            digital_signature: true.into(),
            content_commitment: false.into(),
            key_encipherment: false.into(),
            key_agreement: false.into(),
        },
        vec![
            PrivacyX509ExtendedKeyUsageV1::ClientAuthentication,
            PrivacyX509ExtendedKeyUsageV1::WalletIdentity,
        ],
        disclosures,
        previous_record_digest,
        lifecycle,
    )
    .expect("canonical X.509 certificate-policy record")
}

fn x509_crl_record(
    trust_anchor_id: PrivacyIssuerIdV1,
    policy_id: PrivacyPolicyIdV1,
    epoch: u64,
    crl_number: u64,
    _root_byte: u8,
    previous_record_digest: Option<PrivacyZkX509CrlRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509CrlRecordV1 {
    PrivacyZkX509CrlRecordV1::new(
        trust_anchor_id,
        policy_id,
        epoch,
        crl_number,
        PrivacyX509CrlDerDigestV1::new(indexed_nonzero(0xC1, epoch)),
        PrivacyX509CrlIssuerSpkiDigestV1::new(nonzero(0xC2)),
        1_749_999_900 + epoch,
        1_750_000_600 + epoch,
        previous_record_digest,
        lifecycle,
    )
    .expect("canonical X.509 signed-CRL record")
}

fn insert_x509_trust_anchor(
    commitments: &mut Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    record: PrivacyZkX509TrustAnchorRecordV1,
    admitted_at_height: u64,
) {
    let key = PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(
        record.trust_anchor_id,
        record.record_epoch,
    )
    .expect("trust-anchor revision key");
    let value =
        PrivacyStateItemRecordV1::zk_x509_trust_anchor_governance(record, admitted_at_height)
            .expect("trust-anchor state record");
    commitments.insert(key, value);
}

fn insert_x509_certificate_policy(
    commitments: &mut Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    record: PrivacyZkX509CertificatePolicyRecordV1,
    admitted_at_height: u64,
) {
    let key = PrivacyCommitmentKeyV1::zk_x509_certificate_policy_revision(
        record.trust_anchor_id,
        record.policy_id,
        record.record_epoch,
    )
    .expect("certificate-policy revision key");
    let value =
        PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(record, admitted_at_height)
            .expect("certificate-policy state record");
    commitments.insert(key, value);
}

fn insert_x509_crl(
    commitments: &mut Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    record: PrivacyZkX509CrlRecordV1,
    admitted_at_height: u64,
) {
    let key = PrivacyCommitmentKeyV1::zk_x509_crl_current(
        record.trust_anchor_id,
        record.certificate_policy_id,
    )
    .expect("current signed-CRL key");
    let value = PrivacyStateItemRecordV1::zk_x509_crl_governance(record, admitted_at_height)
        .expect("signed-CRL state record");
    commitments.insert(key, value);
}

fn x509_root_provenance(
    key: PrivacyRootKeyV1,
    trust_anchor: PrivacyZkX509TrustAnchorRecordV1,
    admitted_at_height: u64,
) -> PrivacyRootProvenanceV1 {
    let publication = PrivacyRootPublicationV1 {
        namespace: key.namespace(),
        role: key.role(),
        epoch: key.epoch(),
        root: key.root(),
    };
    match publication.role {
        PrivacyRootRoleV1::CertificateAuthorityMembership => {
            PrivacyRootProvenanceV1::zk_x509_ca_governance(
                publication.digest().expect("root publication digest"),
                publication.namespace,
                publication.epoch,
                publication.root,
                trust_anchor,
                admitted_at_height,
            )
            .expect("X.509 CA-root provenance")
        }
        _ => panic!("X.509 root fixture requires a closed X.509 role"),
    }
}

fn root_provenance() -> PrivacyRootProvenanceV1 {
    PrivacyRootProvenanceV1::verified_proof(
        PrivacyStatementDigestV1::new(nonzero(50)),
        1,
        0,
        1,
        PrivacyRootV1::new(nonzero(49)),
    )
    .expect("valid root provenance")
}

fn root_entries(
    roots: &Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
) -> Vec<(PrivacyRootKeyV1, PrivacyRootProvenanceV1)> {
    roots
        .view()
        .iter()
        .map(|(key, provenance)| (*key, *provenance))
        .collect()
}

fn first_root_entry(
    roots: &Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    expectation: &str,
) -> (PrivacyRootKeyV1, PrivacyRootProvenanceV1) {
    roots
        .view()
        .iter()
        .next()
        .map(|(key, provenance)| (*key, *provenance))
        .expect(expectation)
}

fn remove_root(
    roots: &mut Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    removed_key: PrivacyRootKeyV1,
) {
    *roots = root_entries(roots)
        .into_iter()
        .filter(|(key, _)| *key != removed_key)
        .collect();
}

fn pgc_accounts(count: u8) -> Vec<PrivacyPgcAccountV1> {
    let mut public_keys = (1..=u64::from(count)).map(p256_point).collect::<Vec<_>>();
    public_keys.sort_unstable();
    public_keys
        .into_iter()
        .enumerate()
        .map(|(index, public_key)| {
            let multiple = u64::try_from(index).expect("small fixture index") + 100;
            PrivacyPgcAccountV1 {
                public_key,
                encrypted_balance: PrivacyP256CiphertextV1 {
                    left: p256_point(multiple),
                    right: p256_point(multiple + 100),
                },
            }
        })
        .collect()
}

fn activation_proposal() -> PrivacyProtocolActivationRecordV1 {
    crate::privacy_profiles::compiled_privacy_profile_v1(
        PrivacyProtocolIdV1::VeRangeTransparentRangeV1,
    )
    .expect("compiled VeRange profile")
    .activation_record(PrivacyProtocolLifecycleV1::Proposed(
        PrivacyProposedLifecycleV1 {
            proposed_at_height: 1_000,
            activate_at_height: 1_300,
        },
    ))
}

fn active_protocol_activations(
    protocol_id: PrivacyProtocolIdV1,
    profile_expectation: &str,
) -> Storage<PrivacyActivationKeyV1, PrivacyProtocolActivationRecordV1> {
    let activation = crate::privacy_profiles::compiled_privacy_profile_v1(protocol_id)
        .expect(profile_expectation)
        .activation_record(PrivacyProtocolLifecycleV1::Active(
            PrivacyActiveLifecycleV1 {
                proposed_at_height: 1,
                activated_at_height: 2,
                state_since_height: 2,
            },
        ));
    let mut activations = Storage::new();
    activations.insert(PrivacyActivationKeyV1::new(protocol_id), activation);
    activations
}

fn activation_with_tighter_aggregation_limit() -> (
    PrivacyProtocolActivationRecordV1,
    iroha_data_model::privacy::PrivacyProtocolActivationLimitsV1,
) {
    let mut proposal = activation_proposal();
    let mut next_limits = proposal.protocol_limits;
    let iroha_data_model::privacy::PrivacyProtocolActivationLimitsV1::VeRangeTransparentRangeV1(
        ref mut limits,
    ) = next_limits
    else {
        unreachable!("VeRange fixture")
    };
    limits.max_aggregation_count -= 1;
    proposal.pending_protocol_limits_tightening = Some(
        iroha_data_model::privacy::PrivacyProtocolLimitsTighteningV1 {
            scheduled_at_height: 1_000,
            effective_at_height: 1_300,
            next_limits,
        },
    );
    (proposal, next_limits)
}

struct PgcPersistedFixture {
    activations: Storage<PrivacyActivationKeyV1, PrivacyProtocolActivationRecordV1>,
    pgc_accounts: Storage<PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1>,
    pgc_pool_invariants: Storage<PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1>,
    nullifiers: Storage<PrivacyNullifierKeyV1, PrivacyStateItemRecordV1>,
    commitments: Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    roots: Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    root_heads: Storage<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>,
    namespace: PrivacyNamespaceV1,
    invariant_key: PrivacyPgcPoolInvariantKeyV1,
    account_keys: Vec<PrivacyPgcAccountKeyV1>,
    root_key: PrivacyRootKeyV1,
    head_key: PrivacyRootHeadKeyV1,
    root: PrivacyRootV1,
    bootstrap_digest: PrivacyPgcAccountBootstrapDigestV1,
    bootstrap_proof_digest: PrivacyPgcBootstrapProofDigestV1,
    provenance: PrivacyRootProvenanceV1,
}

impl PgcPersistedFixture {
    fn validate(&self) -> Result<(), String> {
        validate_privacy_persisted_state_v1(
            &PrivacyConsensusPolicyV1::taira_default(),
            &self.activations.view(),
            &self.pgc_accounts.view(),
            &self.pgc_pool_invariants.view(),
            &self.nullifiers.view(),
            &self.commitments.view(),
            &self.roots.view(),
            &self.root_heads.view(),
        )
    }

    fn replace_root_and_head(
        &mut self,
        epoch: u64,
        root: PrivacyRootV1,
        provenance: PrivacyRootProvenanceV1,
    ) {
        self.root_key = PrivacyRootKeyV1::new(
            self.namespace,
            PrivacyRootRoleV1::PgcAccountState,
            epoch,
            root,
        )
        .expect("replacement root key");
        self.roots = Storage::new();
        self.roots.insert(self.root_key, provenance);
        self.root_heads = Storage::new();
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(epoch, root, provenance, None)
                .expect("replacement root head"),
        );
    }

    fn invariant(&self) -> PrivacyPgcPoolInvariantV1 {
        *self
            .pgc_pool_invariants
            .view()
            .get(&self.invariant_key)
            .expect("fixture pool invariant")
    }

    fn account_table(&self) -> Vec<PrivacyPgcAccountV1> {
        self.pgc_accounts
            .view()
            .iter()
            .map(|(key, state)| PrivacyPgcAccountV1 {
                public_key: key.public_key(),
                encrypted_balance: state.encrypted_balance(),
            })
            .collect()
    }

    fn replace_first_account(
        &mut self,
        epoch_delta: u64,
        provenance: Option<PrivacyPgcAccountProvenanceV1>,
        expectation: &str,
    ) {
        let key = self.account_keys[0];
        let state = *self.pgc_accounts.view().get(&key).expect("first account");
        self.pgc_accounts.insert(
            key,
            PrivacyPgcAccountStateV1::new(
                state.encrypted_balance,
                state.epoch + epoch_delta,
                provenance.unwrap_or(state.provenance),
            )
            .expect(expectation),
        );
    }

    fn advance_with_retention(&mut self, retained_root_count: u32) {
        let head = *self
            .root_heads
            .view()
            .get(&self.head_key)
            .expect("fixture current head");
        let next_epoch = head.epoch().checked_add(1).expect("fixture epoch advance");
        let mut statement_bytes = [0xD0; 32];
        statement_bytes[..8].copy_from_slice(&next_epoch.to_be_bytes());
        let statement_digest = PrivacyStatementDigestV1::new(statement_bytes);
        let account_provenance =
            PrivacyPgcAccountProvenanceV1::verified_proof(statement_digest, next_epoch + 10, 0)
                .expect("successor account provenance");
        let invariant = self.invariant();
        let account_table = self.account_table();
        let next_root = compute_privacy_pgc_account_state_root_v1(
            self.namespace,
            next_epoch,
            invariant.total_supply(),
            &account_table,
        )
        .expect("successor account root");
        let root_provenance = PrivacyRootProvenanceV1::verified_pgc_successor(
            statement_digest,
            next_epoch + 10,
            0,
            head.epoch(),
            head.root(),
            invariant
                .digest(self.namespace)
                .expect("pool invariant digest"),
        )
        .expect("successor root provenance");
        let next_key = PrivacyRootKeyV1::new(
            self.namespace,
            PrivacyRootRoleV1::PgcAccountState,
            next_epoch,
            next_root,
        )
        .expect("successor root key");
        let removals = plan_privacy_root_history_update_v1(
            &self.roots.view(),
            &[next_key],
            retained_root_count,
        )
        .expect("successor history plan");
        let retention_anchor = removals
            .last()
            .map(|key| {
                PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root())
                    .expect("pruned root anchor")
            })
            .or(head.retention_anchor());

        let retained_roots = self
            .roots
            .view()
            .iter()
            .filter(|(key, _)| !removals.contains(key))
            .map(|(key, provenance)| (*key, *provenance))
            .collect::<Vec<_>>();
        self.roots = retained_roots.into_iter().collect();
        for key in &self.account_keys {
            let encrypted_balance = self
                .pgc_accounts
                .view()
                .get(key)
                .expect("fixture account")
                .encrypted_balance();
            self.pgc_accounts.insert(
                *key,
                PrivacyPgcAccountStateV1::new(encrypted_balance, next_epoch, account_provenance)
                    .expect("successor account state"),
            );
        }
        self.roots.insert(next_key, root_provenance);
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(next_epoch, next_root, root_provenance, retention_anchor)
                .expect("successor head"),
        );
        self.root_key = next_key;
        self.root = next_root;
        self.provenance = root_provenance;
    }

    fn tighten_retention(&mut self, retained_root_count: u32) {
        let head = *self
            .root_heads
            .view()
            .get(&self.head_key)
            .expect("fixture current head");
        let plans = plan_privacy_root_retention_reduction_v1(
            &self.roots.view(),
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            retained_root_count,
        )
        .expect("retention reduction plan");
        if plans.is_empty() {
            return;
        }
        assert_eq!(plans.len(), 1);
        let plan = &plans[0];
        assert_eq!(plan.head_key, self.head_key);
        let retained_roots = self
            .roots
            .view()
            .iter()
            .filter(|(key, _)| !plan.removal_keys.contains(key))
            .map(|(key, provenance)| (*key, *provenance))
            .collect::<Vec<_>>();
        self.roots = retained_roots.into_iter().collect();
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(
                head.epoch(),
                head.root(),
                head.provenance(),
                Some(plan.new_anchor),
            )
            .expect("retention-tightened head"),
        );
    }

    fn load_with_retention(
        &self,
        retained_root_count: u32,
    ) -> Result<PrivacyPgcPoolSnapshotV1, String> {
        load_privacy_pgc_pool_snapshot_v1(
            self.namespace,
            retained_root_count,
            &self.pgc_accounts.view(),
            &self.pgc_pool_invariants.view(),
            &self.roots.view(),
            &self.root_heads.view(),
        )
    }
}

fn pgc_persisted_fixture() -> PgcPersistedFixture {
    let namespace = pgc_namespace(20);
    let bootstrap_digest = PrivacyPgcAccountBootstrapDigestV1::new(nonzero(0xB1));
    let bootstrap_proof_digest = PrivacyPgcBootstrapProofDigestV1::new(nonzero(0xB2));
    let total_supply = 160;
    let epoch = PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1;
    let account_table = pgc_accounts(16);
    let root =
        compute_privacy_pgc_account_state_root_v1(namespace, epoch, total_supply, &account_table)
            .expect("canonical fixture root");
    let account_provenance =
        PrivacyPgcAccountProvenanceV1::bootstrap(bootstrap_digest, bootstrap_proof_digest, 9)
            .expect("bootstrap account provenance");
    let provenance =
        PrivacyRootProvenanceV1::verified_bootstrap(bootstrap_digest, bootstrap_proof_digest, 9)
            .expect("bootstrap root provenance");

    let activations = active_protocol_activations(
        PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
        "compiled Anonymous PGC profile",
    );

    let mut pgc_accounts = Storage::new();
    let mut account_keys = Vec::with_capacity(account_table.len());
    for account in account_table {
        let key = PrivacyPgcAccountKeyV1::new(namespace, account.public_key).expect("account key");
        pgc_accounts.insert(
            key,
            PrivacyPgcAccountStateV1::new(account.encrypted_balance, epoch, account_provenance)
                .expect("account state"),
        );
        account_keys.push(key);
    }
    let invariant_key = PrivacyPgcPoolInvariantKeyV1::new(namespace).expect("pool invariant key");
    let mut pgc_pool_invariants = Storage::new();
    pgc_pool_invariants.insert(
        invariant_key,
        PrivacyPgcPoolInvariantV1::new(
            total_supply,
            root,
            bootstrap_digest,
            bootstrap_proof_digest,
        )
        .expect("pool invariant"),
    );
    let root_key =
        PrivacyRootKeyV1::new(namespace, PrivacyRootRoleV1::PgcAccountState, epoch, root)
            .expect("root key");
    let head_key =
        PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::PgcAccountState).expect("head key");
    let mut roots = Storage::new();
    roots.insert(root_key, provenance);
    let mut root_heads = Storage::new();
    root_heads.insert(
        head_key,
        PrivacyRootHeadRecordV1::new(epoch, root, provenance, None).expect("root head"),
    );

    PgcPersistedFixture {
        activations,
        pgc_accounts,
        pgc_pool_invariants,
        nullifiers: Storage::new(),
        commitments: Storage::new(),
        roots,
        root_heads,
        namespace,
        invariant_key,
        account_keys,
        root_key,
        head_key,
        root,
        bootstrap_digest,
        bootstrap_proof_digest,
        provenance,
    }
}

fn expect_pgc_persisted_error(mutate: fn(&mut PgcPersistedFixture), expected: &str) {
    let mut fixture = pgc_persisted_fixture();
    mutate(&mut fixture);
    let error = fixture
        .validate()
        .expect_err("adversarial persisted state must reject");
    assert!(
        error.contains(expected),
        "expected `{expected}` in persisted-state rejection, got `{error}`"
    );
}

struct OrchardPersistedFixture {
    activations: Storage<PrivacyActivationKeyV1, PrivacyProtocolActivationRecordV1>,
    pgc_accounts: Storage<PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1>,
    pgc_pool_invariants: Storage<PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1>,
    nullifiers: Storage<PrivacyNullifierKeyV1, PrivacyStateItemRecordV1>,
    commitments: Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    roots: Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    root_heads: Storage<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>,
    namespace: PrivacyNamespaceV1,
    bootstrap_digest: PrivacyOrchardPoolBootstrapDigestV1,
    state_key: PrivacyCommitmentKeyV1,
    head_key: PrivacyRootHeadKeyV1,
}

impl OrchardPersistedFixture {
    fn validate(&self) -> Result<(), String> {
        validate_privacy_persisted_state_v1(
            &PrivacyConsensusPolicyV1::taira_default(),
            &self.activations.view(),
            &self.pgc_accounts.view(),
            &self.pgc_pool_invariants.view(),
            &self.nullifiers.view(),
            &self.commitments.view(),
            &self.roots.view(),
            &self.root_heads.view(),
        )
    }

    fn load_with_retention(
        &self,
        retained_root_count: u32,
    ) -> Result<PrivacyOrchardPoolSnapshotV1, String> {
        load_privacy_orchard_pool_snapshot_v1(
            self.namespace,
            retained_root_count,
            &self.commitments.view(),
            &self.roots.view(),
            &self.root_heads.view(),
        )
    }

    fn state(&self) -> PrivacyOrchardPoolStateV1 {
        self.commitments
            .view()
            .get(&self.state_key)
            .and_then(PrivacyStateItemRecordV1::orchard_pool_state_ref)
            .expect("fixture Orchard pool state")
            .clone()
    }

    fn set_state(&mut self, state: PrivacyOrchardPoolStateV1) {
        self.commitments.insert(
            self.state_key,
            PrivacyStateItemRecordV1::orchard_pool_state(state)
                .expect("canonical Orchard pool state record"),
        );
    }

    fn advance_with_retention(&mut self, retained_root_count: u32, note_commitments: &[[u8; 32]]) {
        let snapshot = self
            .load_with_retention(retained_root_count)
            .expect("coherent Orchard predecessor");
        let successor = snapshot
            .derive_successor(note_commitments)
            .expect("canonical Orchard commitments");
        let next_epoch = successor.epoch();
        let mut statement_bytes = [0xC0; 32];
        statement_bytes[..8].copy_from_slice(&next_epoch.to_be_bytes());
        let statement_digest = PrivacyStatementDigestV1::new(statement_bytes);
        let root_provenance = PrivacyRootProvenanceV1::orchard_pool_successor(
            self.bootstrap_digest,
            statement_digest,
            next_epoch + 10,
            0,
            snapshot.current_epoch(),
            snapshot.current_root(),
        )
        .expect("successor root provenance");
        let next_key = PrivacyRootKeyV1::new(
            self.namespace,
            PrivacyRootRoleV1::NoteCommitmentAnchor,
            next_epoch,
            successor.root(),
        )
        .expect("successor root key");
        let removals = plan_privacy_root_history_update_v1(
            &self.roots.view(),
            &[next_key],
            retained_root_count,
        )
        .expect("successor history plan");
        let predecessor_head = *self
            .root_heads
            .view()
            .get(&self.head_key)
            .expect("fixture predecessor head");
        let retention_anchor = removals
            .last()
            .map(|key| {
                PrivacyRootRetentionAnchorV1::new(key.epoch(), key.root())
                    .expect("pruned Orchard root anchor")
            })
            .or(predecessor_head.retention_anchor());
        let retained = self
            .roots
            .view()
            .iter()
            .filter(|(key, _)| !removals.contains(key))
            .map(|(key, provenance)| (*key, *provenance))
            .collect::<Vec<_>>();
        self.roots = retained.into_iter().collect();
        self.roots.insert(next_key, root_provenance);
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(
                next_epoch,
                successor.root(),
                root_provenance,
                retention_anchor,
            )
            .expect("successor root head"),
        );
        self.set_state(successor);
    }
}

fn orchard_persisted_fixture() -> OrchardPersistedFixture {
    let namespace = orchard_namespace(0xA7);
    let bootstrap_digest = PrivacyOrchardPoolBootstrapDigestV1::new(nonzero(0xA8));
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("orchard_asset").expect("asset name"),
    );
    let state =
        PrivacyOrchardPoolStateV1::bootstrap(bootstrap_digest, asset_definition_id, account(0xA9))
            .expect("canonical Orchard empty state");
    let root = state.root();
    let provenance = PrivacyRootProvenanceV1::orchard_pool_bootstrap(bootstrap_digest, 9)
        .expect("Orchard bootstrap provenance");
    let root_key = PrivacyRootKeyV1::new(
        namespace,
        PrivacyRootRoleV1::NoteCommitmentAnchor,
        PRIVACY_ORCHARD_POOL_INITIAL_EPOCH_V1,
        root,
    )
    .expect("Orchard bootstrap root key");
    let head_key = PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::NoteCommitmentAnchor)
        .expect("Orchard head key");
    let state_key =
        PrivacyCommitmentKeyV1::orchard_pool_state(namespace).expect("Orchard state key");

    let activations = active_protocol_activations(
        PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
        "compiled Orchard profile",
    );
    let mut commitments = Storage::new();
    commitments.insert(
        state_key,
        PrivacyStateItemRecordV1::orchard_pool_state(state).expect("Orchard state record"),
    );
    let mut roots = Storage::new();
    roots.insert(root_key, provenance);
    let mut root_heads = Storage::new();
    root_heads.insert(
        head_key,
        PrivacyRootHeadRecordV1::new(
            PRIVACY_ORCHARD_POOL_INITIAL_EPOCH_V1,
            root,
            provenance,
            None,
        )
        .expect("Orchard bootstrap head"),
    );

    OrchardPersistedFixture {
        activations,
        pgc_accounts: Storage::new(),
        pgc_pool_invariants: Storage::new(),
        nullifiers: Storage::new(),
        commitments,
        roots,
        root_heads,
        namespace,
        bootstrap_digest,
        state_key,
        head_key,
    }
}

fn expect_orchard_persisted_error(mutate: fn(&mut OrchardPersistedFixture), expected: &str) {
    let mut fixture = orchard_persisted_fixture();
    mutate(&mut fixture);
    let error = fixture
        .validate()
        .expect_err("adversarial Orchard state must reject");
    assert!(
        error.contains(expected),
        "expected `{expected}` in Orchard persisted-state rejection, got `{error}`"
    );
}

struct ProofManagedPersistedFixture {
    commitments: Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    roots: Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    root_heads: Storage<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>,
    bootstrap: PrivacyProofManagedPoolBootstrapV1,
    bootstrap_digest: PrivacyProofManagedPoolBootstrapDigestV1,
    namespace: PrivacyNamespaceV1,
    config_key: PrivacyCommitmentKeyV1,
    head_key: PrivacyRootHeadKeyV1,
    initial_root: PrivacyRootV1,
}

impl ProofManagedPersistedFixture {
    fn load(&self) -> Result<PrivacyProofManagedPoolSnapshotV1, String> {
        load_privacy_proof_managed_pool_snapshot_v1(
            self.namespace,
            PrivacyConsensusPolicyV1::taira_default().admission_retained_root_count(),
            &self.commitments.view(),
            &self.roots.view(),
            &self.root_heads.view(),
        )
    }

    fn remove_commitment(&mut self, key: PrivacyCommitmentKeyV1) {
        self.commitments = self
            .commitments
            .view()
            .iter()
            .filter(|(candidate, _)| **candidate != key)
            .map(|(candidate, record)| (*candidate, record.clone()))
            .collect();
    }

    fn advance(&mut self, outputs: &[PrivacyCommitmentV1]) {
        let snapshot = self.load().expect("coherent proof-managed predecessor");
        let successor = snapshot
            .derive_note_successor(outputs)
            .expect("canonical proof-managed append");
        let mut statement_bytes = [0xD0; 32];
        statement_bytes[..8].copy_from_slice(&successor.epoch().to_be_bytes());
        let statement_digest = PrivacyStatementDigestV1::new(statement_bytes);
        let output_count = u32::try_from(outputs.len()).expect("output count");
        for (output_index, commitment) in outputs.iter().enumerate() {
            let key =
                PrivacyCommitmentKeyV1::proof_managed_pool_commitment(self.namespace, *commitment)
                    .expect("output key");
            let output_index = u32::try_from(output_index).expect("output index");
            let append_position = snapshot
                .output_count()
                .checked_add(u64::from(output_index))
                .expect("append position");
            let item = PrivacyStateItemRecordV1::proof_managed_pool_verified_commitment(
                self.bootstrap_digest,
                statement_digest,
                successor.epoch(),
                output_index,
                append_position,
                1,
                output_count,
                10 + successor.epoch(),
                0,
            )
            .expect("verified commitment");
            self.commitments.insert(key, item);
        }
        self.commitments.insert(
            self.config_key,
            PrivacyStateItemRecordV1::proof_managed_pool_state(
                self.bootstrap.clone(),
                self.bootstrap_digest,
                self.initial_root,
                PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(successor.clone()),
                7,
            )
            .expect("successor config"),
        );
        let provenance = PrivacyRootProvenanceV1::proof_managed_pool_successor(
            self.bootstrap_digest,
            self.namespace.protocol_id(),
            statement_digest,
            1,
            output_count,
            10 + successor.epoch(),
            0,
            snapshot.current_epoch(),
            snapshot.current_root(),
        )
        .expect("successor provenance");
        let root_key = PrivacyRootKeyV1::new(
            self.namespace,
            self.bootstrap.root_role(),
            successor.epoch(),
            successor.root(),
        )
        .expect("successor root key");
        self.roots.insert(root_key, provenance);
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(successor.epoch(), successor.root(), provenance, None)
                .expect("successor head"),
        );
    }
}

fn proof_managed_note_persisted_fixture(
    protocol_id: PrivacyProtocolIdV1,
) -> ProofManagedPersistedFixture {
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("private_note_state").expect("asset name"),
    );
    let initial_note_commitments = vec![
        PrivacyCommitmentV1::new(nonzero(0xB4)),
        PrivacyCommitmentV1::new(nonzero(0xB5)),
    ];
    let bootstrap = match protocol_id {
        PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1 => {
            PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
                iroha_data_model::privacy::PrivacyIvmPrivateNotePoolBootstrapV1 {
                    pool_id: PrivacyPoolIdV1::new(nonzero(0xB1)),
                    asset_definition_id,
                    reserve_account: account(0xB2),
                    program_id: iroha_data_model::privacy::PrivacyProgramIdV1::new(nonzero(0xB3)),
                    initial_note_commitments,
                },
            )
        }
        PrivacyProtocolIdV1::PqMaspStarkV0 => PrivacyProofManagedPoolBootstrapV1::PqMaspStarkV0(
            iroha_data_model::privacy::PrivacyPqMaspPoolBootstrapV1 {
                pool_id: PrivacyPoolIdV1::new(nonzero(0xB1)),
                asset_definition_id,
                initial_note_commitments,
            },
        ),
        _ => panic!("note fixture accepts only private-IVM or PQ-MASP"),
    };
    let namespace = bootstrap.namespace();
    let bootstrap_digest = bootstrap.digest().expect("bootstrap digest");
    let initial_root = crate::privacy_engines::proof_managed_pool_initial_root_v1(&bootstrap)
        .expect("native initial root");
    let config_key =
        PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace).expect("config key");
    let mut commitments = Storage::new();
    commitments.insert(
        config_key,
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
            bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            7,
        )
        .expect("bootstrap config"),
    );
    for (position, commitment) in bootstrap
        .initial_note_commitments()
        .expect("private-note bootstrap commitments")
        .iter()
        .enumerate()
    {
        let genesis_item = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
            bootstrap_digest,
            u64::try_from(position).expect("genesis position"),
            7,
        )
        .expect("genesis item");
        commitments.insert(
            PrivacyCommitmentKeyV1::proof_managed_pool_commitment(namespace, *commitment)
                .expect("genesis key"),
            genesis_item,
        );
    }
    let provenance = PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(
        bootstrap_digest,
        namespace.protocol_id(),
        7,
    )
    .expect("bootstrap provenance");
    let root_key = PrivacyRootKeyV1::new(namespace, bootstrap.root_role(), 1, initial_root)
        .expect("bootstrap root key");
    let head_key = PrivacyRootHeadKeyV1::new(namespace, bootstrap.root_role()).expect("head key");
    let mut roots = Storage::new();
    roots.insert(root_key, provenance);
    let mut root_heads = Storage::new();
    root_heads.insert(
        head_key,
        PrivacyRootHeadRecordV1::new(1, initial_root, provenance, None).expect("bootstrap head"),
    );
    ProofManagedPersistedFixture {
        commitments,
        roots,
        root_heads,
        bootstrap,
        bootstrap_digest,
        namespace,
        config_key,
        head_key,
        initial_root,
    }
}

fn proof_managed_persisted_fixture() -> ProofManagedPersistedFixture {
    proof_managed_note_persisted_fixture(PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1)
}

fn pq_masp_persisted_fixture() -> ProofManagedPersistedFixture {
    proof_managed_note_persisted_fixture(PrivacyProtocolIdV1::PqMaspStarkV0)
}

impl ProofManagedPersistedFixture {
    fn remove_fcmp_output(&mut self, output: PrivacyFcmpOutputTupleV1) {
        let key = PrivacyCommitmentKeyV1::fcmp_output(self.namespace, output.output_id())
            .expect("typed FCMP++ output key");
        self.remove_commitment(key);
    }

    fn advance_fcmp(&mut self, outputs: &[PrivacyFcmpOutputTupleV1]) {
        let snapshot = self.load().expect("coherent FCMP++ predecessor");
        let successor = snapshot
            .derive_fcmp_successor(outputs)
            .expect("canonical FCMP++ append");
        let mut statement_bytes = [0xE0; 32];
        statement_bytes[..8].copy_from_slice(&successor.epoch().to_be_bytes());
        let statement_digest = PrivacyStatementDigestV1::new(statement_bytes);
        let output_count = u32::try_from(outputs.len()).expect("output count");
        for (output_index, output) in outputs.iter().copied().enumerate() {
            let key = PrivacyCommitmentKeyV1::fcmp_output(self.namespace, output.output_id())
                .expect("typed output key");
            let output_index = u32::try_from(output_index).expect("output index");
            let append_position = snapshot
                .output_count()
                .checked_add(u64::from(output_index))
                .expect("append position");
            let record = PrivacyStateItemRecordV1::fcmp_verified_output(
                self.bootstrap_digest,
                output,
                statement_digest,
                successor.epoch(),
                output_index,
                append_position,
                1,
                output_count,
                20 + successor.epoch(),
                0,
            )
            .expect("verified FCMP++ output");
            self.commitments.insert(key, record);
        }
        self.commitments.insert(
            self.config_key,
            PrivacyStateItemRecordV1::proof_managed_pool_state(
                self.bootstrap.clone(),
                self.bootstrap_digest,
                self.initial_root,
                PrivacyProofManagedPoolAccumulatorStateV1::Fcmp(successor.clone()),
                7,
            )
            .expect("FCMP++ successor config"),
        );
        let provenance = PrivacyRootProvenanceV1::proof_managed_pool_successor(
            self.bootstrap_digest,
            self.namespace.protocol_id(),
            statement_digest,
            1,
            output_count,
            20 + successor.epoch(),
            0,
            snapshot.current_epoch(),
            snapshot.current_root(),
        )
        .expect("FCMP++ successor provenance");
        let root = successor.root().history_commitment();
        let root_key = PrivacyRootKeyV1::new(
            self.namespace,
            PrivacyRootRoleV1::OutputSet,
            successor.epoch(),
            root,
        )
        .expect("FCMP++ successor root key");
        self.roots.insert(root_key, provenance);
        self.root_heads.insert(
            self.head_key,
            PrivacyRootHeadRecordV1::new(successor.epoch(), root, provenance, None)
                .expect("FCMP++ successor head"),
        );
    }
}

fn fcmp_persisted_fixture() -> ProofManagedPersistedFixture {
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("fcmp_state").expect("asset name"),
    );
    let bootstrap = PrivacyProofManagedPoolBootstrapV1::MoneroFcmpPlusPlusV1(
        iroha_data_model::privacy::PrivacyFcmpPoolBootstrapV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(0xD1)),
            asset_definition_id,
            initial_outputs: sorted_fcmp_output_tuples(&[11, 21]),
        },
    );
    bootstrap.validate().expect("canonical FCMP++ bootstrap");
    let namespace = bootstrap.namespace();
    let bootstrap_digest = bootstrap.digest().expect("FCMP++ bootstrap digest");
    let initial_root = crate::privacy_engines::proof_managed_pool_initial_root_v1(&bootstrap)
        .expect("native FCMP++ initial root");
    let config_key =
        PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace).expect("config key");
    let mut commitments = Storage::new();
    commitments.insert(
        config_key,
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
            bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            7,
        )
        .expect("FCMP++ bootstrap config"),
    );
    for (position, output) in bootstrap
        .initial_fcmp_outputs()
        .expect("FCMP++ genesis outputs")
        .iter()
        .copied()
        .enumerate()
    {
        let record = PrivacyStateItemRecordV1::fcmp_bootstrap_output(
            bootstrap_digest,
            output,
            u64::try_from(position).expect("genesis position"),
            7,
        )
        .expect("FCMP++ genesis provenance");
        commitments.insert(
            PrivacyCommitmentKeyV1::fcmp_output(namespace, output.output_id())
                .expect("FCMP++ genesis key"),
            record,
        );
    }
    let provenance = PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(
        bootstrap_digest,
        namespace.protocol_id(),
        7,
    )
    .expect("FCMP++ bootstrap provenance");
    let root_key = PrivacyRootKeyV1::new(namespace, PrivacyRootRoleV1::OutputSet, 1, initial_root)
        .expect("FCMP++ bootstrap root key");
    let head_key = PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::OutputSet)
        .expect("FCMP++ head key");
    let mut roots = Storage::new();
    roots.insert(root_key, provenance);
    let mut root_heads = Storage::new();
    root_heads.insert(
        head_key,
        PrivacyRootHeadRecordV1::new(1, initial_root, provenance, None)
            .expect("FCMP++ bootstrap head"),
    );
    ProofManagedPersistedFixture {
        commitments,
        roots,
        root_heads,
        bootstrap,
        bootstrap_digest,
        namespace,
        config_key,
        head_key,
        initial_root,
    }
}

fn validate_proof_managed_fixture_maps(
    protocol_id: PrivacyProtocolIdV1,
    nullifiers: &Storage<PrivacyNullifierKeyV1, PrivacyStateItemRecordV1>,
    commitments: &Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
    roots: &Storage<PrivacyRootKeyV1, PrivacyRootProvenanceV1>,
    root_heads: &Storage<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>,
) -> Result<(), String> {
    let activations = active_protocol_activations(protocol_id, "compiled proof-managed profile");
    validate_privacy_persisted_state_v1(
        &PrivacyConsensusPolicyV1::taira_default(),
        &activations.view(),
        &Storage::<PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1>::new().view(),
        &Storage::<PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1>::new().view(),
        &nullifiers.view(),
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
}

#[test]
fn orchard_bootstrap_is_canonical_authoritative_and_restart_safe() {
    let mut fixture = orchard_persisted_fixture();
    fixture.validate().expect("coherent Orchard bootstrap");
    let snapshot = fixture
        .load_with_retention(
            PrivacyConsensusPolicyV1::taira_default().admission_retained_root_count(),
        )
        .expect("bounded Orchard snapshot");
    assert_eq!(snapshot.namespace(), fixture.namespace);
    assert_eq!(
        snapshot.current_epoch(),
        PRIVACY_ORCHARD_POOL_INITIAL_EPOCH_V1
    );
    assert_eq!(
        snapshot.current_root().into_bytes(),
        crate::privacy_engines::orchard::orchard_empty_root_v1()
    );
    assert_eq!(snapshot.state().tree_size(), 0);
    assert_eq!(snapshot.state().leaf(), None);
    assert!(snapshot.state().ommers().is_empty());
    assert_eq!(snapshot.bootstrap_digest(), fixture.bootstrap_digest);
    assert!(snapshot.contains_retained_anchor(
        PRIVACY_ORCHARD_POOL_INITIAL_EPOCH_V1,
        snapshot.current_root()
    ));
    assert_eq!(snapshot.retention_anchor(), None);

    let activations = norito::json::to_json(&fixture.activations).expect("encode activations");
    let nullifiers = norito::json::to_json(&fixture.nullifiers).expect("encode nullifiers");
    let commitments = norito::json::to_json(&fixture.commitments).expect("encode commitments");
    let roots = norito::json::to_json(&fixture.roots).expect("encode roots");
    let root_heads = norito::json::to_json(&fixture.root_heads).expect("encode root heads");
    fixture.activations = norito::json::from_json(&activations).expect("restore activations");
    fixture.nullifiers = norito::json::from_json(&nullifiers).expect("restore nullifiers");
    fixture.commitments = norito::json::from_json(&commitments).expect("restore commitments");
    fixture.roots = norito::json::from_json(&roots).expect("restore roots");
    fixture.root_heads = norito::json::from_json(&root_heads).expect("restore root heads");
    fixture
        .validate()
        .expect("restored Orchard state preserves every invariant");
}

#[test]
fn orchard_public_dependencies_are_typed_bounded_and_fail_closed() {
    let fixture = orchard_persisted_fixture();
    let state = fixture.state();
    let references = load_privacy_orchard_pool_references_v1(&fixture.commitments.view())
        .expect("canonical Orchard public dependencies");
    assert_eq!(
        references,
        vec![PrivacyOrchardPoolReferenceV1 {
            namespace: fixture.namespace,
            asset_definition_id: state.asset_definition_id().clone(),
            reserve_account: state.reserve_account().clone(),
        }]
    );

    let mut accounts = Storage::<AccountId, ()>::new();
    let mut asset_definitions = Storage::<AssetDefinitionId, ()>::new();
    accounts.insert(state.reserve_account().clone(), ());
    asset_definitions.insert(state.asset_definition_id().clone(), ());
    validate_privacy_orchard_public_dependencies_v1(
        &fixture.commitments.view(),
        &accounts.view(),
        &asset_definitions.view(),
    )
    .expect("both exact public dependencies exist");

    let error = validate_privacy_orchard_public_dependencies_v1(
        &fixture.commitments.view(),
        &Storage::<AccountId, ()>::new().view(),
        &asset_definitions.view(),
    )
    .expect_err("missing reserve account must reject restored state");
    assert!(error.contains("references missing reserve account"));
    assert!(error.contains(&state.reserve_account().to_string()));

    let error = validate_privacy_orchard_public_dependencies_v1(
        &fixture.commitments.view(),
        &accounts.view(),
        &Storage::<AssetDefinitionId, ()>::new().view(),
    )
    .expect_err("missing asset definition must reject restored state");
    assert!(error.contains("references missing asset definition"));
    assert!(error.contains(&state.asset_definition_id().to_string()));
}

#[test]
fn orchard_compact_state_rehashes_and_rejects_impossible_transition_shapes() {
    let fixture = orchard_persisted_fixture();
    let state = fixture.state();
    state.validate().expect("canonical empty state");

    let successor =
        append_orchard_fixture(&state, &[[0; 32], [1; 32]], "two canonical Orchard leaves");
    let advanced = state
        .advance(successor.clone())
        .expect("one two-action transition");
    assert_eq!(advanced.epoch(), state.epoch() + 1);
    assert_eq!(advanced.tree_size(), 2);
    assert_eq!(advanced.asset_definition_id(), state.asset_definition_id());
    assert_eq!(advanced.reserve_account(), state.reserve_account());
    advanced.validate().expect("successor rehashes exactly");

    let no_op = append_orchard_fixture(
        &state,
        &[],
        "empty native append is representable but not a ledger transition",
    );
    assert_eq!(
        state.advance(no_op),
        Err("Orchard successor must append one or two actions")
    );
    let three = append_orchard_fixture(
        &state,
        &[[0; 32], [1; 32], [2; 32]],
        "three leaves fit the tree but exceed the compiled action bound",
    );
    assert_eq!(
        state.advance(three),
        Err("Orchard successor must append one or two actions")
    );

    let mut corruptions = Vec::new();
    let mut changed = state.clone();
    changed.bootstrap_digest = PrivacyOrchardPoolBootstrapDigestV1::new([0; 32]);
    corruptions.push(changed);
    let mut changed = state.clone();
    changed.epoch = 0;
    corruptions.push(changed);
    let mut changed = state.clone();
    changed.root = PrivacyRootV1::new([0; 32]);
    corruptions.push(changed);
    let mut changed = state.clone();
    changed.tree_size = 1;
    corruptions.push(changed);
    let mut changed = advanced.clone();
    changed.epoch = PRIVACY_ORCHARD_POOL_INITIAL_EPOCH_V1;
    corruptions.push(changed);
    let mut changed = advanced.clone();
    changed.tree_size = 3;
    corruptions.push(changed);
    let mut changed = advanced.clone();
    let mut changed_root = changed.root().into_bytes();
    changed_root[0] ^= 1;
    changed.root = PrivacyRootV1::new(changed_root);
    corruptions.push(changed);
    let mut changed = advanced.clone();
    changed.leaf = Some([u8::MAX; 32]);
    corruptions.push(changed);
    let mut changed = advanced;
    changed.ommers.clear();
    corruptions.push(changed);
    for corrupted in corruptions {
        assert!(
            corrupted.validate().is_err(),
            "every malformed or impossible compact state must fail closed"
        );
    }
}

#[test]
fn orchard_persisted_state_rejects_orphans_wrong_roles_and_cross_origin_state() {
    expect_orchard_persisted_error(
        |fixture| fixture.activations = Storage::new(),
        "unregistered protocol",
    );
    expect_orchard_persisted_error(
        |fixture| fixture.commitments = Storage::new(),
        "no authoritative compact frontier",
    );
    expect_orchard_persisted_error(
        |fixture| fixture.roots = Storage::new(),
        "has no retained history",
    );
    expect_orchard_persisted_error(
        |fixture| fixture.root_heads = Storage::new(),
        "has no current head",
    );
    expect_orchard_persisted_error(
        |fixture| {
            fixture.commitments.insert(
                fixture.state_key,
                PrivacyStateItemRecordV1::zk_ams_verified_proof(
                    PrivacyZkAmsRegistryBootstrapDigestV1::new(nonzero(0x31)),
                    PrivacyStatementDigestV1::new(nonzero(0x32)),
                    3,
                    0,
                )
                .expect("locally valid wrong-role record"),
            );
        },
        "wrong-role provenance",
    );
    expect_orchard_persisted_error(
        |fixture| {
            let mut state = fixture.state();
            state.bootstrap_digest = PrivacyOrchardPoolBootstrapDigestV1::new(nonzero(0x33));
            fixture.set_state(state);
        },
        "origin differs from its pool state",
    );
    expect_orchard_persisted_error(
        |fixture| {
            let snapshot = fixture
                .load_with_retention(
                    PrivacyConsensusPolicyV1::taira_default().admission_retained_root_count(),
                )
                .expect("bootstrap snapshot");
            let successor = snapshot
                .derive_successor(&[[0; 32]])
                .expect("valid but uncommitted successor");
            fixture.set_state(successor);
        },
        "compact frontier does not equal its current root head",
    );
    expect_orchard_persisted_error(
        |fixture| {
            let head = *fixture
                .root_heads
                .view()
                .get(&fixture.head_key)
                .expect("bootstrap head");
            fixture.root_heads.insert(
                fixture.head_key,
                PrivacyRootHeadRecordV1::new(
                    head.epoch(),
                    PrivacyRootV1::new(nonzero(0x34)),
                    head.provenance(),
                    None,
                )
                .expect("locally valid mismatched head"),
            );
        },
        "does not equal latest",
    );
    expect_orchard_persisted_error(
        |fixture| {
            let key = *fixture
                .roots
                .view()
                .iter()
                .next()
                .map(|(key, _)| key)
                .expect("bootstrap root");
            fixture.roots.insert(
                key,
                PrivacyRootProvenanceV1::governance(
                    PrivacyRootPublicationDigestV1::new(nonzero(0x35)),
                    9,
                )
                .expect("locally valid wrong origin"),
            );
        },
        "invalid provenance",
    );
}

#[test]
fn orchard_nullifiers_are_canonical_pool_scoped_origin_bound_and_restart_safe() {
    let mut fixture = orchard_persisted_fixture();
    let nullifier = [0; 32];
    let key = PrivacyNullifierKeyV1::orchard_nullifier(fixture.namespace, nullifier)
        .expect("canonical Orchard nullifier");
    let record = PrivacyStateItemRecordV1::orchard_verified_nullifier(
        fixture.bootstrap_digest,
        PrivacyStatementDigestV1::new(nonzero(0x41)),
        10,
        0,
    )
    .expect("verified nullifier record");
    fixture.nullifiers.insert(key, record.clone());
    fixture.validate().expect("origin-bound nullifier");
    let encoded = norito::json::to_json(&fixture.nullifiers).expect("encode nullifiers");
    fixture.nullifiers = norito::json::from_json(&encoded).expect("restore nullifiers");
    fixture
        .validate()
        .expect("canonical nullifier survives restart");

    assert!(
        PrivacyNullifierKeyV1::orchard_nullifier(fixture.namespace, [u8::MAX; 32]).is_err(),
        "non-canonical Pallas-base encodings must reject"
    );
    assert!(
        PrivacyNullifierKeyV1::orchard_nullifier(vega_namespace(), nullifier).is_err(),
        "a nullifier cannot be relabeled into another protocol namespace"
    );

    let mut cross_origin = orchard_persisted_fixture();
    cross_origin.nullifiers.insert(
        key,
        PrivacyStateItemRecordV1::orchard_verified_nullifier(
            PrivacyOrchardPoolBootstrapDigestV1::new(nonzero(0x42)),
            PrivacyStatementDigestV1::new(nonzero(0x43)),
            10,
            0,
        )
        .expect("locally valid cross-origin record"),
    );
    assert!(
        cross_origin
            .validate()
            .expect_err("cross-origin nullifier")
            .contains("wrong-role or cross-bootstrap")
    );

    let mut wrong_role = orchard_persisted_fixture();
    wrong_role.nullifiers.insert(
        key,
        PrivacyStateItemRecordV1::zk_ams_verified_proof(
            PrivacyZkAmsRegistryBootstrapDigestV1::new(nonzero(0x44)),
            PrivacyStatementDigestV1::new(nonzero(0x45)),
            10,
            0,
        )
        .expect("locally valid wrong-role record"),
    );
    assert!(
        wrong_role
            .validate()
            .expect_err("wrong-role nullifier")
            .contains("wrong-role or cross-bootstrap")
    );

    let mut orphan = orchard_persisted_fixture();
    let orphan_namespace = orchard_namespace(0x46);
    let orphan_key = PrivacyNullifierKeyV1::orchard_nullifier(orphan_namespace, nullifier)
        .expect("canonical orphan key");
    orphan.nullifiers.insert(orphan_key, record);
    assert!(
        orphan
            .validate()
            .expect_err("orphan nullifier")
            .contains("no authoritative note-commitment pool")
    );
}

#[test]
fn orchard_retained_window_rejects_gaps_duplicates_forgery_and_bad_anchors() {
    let rolled = || {
        let mut fixture = orchard_persisted_fixture();
        for index in 0..5 {
            fixture.advance_with_retention(3, &[if index % 2 == 0 { [0; 32] } else { [1; 32] }]);
        }
        let snapshot = fixture
            .load_with_retention(3)
            .expect("valid retained Orchard window");
        assert_eq!(snapshot.current_epoch(), 6);
        assert_eq!(
            snapshot
                .retention_anchor()
                .expect("pruned prefix anchor")
                .epoch(),
            3
        );
        assert_eq!(fixture.roots.view().iter().count(), 3);
        fixture
    };

    let mut restart = rolled();
    let commitments = norito::json::to_json(&restart.commitments).expect("encode compact state");
    let roots = norito::json::to_json(&restart.roots).expect("encode retained roots");
    let heads = norito::json::to_json(&restart.root_heads).expect("encode root heads");
    restart.commitments = norito::json::from_json(&commitments).expect("restore compact state");
    restart.roots = norito::json::from_json(&roots).expect("restore retained roots");
    restart.root_heads = norito::json::from_json(&heads).expect("restore root heads");
    restart
        .load_with_retention(3)
        .expect("retained window survives exact restart");

    let mut fixture = rolled();
    let removed_key = root_entries(&fixture.roots)[1].0;
    remove_root(&mut fixture.roots, removed_key);
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("middle gap")
            .contains("gap or forged parent")
    );

    let mut fixture = rolled();
    let (first_key, first_provenance) = first_root_entry(&fixture.roots, "first retained root");
    let duplicate_key = PrivacyRootKeyV1::new(
        fixture.namespace,
        PrivacyRootRoleV1::NoteCommitmentAnchor,
        first_key.epoch(),
        PrivacyRootV1::new(nonzero(0x51)),
    )
    .expect("same-epoch alternate root");
    fixture.roots.insert(duplicate_key, first_provenance);
    assert!(
        fixture
            .load_with_retention(4)
            .expect_err("duplicate epoch")
            .contains("duplicate epoch")
    );

    let mut fixture = rolled();
    let retained = root_entries(&fixture.roots);
    fixture.roots.insert(retained[0].0, retained[1].1);
    fixture.roots.insert(retained[1].0, retained[0].1);
    assert!(
        fixture.load_with_retention(3).is_err(),
        "reordered successor provenance must reject"
    );

    let mut fixture = rolled();
    let (first_key, first_provenance) = first_root_entry(&fixture.roots, "first retained root");
    let PrivacyRootProvenanceV1::OrchardPoolSuccessor {
        statement_digest,
        admitted_at_height,
        action_index,
        parent_epoch,
        ..
    } = first_provenance
    else {
        panic!("rolled Orchard prefix starts with a successor");
    };
    fixture.roots.insert(
        first_key,
        PrivacyRootProvenanceV1::orchard_pool_successor(
            fixture.bootstrap_digest,
            statement_digest,
            admitted_at_height,
            action_index,
            parent_epoch,
            PrivacyRootV1::new(nonzero(0x52)),
        )
        .expect("locally valid forged parent"),
    );
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("forged pruned-prefix parent")
            .contains("exact pruned-prefix anchor")
    );

    let mut fixture = rolled();
    let (last_key, last_provenance) = root_entries(&fixture.roots)
        .last()
        .copied()
        .expect("latest retained root");
    let PrivacyRootProvenanceV1::OrchardPoolSuccessor {
        statement_digest,
        admitted_at_height,
        action_index,
        parent_epoch,
        parent_root,
        ..
    } = last_provenance
    else {
        panic!("latest Orchard root is a successor");
    };
    let forged = PrivacyRootProvenanceV1::orchard_pool_successor(
        PrivacyOrchardPoolBootstrapDigestV1::new(nonzero(0x53)),
        statement_digest,
        admitted_at_height,
        action_index,
        parent_epoch,
        parent_root,
    )
    .expect("locally valid cross-origin successor");
    fixture.roots.insert(last_key, forged);
    fixture.root_heads.insert(
        fixture.head_key,
        PrivacyRootHeadRecordV1::new(
            last_key.epoch(),
            last_key.root(),
            forged,
            fixture
                .root_heads
                .view()
                .get(&fixture.head_key)
                .expect("rolled head")
                .retention_anchor(),
        )
        .expect("cross-origin head"),
    );
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("cross-origin successor")
            .contains("different pool bootstrap")
    );

    for anchor in [
        None,
        Some(
            PrivacyRootRetentionAnchorV1::new(3, PrivacyRootV1::new(nonzero(0x54)))
                .expect("wrong-root anchor"),
        ),
        Some(
            PrivacyRootRetentionAnchorV1::new(2, PrivacyRootV1::new(nonzero(0x55)))
                .expect("stale anchor"),
        ),
        Some(
            PrivacyRootRetentionAnchorV1::new(4, PrivacyRootV1::new(nonzero(0x56)))
                .expect("advanced anchor"),
        ),
    ] {
        let mut fixture = rolled();
        let head = *fixture
            .root_heads
            .view()
            .get(&fixture.head_key)
            .expect("rolled head");
        fixture.root_heads.insert(
            fixture.head_key,
            PrivacyRootHeadRecordV1::new(head.epoch(), head.root(), head.provenance(), anchor)
                .expect("locally valid forged anchor"),
        );
        assert!(
            fixture.load_with_retention(3).is_err(),
            "missing, wrong-root, stale, and advanced anchors must reject"
        );
    }

    let mut fixture = orchard_persisted_fixture();
    let bootstrap_key = first_root_entry(&fixture.roots, "bootstrap key").0;
    fixture.roots.insert(
        bootstrap_key,
        PrivacyRootProvenanceV1::governance(PrivacyRootPublicationDigestV1::new(nonzero(0x57)), 9)
            .expect("wrong-role origin"),
    );
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("governance-forged Orchard origin")
            .contains("invalid provenance")
    );
}

#[test]
fn due_activation_plan_preserves_schedule_across_height_jump_and_restart() {
    let proposal = activation_proposal();
    let key = PrivacyActivationKeyV1::new(proposal.protocol_id);
    let mut activations = Storage::new();
    activations.insert(key, proposal);

    assert!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_299)
            .expect("valid registry")
            .is_empty()
    );

    let promotions = plan_due_privacy_activation_promotions_v1(&activations.view(), 1_337)
        .expect("height jump promotes due proposal");
    assert_eq!(promotions.len(), 1);
    assert_eq!(
        promotions[0].1.lifecycle,
        PrivacyProtocolLifecycleV1::Active(iroha_data_model::privacy::PrivacyActiveLifecycleV1 {
            proposed_at_height: 1_000,
            activated_at_height: 1_300,
            state_since_height: 1_300,
        })
    );

    for (key, record) in promotions {
        activations.insert(key, record);
    }
    assert!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_338)
            .expect("restored active registry")
            .is_empty(),
        "promotion must happen exactly once"
    );
}

#[test]
fn malformed_activation_aborts_entire_promotion_plan_without_mutation() {
    let proposal = activation_proposal();
    let valid_key = PrivacyActivationKeyV1::new(proposal.protocol_id);
    let mismatched_key = PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::PqMaspStarkV0);
    let mut activations = Storage::new();
    activations.insert(valid_key, proposal);
    activations.insert(mismatched_key, proposal);

    assert!(matches!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_300),
        Err(PrivacyActivationPromotionErrorV1::KeyProtocolMismatch(_))
    ));
    assert_eq!(
        activations
            .view()
            .get(&valid_key)
            .expect("valid record remains")
            .lifecycle,
        proposal.lifecycle,
        "read-only planning cannot partially promote an earlier record"
    );
}

#[test]
fn promotion_rejects_a_missed_protocol_limit_schedule() {
    let (proposal, _) = activation_with_tighter_aggregation_limit();
    let key = PrivacyActivationKeyV1::new(proposal.protocol_id);
    let mut activations = Storage::new();
    activations.insert(key, proposal);

    assert!(matches!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_301),
        Err(PrivacyActivationPromotionErrorV1::MissedProtocolLimits(error))
            if error.protocol_id == proposal.protocol_id
                && error.effective_at_height == 1_300
                && error.incoming_height == 1_301
    ));
}

#[test]
fn protocol_limit_schedule_applies_with_lifecycle_only_at_exact_height() {
    let (proposal, next_limits) = activation_with_tighter_aggregation_limit();
    let key = PrivacyActivationKeyV1::new(proposal.protocol_id);
    let mut activations = Storage::new();
    activations.insert(key, proposal);

    assert!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_299)
            .expect("valid pre-effective registry")
            .is_empty()
    );
    let promotions = plan_due_privacy_activation_promotions_v1(&activations.view(), 1_300)
        .expect("lifecycle and protocol limits apply atomically");
    assert_eq!(promotions.len(), 1);
    let promoted = promotions[0].1;
    assert_eq!(promoted.protocol_limits, next_limits);
    assert_eq!(promoted.pending_protocol_limits_tightening, None);
    assert_eq!(
        promoted.lifecycle,
        PrivacyProtocolLifecycleV1::Active(iroha_data_model::privacy::PrivacyActiveLifecycleV1 {
            proposed_at_height: 1_000,
            activated_at_height: 1_300,
            state_since_height: 1_300,
        })
    );

    assert!(
        validate_privacy_activations_at_committed_height_v1(&activations.view(), 999)
            .expect_err("a snapshot cannot contain a future-admitted schedule")
            .contains("scheduled-at")
    );
    validate_privacy_activations_at_committed_height_v1(&activations.view(), 1_299)
        .expect("effective E is valid in committed E-1");
    assert!(
        validate_privacy_activations_at_committed_height_v1(&activations.view(), 1_300)
            .expect_err("effective E cannot remain pending in committed E")
            .contains("not after committed height")
    );
}

#[test]
fn restored_activation_lifecycle_is_exact_at_committed_height() {
    let validate = |record: PrivacyProtocolActivationRecordV1, committed_height| {
        let key = PrivacyActivationKeyV1::new(record.protocol_id);
        let mut activations = Storage::new();
        activations.insert(key, record);
        validate_privacy_activations_at_committed_height_v1(&activations.view(), committed_height)
    };

    let proposal = activation_proposal();
    assert!(
        validate(proposal, 999)
            .expect_err("future proposal admission must reject")
            .contains("proposal height")
    );
    validate(proposal, 1_000).expect("proposal is durable at its admission height");
    assert!(
        validate(proposal, 1_300)
            .expect_err("due proposal must already be promoted")
            .contains("remains proposed")
    );

    let mut active = proposal;
    active.lifecycle = PrivacyProtocolLifecycleV1::Active(PrivacyActiveLifecycleV1 {
        proposed_at_height: 1_000,
        activated_at_height: 1_300,
        state_since_height: 1_300,
    });
    assert!(
        validate(active, 1_299)
            .expect_err("future active interval must reject")
            .contains("activation height")
    );
    validate(active, 1_300).expect("active E is durable in committed E");

    let mut suspended = active;
    suspended.lifecycle = PrivacyProtocolLifecycleV1::Suspended(PrivacySuspendedLifecycleV1 {
        proposed_at_height: 1_000,
        activated_at_height: 1_300,
        state_since_height: 1_400,
    });
    assert!(
        validate(suspended, 1_399)
            .expect_err("future suspension must reject")
            .contains("lifecycle state height")
    );
    validate(suspended, 1_400).expect("suspension is durable at its exact transition height");

    let mut retired = proposal;
    retired.lifecycle = PrivacyProtocolLifecycleV1::Retired(PrivacyRetiredLifecycleV1 {
        proposed_at_height: 1_000,
        activated_at_height: None,
        state_since_height: 1_200,
    });
    assert!(
        validate(retired, 1_199)
            .expect_err("future retirement must reject")
            .contains("lifecycle state height")
    );
    validate(retired, 1_200).expect("retirement is durable at its exact transition height");

    let mut uncompiled = active;
    uncompiled.verifier_digest = PrivacyVerifierDigestV1::new(nonzero(0xD7));
    assert!(
        validate(uncompiled, 1_300)
            .expect_err("uncompiled restored activation must reject")
            .contains("not compiled")
    );
}

#[test]
fn promotion_rejects_structurally_valid_but_uncompiled_binding() {
    let mut proposal = activation_proposal();
    proposal.verifier_digest = PrivacyVerifierDigestV1::new(nonzero(0xD7));
    proposal
        .validate()
        .expect("non-zero alternate digest remains structurally valid");
    let key = PrivacyActivationKeyV1::new(proposal.protocol_id);
    let mut activations = Storage::new();
    activations.insert(key, proposal);

    assert!(matches!(
        plan_due_privacy_activation_promotions_v1(&activations.view(), 1_300),
        Err(PrivacyActivationPromotionErrorV1::CompiledProfile(error))
            if error.protocol_id == PrivacyProtocolIdV1::VeRangeTransparentRangeV1
            && matches!(
                &error.source,
                crate::privacy_profiles::CompiledPrivacyProfileValidationErrorV1::VerifierDigestMismatch
            )
    ));
    assert_eq!(
        activations
            .view()
            .get(&key)
            .expect("record remains")
            .lifecycle,
        proposal.lifecycle,
        "failed compiled-profile validation cannot partially promote"
    );
}

#[test]
fn pgc_account_root_commits_namespace_epoch_order_and_ciphertexts() {
    let namespace = pgc_namespace(20);
    let accounts = pgc_accounts(16);
    let root = compute_privacy_pgc_account_state_root_v1(namespace, 7, 160, &accounts)
        .expect("canonical PGC account table");
    assert_eq!(
        compute_privacy_pgc_account_state_root_v1(namespace, 7, 160, &accounts)
            .expect("same input"),
        root,
        "root derivation must be deterministic"
    );
    assert_ne!(
        compute_privacy_pgc_account_state_root_v1(pgc_namespace(21), 7, 160, &accounts)
            .expect("different pool"),
        root,
        "pool namespace must be domain bound"
    );
    assert_ne!(
        compute_privacy_pgc_account_state_root_v1(namespace, 8, 160, &accounts)
            .expect("different epoch"),
        root,
        "epoch must be committed"
    );
    assert_ne!(
        compute_privacy_pgc_account_state_root_v1(namespace, 7, 161, &accounts)
            .expect("different supply"),
        root,
        "aggregate supply must be committed"
    );
    assert_ne!(
        compute_privacy_pgc_account_state_root_v1(namespace, 7, u32::MAX, &accounts)
            .expect("inclusive u32 boundary"),
        root,
        "maximum aggregate supply must be hashed without wrapping"
    );

    let mut changed = accounts.clone();
    changed[5].encrypted_balance.left = pgc_accounts(16)[7].encrypted_balance.right;
    assert_ne!(
        compute_privacy_pgc_account_state_root_v1(namespace, 7, 160, &changed)
            .expect("changed ciphertext"),
        root,
        "every encrypted-balance component must be committed"
    );
}

#[test]
fn pgc_account_root_rejects_noncanonical_tables() {
    let namespace = pgc_namespace(20);
    let accounts = pgc_accounts(16);
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 0, 160, &accounts),
        Err(PrivacyPgcAccountStateRootErrorV1::ZeroEpoch),
        "epoch zero must fail at the typed public boundary"
    );
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 0, &accounts),
        Err(PrivacyPgcAccountStateRootErrorV1::ZeroTotalSupply),
        "zero supply must fail at the typed public boundary"
    );
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 160, &accounts[..15]),
        Err(PrivacyPgcAccountStateRootErrorV1::InvalidAccountCount),
        "cardinality outside the closed 16/32/64 set must fail explicitly"
    );

    let mut unordered = accounts.clone();
    unordered.swap(4, 5);
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 160, &unordered),
        Err(PrivacyPgcAccountStateRootErrorV1::KeysNotStrictlyIncreasing),
        "account keys must have one canonical strict order"
    );

    let mut duplicate = accounts.clone();
    duplicate[5].public_key = duplicate[4].public_key;
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 160, &duplicate),
        Err(PrivacyPgcAccountStateRootErrorV1::KeysNotStrictlyIncreasing),
        "duplicate accounts must fail at the ordering gate"
    );

    let mut zero_component = accounts;
    zero_component[3].encrypted_balance.right = PrivacyP256PointV1::new([0; 33]);
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 160, &zero_component),
        Err(PrivacyPgcAccountStateRootErrorV1::ZeroPoint),
        "zero encoded points must fail before hashing"
    );

    let mut off_curve = pgc_accounts(16);
    let mut invalid = [u8::MAX; 33];
    invalid[0] = 2;
    off_curve[3].encrypted_balance.right = PrivacyP256PointV1::new(invalid);
    assert_eq!(
        derive_privacy_pgc_account_state_root_v1(namespace, 1, 160, &off_curve),
        Err(PrivacyPgcAccountStateRootErrorV1::InvalidPoint),
        "non-zero off-curve encodings must not enter durable account state"
    );
}

#[test]
fn persisted_pgc_state_survives_exact_json_restart_validation() {
    let mut fixture = pgc_persisted_fixture();
    fixture.validate().expect("coherent bootstrap state");
    let runtime_snapshot = load_privacy_pgc_pool_snapshot_v1(
        fixture.namespace,
        PrivacyConsensusLimitsV1::taira_default().retained_root_count,
        &fixture.pgc_accounts.view(),
        &fixture.pgc_pool_invariants.view(),
        &fixture.roots.view(),
        &fixture.root_heads.view(),
    )
    .expect("bounded runtime snapshot");
    assert_eq!(runtime_snapshot.namespace(), fixture.namespace);
    assert_eq!(runtime_snapshot.accounts().len(), 16);
    assert_eq!(
        runtime_snapshot.current_epoch(),
        PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1
    );
    assert_eq!(runtime_snapshot.current_root(), fixture.root);
    assert_eq!(
        runtime_snapshot.retained_current_root(),
        Some((PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1, fixture.root))
    );

    let activations =
        norito::json::to_json(&fixture.activations).expect("encode activation storage");
    let accounts = norito::json::to_json(&fixture.pgc_accounts).expect("encode account storage");
    let invariants =
        norito::json::to_json(&fixture.pgc_pool_invariants).expect("encode invariant storage");
    let nullifiers = norito::json::to_json(&fixture.nullifiers).expect("encode nullifier storage");
    let commitments =
        norito::json::to_json(&fixture.commitments).expect("encode commitment storage");
    let roots = norito::json::to_json(&fixture.roots).expect("encode root storage");
    let root_heads = norito::json::to_json(&fixture.root_heads).expect("encode root-head storage");

    fixture.activations =
        norito::json::from_json(&activations).expect("restore activation storage");
    fixture.pgc_accounts = norito::json::from_json(&accounts).expect("restore account storage");
    fixture.pgc_pool_invariants =
        norito::json::from_json(&invariants).expect("restore invariant storage");
    fixture.nullifiers = norito::json::from_json(&nullifiers).expect("restore nullifier storage");
    fixture.commitments =
        norito::json::from_json(&commitments).expect("restore commitment storage");
    fixture.roots = norito::json::from_json(&roots).expect("restore root storage");
    fixture.root_heads = norito::json::from_json(&root_heads).expect("restore root-head storage");

    fixture
        .validate()
        .expect("restored state must preserve every cross-map invariant");
}

#[test]
fn persisted_pgc_state_rejects_every_orphan_class() {
    expect_pgc_persisted_error(
        |fixture| fixture.activations = Storage::new(),
        "unregistered protocol",
    );
    expect_pgc_persisted_error(
        |fixture| fixture.pgc_pool_invariants = Storage::new(),
        "no pool invariant",
    );
    expect_pgc_persisted_error(
        |fixture| fixture.pgc_accounts = Storage::new(),
        "has no encrypted account table",
    );
    expect_pgc_persisted_error(
        |fixture| fixture.roots = Storage::new(),
        "has no retained history",
    );
    expect_pgc_persisted_error(
        |fixture| fixture.root_heads = Storage::new(),
        "has no current head",
    );
}

#[test]
fn persisted_pgc_state_rejects_supply_digest_root_epoch_and_provenance_corruption() {
    expect_pgc_persisted_error(
        |fixture| {
            fixture.pgc_pool_invariants.insert(
                fixture.invariant_key,
                PrivacyPgcPoolInvariantV1::new(
                    161,
                    fixture.root,
                    fixture.bootstrap_digest,
                    fixture.bootstrap_proof_digest,
                )
                .expect("altered supply remains locally valid"),
            );
        },
        "does not match its root head",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.pgc_pool_invariants.insert(
                fixture.invariant_key,
                PrivacyPgcPoolInvariantV1::new(
                    160,
                    PrivacyRootV1::new(nonzero(0xC0)),
                    fixture.bootstrap_digest,
                    fixture.bootstrap_proof_digest,
                )
                .expect("altered bootstrap root remains locally valid"),
            );
        },
        "bootstrap root provenance differs from its immutable invariant",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.pgc_pool_invariants.insert(
                fixture.invariant_key,
                PrivacyPgcPoolInvariantV1::new(
                    160,
                    fixture.root,
                    PrivacyPgcAccountBootstrapDigestV1::new(nonzero(0xC1)),
                    fixture.bootstrap_proof_digest,
                )
                .expect("altered public digest remains locally valid"),
            );
        },
        "bootstrap root provenance differs from its immutable invariant",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.pgc_pool_invariants.insert(
                fixture.invariant_key,
                PrivacyPgcPoolInvariantV1::new(
                    160,
                    fixture.root,
                    fixture.bootstrap_digest,
                    PrivacyPgcBootstrapProofDigestV1::new(nonzero(0xC2)),
                )
                .expect("altered proof digest remains locally valid"),
            );
        },
        "bootstrap root provenance differs from its immutable invariant",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.replace_first_account(1, None, "altered epoch remains locally valid");
        },
        "contains mixed epochs",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.replace_first_account(
                0,
                Some(
                    PrivacyPgcAccountProvenanceV1::verified_proof(
                        PrivacyStatementDigestV1::new(nonzero(0xC3)),
                        9,
                        0,
                    )
                    .expect("alternate provenance"),
                ),
                "altered provenance remains locally valid",
            );
        },
        "contains mixed provenance",
    );
    expect_pgc_persisted_error(
        |fixture| {
            fixture.replace_root_and_head(
                PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1,
                PrivacyRootV1::new(nonzero(0xC4)),
                fixture.provenance,
            );
        },
        "bootstrap root provenance differs from its immutable invariant",
    );
    expect_pgc_persisted_error(
        |fixture| {
            let wrong = PrivacyRootProvenanceV1::verified_bootstrap(
                fixture.bootstrap_digest,
                fixture.bootstrap_proof_digest,
                10,
            )
            .expect("different admitted height");
            fixture.root_heads.insert(
                fixture.head_key,
                PrivacyRootHeadRecordV1::new(
                    PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1,
                    fixture.root,
                    wrong,
                    None,
                )
                .expect("locally valid mismatched head"),
            );
        },
        "does not equal latest history entry",
    );
    expect_pgc_persisted_error(
        |fixture| {
            let governance = PrivacyRootProvenanceV1::governance(
                PrivacyRootPublicationDigestV1::new(nonzero(0xC5)),
                9,
            )
            .expect("governance provenance");
            fixture.replace_root_and_head(
                PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1,
                fixture.root,
                governance,
            );
        },
        "begins with invalid provenance",
    );
}

#[test]
fn persisted_pgc_state_allows_only_proof_successors_after_verified_bootstrap() {
    let mut fixture = pgc_persisted_fixture();
    let statement_digest = PrivacyStatementDigestV1::new(nonzero(0xD1));
    let account_provenance = PrivacyPgcAccountProvenanceV1::verified_proof(statement_digest, 10, 0)
        .expect("proof account provenance");
    let invariant = *fixture
        .pgc_pool_invariants
        .view()
        .get(&fixture.invariant_key)
        .expect("pool invariant");
    let root_provenance = PrivacyRootProvenanceV1::verified_pgc_successor(
        statement_digest,
        10,
        0,
        PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1,
        fixture.root,
        invariant
            .digest(fixture.namespace)
            .expect("pool invariant digest"),
    )
    .expect("proof root provenance");
    let account_table = fixture.account_table();
    for key in &fixture.account_keys {
        let encrypted_balance = fixture
            .pgc_accounts
            .view()
            .get(key)
            .expect("account")
            .encrypted_balance();
        fixture.pgc_accounts.insert(
            *key,
            PrivacyPgcAccountStateV1::new(
                encrypted_balance,
                PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1 + 1,
                account_provenance,
            )
            .expect("proof-updated account"),
        );
    }
    let successor_epoch = PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1 + 1;
    let successor_root = compute_privacy_pgc_account_state_root_v1(
        fixture.namespace,
        successor_epoch,
        160,
        &account_table,
    )
    .expect("successor root");
    let successor_key = PrivacyRootKeyV1::new(
        fixture.namespace,
        PrivacyRootRoleV1::PgcAccountState,
        successor_epoch,
        successor_root,
    )
    .expect("successor root key");
    fixture.roots.insert(successor_key, root_provenance);
    fixture.root_heads.insert(
        fixture.head_key,
        PrivacyRootHeadRecordV1::new(successor_epoch, successor_root, root_provenance, None)
            .expect("successor head"),
    );
    fixture
        .validate()
        .expect("one verified-proof successor is coherent");

    expect_pgc_persisted_error(
        |fixture| {
            let second_bootstrap = PrivacyRootProvenanceV1::verified_bootstrap(
                fixture.bootstrap_digest,
                fixture.bootstrap_proof_digest,
                10,
            )
            .expect("second bootstrap provenance");
            let second_root = PrivacyRootV1::new(nonzero(0xD2));
            fixture.roots.insert(
                PrivacyRootKeyV1::new(
                    fixture.namespace,
                    PrivacyRootRoleV1::PgcAccountState,
                    PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1 + 1,
                    second_root,
                )
                .expect("second root"),
                second_bootstrap,
            );
            fixture.root_heads.insert(
                fixture.head_key,
                PrivacyRootHeadRecordV1::new(
                    PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1 + 1,
                    second_root,
                    second_bootstrap,
                    None,
                )
                .expect("second head"),
            );
        },
        "contains a non-PGC successor",
    );
}
