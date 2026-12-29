use std::{str::FromStr as _, sync::OnceLock};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    asset::AssetDefinitionId,
    domain::DomainId,
    name::Name,
    privacy::{
        BootleLanternAllowedAttributeValuesV1, BootleLanternAttributeValueV1,
        BootleLanternDisclosedAttributeV1, IROHA_JINDO_MAX_ROUNDED_COMMITMENT_COEFFICIENT_V1,
        IrohaZkAmsProofV1, PrivacyActiveLifecycleV1, PrivacyBootleLanternIssuerPolicyDigestV1,
        PrivacyChallengeV1, PrivacyCredentialDocumentTypeV1, PrivacyEncryptionKeyV1,
        PrivacyEngineIdV1, PrivacyFcmpInputPublicV1, PrivacyFcmpKeyImageV1,
        PrivacyFcmpPoolBootstrapV1, PrivacyFcmpTreeRootV1, PrivacyIssuerIdV1,
        PrivacyIvmPrivateNotePoolBootstrapV1, PrivacyJindoFieldElementV1, PrivacyNamespaceScopeV1,
        PrivacyNoteEncryptionKeyDigestV1, PrivacyOrchardActionV1,
        PrivacyOrchardPoolBootstrapDigestV1, PrivacyP256PointV1, PrivacyParameterDigestV1,
        PrivacyParameterIdV1, PrivacyPgcAccountBootstrapDigestV1, PrivacyPgcBootstrapProofDigestV1,
        PrivacyPolicyIdV1, PrivacyPoolIdV1, PrivacyPoolNamespaceV1, PrivacyPqMaspPoolBootstrapV1,
        PrivacyProofManagedPoolBootstrapV1, PrivacyProofSystemIdV1, PrivacyProofV1,
        PrivacyProposedLifecycleV1, PrivacyProtocolLifecycleV1, PrivacyRecipientIdV1,
        PrivacyRootPublicationV1, PrivacySessionTranscriptDigestV1, PrivacyStatementContextV1,
        PrivacyStatementValidationError, PrivacyTransactionIntentDigestV1,
        PrivacyValueBalanceDirectionV1, PrivacyValueBalanceV1,
        PrivacyVegaDeviceAuthenticationDigestV1, PrivacyVegaMdlDateV1,
        PrivacyVegaMdlDigestAlgorithmV1, PrivacyVegaMdlNamespaceV1,
        PrivacyVegaMdlSignatureAlgorithmV1, PrivacyX509CrlDerDigestV1,
        PrivacyZkAmsAdmissionAnchorV1, PrivacyZkAmsBatchAdmissionV1, PrivacyZkAmsCredentialNonceV1,
        PrivacyZkAmsKeyImageV1, PrivacyZkAmsPersonhoodCredentialV1, PrivacyZkAmsProvisionAccountV1,
        PrivacyZkAmsRegistryBootstrapV1, PrivacyZkAmsRegistryIdV1, PrivacyZkAmsSeedPublicKeyV1,
        PrivacyZkAmsSubjectCommitmentV1, PrivacyZkX509CrlRecordV1,
        VeRangeTransparentRangeStatementV1, ZK_AMS_PHC_VERSION_V1,
        ZK_AMS_REGISTRY_BOOTSTRAP_INITIAL_EPOCH_V1, ZkAcePqAuthorizationStatementV1,
        zk_ams_registry_record_digest_v1,
    },
    zk::derive_zk_ace_privacy_authorization_digest,
};
use iroha_zkp_halo2::vega::MAX_VEGA_PROOF_BYTES_V1;
use iroha_zkp_halo2::vega::ZkAmsMaskedProverConfigV1;
use mv::storage::Storage;
use p256::ecdsa::{
    Signature as P256Signature, SigningKey as P256SigningKey, signature::hazmat::PrehashSigner as _,
};
use rand_core_06::{CryptoRng, Error as RngError, RngCore};
use sha2::{Digest, Sha256};

use super::*;
use crate::{
    privacy_engines::{
        anonymous_pgc::{
            TwistedElGamalKeyPairV1, add_ciphertexts, encrypt_with_randomness,
            payment::{
                AnonymousPgcPaymentWitnessV1, encrypt_signed_with_randomness, prove_payment,
            },
        },
        bootle_lantern::{
            codec::PROOF_BYTES_V1 as BOOTLE_LANTERN_PROOF_BYTES_V1,
            issuer::{
                BootleLanternIssuerKeyPairV1, BootleLanternIssuerPolicyMetadataV1,
                holder_finalize_blind_issuance_v1, holder_prepare_blind_issuance_with_rng_v1,
                issuer_blind_issue_with_rng_v1,
            },
            prove_bound_presentation_v1,
        },
        fcmp_plus_plus::{
            FcmpInputRerandomizationV1, FcmpProverInputV1, FcmpWalletNoteV1,
            build_fcmp_frontier_v1, encrypt_fcmp_wallet_note_v1, fcmp_recipient_public_key_v1,
            fcmp_test_spendable_output_v1, prove_fcmp_plus_plus_v1,
        },
        ivm_private_note::private_note_statement_fixture_v1,
        jindo::{
            JINDO_NATIVE_PROOF_BYTES_V1, commit_polynomial_v1, evaluate_polynomial_v1,
            prove_batched_evaluation_v1,
        },
        orchard::tests::build_fixture as orchard_native_fixture,
        p256::SecretScalarV1,
        pq_masp::{
            relation::{
                derive_pq_masp_note_commitment_v1, derive_pq_masp_note_encryption_keys_digest_v1,
                tests::valid_fixture as pq_masp_fixture,
            },
            wire::{authorize_pq_masp_stark_proof_v1, derive_pq_masp_authorization_key_digest_v1},
        },
        vega::derive_device_authentication_digest_v1,
        verange::{commit, prove_batch},
        zk_ace::{ZkAcePrivacyWitnessV1, prove_zk_ace_privacy_v1},
        zk_ams::{
            ZK_AMS_MAX_ADMISSION_BATCH_SIZE_V1, ZK_AMS_MIN_RING_SIZE_V1,
            ZkAmsBatchCredentialWitnessV1, ZkAmsSeedSecretV1, prove_zk_ams_batch_admission_v1,
            sign_zk_ams_provision_statement_v1, zk_ams_generator_digest_v1, zk_ams_key_image_v1,
            zk_ams_registry_transition_root_v1, zk_ams_seed_public_key_v1,
        },
        zk_x509::{
            credential_stark::{
                ZkX509CredentialProofErrorV1, ZkX509CredentialPublicBindingV1,
                encode_zk_x509_credential_envelope_v1,
            },
            relation::release_fixture::build_zk_x509_release_fixture_v1,
        },
    },
    privacy_profiles::{
        CompiledPrivacyProfileV1, compiled_privacy_profile_v1,
        zk_x509_release_candidate_profile_material_v1,
    },
    privacy_state::{
        PrivacyCommitmentKeyV1, PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1, PrivacyRootKeyV1,
        PrivacyRootProvenanceV1, PrivacyStateItemRecordV1,
        load_privacy_zk_x509_authoritative_state_v1, privacy_zk_x509_ca_namespace_v1,
    },
};
use soranet_pq::{HedgedRngSeed, MlDsaSuite, generate_mldsa_keypair_from_seed};

const TEST_CONSENSUS_LIMITS: PrivacyConsensusLimitsV1 = PrivacyConsensusLimitsV1::taira_default();

struct KatRng {
    seed: [u8; 32],
    counter: u64,
}

impl KatRng {
    fn new(seed: [u8; 32]) -> Self {
        Self { seed, counter: 0 }
    }
}

impl RngCore for KatRng {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = [0; 4];
        self.fill_bytes(&mut bytes);
        u32::from_be_bytes(bytes)
    }

    fn next_u64(&mut self) -> u64 {
        let mut bytes = [0; 8];
        self.fill_bytes(&mut bytes);
        u64::from_be_bytes(bytes)
    }

    fn fill_bytes(&mut self, destination: &mut [u8]) {
        for chunk in destination.chunks_mut(32) {
            let mut hash = Sha256::new();
            hash.update(b"iroha.privacy.verifier.kat-rng.v1");
            hash.update(self.seed);
            hash.update(self.counter.to_be_bytes());
            self.counter = self.counter.wrapping_add(1);
            let block: [u8; 32] = hash.finalize().into();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
    }

    fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), RngError> {
        self.fill_bytes(destination);
        Ok(())
    }
}

impl CryptoRng for KatRng {}

fn secret(value: u8) -> SecretScalarV1 {
    let mut bytes = [0; 32];
    bytes[31] = value;
    SecretScalarV1::from_bytes(bytes).expect("canonical non-zero scalar")
}

fn active_privacy_lifecycle() -> PrivacyProtocolLifecycleV1 {
    PrivacyProtocolLifecycleV1::Active(PrivacyActiveLifecycleV1 {
        proposed_at_height: 1,
        activated_at_height: 2,
        state_since_height: 2,
    })
}

fn compiled_envelope(
    compiled: &CompiledPrivacyProfileV1,
    statement_digest: PrivacyStatementDigestV1,
    statement: PrivacyStatementV1,
    proof: PrivacyProofV1,
) -> PrivacyProofEnvelopeV1 {
    PrivacyProofEnvelopeV1 {
        protocol_id: compiled.protocol_id,
        proof_system_id: compiled.proof_system_id,
        engine_id: compiled.engine_id,
        parameter_id: compiled.parameter_id,
        parameter_digest: compiled.parameter_digest,
        verifier_digest: compiled.verifier_digest,
        statement_schema_digest: compiled.statement_schema_digest,
        engine_manifest_digest: compiled.engine_manifest_digest,
        statement_digest,
        statement,
        proof,
    }
}

fn active_profile() -> (CompiledPrivacyProfileV1, PrivacyProtocolActivationRecordV1) {
    let profile = compiled_privacy_profile_v1(PrivacyProtocolIdV1::VeRangeTransparentRangeV1)
        .expect("compiled VeRange");
    let activation = profile.activation_record(active_privacy_lifecycle());
    (profile, activation)
}

fn active_zk_x509_profile() -> (CompiledPrivacyProfileV1, PrivacyProtocolActivationRecordV1) {
    let profile = zk_x509_release_candidate_profile_material_v1()
        .expect("release-pinned zk-X.509 candidate profile");
    let activation = profile.activation_record(active_privacy_lifecycle());
    (profile, activation)
}

fn zk_x509_dispatch_fixture_with_crl_v1(
    current_crl: Option<PrivacyZkX509CrlRecordV1>,
) -> (
    iroha_data_model::privacy::IrohaZkX509StarkP256StatementV1,
    PrivacyZkX509AuthoritativeStateV1,
) {
    let (profile, _) = active_zk_x509_profile();
    let fixture = build_zk_x509_release_fixture_v1(
        PrivacyStatementContextV1 {
            chain_id: ChainId::from("taira-zk-x509-dispatch-test"),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0x62; 32]),
            parameter_id: profile.parameter_id,
            parameter_digest: profile.parameter_digest,
            verifier_digest: profile.verifier_digest,
            statement_schema_digest: profile.statement_schema_digest,
            engine_manifest_digest: profile.engine_manifest_digest,
        },
        false,
    )
    .expect("canonical zk-X.509 release fixture");
    let Some(crl) = current_crl else {
        return (fixture.statement, fixture.authoritative_state);
    };
    let statement = fixture.statement;
    let trust_anchor = fixture.authoritative_state.trust_anchor();
    let certificate_policy = fixture.authoritative_state.certificate_policy().clone();

    let mut commitments = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    commitments.insert(
        PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(
            trust_anchor.trust_anchor_id,
            trust_anchor.record_epoch,
        )
        .expect("trust-anchor revision key"),
        PrivacyStateItemRecordV1::zk_x509_trust_anchor_governance(trust_anchor, 1)
            .expect("trust-anchor governance record"),
    );
    commitments.insert(
        PrivacyCommitmentKeyV1::zk_x509_certificate_policy_revision(
            certificate_policy.trust_anchor_id,
            certificate_policy.policy_id,
            certificate_policy.record_epoch,
        )
        .expect("certificate-policy revision key"),
        PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(
            certificate_policy.clone(),
            1,
        )
        .expect("certificate-policy governance record"),
    );
    commitments.insert(
        PrivacyCommitmentKeyV1::zk_x509_crl_current(crl.trust_anchor_id, crl.certificate_policy_id)
            .expect("current signed-CRL key"),
        PrivacyStateItemRecordV1::zk_x509_crl_governance(crl, 1)
            .expect("signed-CRL governance record"),
    );

    let ca_namespace =
        privacy_zk_x509_ca_namespace_v1(trust_anchor.trust_anchor_id).expect("CA namespace");
    let root_key = PrivacyRootKeyV1::new(
        ca_namespace,
        PrivacyRootRoleV1::CertificateAuthorityMembership,
        trust_anchor.ca_membership_root_epoch,
        trust_anchor.ca_membership_root,
    )
    .expect("CA root key");
    let publication = PrivacyRootPublicationV1::new(
        ca_namespace,
        PrivacyRootRoleV1::CertificateAuthorityMembership,
        root_key.epoch(),
        root_key.root(),
    )
    .expect("CA root publication");
    let provenance = PrivacyRootProvenanceV1::zk_x509_ca_governance(
        publication.digest().expect("CA publication digest"),
        publication.namespace,
        publication.epoch,
        publication.root,
        trust_anchor,
        1,
    )
    .expect("CA root provenance");
    let mut roots = Storage::<PrivacyRootKeyV1, PrivacyRootProvenanceV1>::new();
    roots.insert(root_key, provenance);
    let mut root_heads = Storage::<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>::new();
    root_heads.insert(
        PrivacyRootHeadKeyV1::new(
            ca_namespace,
            PrivacyRootRoleV1::CertificateAuthorityMembership,
        )
        .expect("CA root-head key"),
        PrivacyRootHeadRecordV1::new(root_key.epoch(), root_key.root(), provenance, None)
            .expect("CA root head"),
    );
    let authoritative_state = load_privacy_zk_x509_authoritative_state_v1(
        trust_anchor.trust_anchor_id,
        certificate_policy.policy_id,
        TEST_CONSENSUS_LIMITS.retained_root_count,
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect("complete authoritative X.509 state");
    (statement, authoritative_state)
}

pub(crate) fn zk_x509_dispatch_fixture_for_test() -> (
    iroha_data_model::privacy::IrohaZkX509StarkP256StatementV1,
    PrivacyZkX509AuthoritativeStateV1,
) {
    zk_x509_dispatch_fixture_with_crl_v1(None)
}

fn zk_x509_dispatch_fixture_with_successor_crl_v1() -> (
    iroha_data_model::privacy::IrohaZkX509StarkP256StatementV1,
    PrivacyZkX509AuthoritativeStateV1,
) {
    let (_, authoritative_state) = zk_x509_dispatch_fixture_for_test();
    let current = authoritative_state.crl_record();
    let successor = PrivacyZkX509CrlRecordV1::new(
        current.trust_anchor_id,
        current.certificate_policy_id,
        current
            .record_epoch
            .checked_add(1)
            .expect("fixture CRL epoch has a successor"),
        current
            .crl_number
            .checked_add(1)
            .expect("fixture CRL number has a successor"),
        PrivacyX509CrlDerDigestV1::new([0xD1; 32]),
        current.issuer_spki_digest,
        current.this_update_unix_seconds,
        current.next_update_unix_seconds,
        Some(current.record_digest),
        current.lifecycle,
    )
    .expect("canonical successor signed-CRL record");
    zk_x509_dispatch_fixture_with_crl_v1(Some(successor))
}

fn zk_x509_context<'a>(
    statement: &'a iroha_data_model::privacy::IrohaZkX509StarkP256StatementV1,
    activation: &'a PrivacyProtocolActivationRecordV1,
    authoritative_state: Option<&'a PrivacyZkX509AuthoritativeStateV1>,
    certificate_nullifier_consumed: bool,
    genesis_hash: [u8; 32],
) -> PrivacyVerificationContextV1<'a> {
    PrivacyVerificationContextV1 {
        activation,
        consensus_limits: &TEST_CONSENSUS_LIMITS,
        chain_id: &statement.context.chain_id,
        genesis_hash,
        current_height: 10,
        expected_action_index: statement.context.action_index,
        block_timestamp_ms: statement
            .presentation_not_before_unix_seconds
            .checked_mul(1_000)
            .expect("fixture timestamp"),
        pgc_state: None,
        orchard_state: None,
        proof_managed_state: None,
        zk_x509_state: authoritative_state.map(|authoritative_state| {
            PrivacyZkX509VerificationStateV1 {
                authoritative_state,
                certificate_nullifier_consumed,
            }
        }),
        bootle_lantern_policy: None,
        vega_issuer_record: None,
    }
}

#[path = "../zk_x509_tests.rs"]
mod zk_x509_tests;

fn valid_envelope() -> (
    PrivacyProofEnvelopeV1,
    PrivacyProtocolActivationRecordV1,
    ChainId,
) {
    let (compiled, activation) = active_profile();
    let chain_id = ChainId::from("taira-privacy-test");
    let native_profile = VeRangeBitLengthV1::Bits32;
    let values = [7_u64, 19_u64];
    let blindings = [secret(3), secret(5)];
    let native_commitments = values
        .iter()
        .zip(&blindings)
        .map(|(value, blinding)| {
            commit(native_profile, *value, blinding).expect("valid commitment")
        })
        .collect::<Vec<_>>();
    let value_commitments = native_commitments
        .iter()
        .map(|point| PrivacyP256PointV1::new(*point.as_bytes()))
        .collect();
    let context = PrivacyStatementContextV1 {
        chain_id: chain_id.clone(),
        action_index: 0,
        transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xD1; 32]),
        parameter_id: compiled.parameter_id,
        parameter_digest: compiled.parameter_digest,
        verifier_digest: compiled.verifier_digest,
        statement_schema_digest: compiled.statement_schema_digest,
        engine_manifest_digest: compiled.engine_manifest_digest,
    };
    let statement =
        PrivacyStatementV1::VeRangeTransparentRangeV1(VeRangeTransparentRangeStatementV1 {
            context,
            asset_definition_id: AssetDefinitionId::new(
                DomainId::try_new("privacy", "universal").expect("domain"),
                Name::from_str("asset").expect("name"),
            ),
            policy_id: PrivacyPolicyIdV1::new([0x91; 32]),
            value_commitments,
            bit_length: PrivacyVeRangeBitLengthV1::Bits32,
            aggregation_count: 2,
        });
    let statement_digest = statement.digest().expect("statement digest");
    let parameters = VeRangeParametersV1::for_profile(native_profile).expect("VeRange parameters");
    let transcript = TranscriptBindingV1 {
        chain_id: chain_id.as_str().as_bytes(),
        genesis_hash: [0xA7; 32],
        action_index: 0,
        statement_digest: *statement_digest.as_bytes(),
        parameter_id: *compiled.parameter_id.as_bytes(),
        parameter_digest: *compiled.parameter_digest.as_bytes(),
        verifier_digest: *compiled.verifier_digest.as_bytes(),
        statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
        engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
        generator_digest: parameters.generator_digest(),
    };
    let native_statement =
        VeRangeType1BatchStatementV1::new(native_profile, native_commitments, transcript)
            .expect("native statement");
    let proof = prove_batch(
        &native_statement,
        &values,
        &blindings,
        &mut KatRng::new([0x62; 32]),
    )
    .expect("proof")
    .encode();
    (
        compiled_envelope(
            &compiled,
            statement_digest,
            statement,
            PrivacyProofV1::VeRangeTransparentRangeV1(PrivacyProofBytesV1::new(proof)),
        ),
        activation,
        chain_id,
    )
}

fn jindo_field(value: u64) -> PrivacyJindoFieldElementV1 {
    let mut encoding = [0_u8; 32];
    encoding[..8].copy_from_slice(&value.to_le_bytes());
    PrivacyJindoFieldElementV1::new(encoding)
}

struct JindoFixture {
    envelope: PrivacyProofEnvelopeV1,
    activation: PrivacyProtocolActivationRecordV1,
    chain_id: ChainId,
}

impl JindoFixture {
    fn new() -> Self {
        let compiled =
            compiled_privacy_profile_v1(PrivacyProtocolIdV1::IrohaJindoPolynomialCommitmentV0)
                .expect("compiled Jindo");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-privacy-jindo-test");
        let polynomial = vec![
            jindo_field(3),
            jindo_field(5),
            jindo_field(7),
            jindo_field(11),
        ];
        let evaluation_point = jindo_field(13);
        let claim = evaluate_polynomial_v1(&polynomial, evaluation_point)
            .expect("canonical Jindo evaluation");
        let (commitment, opening) = commit_polynomial_v1(&polynomial, &mut KatRng::new([0x6a; 32]))
            .expect("Jindo commitment");
        let statement = IrohaJindoPolynomialCommitmentStatementV1 {
            context: PrivacyStatementContextV1 {
                chain_id: chain_id.clone(),
                action_index: 0,
                transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xd2; 32]),
                parameter_id: compiled.parameter_id,
                parameter_digest: compiled.parameter_digest,
                verifier_digest: compiled.verifier_digest,
                statement_schema_digest: compiled.statement_schema_digest,
                engine_manifest_digest: compiled.engine_manifest_digest,
            },
            polynomial_commitments: vec![commitment],
            evaluation_point,
            claimed_evaluations: vec![claim],
        };
        let typed_statement =
            PrivacyStatementV1::IrohaJindoPolynomialCommitmentV0(statement.clone());
        let statement_digest = typed_statement.digest().expect("Jindo statement digest");
        let transcript = TranscriptBindingV1 {
            chain_id: chain_id.as_str().as_bytes(),
            genesis_hash: [0xa7; 32],
            action_index: 0,
            statement_digest: *statement_digest.as_bytes(),
            parameter_id: *compiled.parameter_id.as_bytes(),
            parameter_digest: *compiled.parameter_digest.as_bytes(),
            verifier_digest: *compiled.verifier_digest.as_bytes(),
            statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
            engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
            generator_digest: jindo_crs_digest_v1(),
        };
        let proof = prove_batched_evaluation_v1(&statement, &[polynomial], &[opening], &transcript)
            .expect("Jindo proof");
        assert_eq!(proof.len(), JINDO_NATIVE_PROOF_BYTES_V1);
        Self {
            envelope: compiled_envelope(
                &compiled,
                statement_digest,
                typed_statement,
                PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(PrivacyProofBytesV1::new(proof)),
            ),
            activation,
            chain_id,
        }
    }

    fn verification_context<'a>(
        &'a self,
        consensus_limits: &'a PrivacyConsensusLimitsV1,
    ) -> PrivacyVerificationContextV1<'a> {
        let mut context = verification_context(&self.activation, &self.chain_id);
        context.consensus_limits = consensus_limits;
        context
    }
}

fn jindo_fixture() -> &'static JindoFixture {
    static FIXTURE: OnceLock<JindoFixture> = OnceLock::new();
    FIXTURE.get_or_init(JindoFixture::new)
}

struct BootleLanternFixture {
    envelope: PrivacyProofEnvelopeV1,
    activation: PrivacyProtocolActivationRecordV1,
    chain_id: ChainId,
    policy: BootleLanternIssuerPolicyV1,
}

impl BootleLanternFixture {
    fn new() -> Self {
        let compiled =
            compiled_privacy_profile_v1(PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1)
                .expect("compiled Bootle/Lantern");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-privacy-bootle-lantern-test");
        let genesis_hash = [0xA7; 32];
        let context = PrivacyStatementContextV1 {
            chain_id: chain_id.clone(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xB4; 32]),
            parameter_id: compiled.parameter_id,
            parameter_digest: compiled.parameter_digest,
            verifier_digest: compiled.verifier_digest,
            statement_schema_digest: compiled.statement_schema_digest,
            engine_manifest_digest: compiled.engine_manifest_digest,
        };
        let mut keygen_rng = KatRng::new([0xB3; 32]);
        let issuer_key_pair = BootleLanternIssuerKeyPairV1::generate_with_rng_v1(
            PrivacyParameterIdV1::new([0xB3; 32]),
            &mut keygen_rng,
        )
        .expect("native issuer key generation");
        let policy = issuer_key_pair
            .active_policy_v1(BootleLanternIssuerPolicyMetadataV1 {
                issuer_id: PrivacyIssuerIdV1::new([0xB1; 32]),
                policy_id: PrivacyPolicyIdV1::new([0xB2; 32]),
                epoch: 1,
                required_disclosure_bitmap: 0b0000_0010,
                allowed_values: (0..8)
                    .map(|index| BootleLanternAllowedAttributeValuesV1 {
                        values: if index == 1 {
                            vec![BootleLanternAttributeValueV1::new([1; 8])]
                        } else {
                            Vec::new()
                        },
                    })
                    .collect(),
            })
            .expect("canonical initial native issuer policy");
        let mut attributes = [[0_u8; 8]; 8];
        attributes[1] = [1; 8];
        let mut holder_mask_rng = KatRng::new([0xB4; 32]);
        let mut holder_proof_rng = KatRng::new([0xB5; 32]);
        let (issuance_request, issuance_state) = holder_prepare_blind_issuance_with_rng_v1(
            &context,
            genesis_hash,
            &policy,
            attributes,
            &mut holder_mask_rng,
            &mut holder_proof_rng,
        )
        .expect("holder blind-issuance request");
        let mut tag_rng = KatRng::new([0xB6; 32]);
        let mut preimage_rng = KatRng::new([0xB7; 32]);
        let issuance_response = issuer_blind_issue_with_rng_v1(
            &issuer_key_pair,
            &context,
            genesis_hash,
            &policy,
            &issuance_request,
            &mut tag_rng,
            &mut preimage_rng,
        )
        .expect("native blind issuance");
        let credential = holder_finalize_blind_issuance_v1(
            issuance_state,
            &context,
            genesis_hash,
            &policy,
            issuance_response,
        )
        .expect("holder issuance finalization");
        let statement = IrohaBootleLanternAnoncredStatementV1 {
            context,
            issuer_id: policy.issuer_id,
            policy_id: policy.policy_id,
            issuer_policy_epoch: policy.epoch,
            issuer_policy_record_digest: policy.record_digest,
            issuer_parameter_id: policy.issuer_parameter_id,
            issuer_parameter_digest: policy.issuer_parameter_digest,
            disclosures: vec![BootleLanternDisclosedAttributeV1 {
                index: 1,
                value: BootleLanternAttributeValueV1::new([1; 8]),
            }],
        };
        let typed_statement = PrivacyStatementV1::IrohaBootleLanternAnoncredV1(statement.clone());
        let statement_digest = typed_statement
            .digest()
            .expect("Bootle/Lantern statement digest");
        let witness = credential
            .presentation_witness_v1(&statement, &policy, genesis_hash)
            .expect("issued Bootle/Lantern witness");
        let proof = prove_bound_presentation_v1(
            &statement,
            &policy,
            genesis_hash,
            &witness,
            &mut KatRng::new([0xB8; 32]),
        )
        .expect("Bootle/Lantern proof")
        .encode();
        assert_eq!(proof.len(), BOOTLE_LANTERN_PROOF_BYTES_V1);

        Self {
            envelope: compiled_envelope(
                &compiled,
                statement_digest,
                typed_statement,
                PrivacyProofV1::IrohaBootleLanternAnoncredV1(PrivacyProofBytesV1::new(proof)),
            ),
            activation,
            chain_id,
            policy,
        }
    }

    fn verification_context<'a>(
        &'a self,
        consensus_limits: &'a PrivacyConsensusLimitsV1,
    ) -> PrivacyVerificationContextV1<'a> {
        let mut context = verification_context(&self.activation, &self.chain_id);
        context.consensus_limits = consensus_limits;
        context.bootle_lantern_policy = Some(&self.policy);
        context
    }
}

fn bootle_lantern_fixture() -> &'static BootleLanternFixture {
    static FIXTURE: OnceLock<BootleLanternFixture> = OnceLock::new();
    FIXTURE.get_or_init(BootleLanternFixture::new)
}

fn bootle_lantern_statement_mut(
    envelope: &mut PrivacyProofEnvelopeV1,
) -> &mut IrohaBootleLanternAnoncredStatementV1 {
    let PrivacyStatementV1::IrohaBootleLanternAnoncredV1(statement) = &mut envelope.statement
    else {
        unreachable!("Bootle/Lantern fixture")
    };
    statement
}

fn redigest_bootle_lantern_policy(policy: &mut BootleLanternIssuerPolicyV1) {
    policy.issuer_parameter_digest = policy
        .computed_issuer_parameter_digest()
        .expect("issuer parameter digest");
    policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    policy.record_digest = policy.computed_record_digest().expect("policy digest");
}

const VEGA_TRUSTED_TIMESTAMP_MS: u64 = 1_785_024_000_000;

fn vega_issuer_key() -> PrivacyP256PointV1 {
    PrivacyP256PointV1::new([
        0x03, 0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63, 0xa4,
        0x40, 0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1, 0x39, 0x45, 0xd8,
        0x98, 0xc2, 0x96,
    ])
}

fn vega_invalid_proof_fixture() -> (
    PrivacyProofEnvelopeV1,
    PrivacyProtocolActivationRecordV1,
    ChainId,
    PrivacyVegaIssuerRecordV1,
) {
    let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::VegaExistingCredentialZkV0)
        .expect("compiled Vega");
    let activation = compiled.activation_record(active_privacy_lifecycle());
    let chain_id = ChainId::from("taira-privacy-vega-test");
    let issuer_record = PrivacyVegaIssuerRecordV1::new(
        PrivacyIssuerIdV1::new([0x41; 32]),
        1,
        vega_issuer_key(),
        PrivacyCredentialDocumentTypeV1::Iso18013_5Mdl,
        PrivacyVegaMdlNamespaceV1::OrgIso18013_5_1,
        PrivacyVegaMdlDigestAlgorithmV1::Sha256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("canonical Vega issuer record");
    let mut statement = VegaExistingCredentialStatementV1 {
        context: PrivacyStatementContextV1 {
            chain_id: chain_id.clone(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xd4; 32]),
            parameter_id: compiled.parameter_id,
            parameter_digest: compiled.parameter_digest,
            verifier_digest: compiled.verifier_digest,
            statement_schema_digest: compiled.statement_schema_digest,
            engine_manifest_digest: compiled.engine_manifest_digest,
        },
        issuer_id: issuer_record.issuer_id,
        issuer_record_epoch: issuer_record.record_epoch,
        issuer_record_digest: issuer_record.record_digest,
        document_type: issuer_record.document_type,
        namespace: issuer_record.namespace,
        digest_algorithm: issuer_record.digest_algorithm,
        issuer_authentication_algorithm: issuer_record.issuer_authentication_algorithm,
        device_authentication_algorithm: issuer_record.device_authentication_algorithm,
        issuer_public_key: issuer_record.issuer_public_key,
        device_authentication_digest: PrivacyVegaDeviceAuthenticationDigestV1::new([0x11; 32]),
        presentation_date: PrivacyVegaMdlDateV1 {
            year: 2026,
            month: 7,
            day: 26,
        },
        minimum_age_years: 18,
        reader_challenge: PrivacyChallengeV1::new([0x31; 32]),
        session_transcript_digest: PrivacySessionTranscriptDigestV1::new([0x32; 32]),
    };
    let binding = VegaMdlConsensusBindingV1::from_context(&statement.context, [0xa7; 32]);
    statement.device_authentication_digest =
        derive_device_authentication_digest_v1(&statement, &binding)
            .expect("canonical Vega device binding");
    let typed_statement = PrivacyStatementV1::VegaExistingCredentialZkV0(statement);
    let statement_digest = typed_statement.digest().expect("Vega statement digest");
    (
        compiled_envelope(
            &compiled,
            statement_digest,
            typed_statement,
            PrivacyProofV1::VegaExistingCredentialZkV0(PrivacyProofBytesV1::new(vec![0x51])),
        ),
        activation,
        chain_id,
        issuer_record,
    )
}

struct OrchardFixture {
    envelope: PrivacyProofEnvelopeV1,
    activation: PrivacyProtocolActivationRecordV1,
    chain_id: ChainId,
    namespace: PrivacyNamespaceV1,
    snapshot: PrivacyOrchardPoolSnapshotV1,
}

impl OrchardFixture {
    fn new() -> Self {
        let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::OrchardHalo2ActionsV1)
            .expect("compiled Orchard");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-privacy-orchard-test");
        let pool_id = PrivacyPoolIdV1::new([0xB6; 32]);
        let namespace = PrivacyNamespaceV1::new(
            PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
            PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 { pool_id }),
        );
        let asset_definition_id = AssetDefinitionId::new(
            DomainId::try_new("privacy", "universal").expect("domain"),
            Name::from_str("orchard_asset").expect("name"),
        );
        let reserve_key =
            KeyPair::try_from_seed(vec![0xB7; 32], Algorithm::Ed25519).expect("reserve keypair");
        let snapshot = PrivacyOrchardPoolSnapshotV1::canonical_bootstrap_for_test(
            namespace,
            PrivacyOrchardPoolBootstrapDigestV1::new([0xB8; 32]),
            asset_definition_id.clone(),
            AccountId::new(reserve_key.public_key().clone()),
        );
        let statement_context = PrivacyStatementContextV1 {
            chain_id: chain_id.clone(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0x44; 32]),
            parameter_id: compiled.parameter_id,
            parameter_digest: compiled.parameter_digest,
            verifier_digest: compiled.verifier_digest,
            statement_schema_digest: compiled.statement_schema_digest,
            engine_manifest_digest: compiled.engine_manifest_digest,
        };
        let consensus_binding = PrivacyNativeConsensusBindingV1::new(
            &statement_context,
            [0xA7; 32],
            &TEST_CONSENSUS_LIMITS,
        )
        .expect("canonical Orchard runtime consensus binding");
        let (public, authorization) = orchard_native_fixture(1, [0xA7; 32], consensus_binding);
        assert_eq!(
            public.anchor,
            snapshot.current_root().into_bytes(),
            "native fixture uses the canonical empty Orchard anchor"
        );
        let value_balance = match public.value_balance.cmp(&0) {
            core::cmp::Ordering::Equal => PrivacyValueBalanceV1::balanced(),
            core::cmp::Ordering::Less => PrivacyValueBalanceV1 {
                direction: PrivacyValueBalanceDirectionV1::IntoPool,
                amount: u128::from(public.value_balance.unsigned_abs()),
            },
            core::cmp::Ordering::Greater => PrivacyValueBalanceV1 {
                direction: PrivacyValueBalanceDirectionV1::OutOfPool,
                amount: u128::from(public.value_balance.unsigned_abs()),
            },
        };
        let statement = PrivacyStatementV1::OrchardHalo2ActionsV1(OrchardHalo2ActionsStatementV1 {
            context: statement_context,
            asset_definition_id,
            pool_id,
            anchor: snapshot.current_root(),
            anchor_epoch: snapshot.current_epoch(),
            actions: public
                .actions
                .iter()
                .map(|action| PrivacyOrchardActionV1 {
                    nullifier: action.nullifier,
                    randomized_key: action.randomized_key,
                    note_commitment: action.note_commitment,
                    ephemeral_key: action.ephemeral_key,
                    encrypted_note: action.encrypted_note.to_vec(),
                    outgoing_ciphertext: action.outgoing_ciphertext.to_vec(),
                    value_commitment: action.value_commitment,
                })
                .collect(),
            value_balance,
            expiry_height: 100,
        });
        let statement_digest = statement.digest().expect("Orchard statement digest");
        let envelope = compiled_envelope(
            &compiled,
            statement_digest,
            statement,
            PrivacyProofV1::OrchardHalo2ActionsV1(PrivacyProofBytesV1::new(authorization.clone())),
        );
        Self {
            envelope,
            activation,
            chain_id,
            namespace,
            snapshot,
        }
    }

    fn verification_context(&self) -> PrivacyVerificationContextV1<'_> {
        let mut context = verification_context(&self.activation, &self.chain_id);
        context.orchard_state = Some(&self.snapshot);
        context
    }
}

fn orchard_fixture() -> &'static OrchardFixture {
    static FIXTURE: OnceLock<OrchardFixture> = OnceLock::new();
    FIXTURE.get_or_init(OrchardFixture::new)
}

fn orchard_statement_mut(
    envelope: &mut PrivacyProofEnvelopeV1,
) -> &mut OrchardHalo2ActionsStatementV1 {
    let PrivacyStatementV1::OrchardHalo2ActionsV1(statement) = &mut envelope.statement else {
        unreachable!("Orchard fixture")
    };
    statement
}

fn fcmp_scalar(value: u64) -> [u8; 32] {
    let mut scalar = [0_u8; 32];
    scalar[..8].copy_from_slice(&value.to_le_bytes());
    scalar
}

struct IvmPrivateNotePreflightFixture {
    statement: IrohaIvmPrivateNoteStarkStatementV1,
    snapshot: PrivacyProofManagedPoolSnapshotV1,
    input_commitment: PrivacyCommitmentV1,
    reserve_account: AccountId,
}

impl IvmPrivateNotePreflightFixture {
    fn new() -> Self {
        let (mut statement, input_commitment) = private_note_statement_fixture_v1();
        let reserve_key = KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::Ed25519)
            .expect("private-IVM reserve keypair");
        let reserve_account = AccountId::new(reserve_key.public_key().clone());
        let bootstrap = PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
            PrivacyIvmPrivateNotePoolBootstrapV1 {
                pool_id: statement.pool_id,
                asset_definition_id: statement.asset_definition_id.clone(),
                reserve_account: reserve_account.clone(),
                program_id: statement.program_id,
                initial_note_commitments: vec![input_commitment],
            },
        );
        let snapshot =
            PrivacyProofManagedPoolSnapshotV1::canonical_private_note_bootstrap_for_test(bootstrap);
        statement.state_root = snapshot.current_root();
        statement.root_epoch = snapshot.current_epoch();
        statement.execution_epoch = snapshot.current_epoch();
        statement.action_digest = iroha_data_model::privacy::PrivacyActionDigestV1::new([0; 32]);
        statement.action_digest = statement
            .computed_action_digest()
            .expect("canonical private-IVM action digest");
        Self {
            statement,
            snapshot,
            input_commitment,
            reserve_account,
        }
    }

    fn expected_namespace(&self) -> PrivacyNamespaceV1 {
        PrivacyNamespaceV1::from_statement(&PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(
            self.statement.clone(),
        ))
    }
}

struct PqMaspPreflightFixture {
    statement: PqMaspStarkStatementV1,
    snapshot: PrivacyProofManagedPoolSnapshotV1,
    input_commitment: PrivacyCommitmentV1,
}

impl PqMaspPreflightFixture {
    fn new() -> Self {
        let (statement, witness) = pq_masp_fixture();
        let input_commitment =
            derive_pq_masp_note_commitment_v1(&statement, &witness.inputs[0].note)
                .expect("canonical PQ-MASP input commitment");
        let snapshot = PrivacyProofManagedPoolSnapshotV1::canonical_pq_masp_bootstrap_for_test(
            PrivacyProofManagedPoolBootstrapV1::PqMaspStarkV0(PrivacyPqMaspPoolBootstrapV1 {
                pool_id: statement.pool_id,
                asset_definition_id: statement.asset_definition_id.clone(),
                initial_note_commitments: vec![input_commitment],
            }),
        );
        assert_eq!(statement.anchor, snapshot.current_root());
        assert_eq!(statement.anchor_epoch, snapshot.current_epoch());
        Self {
            statement,
            snapshot,
            input_commitment,
        }
    }

    fn expected_namespace(&self) -> PrivacyNamespaceV1 {
        PrivacyNamespaceV1::from_statement(&PrivacyStatementV1::PqMaspStarkV0(
            self.statement.clone(),
        ))
    }

    fn envelope(
        &self,
        statement: PqMaspStarkStatementV1,
        proof: Vec<u8>,
    ) -> PrivacyProofEnvelopeV1 {
        let typed_statement = PrivacyStatementV1::PqMaspStarkV0(statement.clone());
        let statement_digest = typed_statement.digest().expect("PQ-MASP statement digest");
        PrivacyProofEnvelopeV1 {
            protocol_id: PrivacyProtocolIdV1::PqMaspStarkV0,
            proof_system_id: PrivacyProofSystemIdV1::StarkFriSha256Goldilocks,
            engine_id: PrivacyEngineIdV1::NativeGoldilocksStarkFri,
            parameter_id: statement.context.parameter_id,
            parameter_digest: statement.context.parameter_digest,
            verifier_digest: statement.context.verifier_digest,
            statement_schema_digest: statement.context.statement_schema_digest,
            engine_manifest_digest: statement.context.engine_manifest_digest,
            statement_digest,
            statement: typed_statement,
            proof: PrivacyProofV1::PqMaspStarkV0(PrivacyProofBytesV1::new(proof)),
        }
    }
}

fn model_fcmp_output(output: FcmpOutputTupleV1) -> PrivacyFcmpOutputTupleV1 {
    let (output_key, linking_tag_generator, amount_commitment) = output.components();
    PrivacyFcmpOutputTupleV1 {
        output_key,
        linking_tag_generator,
        amount_commitment,
    }
}

struct FcmpFixture {
    envelope: PrivacyProofEnvelopeV1,
    activation: PrivacyProtocolActivationRecordV1,
    chain_id: ChainId,
    snapshot: PrivacyProofManagedPoolSnapshotV1,
    initial_output: PrivacyFcmpOutputTupleV1,
}

impl FcmpFixture {
    fn new() -> Self {
        let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1)
            .expect("compiled FCMP++");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-privacy-fcmp-test");
        let pool_id = PrivacyPoolIdV1::new([0xC1; 32]);
        let asset_definition_id = AssetDefinitionId::new(
            DomainId::try_new("privacy", "universal").expect("domain"),
            Name::from_str("fcmp_asset").expect("name"),
        );
        let (initial_native, spend_x, output_y) = fcmp_test_spendable_output_v1(17, 23, 31, 11, 37);
        let initial_output = model_fcmp_output(initial_native);
        let bootstrap =
            PrivacyProofManagedPoolBootstrapV1::MoneroFcmpPlusPlusV1(PrivacyFcmpPoolBootstrapV1 {
                pool_id,
                asset_definition_id: asset_definition_id.clone(),
                initial_outputs: vec![initial_output],
            });
        let snapshot =
            PrivacyProofManagedPoolSnapshotV1::canonical_fcmp_bootstrap_for_test(bootstrap);
        let native_root = build_fcmp_frontier_v1(&[initial_native])
            .expect("FCMP++ origin frontier")
            .root;
        assert_eq!(
            snapshot
                .fcmp_accumulator_state()
                .expect("FCMP++ frontier")
                .root()
                .point,
            native_root.point()
        );

        let (first_native_output, first_spend_x, first_output_y) =
            fcmp_test_spendable_output_v1(43, 47, 53, 4, 29);
        let (second_native_output, second_spend_x, second_output_y) =
            fcmp_test_spendable_output_v1(59, 61, 67, 7, 49);
        let native_outputs = [first_native_output, second_native_output];
        let outputs = native_outputs
            .into_iter()
            .map(model_fcmp_output)
            .collect::<Vec<_>>();
        let output_notes = [
            FcmpWalletNoteV1::new(
                first_native_output,
                first_spend_x,
                first_output_y,
                4,
                fcmp_scalar(29),
            )
            .expect("first FCMP++ output note"),
            FcmpWalletNoteV1::new(
                second_native_output,
                second_spend_x,
                second_output_y,
                7,
                fcmp_scalar(49),
            )
            .expect("second FCMP++ output note"),
        ];
        let mut encryption_rng = KatRng::new([0xC4; 32]);
        let encrypted_outputs = outputs
            .iter()
            .copied()
            .zip(&output_notes)
            .enumerate()
            .map(|(index, (output, note))| {
                let recipient_secret = [0xD0 + u8::try_from(index).expect("fixture index"); 32];
                let recipient_public = fcmp_recipient_public_key_v1(recipient_secret)
                    .expect("FCMP++ recipient public key");
                encrypt_fcmp_wallet_note_v1(
                    &mut encryption_rng,
                    pool_id,
                    output,
                    note,
                    recipient_public,
                )
                .expect("canonical FCMP++ encrypted output")
            })
            .collect();
        let rerandomization = FcmpInputRerandomizationV1::new(
            fcmp_scalar(71),
            fcmp_scalar(73),
            fcmp_scalar(79),
            fcmp_scalar(41),
        )
        .expect("FCMP++ rerandomization");
        let prover_input = FcmpProverInputV1::new(
            initial_native,
            spend_x,
            output_y,
            rerandomization,
            vec![initial_native],
            Vec::new(),
        )
        .expect("FCMP++ prover input");
        let native_public = prover_input.public_input().expect("FCMP++ public input");
        let statement = PrivacyStatementV1::MoneroFcmpPlusPlusV1(MoneroFcmpPlusPlusStatementV1 {
            context: PrivacyStatementContextV1 {
                chain_id: chain_id.clone(),
                action_index: 0,
                transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xC2; 32]),
                parameter_id: compiled.parameter_id,
                parameter_digest: compiled.parameter_digest,
                verifier_digest: compiled.verifier_digest,
                statement_schema_digest: compiled.statement_schema_digest,
                engine_manifest_digest: compiled.engine_manifest_digest,
            },
            asset_definition_id,
            pool_id,
            output_set_root: snapshot
                .fcmp_accumulator_state()
                .expect("FCMP++ frontier")
                .root(),
            root_epoch: snapshot.current_epoch(),
            inputs: vec![PrivacyFcmpInputPublicV1 {
                output_key_tilde: native_public.output_key_tilde,
                linking_tag_generator_tilde: native_public.linking_tag_generator_tilde,
                rerandomization_commitment: native_public.rerandomization_commitment,
                pseudo_out: native_public.pseudo_out,
                key_image: PrivacyFcmpKeyImageV1::new(native_public.key_image),
            }],
            outputs: outputs.clone(),
            encrypted_outputs,
        });
        let statement_digest = statement.digest().expect("FCMP++ statement digest");
        let mut envelope = compiled_envelope(
            &compiled,
            statement_digest,
            statement,
            PrivacyProofV1::MoneroFcmpPlusPlusV1(PrivacyProofBytesV1::new(Vec::new())),
        );
        let mut verification_context = verification_context(&activation, &chain_id);
        verification_context.proof_managed_state = Some(&snapshot);
        let runtime_context = fcmp_runtime_context_hash_v1(&envelope, &verification_context)
            .expect("FCMP++ runtime context");
        let output_openings = output_notes
            .iter()
            .map(FcmpWalletNoteV1::commitment_opening)
            .collect::<Result<Vec<_>, _>>()
            .expect("FCMP++ output range openings");
        let proof = prove_fcmp_plus_plus_v1(
            &mut KatRng::new([0xC3; 32]),
            runtime_context,
            &[prover_input],
            &output_openings,
            native_root,
        )
        .expect("FCMP++ proof");
        assert_eq!(proof.public_inputs(), &[native_public]);
        envelope.proof = PrivacyProofV1::MoneroFcmpPlusPlusV1(PrivacyProofBytesV1::new(
            proof.proof_wire().to_vec(),
        ));
        Self {
            envelope,
            activation,
            chain_id,
            snapshot,
            initial_output,
        }
    }

    fn verification_context<'a>(
        &'a self,
        snapshot: Option<&'a PrivacyProofManagedPoolSnapshotV1>,
    ) -> PrivacyVerificationContextV1<'a> {
        let mut context = verification_context(&self.activation, &self.chain_id);
        context.proof_managed_state = snapshot;
        context
    }
}

fn fcmp_fixture() -> &'static FcmpFixture {
    static FIXTURE: OnceLock<FcmpFixture> = OnceLock::new();
    FIXTURE.get_or_init(FcmpFixture::new)
}

pub(crate) struct FcmpRuntimeFixtureForTest {
    pub(crate) envelope: PrivacyProofEnvelopeV1,
    pub(crate) activation: PrivacyProtocolActivationRecordV1,
    pub(crate) chain_id: ChainId,
    pub(crate) snapshot: PrivacyProofManagedPoolSnapshotV1,
    pub(crate) initial_output: PrivacyFcmpOutputTupleV1,
    pub(crate) genesis_hash: [u8; 32],
    pub(crate) current_height: u64,
    pub(crate) block_timestamp_ms: u64,
}

pub(crate) fn fcmp_runtime_fixture_for_test() -> FcmpRuntimeFixtureForTest {
    let fixture = fcmp_fixture();
    FcmpRuntimeFixtureForTest {
        envelope: fixture.envelope.clone(),
        activation: fixture.activation,
        chain_id: fixture.chain_id.clone(),
        snapshot: fixture.snapshot.clone(),
        initial_output: fixture.initial_output,
        genesis_hash: [0xA7; 32],
        current_height: 10,
        block_timestamp_ms: 1_800_000_000_000,
    }
}

#[cfg(feature = "zk-stark")]
pub(crate) struct ZkAceRuntimeFixtureForTest {
    pub(crate) envelope: PrivacyProofEnvelopeV1,
    pub(crate) activation: PrivacyProtocolActivationRecordV1,
    pub(crate) chain_id: ChainId,
    pub(crate) genesis_hash: [u8; 32],
    pub(crate) current_height: u64,
    pub(crate) block_timestamp_ms: u64,
}

#[cfg(feature = "zk-stark")]
pub(crate) fn zk_ace_runtime_fixture_for_test() -> ZkAceRuntimeFixtureForTest {
    static FIXTURE: OnceLock<(
        PrivacyProofEnvelopeV1,
        PrivacyProtocolActivationRecordV1,
        ChainId,
    )> = OnceLock::new();
    let (envelope, activation, chain_id) = FIXTURE.get_or_init(|| {
        let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::ZkAcePqAuthorizationV0)
            .expect("compiled ZK-ACE profile");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-zk-ace-runtime-test-v1");
        let account = |seed: u8| {
            let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("ZK-ACE runtime account");
            AccountId::new(key_pair.public_key().clone())
        };
        let witness = ZkAcePrivacyWitnessV1::try_new([0x91; 32], [0x92; 32], [0x93; 32])
            .expect("canonical ZK-ACE witness");
        let statement = ZkAcePqAuthorizationStatementV1 {
            context: PrivacyStatementContextV1 {
                chain_id: chain_id.clone(),
                action_index: 0,
                transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0x94; 32]),
                parameter_id: compiled.parameter_id,
                parameter_digest: compiled.parameter_digest,
                verifier_digest: compiled.verifier_digest,
                statement_schema_digest: compiled.statement_schema_digest,
                engine_manifest_digest: compiled.engine_manifest_digest,
            },
            identity_commitment: witness.identity_commitment_v1(),
            policy_id: PrivacyPolicyIdV1::new([0x9A; 32]),
            policy_digest: PrivacyPolicyDigestV1::new([0x9B; 32]),
            source: account(0x9C),
            destination: account(0x9D),
            asset_definition_id: AssetDefinitionId::new(
                DomainId::try_new("privacy", "universal").expect("privacy domain"),
                Name::from_str("zkace_runtime").expect("asset name"),
            ),
            amount: 19,
            authorization_epoch: 1,
            replay_nullifier: PrivacyNullifierV1::new([0; 32]),
        };
        let genesis_hash = [0xA7; 32];
        let mut public_inputs = ZkAcePrivacyPublicInputsV1::new(statement, genesis_hash);
        let authorization_digest = derive_zk_ace_privacy_authorization_digest(&public_inputs)
            .expect("ZK-ACE authorization digest");
        public_inputs.statement.replay_nullifier =
            witness.replay_nullifier_v1(&authorization_digest, &chain_id);
        let proof =
            prove_zk_ace_privacy_v1(&public_inputs, &witness).expect("native ZK-ACE runtime proof");
        let statement = PrivacyStatementV1::ZkAcePqAuthorizationV0(public_inputs.statement.clone());
        let statement_digest = statement.digest().expect("ZK-ACE statement digest");
        let envelope = compiled_envelope(
            &compiled,
            statement_digest,
            statement,
            PrivacyProofV1::ZkAcePqAuthorizationV0(PrivacyProofBytesV1::new(proof)),
        );
        (envelope, activation, chain_id)
    });
    ZkAceRuntimeFixtureForTest {
        envelope: envelope.clone(),
        activation: *activation,
        chain_id: chain_id.clone(),
        genesis_hash: [0xA7; 32],
        current_height: 10,
        block_timestamp_ms: 1_800_000_000_000,
    }
}

pub(crate) struct ZkAmsRuntimeFixtureForTest {
    pub(crate) batch_envelope: PrivacyProofEnvelopeV1,
    pub(crate) provision_envelope: PrivacyProofEnvelopeV1,
    pub(crate) activation: PrivacyProtocolActivationRecordV1,
    pub(crate) chain_id: ChainId,
    pub(crate) genesis_hash: [u8; 32],
    pub(crate) current_height: u64,
    pub(crate) block_timestamp_ms: u64,
    pub(crate) bootstrap: PrivacyZkAmsRegistryBootstrapV1,
    pub(crate) prestate_anchors: Vec<PrivacyZkAmsAdmissionAnchorV1>,
    pub(crate) prestate_statement_digest: PrivacyStatementDigestV1,
    pub(crate) current_root: PrivacyRootV1,
    pub(crate) current_epoch: u64,
}

pub(crate) fn zk_ams_runtime_fixture_for_test() -> ZkAmsRuntimeFixtureForTest {
    static FIXTURE: OnceLock<ZkAmsRuntimeFixtureForTest> = OnceLock::new();
    let fixture = FIXTURE.get_or_init(|| {
        let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::IrohaZkAmsV1)
            .expect("compiled ZK-AMS profile");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-zk-ams-runtime-test-v1");
        let genesis_hash = [0xA7; 32];
        let issuer_signing_key =
            P256SigningKey::from_bytes((&[7_u8; 32]).into()).expect("ZK-AMS issuer signing key");
        let issuer_public_key = {
            let encoded = issuer_signing_key.verifying_key().to_encoded_point(true);
            PrivacyP256PointV1::new(
                encoded
                    .as_bytes()
                    .try_into()
                    .expect("compressed P-256 issuer key"),
            )
        };
        let bootstrap = PrivacyZkAmsRegistryBootstrapV1 {
            issuer_id: PrivacyIssuerIdV1::new([0x31; 32]),
            registry_id: PrivacyZkAmsRegistryIdV1::new([0x33; 32]),
            policy_id: PrivacyPolicyIdV1::new([0x35; 32]),
            issuer_public_key,
            policy_digest: PrivacyPolicyDigestV1::new([0x36; 32]),
            initial_registry_root: PrivacyRootV1::new([0x37; 32]),
            initial_registry_epoch: ZK_AMS_REGISTRY_BOOTSTRAP_INITIAL_EPOCH_V1,
        };
        bootstrap.validate().expect("canonical ZK-AMS bootstrap");
        let mut ring = (1..=ZK_AMS_MIN_RING_SIZE_V1)
            .map(|index| {
                let mut bytes = [0_u8; 32];
                bytes[0] = u8::try_from(index).expect("bounded ZK-AMS ring index");
                let secret = ZkAmsSeedSecretV1::from_bytes(bytes).expect("ZK-AMS seed secret");
                (zk_ams_seed_public_key_v1(&secret), secret)
            })
            .collect::<Vec<_>>();
        ring.sort_by_key(|(public, _)| *public);
        let credentials = ring
            .iter()
            .enumerate()
            .map(|(index, (public, _))| {
                let index = u8::try_from(index).expect("bounded ZK-AMS credential index");
                PrivacyZkAmsPersonhoodCredentialV1 {
                    version: ZK_AMS_PHC_VERSION_V1,
                    issuer_id: bootstrap.issuer_id,
                    policy_id: bootstrap.policy_id,
                    subject_commitment: PrivacyZkAmsSubjectCommitmentV1::new(
                        [0x41_u8.checked_add(index).expect("bounded subject byte"); 32],
                    ),
                    seed_public_key: PrivacyZkAmsSeedPublicKeyV1::new(*public),
                    credential_nonce: PrivacyZkAmsCredentialNonceV1::new(
                        [0x51_u8.checked_add(index).expect("bounded nonce byte"); 32],
                    ),
                }
            })
            .collect::<Vec<_>>();
        let anchors = credentials
            .iter()
            .map(|credential| PrivacyZkAmsAdmissionAnchorV1 {
                phc_hash: credential.digest(),
                seed_public_key: credential.seed_public_key,
            })
            .collect::<Vec<_>>();
        let batch_start = anchors
            .len()
            .checked_sub(ZK_AMS_MAX_ADMISSION_BATCH_SIZE_V1)
            .expect("minimum ZK-AMS ring exceeds one admission batch");
        let prestate_anchors = anchors[..batch_start].to_vec();
        let batch_anchors = anchors[batch_start..].to_vec();
        let current_epoch = bootstrap
            .initial_registry_epoch
            .checked_add(1)
            .expect("ZK-AMS prestate epoch");
        let prestate_batch_size =
            u32::try_from(prestate_anchors.len()).expect("prestate batch size");
        let current_root = prestate_anchors.iter().copied().enumerate().fold(
            bootstrap.initial_registry_root,
            |prior_root, (index, anchor)| {
                zk_ams_registry_transition_root_v1(
                    bootstrap.registry_id,
                    prior_root,
                    bootstrap.initial_registry_epoch,
                    current_epoch,
                    prestate_batch_size,
                    u32::try_from(index).expect("prestate anchor index"),
                    anchor,
                )
            },
        );
        let prestate_statement_digest = PrivacyStatementDigestV1::new([0xE1; 32]);
        let batch_next_epoch = current_epoch.checked_add(1).expect("batch successor epoch");
        let batch_size = u32::try_from(batch_anchors.len()).expect("batch anchor count");
        let batch_next_root = batch_anchors.iter().copied().enumerate().fold(
            current_root,
            |prior_root, (index, anchor)| {
                zk_ams_registry_transition_root_v1(
                    bootstrap.registry_id,
                    prior_root,
                    current_epoch,
                    batch_next_epoch,
                    batch_size,
                    u32::try_from(index).expect("batch anchor index"),
                    anchor,
                )
            },
        );
        let statement_context = |transaction_intent_byte: u8| PrivacyStatementContextV1 {
            chain_id: chain_id.clone(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new(
                [transaction_intent_byte; 32],
            ),
            parameter_id: compiled.parameter_id,
            parameter_digest: compiled.parameter_digest,
            verifier_digest: compiled.verifier_digest,
            statement_schema_digest: compiled.statement_schema_digest,
            engine_manifest_digest: compiled.engine_manifest_digest,
        };
        let batch_statement = IrohaZkAmsStatementV1 {
            context: statement_context(0x21),
            issuer_id: bootstrap.issuer_id,
            issuer_public_key: bootstrap.issuer_public_key,
            issuer_policy_record_digest: bootstrap.issuer_policy_record_digest(),
            registry_id: bootstrap.registry_id,
            registry_record_digest: zk_ams_registry_record_digest_v1(
                bootstrap.issuer_id,
                bootstrap.registry_id,
                bootstrap.policy_id,
                bootstrap.issuer_policy_record_digest(),
                bootstrap.policy_digest,
                current_root,
                current_epoch,
            ),
            policy_id: bootstrap.policy_id,
            policy_digest: bootstrap.policy_digest,
            action: PrivacyZkAmsActionV1::BatchAdmission(PrivacyZkAmsBatchAdmissionV1 {
                account_registry_root: current_root,
                account_registry_root_epoch: current_epoch,
                next_account_registry_root: batch_next_root,
                next_account_registry_root_epoch: batch_next_epoch,
                anchors: batch_anchors.clone(),
            }),
        };
        let batch_typed_statement = PrivacyStatementV1::IrohaZkAmsV1(batch_statement.clone());
        let batch_statement_digest = batch_typed_statement
            .digest()
            .expect("ZK-AMS batch statement digest");
        let batch_binding = TranscriptBindingV1 {
            chain_id: chain_id.as_str().as_bytes(),
            genesis_hash,
            action_index: 0,
            statement_digest: *batch_statement_digest.as_bytes(),
            parameter_id: *compiled.parameter_id.as_bytes(),
            parameter_digest: *compiled.parameter_digest.as_bytes(),
            verifier_digest: *compiled.verifier_digest.as_bytes(),
            statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
            engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
            generator_digest: zk_ams_generator_digest_v1(),
        };
        let signatures = credentials[batch_start..]
            .iter()
            .map(|credential| {
                let signature: P256Signature = issuer_signing_key
                    .sign_prehash(credential.digest().as_bytes())
                    .expect("ZK-AMS issuer signature");
                let signature = signature.normalize_s().unwrap_or(signature);
                <[u8; 64]>::from(signature.to_bytes())
            })
            .collect::<Vec<_>>();
        let batch_witnesses = credentials[batch_start..]
            .iter()
            .zip(&signatures)
            .zip(&ring[batch_start..])
            .map(|((credential, signature), (_, secret))| {
                ZkAmsBatchCredentialWitnessV1::new(credential, signature, secret)
            })
            .collect::<Vec<_>>();
        let batch_proof = prove_zk_ams_batch_admission_v1(
            &batch_statement,
            &batch_binding,
            &batch_witnesses,
            ZkAmsMaskedProverConfigV1::new(1).expect("ZK-AMS prover config"),
            &mut KatRng::new([0xB6; 32]),
        )
        .expect("native ZK-AMS batch proof");
        let batch_envelope = compiled_envelope(
            &compiled,
            batch_statement_digest,
            batch_typed_statement,
            PrivacyProofV1::IrohaZkAmsV1(IrohaZkAmsProofV1::MaskedRelaxedSpartanBatchAdmission(
                PrivacyProofBytesV1::new(batch_proof),
            )),
        );

        let signer_index = 5;
        let signer_secret = &ring[signer_index].1;
        let key_image = zk_ams_key_image_v1(signer_secret).expect("ZK-AMS key image");
        let account_key = KeyPair::try_from_seed(vec![0x40; 32], Algorithm::Ed25519)
            .expect("ZK-AMS provisioned account");
        let provision_statement = IrohaZkAmsStatementV1 {
            context: statement_context(0x22),
            issuer_id: bootstrap.issuer_id,
            issuer_public_key: bootstrap.issuer_public_key,
            issuer_policy_record_digest: bootstrap.issuer_policy_record_digest(),
            registry_id: bootstrap.registry_id,
            registry_record_digest: zk_ams_registry_record_digest_v1(
                bootstrap.issuer_id,
                bootstrap.registry_id,
                bootstrap.policy_id,
                bootstrap.issuer_policy_record_digest(),
                bootstrap.policy_digest,
                batch_next_root,
                batch_next_epoch,
            ),
            policy_id: bootstrap.policy_id,
            policy_digest: bootstrap.policy_digest,
            action: PrivacyZkAmsActionV1::ProvisionAccount(PrivacyZkAmsProvisionAccountV1 {
                account_registry_root: batch_next_root,
                account_registry_root_epoch: batch_next_epoch,
                admitted_seed_key_ring: ring
                    .iter()
                    .map(|(public, _)| PrivacyZkAmsSeedPublicKeyV1::new(*public))
                    .collect(),
                account_id: AccountId::new(account_key.public_key().clone()),
                key_image: PrivacyZkAmsKeyImageV1::new(key_image),
            }),
        };
        let provision_typed_statement =
            PrivacyStatementV1::IrohaZkAmsV1(provision_statement.clone());
        let provision_statement_digest = provision_typed_statement
            .digest()
            .expect("ZK-AMS provision statement digest");
        let provision_binding = TranscriptBindingV1 {
            chain_id: chain_id.as_str().as_bytes(),
            genesis_hash,
            action_index: 0,
            statement_digest: *provision_statement_digest.as_bytes(),
            parameter_id: *compiled.parameter_id.as_bytes(),
            parameter_digest: *compiled.parameter_digest.as_bytes(),
            verifier_digest: *compiled.verifier_digest.as_bytes(),
            statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
            engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
            generator_digest: zk_ams_generator_digest_v1(),
        };
        let provision_proof = sign_zk_ams_provision_statement_v1(
            &provision_statement,
            &provision_binding,
            signer_index,
            signer_secret,
            &mut KatRng::new([0xC6; 32]),
        )
        .expect("native ZK-AMS provisioning proof");
        let provision_envelope = compiled_envelope(
            &compiled,
            provision_statement_digest,
            provision_typed_statement,
            PrivacyProofV1::IrohaZkAmsV1(IrohaZkAmsProofV1::Ristretto255LsagProvisionAccount(
                PrivacyProofBytesV1::new(provision_proof),
            )),
        );
        ZkAmsRuntimeFixtureForTest {
            batch_envelope,
            provision_envelope,
            activation,
            chain_id,
            genesis_hash,
            current_height: 10,
            block_timestamp_ms: 1_800_000_000_000,
            bootstrap,
            prestate_anchors,
            prestate_statement_digest,
            current_root,
            current_epoch,
        }
    });
    ZkAmsRuntimeFixtureForTest {
        batch_envelope: fixture.batch_envelope.clone(),
        provision_envelope: fixture.provision_envelope.clone(),
        activation: fixture.activation,
        chain_id: fixture.chain_id.clone(),
        genesis_hash: fixture.genesis_hash,
        current_height: fixture.current_height,
        block_timestamp_ms: fixture.block_timestamp_ms,
        bootstrap: fixture.bootstrap,
        prestate_anchors: fixture.prestate_anchors.clone(),
        prestate_statement_digest: fixture.prestate_statement_digest,
        current_root: fixture.current_root,
        current_epoch: fixture.current_epoch,
    }
}

fn fcmp_statement_mut(envelope: &mut PrivacyProofEnvelopeV1) -> &mut MoneroFcmpPlusPlusStatementV1 {
    let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) = &mut envelope.statement else {
        unreachable!("FCMP++ fixture")
    };
    statement
}

struct PgcFixture {
    envelope: PrivacyProofEnvelopeV1,
    activation: PrivacyProtocolActivationRecordV1,
    chain_id: ChainId,
    namespace: PrivacyNamespaceV1,
    total_supply: u32,
    bootstrap_digest: PrivacyPgcAccountBootstrapDigestV1,
    bootstrap_proof_digest: PrivacyPgcBootstrapProofDigestV1,
    current_root: PrivacyRootV1,
    current_epoch: u64,
    accounts: Vec<PrivacyPgcAccountV1>,
}

impl PgcFixture {
    fn new() -> Self {
        Self::with_declared_transition(None, None)
    }

    fn with_declared_transition(
        next_root_override: Option<PrivacyRootV1>,
        next_epoch_override: Option<u64>,
    ) -> Self {
        let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1)
            .expect("compiled Anonymous PGC");
        let activation = compiled.activation_record(active_privacy_lifecycle());
        let chain_id = ChainId::from("taira-privacy-test");
        let pool_id = PrivacyPoolIdV1::new([0xb1; 32]);
        let namespace = PrivacyNamespaceV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 { pool_id }),
        );
        let total_supply = 1_600;
        let bootstrap_digest = PrivacyPgcAccountBootstrapDigestV1::new([0xb2; 32]);
        let bootstrap_proof_digest = PrivacyPgcBootstrapProofDigestV1::new([0xb3; 32]);
        let current_epoch = 1;

        let mut key_pairs = (2_u8..18)
            .map(|value| TwistedElGamalKeyPairV1::from_secret(secret(value)).expect("PGC key pair"))
            .collect::<Vec<_>>();
        key_pairs.sort_by_key(TwistedElGamalKeyPairV1::public_key);
        let public_keys = key_pairs
            .iter()
            .map(TwistedElGamalKeyPairV1::public_key)
            .collect::<Vec<_>>();
        let public_key_wires = public_keys
            .iter()
            .map(|key| PrivacyP256PointV1::new(*key.as_point().as_bytes()))
            .collect::<Vec<_>>();
        let current_randomness = (0_u8..16)
            .map(|index| secret(100 + index))
            .collect::<Vec<_>>();
        let current_ciphertexts = public_keys
            .iter()
            .copied()
            .zip(&current_randomness)
            .map(|(key, randomness)| {
                encrypt_with_randomness(key, 100, randomness).expect("current balance")
            })
            .collect::<Vec<_>>();
        let accounts = public_key_wires
            .iter()
            .copied()
            .zip(current_ciphertexts.iter().copied())
            .map(|(public_key, encrypted_balance)| PrivacyPgcAccountV1 {
                public_key,
                encrypted_balance: pgc_ciphertext_wire(encrypted_balance),
            })
            .collect::<Vec<_>>();
        let current_root = compute_privacy_pgc_account_state_root_v1(
            namespace,
            current_epoch,
            total_supply,
            &accounts,
        )
        .expect("current account root");

        let sender_index = 7;
        let recipient_count = 2;
        let mut transfer_values = vec![0_i64; 16];
        transfer_values[2] = 20;
        transfer_values[12] = 30;
        transfer_values[sender_index] = -50;
        let transfer_randomness = (0_u8..16)
            .map(|index| secret(40 + index))
            .collect::<Vec<_>>();
        let transfer_ciphertexts = public_keys
            .iter()
            .copied()
            .zip(&transfer_values)
            .zip(&transfer_randomness)
            .map(|((key, value), randomness)| {
                encrypt_signed_with_randomness(key, *value, randomness)
                    .expect("transfer ciphertext")
            })
            .collect::<Vec<_>>();
        let next_accounts = public_key_wires
            .iter()
            .copied()
            .zip(
                current_ciphertexts
                    .iter()
                    .copied()
                    .zip(transfer_ciphertexts.iter().copied())
                    .map(|(current, transfer)| {
                        add_ciphertexts(current, transfer).expect("successor ciphertext")
                    }),
            )
            .map(|(public_key, encrypted_balance)| PrivacyPgcAccountV1 {
                public_key,
                encrypted_balance: pgc_ciphertext_wire(encrypted_balance),
            })
            .collect::<Vec<_>>();
        let next_epoch = current_epoch + 1;
        let next_root = compute_privacy_pgc_account_state_root_v1(
            namespace,
            next_epoch,
            total_supply,
            &next_accounts,
        )
        .expect("next account root");
        let declared_next_root = next_root_override.unwrap_or(next_root);
        let declared_next_epoch = next_epoch_override.unwrap_or(next_epoch);
        let statement_context = PrivacyStatementContextV1 {
            chain_id: chain_id.clone(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xD2; 32]),
            parameter_id: compiled.parameter_id,
            parameter_digest: compiled.parameter_digest,
            verifier_digest: compiled.verifier_digest,
            statement_schema_digest: compiled.statement_schema_digest,
            engine_manifest_digest: compiled.engine_manifest_digest,
        };
        let statement = PrivacyStatementV1::AnonymousPgcKOutOfNV1(AnonymousPgcKOutOfNStatementV1 {
            context: statement_context,
            asset_definition_id: AssetDefinitionId::new(
                DomainId::try_new("privacy", "universal").expect("domain"),
                Name::from_str("asset").expect("name"),
            ),
            pool_id,
            account_state_root: current_root,
            account_state_root_epoch: current_epoch,
            next_account_state_root: declared_next_root,
            next_account_state_root_epoch: declared_next_epoch,
            anonymity_set_public_keys: public_key_wires,
            transfer_ciphertexts: transfer_ciphertexts
                .iter()
                .copied()
                .map(pgc_ciphertext_wire)
                .collect(),
            recipient_count,
        });
        let statement_digest = statement.digest().expect("PGC statement digest");
        let parameters = AnonymousPgcParametersV1::get().expect("PGC parameters");
        let transcript = TranscriptBindingV1 {
            chain_id: chain_id.as_str().as_bytes(),
            genesis_hash: [0xa7; 32],
            action_index: 0,
            statement_digest: *statement_digest.as_bytes(),
            parameter_id: *compiled.parameter_id.as_bytes(),
            parameter_digest: *compiled.parameter_digest.as_bytes(),
            verifier_digest: *compiled.verifier_digest.as_bytes(),
            statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
            engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
            generator_digest: parameters.generator_digest(),
        };
        let native_invariant = AnonymousPgcPoolInvariantV1::new(
            total_supply,
            *bootstrap_digest.as_bytes(),
            *bootstrap_proof_digest.as_bytes(),
        )
        .expect("native invariant");
        let native_statement = AnonymousPgcPaymentStatementV1::new(
            &public_keys,
            &transfer_ciphertexts,
            &current_ciphertexts,
            usize::try_from(recipient_count).expect("recipient count"),
            native_invariant,
            transcript,
        )
        .expect("native PGC statement");
        let witness = AnonymousPgcPaymentWitnessV1 {
            transfer_values: &transfer_values,
            transfer_randomness: &transfer_randomness,
            sender_index,
            sender_secret: key_pairs[sender_index].secret_scalar(),
        };
        let proof = prove_payment(&native_statement, &witness, &mut KatRng::new([0xb4; 32]))
            .expect("PGC payment proof")
            .encode();
        let envelope = compiled_envelope(
            &compiled,
            statement_digest,
            statement,
            PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(proof)),
        );
        Self {
            envelope,
            activation,
            chain_id,
            namespace,
            total_supply,
            bootstrap_digest,
            bootstrap_proof_digest,
            current_root,
            current_epoch,
            accounts,
        }
    }

    fn verification_context(&self) -> PrivacyVerificationContextV1<'_> {
        let mut context = verification_context(&self.activation, &self.chain_id);
        context.pgc_state = Some(self.pgc_state(&self.accounts));
        context
    }

    fn pgc_state<'a>(
        &self,
        accounts: &'a [PrivacyPgcAccountV1],
    ) -> PrivacyPgcVerificationStateV1<'a> {
        PrivacyPgcVerificationStateV1 {
            namespace: self.namespace,
            total_supply: self.total_supply,
            bootstrap_digest: self.bootstrap_digest,
            bootstrap_proof_digest: self.bootstrap_proof_digest,
            current_root: self.current_root,
            current_epoch: self.current_epoch,
            retained_current_root: Some((self.current_epoch, self.current_root)),
            accounts,
        }
    }
}

fn pgc_ciphertext_wire(ciphertext: TwistedElGamalCiphertextV1) -> PrivacyP256CiphertextV1 {
    PrivacyP256CiphertextV1 {
        left: PrivacyP256PointV1::new(*ciphertext.left().as_bytes()),
        right: PrivacyP256PointV1::new(*ciphertext.right().as_bytes()),
    }
}

fn verification_context<'a>(
    activation: &'a PrivacyProtocolActivationRecordV1,
    chain_id: &'a ChainId,
) -> PrivacyVerificationContextV1<'a> {
    PrivacyVerificationContextV1 {
        activation,
        consensus_limits: &TEST_CONSENSUS_LIMITS,
        chain_id,
        genesis_hash: [0xA7; 32],
        current_height: 10,
        expected_action_index: 0,
        block_timestamp_ms: 1_800_000_000_000,
        pgc_state: None,
        orchard_state: None,
        proof_managed_state: None,
        zk_x509_state: None,
        bootle_lantern_policy: None,
        vega_issuer_record: None,
    }
}

fn vega_verification_context<'a>(
    activation: &'a PrivacyProtocolActivationRecordV1,
    chain_id: &'a ChainId,
    issuer_record: &'a PrivacyVegaIssuerRecordV1,
) -> PrivacyVerificationContextV1<'a> {
    let mut context = verification_context(activation, chain_id);
    context.block_timestamp_ms = VEGA_TRUSTED_TIMESTAMP_MS;
    context.vega_issuer_record = Some(issuer_record);
    context
}

fn verange_statement_mut(
    envelope: &mut PrivacyProofEnvelopeV1,
) -> &mut VeRangeTransparentRangeStatementV1 {
    let PrivacyStatementV1::VeRangeTransparentRangeV1(statement) = &mut envelope.statement else {
        unreachable!("VeRange fixture")
    };
    statement
}

fn refresh_statement_digest(envelope: &mut PrivacyProofEnvelopeV1) {
    envelope.statement_digest = envelope
        .statement
        .digest()
        .expect("mutated statement remains canonically encodable");
}

fn jindo_statement_mut(
    envelope: &mut PrivacyProofEnvelopeV1,
) -> &mut IrohaJindoPolynomialCommitmentStatementV1 {
    let PrivacyStatementV1::IrohaJindoPolynomialCommitmentV0(statement) = &mut envelope.statement
    else {
        unreachable!("Jindo fixture")
    };
    statement
}

fn vega_statement_mut(
    envelope: &mut PrivacyProofEnvelopeV1,
) -> &mut VegaExistingCredentialStatementV1 {
    let PrivacyStatementV1::VegaExistingCredentialZkV0(statement) = &mut envelope.statement else {
        unreachable!("Vega fixture")
    };
    statement
}

fn assert_rejected(
    envelope: &PrivacyProofEnvelopeV1,
    activation: &PrivacyProtocolActivationRecordV1,
    chain_id: &ChainId,
    label: &str,
) {
    assert!(
        verify_privacy_envelope_v1(envelope, verification_context(activation, chain_id)).is_err(),
        "adversarial envelope `{label}` was accepted"
    );
}

fn assert_native_jindo_rejected(
    envelope: &PrivacyProofEnvelopeV1,
    context: PrivacyVerificationContextV1<'_>,
    label: &str,
) {
    assert!(
        matches!(
            verify_privacy_envelope_v1(envelope, context),
            Err(PrivacyVerificationErrorV1::NativeJindo(_))
        ),
        "Jindo adversarial envelope `{label}` did not reach and fail the native verifier"
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn zk_ace_production_dispatch_derives_exact_effects_and_rejects_adversarial_binding() {
    let fixture = zk_ace_runtime_fixture_for_test();
    let context = || {
        let mut context = verification_context(&fixture.activation, &fixture.chain_id);
        context.genesis_hash = fixture.genesis_hash;
        context.current_height = fixture.current_height;
        context.block_timestamp_ms = fixture.block_timestamp_ms;
        context
    };
    let effects = verify_privacy_envelope_v1(&fixture.envelope, context())
        .expect("native ZK-ACE production dispatch");
    let PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) = &fixture.envelope.statement else {
        unreachable!("ZK-ACE runtime fixture")
    };
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::ZkAcePqAuthorizationV0
    );
    assert_eq!(
        effects.statement_digest(),
        fixture.envelope.statement_digest
    );
    assert_eq!(effects.action_index(), 0);
    let VerifiedPrivacyLedgerEffectsV1::ZkAceAuthorization(effect) = effects.ledger() else {
        panic!("ZK-ACE dispatch returned the wrong ledger effect")
    };
    assert_eq!(effect.policy_id, statement.policy_id);
    assert_eq!(effect.policy_digest, statement.policy_digest);
    assert_eq!(effect.identity_commitment, statement.identity_commitment);
    assert_eq!(effect.authorization_epoch, statement.authorization_epoch);
    assert_eq!(effect.source, statement.source);
    assert_eq!(effect.destination, statement.destination);
    assert_eq!(effect.asset_definition_id, statement.asset_definition_id);
    assert_eq!(effect.amount, statement.amount);
    assert_eq!(effect.replay_nullifier, statement.replay_nullifier);

    let mut corrupted = fixture.envelope.clone();
    let PrivacyProofV1::ZkAcePqAuthorizationV0(proof) = &mut corrupted.proof else {
        unreachable!("ZK-ACE runtime fixture")
    };
    let middle = proof.bytes.len() / 2;
    proof.bytes[middle] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&corrupted, context()),
        Err(PrivacyVerificationErrorV1::NativeZkAce(_))
    ));

    let mut rebound = fixture.envelope.clone();
    let PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) = &mut rebound.statement else {
        unreachable!("ZK-ACE runtime fixture")
    };
    statement.amount += 1;
    rebound.statement_digest = rebound
        .statement
        .digest()
        .expect("mutated statement remains canonical");
    assert!(matches!(
        verify_privacy_envelope_v1(&rebound, context()),
        Err(PrivacyVerificationErrorV1::NativeZkAce(_))
    ));
}

#[test]
fn zk_ams_production_dispatch_covers_batch_and_successor_provisioning() {
    let fixture = zk_ams_runtime_fixture_for_test();
    let context = |expected_action_index| {
        let mut context = verification_context(&fixture.activation, &fixture.chain_id);
        context.genesis_hash = fixture.genesis_hash;
        context.current_height = fixture.current_height;
        context.expected_action_index = expected_action_index;
        context.block_timestamp_ms = fixture.block_timestamp_ms;
        context
    };
    let batch_effects = verify_privacy_envelope_v1(&fixture.batch_envelope, context(0))
        .expect("native ZK-AMS batch dispatch");
    let PrivacyStatementV1::IrohaZkAmsV1(batch_statement) = &fixture.batch_envelope.statement
    else {
        unreachable!("ZK-AMS batch fixture")
    };
    let PrivacyZkAmsActionV1::BatchAdmission(batch) = &batch_statement.action else {
        unreachable!("ZK-AMS batch action")
    };
    let VerifiedPrivacyLedgerEffectsV1::ZkAmsBatchAdmission(effect) = batch_effects.ledger() else {
        panic!("ZK-AMS batch dispatch returned the wrong ledger effect")
    };
    assert_eq!(effect.current_root, batch.account_registry_root);
    assert_eq!(effect.current_epoch, batch.account_registry_root_epoch);
    assert_eq!(effect.next_root, batch.next_account_registry_root);
    assert_eq!(effect.next_epoch, batch.next_account_registry_root_epoch);
    assert_eq!(effect.anchors, batch.anchors);
    assert_eq!(
        effect.registry_record_digest,
        batch_statement.registry_record_digest
    );

    let provision_effects = verify_privacy_envelope_v1(&fixture.provision_envelope, context(0))
        .expect("native ZK-AMS provision dispatch");
    let PrivacyStatementV1::IrohaZkAmsV1(provision_statement) =
        &fixture.provision_envelope.statement
    else {
        unreachable!("ZK-AMS provision fixture")
    };
    let PrivacyZkAmsActionV1::ProvisionAccount(provision) = &provision_statement.action else {
        unreachable!("ZK-AMS provision action")
    };
    let VerifiedPrivacyLedgerEffectsV1::ZkAmsProvisionAccount(effect) = provision_effects.ledger()
    else {
        panic!("ZK-AMS provision dispatch returned the wrong ledger effect")
    };
    assert_eq!(effect.current_root, batch.next_account_registry_root);
    assert_eq!(effect.current_epoch, batch.next_account_registry_root_epoch);
    assert_eq!(effect.ring, provision.admitted_seed_key_ring);
    assert_eq!(effect.account_id, provision.account_id);
    assert_eq!(effect.key_image, provision.key_image);
    assert_eq!(
        effect.registry_record_digest,
        provision_statement.registry_record_digest
    );

    let mut corrupt_batch = fixture.batch_envelope.clone();
    let PrivacyProofV1::IrohaZkAmsV1(proof) = &mut corrupt_batch.proof else {
        unreachable!("ZK-AMS batch proof")
    };
    let proof = proof.bytes_mut();
    let middle = proof.bytes.len() / 2;
    proof.bytes[middle] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&corrupt_batch, context(0)),
        Err(PrivacyVerificationErrorV1::NativeZkAms(_))
    ));

    let mut rebound = fixture.provision_envelope.clone();
    let PrivacyStatementV1::IrohaZkAmsV1(statement) = &mut rebound.statement else {
        unreachable!("ZK-AMS provision fixture")
    };
    let PrivacyZkAmsActionV1::ProvisionAccount(provision) = &mut statement.action else {
        unreachable!("ZK-AMS provision action")
    };
    let mut changed_root = *provision.account_registry_root.as_bytes();
    changed_root[0] ^= 1;
    provision.account_registry_root = PrivacyRootV1::new(changed_root);
    rebound.statement_digest = rebound
        .statement
        .digest()
        .expect("mutated ZK-AMS statement remains canonical");
    assert!(matches!(
        verify_privacy_envelope_v1(&rebound, context(0)),
        Err(PrivacyVerificationErrorV1::NativeZkAms(_))
    ));

    let mut wrong_action_proof = fixture.batch_envelope.clone();
    wrong_action_proof.proof = fixture.provision_envelope.proof.clone();
    assert!(matches!(
        verify_privacy_envelope_v1(&wrong_action_proof, context(0)),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

#[test]
fn verified_verange_effects_are_exact_and_non_mutating() {
    let (envelope, activation, chain_id) = valid_envelope();
    let effects =
        verify_privacy_envelope_v1(&envelope, verification_context(&activation, &chain_id))
            .expect("valid proof");
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::VeRangeTransparentRangeV1
    );
    assert_eq!(effects.statement_digest(), envelope.statement_digest);
    assert_eq!(effects.action_index(), 0);
    assert_eq!(effects.ledger(), &VerifiedPrivacyLedgerEffectsV1::None);
    assert_eq!(
        effects.encoded_action_bytes(),
        u64::try_from(norito::to_bytes(&envelope).expect("encode").len()).expect("length")
    );
}

#[test]
fn verified_pgc_effect_is_complete_exact_and_replay_becomes_stale() {
    let fixture = PgcFixture::new();
    let effects = verify_privacy_envelope_v1(&fixture.envelope, fixture.verification_context())
        .expect("valid PGC payment");
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1
    );
    assert_eq!(
        effects.statement_digest(),
        fixture.envelope.statement_digest
    );
    let effect = match effects.ledger() {
        VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(effect) => effect,
        VerifiedPrivacyLedgerEffectsV1::None => panic!("missing PGC ledger effect"),
        VerifiedPrivacyLedgerEffectsV1::OrchardActions(_)
        | VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkX509Certificate(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAmsBatchAdmission(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAmsProvisionAccount(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAceAuthorization(_) => {
            panic!("unexpected non-PGC ledger effect")
        }
    };
    assert_eq!(effect.namespace(), fixture.namespace);
    assert_eq!(effect.total_supply(), fixture.total_supply);
    assert_eq!(effect.current_root(), fixture.current_root);
    assert_eq!(effect.current_epoch(), fixture.current_epoch);
    assert_eq!(effect.next_epoch(), fixture.current_epoch + 1);
    assert_eq!(effect.accounts().len(), fixture.accounts.len());
    assert!(
        effect
            .accounts()
            .iter()
            .zip(&fixture.accounts)
            .all(|(next, current)| next.public_key == current.public_key)
    );
    assert_eq!(
        compute_privacy_pgc_account_state_root_v1(
            effect.namespace(),
            effect.next_epoch(),
            effect.total_supply(),
            effect.accounts(),
        )
        .expect("recompute verified next root"),
        effect.next_root()
    );
    let next_accounts = effect.accounts().to_vec();
    let next_root = effect.next_root();
    let next_epoch = effect.next_epoch();
    assert!(matches!(
        effects.into_ledger(),
        VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(_)
    ));

    let mut replay_state = fixture.pgc_state(&next_accounts);
    replay_state.current_root = next_root;
    replay_state.current_epoch = next_epoch;
    replay_state.retained_current_root = Some((next_epoch, next_root));
    let mut replay_context = fixture.verification_context();
    replay_context.pgc_state = Some(replay_state);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, replay_context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::StaleHead
    ));
}

#[test]
fn pgc_trusted_state_memo_and_proof_tampering_fail_closed() {
    let fixture = PgcFixture::new();

    let mut missing = fixture.verification_context();
    missing.pgc_state = None;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, missing),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::MissingTrustedState
    ));

    let mut state = fixture.pgc_state(&fixture.accounts);
    state.retained_current_root = None;
    let mut context = fixture.verification_context();
    context.pgc_state = Some(state);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code
                == PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootNotRetained
    ));

    let mut state = fixture.pgc_state(&fixture.accounts);
    state.current_epoch += 1;
    let mut context = fixture.verification_context();
    context.pgc_state = Some(state);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::StaleHead
    ));

    let mut reordered = fixture.accounts.clone();
    reordered.swap(0, 1);
    let mut context = fixture.verification_context();
    context.pgc_state = Some(fixture.pgc_state(&reordered));
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch
    ));

    let mut context = fixture.verification_context();
    context.pgc_state = Some(fixture.pgc_state(&fixture.accounts[..15]));
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch
    ));

    let mut duplicate = fixture.accounts.clone();
    duplicate[1].public_key = duplicate[0].public_key;
    let mut context = fixture.verification_context();
    context.pgc_state = Some(fixture.pgc_state(&duplicate));
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::AccountTableMismatch
    ));

    let mut changed_ciphertext = fixture.accounts.clone();
    changed_ciphertext[0].encrypted_balance = changed_ciphertext[1].encrypted_balance;
    let mut context = fixture.verification_context();
    context.pgc_state = Some(fixture.pgc_state(&changed_ciphertext));
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootMismatch
    ));

    let mut state = fixture.pgc_state(&fixture.accounts);
    state.total_supply += 1;
    let mut context = fixture.verification_context();
    context.pgc_state = Some(state);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::CurrentRootMismatch
    ));

    let mut changed_provenance = fixture.pgc_state(&fixture.accounts);
    changed_provenance.bootstrap_proof_digest = PrivacyPgcBootstrapProofDigestV1::new([0xb5; 32]);
    let mut context = fixture.verification_context();
    context.pgc_state = Some(changed_provenance);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::NativeAnonymousPgc(_))
    ));

    let mut altered_proof = fixture.envelope.clone();
    let PrivacyProofV1::AnonymousPgcKOutOfNV1(proof) = &altered_proof.proof else {
        unreachable!("PGC proof")
    };
    let mut proof_bytes = proof.as_bytes().to_vec();
    let proof_middle = proof_bytes.len() / 2;
    proof_bytes[proof_middle] ^= 1;
    altered_proof.proof =
        PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(proof_bytes));
    assert!(matches!(
        verify_privacy_envelope_v1(&altered_proof, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::NativeAnonymousPgc(_))
    ));

    let PrivacyProofV1::AnonymousPgcKOutOfNV1(valid_proof) = &fixture.envelope.proof else {
        unreachable!("PGC proof")
    };
    for invalid_bytes in [
        valid_proof.as_bytes()[..valid_proof.as_bytes().len() - 1].to_vec(),
        {
            let mut trailing = valid_proof.as_bytes().to_vec();
            trailing.push(0);
            trailing
        },
    ] {
        let mut invalid = fixture.envelope.clone();
        invalid.proof =
            PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(invalid_bytes));
        assert!(matches!(
            verify_privacy_envelope_v1(&invalid, fixture.verification_context()),
            Err(PrivacyVerificationErrorV1::NativeAnonymousPgc(_))
        ));
    }
    let mut empty = fixture.envelope.clone();
    empty.proof = PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(Vec::new()));
    assert!(matches!(
        verify_privacy_envelope_v1(&empty, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
    let mut all_zero = fixture.envelope.clone();
    all_zero.proof = PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(vec![
            0;
            valid_proof.as_bytes().len()
        ]));
    assert!(matches!(
        verify_privacy_envelope_v1(&all_zero, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut duplicate_statement = fixture.envelope.clone();
    let PrivacyStatementV1::AnonymousPgcKOutOfNV1(statement) = &mut duplicate_statement.statement
    else {
        unreachable!("PGC statement")
    };
    statement.anonymity_set_public_keys[1] = statement.anonymity_set_public_keys[0];
    refresh_statement_digest(&mut duplicate_statement);
    assert!(matches!(
        verify_privacy_envelope_v1(&duplicate_statement, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let forged_next_root =
        PgcFixture::with_declared_transition(Some(PrivacyRootV1::new([0xc1; 32])), None);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &forged_next_root.envelope,
            forged_next_root.verification_context(),
        ),
        Err(PrivacyVerificationErrorV1::AnonymousPgcState(detail))
            if detail.code == PrivacyAnonymousPgcStateFailureCodeV1::NextRootMismatch
    ));

    let forged_next_epoch =
        PgcFixture::with_declared_transition(None, Some(fixture.current_epoch + 2));
    assert!(matches!(
        verify_privacy_envelope_v1(
            &forged_next_epoch.envelope,
            forged_next_epoch.verification_context(),
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

include!("../../cross_suite_replay_test.rs");

#[test]
fn verified_orchard_effect_is_complete_and_derived_from_authoritative_frontier() {
    let fixture = orchard_fixture();
    let effects = verify_privacy_envelope_v1(&fixture.envelope, fixture.verification_context())
        .expect("valid Orchard action");
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::OrchardHalo2ActionsV1
    );
    assert_eq!(
        effects.statement_digest(),
        fixture.envelope.statement_digest
    );
    assert_eq!(effects.action_index(), 0);
    assert_eq!(
        effects.encoded_action_bytes(),
        u64::try_from(
            norito::to_bytes(&fixture.envelope)
                .expect("encode Orchard envelope")
                .len()
        )
        .expect("bounded envelope length")
    );
    let statement = match &fixture.envelope.statement {
        PrivacyStatementV1::OrchardHalo2ActionsV1(statement) => statement,
        _ => unreachable!("Orchard fixture"),
    };
    let effect = match effects.ledger() {
        VerifiedPrivacyLedgerEffectsV1::OrchardActions(effect) => effect,
        VerifiedPrivacyLedgerEffectsV1::None
        | VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(_)
        | VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkX509Certificate(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAmsBatchAdmission(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAmsProvisionAccount(_)
        | VerifiedPrivacyLedgerEffectsV1::ZkAceAuthorization(_) => {
            panic!("missing Orchard ledger effect")
        }
    };
    assert_eq!(effect.namespace(), fixture.namespace);
    assert_eq!(
        effect.bootstrap_digest(),
        fixture.snapshot.bootstrap_digest()
    );
    assert_eq!(
        effect.asset_definition_id(),
        fixture.snapshot.state().asset_definition_id()
    );
    assert_eq!(
        effect.reserve_account(),
        fixture.snapshot.state().reserve_account()
    );
    assert_eq!(effect.anchor(), statement.anchor);
    assert_eq!(effect.anchor_epoch(), statement.anchor_epoch);
    assert_eq!(effect.current_root(), fixture.snapshot.current_root());
    assert_eq!(effect.current_epoch(), fixture.snapshot.current_epoch());
    assert_eq!(
        effect.successor_state().epoch(),
        fixture.snapshot.current_epoch() + 1
    );
    assert_eq!(effect.successor_state().tree_size(), 1);
    assert_ne!(
        effect.successor_state().root(),
        fixture.snapshot.current_root()
    );
    assert_eq!(
        effect.nullifiers(),
        statement
            .actions
            .iter()
            .map(|action| action.nullifier)
            .collect::<Vec<_>>()
    );
    assert_eq!(effect.value_balance(), statement.value_balance);
    assert_eq!(effect.expiry_height(), statement.expiry_height);
}

#[test]
fn orchard_exact_envelope_rejects_changed_nonzero_authoritative_genesis_natively() {
    let fixture = orchard_fixture();
    let original_context = fixture.verification_context();
    let original_genesis = original_context.genesis_hash;
    assert_ne!(original_genesis, [0; 32]);
    verify_privacy_envelope_v1(&fixture.envelope, original_context)
        .expect("Orchard fixture is valid under its proving genesis");

    let mut changed_context = fixture.verification_context();
    changed_context.genesis_hash[0] ^= 1;
    assert_ne!(changed_context.genesis_hash, [0; 32]);
    assert_ne!(changed_context.genesis_hash, original_genesis);
    let error = verify_privacy_envelope_v1(&fixture.envelope, changed_context)
        .expect_err("the exact Orchard envelope must not replay across genesis");
    assert!(
        matches!(
            error,
            PrivacyVerificationErrorV1::NativeOrchard(ref detail)
                if matches!(
                    detail.source,
                    OrchardNativeErrorV1::SpendAuthorizationSignature { index: 0 }
                )
        ),
        "changed genesis must reach and fail the native Orchard authorization: {error:?}"
    );
}
