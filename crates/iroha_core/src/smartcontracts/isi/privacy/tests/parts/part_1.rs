use core::num::NonZeroU64;
use std::{str::FromStr as _, sync::OnceLock};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    Registrable,
    account::Account,
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
    block::BlockHeader,
    domain::{Domain, DomainId},
    name::Name,
    prelude::Mint,
    privacy::{
        AnonymousPgcActivationLimitsV1, AnonymousPgcKOutOfNStatementV1,
        BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1, BOOTLE_LANTERN_RING_DEGREE_V1,
        BootleLanternAllowedAttributeValuesV1, BootleLanternIssuerPublicMatrixV1,
        BootleLanternPolynomialV1, PrivacyActiveLifecycleV1,
        PrivacyBootleLanternIssuerPolicyDigestV1, PrivacyCommitmentV1, PrivacyConsensusLimitsV1,
        PrivacyCredentialDocumentTypeV1, PrivacyEngineIdV1, PrivacyIssuerIdV1,
        PrivacyIvmPrivateNotePoolBootstrapV1, PrivacyNamespaceScopeV1, PrivacyNamespaceV1,
        PrivacyP256CiphertextV1, PrivacyP256PointV1, PrivacyParameterDigestV1,
        PrivacyParameterIdV1, PrivacyPgcAccountBootstrapV1, PrivacyPgcAccountV1,
        PrivacyPgcBootstrapProofBytesV1, PrivacyPolicyDigestV1, PrivacyPolicyIdV1, PrivacyPoolIdV1,
        PrivacyPoolNamespaceV1, PrivacyPqMaspPoolBootstrapV1, PrivacyProofBytesV1,
        PrivacyProofEnvelopeV1, PrivacyProofManagedPoolBootstrapV1, PrivacyProofSystemIdV1,
        PrivacyProofV1, PrivacyProposedLifecycleV1, PrivacyProtocolActivationLimitsV1,
        PrivacyProtocolActivationRecordV1, PrivacyProtocolIdV1, PrivacyRootPublicationV1,
        PrivacyRootV1, PrivacyStatementContextV1, PrivacyStatementDigestV1, PrivacyStatementV1,
        PrivacyTransactionIntentDigestV1, PrivacyTrustAnchorNamespaceV1,
        PrivacyTrustAnchorPolicyNamespaceV1, PrivacyVegaIssuerRecordDigestV1,
        PrivacyVegaIssuerRecordLifecycleV1, PrivacyVegaMdlDigestAlgorithmV1,
        PrivacyVegaMdlNamespaceV1, PrivacyVegaMdlSignatureAlgorithmV1, PrivacyX509CrlDerDigestV1,
        PrivacyX509CrlIssuerSpkiDigestV1, PrivacyX509ExtendedKeyUsageV1, PrivacyX509KeyUsageV1,
        PrivacyX509TrustStoreDigestV1, PrivacyZkAcePolicyLifecycleV1, PrivacyZkAcePolicyRecordV1,
        PrivacyZkX509CertificatePolicyRecordDigestV1, PrivacyZkX509CertificatePolicyRecordV1,
        PrivacyZkX509CrlRecordDigestV1, PrivacyZkX509CrlRecordV1,
        PrivacyZkX509TrustAnchorRecordDigestV1, PrivacyZkX509TrustAnchorRecordV1,
        TAIRA_PRIVACY_MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1,
    },
};
use iroha_test_samples::ALICE_ID;
use mv::storage::Storage;
use rand_core_06::{CryptoRng, Error as RngError, RngCore};
use sha2::{Digest, Sha256};

use super::*;
#[cfg(feature = "zk-stark")]
use crate::privacy_verifier::{ZkAceRuntimeFixtureForTest, zk_ace_runtime_fixture_for_test};
use crate::{
    kura::Kura,
    privacy_engines::{
        anonymous_pgc::{
            AnonymousPgcPoolInvariantV1, TwistedElGamalKeyPairV1, add_ciphertexts,
            bootstrap::{AnonymousPgcBootstrapWitnessV1, prove_bootstrap},
            encrypt_with_randomness,
            payment::{
                AnonymousPgcPaymentStatementV1, AnonymousPgcPaymentWitnessV1,
                encrypt_signed_with_randomness, prove_payment,
            },
        },
        ivm_private_note::private_note_statement_fixture_v1,
        p256::SecretScalarV1,
        pq_masp::relation::{
            derive_pq_masp_note_commitment_v1, tests::valid_fixture as pq_masp_fixture,
        },
    },
    privacy_profiles::compiled_privacy_profile_v1,
    privacy_verifier::{
        FcmpRuntimeFixtureForTest, ZkAmsRuntimeFixtureForTest, fcmp_runtime_fixture_for_test,
        zk_ams_runtime_fixture_for_test,
    },
    query::store::LiveQueryStore,
    state::{State, World},
};

const TEST_CHAIN_ID: &str = "taira-pgc-runtime-test";
const TEST_GENESIS_HASH: [u8; 32] = [0x91; 32];
const TEST_BLOCK_HEIGHT: u64 = 2;

fn state_with_test_world(world: World) -> State {
    let mut state = State::new_with_chain_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        TEST_CHAIN_ID.into(),
    );
    state.push_block_hash_for_testing(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed(TEST_GENESIS_HASH),
    ));
    state
}

fn state_with_fixture_world(
    world: World,
    chain_id: &iroha_data_model::ChainId,
    genesis_hash: [u8; 32],
) -> State {
    let mut state = State::new_with_chain_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    state.push_block_hash_for_testing(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed(genesis_hash),
    ));
    state
}

struct KatRng {
    seed: [u8; 32],
    counter: u64,
}

impl KatRng {
    const fn new(seed: [u8; 32]) -> Self {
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
            hash.update(b"iroha.privacy.pgc-runtime-test-rng.v1");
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

fn secret(value: u64) -> SecretScalarV1 {
    let mut bytes = [0; 32];
    bytes[24..].copy_from_slice(&value.to_be_bytes());
    SecretScalarV1::from_bytes(bytes).expect("canonical non-zero scalar")
}

include!("../../active_lifecycle_helper.rs");

fn valid_bootstrap_instruction() -> BootstrapPrivacyPgcAccountsV1 {
    static INSTRUCTION: OnceLock<BootstrapPrivacyPgcAccountsV1> = OnceLock::new();
    INSTRUCTION
        .get_or_init(|| {
            let namespace = PrivacyNamespaceV1::new(
                PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
                PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                    pool_id: PrivacyPoolIdV1::new([0xA1; 32]),
                }),
            );
            let balances = vec![100_u32; 16];
            let total_supply = balances.iter().copied().sum();
            let mut key_pairs = (2_u64..18)
                .map(|value| {
                    TwistedElGamalKeyPairV1::from_secret(secret(value)).expect("PGC key pair")
                })
                .collect::<Vec<_>>();
            key_pairs.sort_by_key(TwistedElGamalKeyPairV1::public_key);
            let public_keys = key_pairs
                .iter()
                .map(TwistedElGamalKeyPairV1::public_key)
                .collect::<Vec<_>>();
            let randomness = (0_u64..16)
                .map(|index| secret(200 + index))
                .collect::<Vec<_>>();
            let encrypted_balances = public_keys
                .iter()
                .copied()
                .zip(&balances)
                .zip(&randomness)
                .map(|((public_key, balance), randomness)| {
                    encrypt_with_randomness(public_key, *balance, randomness)
                        .expect("PGC encrypted balance")
                })
                .collect::<Vec<_>>();
            let accounts = public_keys
                .iter()
                .zip(&encrypted_balances)
                .map(|(public_key, encrypted_balance)| PrivacyPgcAccountV1 {
                    public_key: PrivacyP256PointV1::new(*public_key.as_point().as_bytes()),
                    encrypted_balance: PrivacyP256CiphertextV1 {
                        left: PrivacyP256PointV1::new(*encrypted_balance.left().as_bytes()),
                        right: PrivacyP256PointV1::new(*encrypted_balance.right().as_bytes()),
                    },
                })
                .collect::<Vec<_>>();
            let initial_epoch = 1;
            let initial_root = compute_privacy_pgc_account_state_root_v1(
                namespace,
                initial_epoch,
                total_supply,
                &accounts,
            )
            .expect("canonical PGC root");
            let bootstrap = PrivacyPgcAccountBootstrapV1 {
                namespace,
                initial_root,
                initial_epoch,
                total_supply,
                accounts,
            };
            let bootstrap_digest = bootstrap.digest().expect("bootstrap digest");
            let namespace_encoding = norito::to_bytes(&namespace).expect("namespace encoding");
            let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1)
                .expect("compiled Anonymous PGC profile");
            let parameters = AnonymousPgcParametersV1::get().expect("Anonymous PGC parameters");
            let statement = AnonymousPgcBootstrapStatementV1::new(
                &namespace_encoding,
                *initial_root.as_bytes(),
                initial_epoch,
                total_supply,
                &public_keys,
                &encrypted_balances,
                TranscriptBindingV1 {
                    chain_id: TEST_CHAIN_ID.as_bytes(),
                    genesis_hash: TEST_GENESIS_HASH,
                    action_index: 0,
                    statement_digest: *bootstrap_digest.as_bytes(),
                    parameter_id: *compiled.parameter_id.as_bytes(),
                    parameter_digest: *compiled.parameter_digest.as_bytes(),
                    verifier_digest: *compiled.verifier_digest.as_bytes(),
                    statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
                    engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
                    generator_digest: parameters.generator_digest(),
                },
            )
            .expect("native bootstrap statement");
            let witness = AnonymousPgcBootstrapWitnessV1 {
                balances: &balances,
                randomness: &randomness,
            };
            let proof = prove_bootstrap(&statement, &witness, &mut KatRng::new([0xB7; 32]))
                .expect("native bootstrap proof")
                .encode();
            BootstrapPrivacyPgcAccountsV1::new(
                bootstrap,
                PrivacyPgcBootstrapProofBytesV1::new(proof),
            )
        })
        .clone()
}

fn valid_payment_instruction() -> SubmitPrivacyProofV1 {
    static INSTRUCTION: OnceLock<SubmitPrivacyProofV1> = OnceLock::new();
    INSTRUCTION
        .get_or_init(|| {
            let bootstrap_instruction = valid_bootstrap_instruction();
            let bootstrap = &bootstrap_instruction.bootstrap;
            let compiled = compiled_privacy_profile_v1(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1)
                .expect("compiled Anonymous PGC profile");
            let mut key_pairs = (2_u64..18)
                .map(|value| {
                    TwistedElGamalKeyPairV1::from_secret(secret(value)).expect("PGC key pair")
                })
                .collect::<Vec<_>>();
            key_pairs.sort_by_key(TwistedElGamalKeyPairV1::public_key);
            let public_keys = key_pairs
                .iter()
                .map(TwistedElGamalKeyPairV1::public_key)
                .collect::<Vec<_>>();
            let current_balances = bootstrap
                .accounts
                .iter()
                .zip(&public_keys)
                .map(|(account, public_key)| {
                    assert_eq!(
                        account.public_key.as_bytes(),
                        public_key.as_point().as_bytes(),
                        "payment key order must equal the bootstrapped table"
                    );
                    TwistedElGamalCiphertextV1::from_sec1_bytes(
                        account.encrypted_balance.left.as_bytes(),
                        account.encrypted_balance.right.as_bytes(),
                    )
                    .expect("bootstrapped ciphertext")
                })
                .collect::<Vec<_>>();
            let sender_index = 7;
            let recipient_count = 2;
            let mut transfer_values = vec![0_i64; public_keys.len()];
            transfer_values[2] = 20;
            transfer_values[12] = 30;
            transfer_values[sender_index] = -50;
            let transfer_randomness = (0..public_keys.len())
                .map(|index| {
                    secret(100 + u64::try_from(index).expect("payment fixture index fits u64"))
                })
                .collect::<Vec<_>>();
            let transfers = public_keys
                .iter()
                .copied()
                .zip(&transfer_values)
                .zip(&transfer_randomness)
                .map(|((public_key, value), randomness)| {
                    encrypt_signed_with_randomness(public_key, *value, randomness)
                        .expect("signed transfer ciphertext")
                })
                .collect::<Vec<_>>();
            let next_balances = current_balances
                .iter()
                .copied()
                .zip(&transfers)
                .map(|(current, transfer)| {
                    add_ciphertexts(current, *transfer).expect("successor balance")
                })
                .collect::<Vec<_>>();
            let transfer_ciphertexts = transfers
                .iter()
                .map(|ciphertext| PrivacyP256CiphertextV1 {
                    left: PrivacyP256PointV1::new(*ciphertext.left().as_bytes()),
                    right: PrivacyP256PointV1::new(*ciphertext.right().as_bytes()),
                })
                .collect::<Vec<_>>();
            let next_accounts = public_keys
                .iter()
                .zip(&next_balances)
                .map(|(public_key, ciphertext)| PrivacyPgcAccountV1 {
                    public_key: PrivacyP256PointV1::new(*public_key.as_point().as_bytes()),
                    encrypted_balance: PrivacyP256CiphertextV1 {
                        left: PrivacyP256PointV1::new(*ciphertext.left().as_bytes()),
                        right: PrivacyP256PointV1::new(*ciphertext.right().as_bytes()),
                    },
                })
                .collect::<Vec<_>>();
            let next_epoch = bootstrap.initial_epoch + 1;
            let next_root = compute_privacy_pgc_account_state_root_v1(
                bootstrap.namespace,
                next_epoch,
                bootstrap.total_supply,
                &next_accounts,
            )
            .expect("successor account root");
            let context = PrivacyStatementContextV1 {
                chain_id: TEST_CHAIN_ID.into(),
                action_index: 0,
                transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xD0; 32]),
                parameter_id: compiled.parameter_id,
                parameter_digest: compiled.parameter_digest,
                verifier_digest: compiled.verifier_digest,
                statement_schema_digest: compiled.statement_schema_digest,
                engine_manifest_digest: compiled.engine_manifest_digest,
            };
            let statement =
                PrivacyStatementV1::AnonymousPgcKOutOfNV1(AnonymousPgcKOutOfNStatementV1 {
                    context,
                    asset_definition_id: AssetDefinitionId::new(
                        DomainId::try_new("privacy", "universal").expect("privacy domain"),
                        Name::from_str("pgc_cash").expect("asset name"),
                    ),
                    pool_id: PrivacyPoolIdV1::new([0xA1; 32]),
                    account_state_root: bootstrap.initial_root,
                    account_state_root_epoch: bootstrap.initial_epoch,
                    next_account_state_root: next_root,
                    next_account_state_root_epoch: next_epoch,
                    anonymity_set_public_keys: bootstrap
                        .accounts
                        .iter()
                        .map(|account| account.public_key)
                        .collect(),
                    transfer_ciphertexts,
                    recipient_count: u32::try_from(recipient_count)
                        .expect("recipient count fits u32"),
                });
            let statement_digest = statement.digest().expect("payment statement digest");
            let parameters = AnonymousPgcParametersV1::get().expect("Anonymous PGC parameters");
            let bootstrap_digest = bootstrap.digest().expect("bootstrap digest");
            let bootstrap_proof_digest = bootstrap_instruction
                .proof
                .digest()
                .expect("bootstrap proof digest");
            let pool_invariant = AnonymousPgcPoolInvariantV1::new(
                bootstrap.total_supply,
                *bootstrap_digest.as_bytes(),
                *bootstrap_proof_digest.as_bytes(),
            )
            .expect("native pool invariant");
            let native_statement = AnonymousPgcPaymentStatementV1::new(
                &public_keys,
                &transfers,
                &current_balances,
                recipient_count,
                pool_invariant,
                TranscriptBindingV1 {
                    chain_id: TEST_CHAIN_ID.as_bytes(),
                    genesis_hash: TEST_GENESIS_HASH,
                    action_index: 0,
                    statement_digest: *statement_digest.as_bytes(),
                    parameter_id: *compiled.parameter_id.as_bytes(),
                    parameter_digest: *compiled.parameter_digest.as_bytes(),
                    verifier_digest: *compiled.verifier_digest.as_bytes(),
                    statement_schema_digest: *compiled.statement_schema_digest.as_bytes(),
                    engine_manifest_digest: *compiled.engine_manifest_digest.as_bytes(),
                    generator_digest: parameters.generator_digest(),
                },
            )
            .expect("native payment statement");
            let witness = AnonymousPgcPaymentWitnessV1 {
                transfer_values: &transfer_values,
                transfer_randomness: &transfer_randomness,
                sender_index,
                sender_secret: key_pairs[sender_index].secret_scalar(),
            };
            let proof = prove_payment(&native_statement, &witness, &mut KatRng::new([0xC7; 32]))
                .expect("native payment proof")
                .encode();
            SubmitPrivacyProofV1::new(PrivacyProofEnvelopeV1 {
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
                proof: PrivacyProofV1::AnonymousPgcKOutOfNV1(PrivacyProofBytesV1::new(proof)),
            })
        })
        .clone()
}

fn bind_submit_privacy_instruction(
    transaction: &mut StateTransaction<'_, '_>,
    instruction: &SubmitPrivacyProofV1,
) {
    let digest = instruction
        .envelope
        .statement
        .context()
        .transaction_intent_digest;
    let submission_hash = crate::privacy::privacy_signed_submission_hash_v1(instruction)
        .expect("privacy submission encodes canonically");
    transaction.bind_privacy_transaction_intent_v1(Some((digest, submission_hash)));
}

fn bind_payment_instruction(
    transaction: &mut StateTransaction<'_, '_>,
    instruction: &SubmitPrivacyProofV1,
) {
    bind_submit_privacy_instruction(transaction, instruction);
}

fn state_with_activation(lifecycle: PrivacyProtocolLifecycleV1) -> State {
    let activation = compiled_privacy_profile_v1(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1)
        .expect("compiled Anonymous PGC profile")
        .activation_record(lifecycle);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let mut world = World::with([], [alice], []);
    world.privacy_activations.insert(
        PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1),
        activation,
    );
    state_with_test_world(world)
}

fn bootle_lantern_public_matrix(seed: usize) -> BootleLanternIssuerPublicMatrixV1 {
    let first_column = core::array::from_fn(|block| BootleLanternPolynomialV1 {
        coefficients: (0..BOOTLE_LANTERN_RING_DEGREE_V1)
            .map(|coefficient| {
                u16::try_from(
                    (seed + block * BOOTLE_LANTERN_RING_DEGREE_V1 + coefficient) % 12_288 + 1,
                )
                .expect("fixture residue fits u16")
            })
            .collect(),
    });
    BootleLanternIssuerPublicMatrixV1::from_r512_first_column_blocks_v1(first_column)
        .expect("canonical degree-512 multiplication matrix")
}

fn bootle_lantern_policy(
    epoch: u64,
    lifecycle: BootleLanternIssuerPolicyLifecycleV1,
) -> BootleLanternIssuerPolicyV1 {
    let mut policy = BootleLanternIssuerPolicyV1 {
        issuer_id: PrivacyIssuerIdV1::new([0xB1; 32]),
        policy_id: PrivacyPolicyIdV1::new([0xB2; 32]),
        epoch,
        lifecycle,
        issuer_parameter_id: PrivacyParameterIdV1::new([0xB3; 32]),
        issuer_parameter_digest: PrivacyParameterDigestV1::new([0; 32]),
        issuer_public_matrix: bootle_lantern_public_matrix(1),
        required_disclosure_bitmap: 0,
        allowed_values: vec![
            BootleLanternAllowedAttributeValuesV1 { values: Vec::new() };
            BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1
        ],
        record_digest: PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]),
    };
    policy.issuer_parameter_digest = policy
        .computed_issuer_parameter_digest()
        .expect("canonical Bootle/Lantern issuer matrix");
    policy.record_digest = policy
        .computed_record_digest()
        .expect("canonical Bootle/Lantern policy");
    policy.validate().expect("valid Bootle/Lantern policy");
    policy
}

fn bootle_lantern_statement(
    policy: &BootleLanternIssuerPolicyV1,
) -> IrohaBootleLanternAnoncredStatementV1 {
    IrohaBootleLanternAnoncredStatementV1 {
        context: PrivacyStatementContextV1 {
            chain_id: TEST_CHAIN_ID.into(),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new([0xB4; 32]),
            parameter_id: PrivacyParameterIdV1::new([0xB5; 32]),
            parameter_digest: PrivacyParameterDigestV1::new([0xB6; 32]),
            verifier_digest: iroha_data_model::privacy::PrivacyVerifierDigestV1::new([0xB7; 32]),
            statement_schema_digest: iroha_data_model::privacy::PrivacyStatementSchemaDigestV1::new(
                [0xB8; 32],
            ),
            engine_manifest_digest: iroha_data_model::privacy::PrivacyEngineManifestDigestV1::new(
                [0xB9; 32],
            ),
        },
        issuer_id: policy.issuer_id,
        policy_id: policy.policy_id,
        issuer_policy_epoch: policy.epoch,
        issuer_policy_record_digest: policy.record_digest,
        issuer_parameter_id: policy.issuer_parameter_id,
        issuer_parameter_digest: policy.issuer_parameter_digest,
        disclosures: Vec::new(),
    }
}

fn rotate_bootle_lantern_policy(
    current: &BootleLanternIssuerPolicyV1,
) -> BootleLanternIssuerPolicyV1 {
    let mut successor = current.clone();
    successor.epoch = current
        .epoch
        .checked_add(1)
        .expect("fixture epoch advances");
    successor.lifecycle = BootleLanternIssuerPolicyLifecycleV1::Active;
    successor.issuer_parameter_id.0[0] ^= 1;
    successor.issuer_public_matrix = bootle_lantern_public_matrix(701);
    successor.issuer_parameter_digest = successor
        .computed_issuer_parameter_digest()
        .expect("rotated issuer matrix");
    successor.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    successor.record_digest = successor
        .computed_record_digest()
        .expect("rotated policy digest");
    successor
        .validate_rotation_successor(current)
        .expect("canonical active successor");
    successor
}

fn revoke_bootle_lantern_policy(
    current: &BootleLanternIssuerPolicyV1,
) -> BootleLanternIssuerPolicyV1 {
    let mut successor = current.clone();
    successor.epoch = current
        .epoch
        .checked_add(1)
        .expect("fixture epoch advances");
    successor.lifecycle = BootleLanternIssuerPolicyLifecycleV1::Revoked;
    successor.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    successor.record_digest = successor
        .computed_record_digest()
        .expect("revoked policy digest");
    successor
        .validate_revocation_successor(current)
        .expect("canonical terminal successor");
    successor
}

fn state_with_exact_bootle_lantern_activation() -> State {
    let protocol_id = PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1;
    let activation = compiled_privacy_profile_v1(protocol_id)
        .expect("compiled Bootle/Lantern profile")
        .activation_record(active_lifecycle());
    validate_compiled_privacy_activation_v1(&activation)
        .expect("exact compiled Bootle/Lantern activation");

    let domain_id = DomainId::try_new("privacy", "universal").expect("domain");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let mut world = World::with([domain], [alice], []);
    world
        .privacy_activations
        .insert(PrivacyActivationKeyV1::new(protocol_id), activation);
    state_with_test_world(world)
}

fn vega_issuer_record(
    issuer_id: PrivacyIssuerIdV1,
    epoch: u64,
    key_scalar: u64,
    previous_record_digest: Option<PrivacyVegaIssuerRecordDigestV1>,
    lifecycle: PrivacyVegaIssuerRecordLifecycleV1,
) -> PrivacyVegaIssuerRecordV1 {
    let key_pair = TwistedElGamalKeyPairV1::from_secret(secret(key_scalar))
        .expect("canonical Vega P-256 key fixture");
    PrivacyVegaIssuerRecordV1::new(
        issuer_id,
        epoch,
        PrivacyP256PointV1::new(*key_pair.public_key().as_point().as_bytes()),
        PrivacyCredentialDocumentTypeV1::Iso18013_5Mdl,
        PrivacyVegaMdlNamespaceV1::OrgIso18013_5_1,
        PrivacyVegaMdlDigestAlgorithmV1::Sha256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
        previous_record_digest,
        lifecycle,
    )
    .expect("canonical governed Vega issuer fixture")
}

fn state_with_exact_vega_activation() -> State {
    let protocol_id = PrivacyProtocolIdV1::VegaExistingCredentialZkV0;
    let activation = compiled_privacy_profile_v1(protocol_id)
        .expect("compiled Vega profile")
        .activation_record(active_lifecycle());
    validate_compiled_privacy_activation_v1(&activation).expect("exact compiled Vega activation");

    let domain_id = DomainId::try_new("privacy", "universal").expect("domain");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let mut world = World::with([domain], [alice], []);
    world
        .privacy_activations
        .insert(PrivacyActivationKeyV1::new(protocol_id), activation);
    state_with_test_world(world)
}

fn zk_ace_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("asset").expect("asset name"),
    )
}

fn zk_ace_policy(
    epoch: u64,
    identity_byte: u8,
    lifecycle: PrivacyZkAcePolicyLifecycleV1,
) -> PrivacyZkAcePolicyRecordV1 {
    PrivacyZkAcePolicyRecordV1::new(
        PrivacyPolicyIdV1::new([0xA1; 32]),
        PrivacyCommitmentV1::new([identity_byte; 32]),
        PrivacyPolicyDigestV1::new([0xA3; 32]),
        epoch,
        zk_ace_asset_definition_id(),
        vec![ALICE_ID.clone()],
        lifecycle,
    )
    .expect("canonical ZK-ACE policy fixture")
}

fn valid_zk_ace_policy() -> PrivacyZkAcePolicyRecordV1 {
    zk_ace_policy(1, 0xA2, PrivacyZkAcePolicyLifecycleV1::Active)
}

fn x509_trust_anchor_id() -> PrivacyIssuerIdV1 {
    PrivacyIssuerIdV1::new([0xC1; 32])
}

fn x509_policy_id() -> PrivacyPolicyIdV1 {
    PrivacyPolicyIdV1::new([0xC2; 32])
}

fn x509_ca_namespace() -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0,
        PrivacyNamespaceScopeV1::TrustAnchor(PrivacyTrustAnchorNamespaceV1 {
            trust_anchor_id: x509_trust_anchor_id(),
        }),
    )
}

fn x509_namespace() -> PrivacyNamespaceV1 {
    PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0,
        PrivacyNamespaceScopeV1::TrustAnchorPolicy(PrivacyTrustAnchorPolicyNamespaceV1 {
            trust_anchor_id: x509_trust_anchor_id(),
            policy_id: x509_policy_id(),
        }),
    )
}

fn x509_trust_anchor(
    epoch: u64,
    trust_store_byte: u8,
    previous: Option<PrivacyZkX509TrustAnchorRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509TrustAnchorRecordV1 {
    let ca_membership_root_epoch = match lifecycle {
        PrivacyZkX509RecordLifecycleV1::Active => epoch,
        PrivacyZkX509RecordLifecycleV1::Revoked => epoch.saturating_sub(1),
    };
    PrivacyZkX509TrustAnchorRecordV1::new(
        x509_trust_anchor_id(),
        epoch,
        PrivacyX509TrustStoreDigestV1::new([trust_store_byte; 32]),
        PrivacyRootV1::new([trust_store_byte.wrapping_add(1); 32]),
        ca_membership_root_epoch,
        previous,
        lifecycle,
    )
    .expect("canonical X.509 trust-anchor fixture")
}

fn x509_policy(
    epoch: u64,
    policy_byte: u8,
    disclosures: Vec<u8>,
    previous: Option<PrivacyZkX509CertificatePolicyRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509CertificatePolicyRecordV1 {
    PrivacyZkX509CertificatePolicyRecordV1::new(
        x509_trust_anchor_id(),
        x509_policy_id(),
        epoch,
        PrivacyPolicyDigestV1::new([policy_byte; 32]),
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
        previous,
        lifecycle,
    )
    .expect("canonical X.509 certificate-policy fixture")
}

#[allow(clippy::too_many_arguments)]
fn x509_crl(
    record_epoch: u64,
    crl_number: u64,
    der_byte: u8,
    this_update_unix_seconds: u64,
    next_update_unix_seconds: u64,
    _root_byte: u8,
    previous: Option<PrivacyZkX509CrlRecordDigestV1>,
    lifecycle: PrivacyZkX509RecordLifecycleV1,
) -> PrivacyZkX509CrlRecordV1 {
    PrivacyZkX509CrlRecordV1::new(
        x509_trust_anchor_id(),
        x509_policy_id(),
        record_epoch,
        crl_number,
        PrivacyX509CrlDerDigestV1::new([der_byte; 32]),
        PrivacyX509CrlIssuerSpkiDigestV1::new([0xE1; 32]),
        this_update_unix_seconds,
        next_update_unix_seconds,
        previous,
        lifecycle,
    )
    .expect("canonical X.509 signed-CRL fixture")
}

fn state_with_exact_zk_ace_activation() -> State {
    let protocol_id = PrivacyProtocolIdV1::ZkAcePqAuthorizationV0;
    let activation = compiled_privacy_profile_v1(protocol_id)
        .expect("compiled ZK-ACE profile")
        .activation_record(active_lifecycle());
    validate_compiled_privacy_activation_v1(&activation).expect("exact compiled activation");

    let domain_id = DomainId::try_new("privacy", "universal").expect("domain");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let asset_definition = AssetDefinition::numeric(zk_ace_asset_definition_id()).build(&ALICE_ID);
    let mut world = World::with([domain], [alice], [asset_definition]);
    world
        .privacy_activations
        .insert(PrivacyActivationKeyV1::new(protocol_id), activation);
    state_with_test_world(world)
}

fn test_header() -> BlockHeader {
    test_header_at(TEST_BLOCK_HEIGHT)
}

fn test_block_header(
    height: NonZeroU64,
    parent_hash: Option<HashOf<BlockHeader>>,
    timestamp_ms: u64,
) -> BlockHeader {
    BlockHeader::new(height, parent_hash, None, None, timestamp_ms, 0)
}

fn test_header_at(height: u64) -> BlockHeader {
    test_block_header(
        NonZeroU64::new(height).expect("non-zero height"),
        None,
        1_800_000_000_000 + height - TEST_BLOCK_HEIGHT,
    )
}

fn successor_test_header(parent_hash: HashOf<BlockHeader>, height_error: &str) -> BlockHeader {
    test_block_header(
        NonZeroU64::new(TEST_BLOCK_HEIGHT + 1).expect(height_error),
        Some(parent_hash),
        1_800_000_000_001,
    )
}

fn state_with_fcmp_runtime_fixture(fixture: &FcmpRuntimeFixtureForTest) -> State {
    let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) = &fixture.envelope.statement else {
        unreachable!("FCMP++ runtime fixture carries its typed statement")
    };
    let domain_id = DomainId::try_new("privacy", "universal").expect("privacy domain");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let asset_definition =
        AssetDefinition::numeric(statement.asset_definition_id.clone()).build(&ALICE_ID);
    let mut world = World::with([domain], [alice], [asset_definition]);
    world.privacy_activations.insert(
        PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1),
        fixture.activation,
    );

    let snapshot = &fixture.snapshot;
    let namespace = snapshot.namespace();
    let bootstrap = snapshot.bootstrap().clone();
    let bootstrap_digest = snapshot.bootstrap_digest();
    let admitted_at_height = snapshot.bootstrap_admitted_at_height();
    let config_key =
        PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace).expect("FCMP++ config key");
    world.privacy_commitments.insert(
        config_key,
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
            bootstrap.clone(),
            bootstrap_digest,
            snapshot.initial_root(),
            admitted_at_height,
        )
        .expect("FCMP++ bootstrap configuration"),
    );
    for (position, output) in bootstrap
        .initial_fcmp_outputs()
        .expect("FCMP++ bootstrap outputs")
        .iter()
        .copied()
        .enumerate()
    {
        world.privacy_commitments.insert(
            PrivacyCommitmentKeyV1::fcmp_output(namespace, output.output_id())
                .expect("FCMP++ bootstrap output key"),
            PrivacyStateItemRecordV1::fcmp_bootstrap_output(
                bootstrap_digest,
                output,
                u64::try_from(position).expect("FCMP++ bootstrap position"),
                admitted_at_height,
            )
            .expect("FCMP++ bootstrap output"),
        );
    }
    let root_provenance = PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(
        bootstrap_digest,
        PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1,
        admitted_at_height,
    )
    .expect("FCMP++ bootstrap root provenance");
    world.privacy_roots.insert(
        PrivacyRootKeyV1::new(
            namespace,
            snapshot.root_role(),
            snapshot.current_epoch(),
            snapshot.current_root(),
        )
        .expect("FCMP++ bootstrap root key"),
        root_provenance,
    );
    world.privacy_root_heads.insert(
        PrivacyRootHeadKeyV1::new(namespace, snapshot.root_role())
            .expect("FCMP++ bootstrap head key"),
        PrivacyRootHeadRecordV1::new(
            snapshot.current_epoch(),
            snapshot.current_root(),
            root_provenance,
            None,
        )
        .expect("FCMP++ bootstrap root head"),
    );

    let state = state_with_fixture_world(world, &fixture.chain_id, fixture.genesis_hash);
    state
}

fn fcmp_test_header(fixture: &FcmpRuntimeFixtureForTest) -> BlockHeader {
    test_block_header(
        NonZeroU64::new(fixture.current_height).expect("non-zero FCMP++ height"),
        None,
        fixture.block_timestamp_ms,
    )
}

fn grant_governance(state_transaction: &mut StateTransaction<'_, '_>) {
    state_transaction
        .world
        .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
}

fn pgc_invariant_entries(
    transaction: &StateTransaction<'_, '_>,
) -> Vec<(PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1)> {
    let entries = &transaction.world.privacy_pgc_pool_invariants;
    entries.iter().map(|(key, value)| (*key, *value)).collect()
}

fn pgc_account_entries(
    transaction: &StateTransaction<'_, '_>,
) -> Vec<(PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1)> {
    let entries = &transaction.world.privacy_pgc_accounts;
    entries.iter().map(|(key, value)| (*key, *value)).collect()
}

fn privacy_root_entries(
    transaction: &StateTransaction<'_, '_>,
) -> Vec<(PrivacyRootKeyV1, PrivacyRootProvenanceV1)> {
    let entries = &transaction.world.privacy_roots;
    entries.iter().map(|(key, value)| (*key, *value)).collect()
}

fn privacy_root_head_entries(
    transaction: &StateTransaction<'_, '_>,
) -> Vec<(PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1)> {
    let entries = &transaction.world.privacy_root_heads;
    entries.iter().map(|(key, value)| (*key, *value)).collect()
}

fn privacy_map_counts(
    state_transaction: &StateTransaction<'_, '_>,
) -> (usize, usize, usize, usize) {
    (
        state_transaction
            .world
            .privacy_pgc_pool_invariants
            .iter()
            .count(),
        state_transaction.world.privacy_pgc_accounts.iter().count(),
        state_transaction.world.privacy_roots.iter().count(),
        state_transaction.world.privacy_root_heads.iter().count(),
    )
}

#[derive(Clone, Debug, PartialEq)]
struct ProofManagedStateSnapshot {
    roots: Vec<Vec<u8>>,
    root_heads: Vec<Vec<u8>>,
    nullifiers: Vec<Vec<u8>>,
    commitments: Vec<Vec<u8>>,
    config: Option<PrivacyStateItemRecordV1>,
    budget: (u32, u64, u32, u64),
}

fn proof_managed_state_snapshot(
    state_transaction: &StateTransaction<'_, '_>,
    config_key: PrivacyCommitmentKeyV1,
) -> ProofManagedStateSnapshot {
    ProofManagedStateSnapshot {
        roots: state_transaction
            .world
            .privacy_roots
            .iter()
            .map(|(key, value)| {
                norito::to_bytes(&(*key, value.clone())).expect("root snapshot encoding")
            })
            .collect(),
        root_heads: state_transaction
            .world
            .privacy_root_heads
            .iter()
            .map(|(key, value)| {
                norito::to_bytes(&(*key, value.clone())).expect("root-head snapshot encoding")
            })
            .collect(),
        nullifiers: state_transaction
            .world
            .privacy_nullifiers
            .iter()
            .map(|(key, value)| {
                norito::to_bytes(&(*key, value.clone())).expect("nullifier snapshot encoding")
            })
            .collect(),
        commitments: state_transaction
            .world
            .privacy_commitments
            .iter()
            .map(|(key, value)| {
                norito::to_bytes(&(*key, value.clone())).expect("commitment snapshot encoding")
            })
            .collect(),
        config: state_transaction
            .world
            .privacy_commitments
            .get(&config_key)
            .cloned(),
        budget: state_transaction.privacy_budget_for_testing(),
    }
}

fn smart_contract_parameter_message(error: &Error) -> &str {
    let Error::InvalidParameter(InvalidParameterError::SmartContract(message)) = error else {
        panic!("expected a typed smart-contract parameter error, got {error:?}");
    };
    message
}

fn assert_parameter_contains(error: &Error, expected: &str) {
    let message = smart_contract_parameter_message(error);
    assert!(message.contains(expected), "{error:?}");
}

fn assert_parameter_case(error: &Error, expected: &str, label: &str) {
    let message = smart_contract_parameter_message(error);
    assert!(message.contains(expected), "{label} returned {error:?}");
}

fn assert_error_contains(error: &Error, expected: &str) {
    assert!(error.to_string().contains(expected), "{error}");
}

fn assert_empty_and_unbudgeted(state_transaction: &StateTransaction<'_, '_>) {
    assert_eq!(privacy_map_counts(state_transaction), (0, 0, 0, 0));
    assert_eq!(state_transaction.privacy_budget_for_testing(), (0, 0, 0, 0));
}

fn assert_proof_managed_submit_rejection_is_atomic(
    transaction: &mut StateTransaction<'_, '_>,
    instruction: SubmitPrivacyProofV1,
    config_key: PrivacyCommitmentKeyV1,
    expected_error: &str,
) {
    let before = proof_managed_state_snapshot(transaction, config_key);
    bind_submit_privacy_instruction(transaction, &instruction);
    let error = instruction
        .execute(&ALICE_ID, transaction)
        .expect_err("adversarial proof-managed submission must reject");
    assert!(
        format!("{error:?}").contains(expected_error),
        "unexpected proof-managed rejection: {error:?}"
    );
    assert_eq!(
        proof_managed_state_snapshot(transaction, config_key),
        before,
        "rejected submission mutated an exact root, head, nullifier, commitment/frontier, configuration, or budget byte: {error:?}"
    );
}

#[test]
fn fcmp_submit_rejections_and_transaction_drop_preserve_exact_proof_managed_state() {
    let fixture = fcmp_runtime_fixture_for_test();
    let state = state_with_fcmp_runtime_fixture(&fixture);
    let namespace = fixture.snapshot.namespace();
    let config_key =
        PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace).expect("FCMP++ config key");
    let PrivacyStatementV1::MoneroFcmpPlusPlusV1(valid_statement) = &fixture.envelope.statement
    else {
        unreachable!("FCMP++ runtime fixture")
    };
    let key_image = valid_statement.inputs[0].key_image;
    let nullifier_count =
        u32::try_from(valid_statement.inputs.len()).expect("FCMP++ key-image count");
    let output_count = u32::try_from(valid_statement.outputs.len()).expect("FCMP++ output count");

    {
        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        transaction.world.privacy_nullifiers.insert(
            PrivacyNullifierKeyV1::fcmp_key_image(namespace, key_image).expect("FCMP++ replay key"),
            PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
                fixture.snapshot.bootstrap_digest(),
                PrivacyStatementDigestV1::new([0xE1; 32]),
                nullifier_count,
                output_count,
                fixture
                    .current_height
                    .checked_sub(1)
                    .expect("FCMP++ fixture height follows genesis"),
                0,
            )
            .expect("FCMP++ replay record"),
        );
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            SubmitPrivacyProofV1::new(fixture.envelope.clone()),
            config_key,
            "FCMP++ key image was already consumed",
        );
    }

    {
        let mut foreign_bootstrap_digest = fixture.snapshot.bootstrap_digest();
        foreign_bootstrap_digest.0[0] ^= 1;
        assert_ne!(
            foreign_bootstrap_digest,
            fixture.snapshot.bootstrap_digest()
        );
        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        transaction.world.privacy_nullifiers.insert(
            PrivacyNullifierKeyV1::fcmp_key_image(namespace, key_image)
                .expect("FCMP++ cross-bootstrap replay key"),
            PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
                foreign_bootstrap_digest,
                PrivacyStatementDigestV1::new([0xE2; 32]),
                nullifier_count,
                output_count,
                fixture
                    .current_height
                    .checked_sub(1)
                    .expect("FCMP++ fixture height follows genesis"),
                0,
            )
            .expect("FCMP++ cross-bootstrap replay record"),
        );
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            SubmitPrivacyProofV1::new(fixture.envelope.clone()),
            config_key,
            "persisted FCMP++ key image has cross-bootstrap provenance",
        );
    }

    {
        let mut foreign_bootstrap_digest = fixture.snapshot.bootstrap_digest();
        foreign_bootstrap_digest.0[0] ^= 1;
        assert_ne!(
            foreign_bootstrap_digest,
            fixture.snapshot.bootstrap_digest()
        );
        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        transaction.world.privacy_commitments.insert(
            PrivacyCommitmentKeyV1::fcmp_output(namespace, fixture.initial_output.output_id())
                .expect("FCMP++ cross-bootstrap output key"),
            PrivacyStateItemRecordV1::fcmp_bootstrap_output(
                foreign_bootstrap_digest,
                fixture.initial_output,
                0,
                fixture.snapshot.bootstrap_admitted_at_height(),
            )
            .expect("FCMP++ cross-bootstrap output record"),
        );
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            SubmitPrivacyProofV1::new(fixture.envelope.clone()),
            config_key,
            "FCMP++ output key or provenance differs from its complete tuple",
        );
    }

    {
        let mut duplicate_output = SubmitPrivacyProofV1::new(fixture.envelope.clone());
        let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) =
            &mut duplicate_output.envelope.statement
        else {
            unreachable!("FCMP++ runtime fixture")
        };
        statement.outputs[0] = fixture.initial_output;
        duplicate_output.envelope.statement_digest = duplicate_output
            .envelope
            .statement
            .digest()
            .expect("modified FCMP++ statement digest");

        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            duplicate_output,
            config_key,
            "FCMP++ output already exists",
        );
    }

    {
        let wrong_typed_root = fixture
            .snapshot
            .derive_fcmp_successor(&valid_statement.outputs)
            .expect("FCMP++ successor")
            .root();
        let mut wrong_root = SubmitPrivacyProofV1::new(fixture.envelope.clone());
        let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) =
            &mut wrong_root.envelope.statement
        else {
            unreachable!("FCMP++ runtime fixture")
        };
        statement.output_set_root = wrong_typed_root;
        wrong_root.envelope.statement_digest = wrong_root
            .envelope
            .statement
            .digest()
            .expect("wrong-root FCMP++ statement digest");

        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            wrong_root,
            config_key,
            "anchor is not in the exact retained root window",
        );
    }

    {
        let successor = fixture
            .snapshot
            .derive_fcmp_successor(&valid_statement.outputs)
            .expect("FCMP++ successor");
        let mut block = state.block(fcmp_test_header(&fixture));
        let mut transaction = block.transaction();
        transaction.world.privacy_commitments.insert(
            config_key,
            PrivacyStateItemRecordV1::proof_managed_pool_state(
                fixture.snapshot.bootstrap().clone(),
                fixture.snapshot.bootstrap_digest(),
                fixture.snapshot.initial_root(),
                PrivacyProofManagedPoolAccumulatorStateV1::Fcmp(successor),
                fixture.snapshot.bootstrap_admitted_at_height(),
            )
            .expect("individually valid but uncommitted FCMP++ frontier"),
        );
        assert_proof_managed_submit_rejection_is_atomic(
            &mut transaction,
            SubmitPrivacyProofV1::new(fixture.envelope.clone()),
            config_key,
            "trusted proof-managed pool state failed validation",
        );
    }

    let baseline;
    {
        let mut block = state.block(fcmp_test_header(&fixture));
        {
            let mut transaction = block.transaction();
            baseline = proof_managed_state_snapshot(&transaction, config_key);
            let valid = SubmitPrivacyProofV1::new(fixture.envelope.clone());
            bind_submit_privacy_instruction(&mut transaction, &valid);
            valid
                .execute(&ALICE_ID, &mut transaction)
                .expect("valid native FCMP++ submission");
            let staged = proof_managed_state_snapshot(&transaction, config_key);
            assert_ne!(
                staged, baseline,
                "valid FCMP++ execution must stage its complete successor"
            );
            assert_ne!(
                staged.config, baseline.config,
                "valid FCMP++ execution must stage its native frontier"
            );
            assert_eq!(staged.budget.0, baseline.budget.0 + 1);
            assert_ne!(
                staged.roots, baseline.roots,
                "valid FCMP++ execution must stage its successor root"
            );
            assert_ne!(
                staged.root_heads, baseline.root_heads,
                "valid FCMP++ execution must stage its successor head"
            );
            assert!(
                staged.nullifiers.len() > baseline.nullifiers.len(),
                "valid FCMP++ execution must stage its key image"
            );
            assert!(
                staged.commitments.len() > baseline.commitments.len(),
                "valid FCMP++ execution must stage every output and successor frontier"
            );
            let late_error = SubmitPrivacyProofV1::new(fixture.envelope.clone())
                .execute(&ALICE_ID, &mut transaction)
                .expect_err("consumed direct submission must reject after staged writes");
            assert!(
                format!("{late_error:?}")
                    .contains("the signed privacy submission has already been consumed"),
                "unexpected late FCMP++ rejection: {late_error:?}"
            );
            assert_eq!(
                proof_managed_state_snapshot(&transaction, config_key),
                staged,
                "late one-shot conflict changed the already staged FCMP++ successor"
            );
            // The mutable overlay intentionally exposes no interleaving writer
            // hook. This one-shot conflict is injected after the final production
            // write, then the complete transaction is dropped below.
        }
        let transaction = block.transaction();
        assert_eq!(
            proof_managed_state_snapshot(&transaction, config_key),
            baseline,
            "dropping the successful FCMP++ transaction published staged state into its parent block"
        );
    }

    let mut block = state.block(fcmp_test_header(&fixture));
    let transaction = block.transaction();
    assert_eq!(
        proof_managed_state_snapshot(&transaction, config_key),
        baseline,
        "dropping the parent block changed committed FCMP++ state"
    );
}

#[test]
fn private_note_apply_rejections_preserve_every_proof_managed_record() {
    let (mut statement, input_commitment) = private_note_statement_fixture_v1();
    let bootstrap = PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
        PrivacyIvmPrivateNotePoolBootstrapV1 {
            pool_id: statement.pool_id,
            asset_definition_id: statement.asset_definition_id.clone(),
            reserve_account: ALICE_ID.clone(),
            program_id: statement.program_id,
            initial_note_commitments: vec![input_commitment],
        },
    );
    let snapshot = PrivacyProofManagedPoolSnapshotV1::canonical_private_note_bootstrap_for_test(
        bootstrap.clone(),
    );
    statement.state_root = snapshot.current_root();
    statement.root_epoch = snapshot.current_epoch();
    statement.execution_epoch = snapshot.current_epoch();
    statement.action_digest = iroha_data_model::privacy::PrivacyActionDigestV1::new([0; 32]);
    statement.action_digest = statement
        .computed_action_digest()
        .expect("canonical private-IVM action digest");
    let successor = snapshot
        .derive_note_successor(&statement.output_commitments)
        .expect("private-IVM successor");
    let statement_digest = PrivacyStatementV1::IrohaIvmPrivateNoteStarkV1(statement.clone())
        .digest()
        .expect("private-IVM statement digest");

    let domain_id = DomainId::try_new("privacy", "universal").expect("domain");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let asset_definition =
        AssetDefinition::numeric(statement.asset_definition_id.clone()).build(&ALICE_ID);
    let world = World::with([domain], [alice], [asset_definition]);
    let state = state_with_test_world(world);
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();

    let config_key = PrivacyCommitmentKeyV1::proof_managed_pool_config(snapshot.namespace())
        .expect("private-IVM config key");
    let config_record = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
        bootstrap,
        snapshot.bootstrap_digest(),
        snapshot.initial_root(),
        1,
    )
    .expect("private-IVM config record");
    transaction
        .world
        .privacy_commitments
        .insert(config_key, config_record);
    let genesis_key = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
        snapshot.namespace(),
        input_commitment,
    )
    .expect("private-IVM genesis commitment key");
    transaction.world.privacy_commitments.insert(
        genesis_key,
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
            snapshot.bootstrap_digest(),
            0,
            1,
        )
        .expect("private-IVM genesis commitment record"),
    );
    let root_provenance = PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(
        snapshot.bootstrap_digest(),
        PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        1,
    )
    .expect("private-IVM root provenance");
    let root_key = PrivacyRootKeyV1::new(
        snapshot.namespace(),
        snapshot.root_role(),
        snapshot.current_epoch(),
        snapshot.current_root(),
    )
    .expect("private-IVM root key");
    transaction
        .world
        .privacy_roots
        .insert(root_key, root_provenance);
    transaction.world.privacy_root_heads.insert(
        PrivacyRootHeadKeyV1::new(snapshot.namespace(), snapshot.root_role())
            .expect("private-IVM head key"),
        PrivacyRootHeadRecordV1::new(
            snapshot.current_epoch(),
            snapshot.current_root(),
            root_provenance,
            None,
        )
        .expect("private-IVM head"),
    );

    let transition = || VerifiedProofManagedPoolTransitionV1::IvmPrivateNote {
        nullifiers: statement.nullifiers.clone(),
        output_commitments: statement.output_commitments.clone(),
        successor_state: successor.clone(),
    };
    let effect = |next_root| {
        VerifiedProofManagedPoolLedgerEffectV1::from_test_parts(
            VerifiedProofManagedPoolLedgerEffectTestPartsV1 {
                namespace: snapshot.namespace(),
                bootstrap_digest: snapshot.bootstrap_digest(),
                asset_definition_id: statement.asset_definition_id.clone(),
                current_root: snapshot.current_root(),
                current_epoch: snapshot.current_epoch(),
                next_root,
                next_epoch: successor.epoch(),
                transition: transition(),
                value_balance: Some(statement.value_balance),
            },
        )
    };
    let assert_atomic_rejection =
        |effect: &VerifiedProofManagedPoolLedgerEffectV1,
         transaction: &StateTransaction<'_, '_>| {
            let before = proof_managed_state_snapshot(transaction, config_key);
            let error = prepare_proof_managed_note_apply_v1(
                ProofManagedNoteApplyContextV1 {
                    effect,
                    snapshot: &snapshot,
                    statement_digest,
                    block_height: transaction.block_height(),
                    expected_action_index: 0,
                    state_transaction: transaction,
                },
                TypedProofManagedNoteApplyV1::IvmPrivateNote {
                    statement: &statement,
                    nullifiers: &statement.nullifiers,
                    output_commitments: &statement.output_commitments,
                    successor_state: &successor,
                },
            )
            .expect_err("adversarial private-IVM apply must reject");
            assert_eq!(
                proof_managed_state_snapshot(transaction, config_key),
                before,
                "rejected apply mutated roots, heads, nullifiers, commitments, config, or budget: {error:?}"
            );
        };

    let mut wrong_next_root = successor.root().into_bytes();
    wrong_next_root[0] ^= 1;
    assert_atomic_rejection(&effect(PrivacyRootV1::new(wrong_next_root)), &transaction);

    let replay_key = PrivacyNullifierKeyV1::proof_managed_nullifier(
        snapshot.namespace(),
        statement.nullifiers[0],
    )
    .expect("private-IVM replay key");
    transaction.world.privacy_nullifiers.insert(
        replay_key,
        PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
            snapshot.bootstrap_digest(),
            PrivacyStatementDigestV1::new([0xF1; 32]),
            1,
            1,
            1,
            0,
        )
        .expect("private-IVM replay record"),
    );
    assert_atomic_rejection(&effect(successor.root()), &transaction);
    transaction.world.privacy_nullifiers.remove(replay_key);

    let duplicate_output_key = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
        snapshot.namespace(),
        statement.output_commitments[0],
    )
    .expect("private-IVM duplicate output key");
    transaction.world.privacy_commitments.insert(
        duplicate_output_key,
        PrivacyStateItemRecordV1::proof_managed_pool_verified_commitment(
            snapshot.bootstrap_digest(),
            PrivacyStatementDigestV1::new([0xF2; 32]),
            successor.epoch(),
            0,
            snapshot.output_count(),
            1,
            1,
            1,
            0,
        )
        .expect("private-IVM duplicate output record"),
    );
    assert_atomic_rejection(&effect(successor.root()), &transaction);

    let (pq_statement, pq_witness) = pq_masp_fixture();
    let pq_input_commitment =
        derive_pq_masp_note_commitment_v1(&pq_statement, &pq_witness.inputs[0].note)
            .expect("canonical PQ-MASP input commitment");
    let pq_snapshot = PrivacyProofManagedPoolSnapshotV1::canonical_pq_masp_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::PqMaspStarkV0(PrivacyPqMaspPoolBootstrapV1 {
            pool_id: pq_statement.pool_id,
            asset_definition_id: pq_statement.asset_definition_id.clone(),
            initial_note_commitments: vec![pq_input_commitment],
        }),
    );
    assert_eq!(pq_statement.anchor, pq_snapshot.current_root());
    assert_eq!(pq_statement.anchor_epoch, pq_snapshot.current_epoch());
    let pq_successor = pq_snapshot
        .derive_note_successor(&pq_statement.output_commitments)
        .expect("PQ-MASP successor");
    let pq_statement_digest = PrivacyStatementV1::PqMaspStarkV0(pq_statement.clone())
        .digest()
        .expect("PQ-MASP statement digest");
    let mut wrong_pq_next_root = pq_successor.root().into_bytes();
    wrong_pq_next_root[0] ^= 1;
    let pq_effect = VerifiedProofManagedPoolLedgerEffectV1::from_test_parts(
        VerifiedProofManagedPoolLedgerEffectTestPartsV1 {
            namespace: pq_snapshot.namespace(),
            bootstrap_digest: pq_snapshot.bootstrap_digest(),
            asset_definition_id: pq_statement.asset_definition_id.clone(),
            current_root: pq_snapshot.current_root(),
            current_epoch: pq_snapshot.current_epoch(),
            next_root: PrivacyRootV1::new(wrong_pq_next_root),
            next_epoch: pq_successor.epoch(),
            transition: VerifiedProofManagedPoolTransitionV1::PqMasp {
                nullifiers: pq_statement.nullifiers.clone(),
                output_commitments: pq_statement.output_commitments.clone(),
                successor_state: pq_successor.clone(),
            },
            value_balance: None,
        },
    );
    let pq_config_key = PrivacyCommitmentKeyV1::proof_managed_pool_config(pq_snapshot.namespace())
        .expect("PQ-MASP config key");
    let before = proof_managed_state_snapshot(&transaction, pq_config_key);
    let error = prepare_proof_managed_note_apply_v1(
        ProofManagedNoteApplyContextV1 {
            effect: &pq_effect,
            snapshot: &pq_snapshot,
            statement_digest: pq_statement_digest,
            block_height: transaction.block_height(),
            expected_action_index: 0,
            state_transaction: &transaction,
        },
        TypedProofManagedNoteApplyV1::PqMasp {
            statement: &pq_statement,
            nullifiers: &pq_statement.nullifiers,
            output_commitments: &pq_statement.output_commitments,
            successor_state: &pq_successor,
        },
    )
    .expect_err("adversarial PQ-MASP apply must reject");
    assert_eq!(
        proof_managed_state_snapshot(&transaction, pq_config_key),
        before,
        "rejected PQ-MASP apply mutated roots, heads, nullifiers, commitments, config, or budget: {error:?}"
    );
}

#[test]
fn bootle_lantern_submit_policy_resolution_is_exact_and_fail_closed() {
    let policy = bootle_lantern_policy(1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let statement = bootle_lantern_statement(&policy);
    let key =
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(policy.issuer_id, policy.policy_id)
            .expect("Bootle/Lantern policy key");
    let mut commitments = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();

    let error = load_active_bootle_lantern_policy_v1(&statement, &commitments.view())
        .expect_err("missing authoritative policy must reject");
    assert_parameter_contains(&error, "not registered");

    commitments.insert(
        key,
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(policy.clone(), 7)
            .expect("valid governed Bootle/Lantern policy"),
    );
    assert_eq!(
        load_active_bootle_lantern_policy_v1(&statement, &commitments.view())
            .expect("exact active policy"),
        policy
    );

    let statement_mutations: [(&str, fn(&mut IrohaBootleLanternAnoncredStatementV1), &str); 6] = [
        (
            "issuer",
            |statement| statement.issuer_id.0[0] ^= 1,
            "not registered",
        ),
        (
            "policy",
            |statement| statement.policy_id.0[0] ^= 1,
            "not registered",
        ),
        (
            "record digest",
            |statement| statement.issuer_policy_record_digest.0[0] ^= 1,
            "does not exactly match",
        ),
        (
            "epoch",
            |statement| statement.issuer_policy_epoch += 1,
            "does not exactly match",
        ),
        (
            "issuer parameter id",
            |statement| statement.issuer_parameter_id.0[0] ^= 1,
            "does not exactly match",
        ),
        (
            "issuer parameter digest",
            |statement| statement.issuer_parameter_digest.0[0] ^= 1,
            "does not exactly match",
        ),
    ];
    for (label, mutate, expected) in statement_mutations {
        let mut substituted = statement.clone();
        mutate(&mut substituted);
        let error = load_active_bootle_lantern_policy_v1(&substituted, &commitments.view())
            .expect_err("statement substitution must reject");
        assert!(
            smart_contract_parameter_message(&error).contains(expected),
            "{label} substitution returned {error:?}"
        );
    }

    let rotated = rotate_bootle_lantern_policy(&policy);
    commitments.insert(
        key,
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(rotated.clone(), 8)
            .expect("valid rotated policy state"),
    );
    let error = load_active_bootle_lantern_policy_v1(&statement, &commitments.view())
        .expect_err("statement selecting a superseded policy revision must reject");
    assert_parameter_contains(&error, "does not exactly match");
    let rotated_statement = bootle_lantern_statement(&rotated);
    assert_eq!(
        load_active_bootle_lantern_policy_v1(&rotated_statement, &commitments.view())
            .expect("statement selects current rotated policy"),
        rotated
    );

    let revoked = revoke_bootle_lantern_policy(&rotated);
    let revoked_statement = bootle_lantern_statement(&revoked);
    commitments.insert(
        key,
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(revoked, 9)
            .expect("valid terminal policy state"),
    );
    let error = load_active_bootle_lantern_policy_v1(&revoked_statement, &commitments.view())
        .expect_err("revoked policy must reject");
    assert_parameter_contains(&error, "revoked");

    let mut corrupted = policy.clone();
    corrupted.record_digest.0[0] ^= 1;
    commitments.insert(
        key,
        PrivacyStateItemRecordV1::BootleLanternIssuerPolicyGovernance {
            policy: corrupted,
            admitted_at_height: 9,
        },
    );
    let error = load_active_bootle_lantern_policy_v1(&statement, &commitments.view())
        .expect_err("corrupted authoritative policy must reject");
    assert!(
        matches!(error, Error::InvariantViolation(_)),
        "corrupted policy returned {error:?}"
    );

    commitments.insert(
        key,
        PrivacyStateItemRecordV1::zk_ace_policy_governance(valid_zk_ace_policy(), 10)
            .expect("valid wrong-role state record"),
    );
    let error = load_active_bootle_lantern_policy_v1(&statement, &commitments.view())
        .expect_err("wrong-role authoritative state must reject");
    assert!(
        matches!(error, Error::InvariantViolation(_)),
        "wrong-role state returned {error:?}"
    );
}

#[test]
fn bootle_lantern_governance_requires_the_exact_registered_activation() {
    let initial = bootle_lantern_policy(1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let key =
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(initial.issuer_id, initial.policy_id)
            .expect("Bootle/Lantern policy key");
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);

    let budget_before = transaction.privacy_budget_for_testing();
    let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone())
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("an unrelated compiled activation does not register Bootle/Lantern");
    assert_parameter_contains(&error, "not registered");
    assert_eq!(transaction.world.privacy_commitments.get(&key), None);
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);

    let unrelated_activation = *transaction
        .world
        .privacy_activations
        .get(&PrivacyActivationKeyV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
        ))
        .expect("unrelated compiled activation");
    transaction.world.privacy_activations.insert(
        PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1),
        unrelated_activation,
    );
    let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial)
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("a wrong-role activation under the exact key fails closed");
    assert!(
        matches!(error, Error::InvariantViolation(_)),
        "wrong-role activation returned {error:?}"
    );
    assert_error_contains(&error, "mismatched protocol id");
    assert_eq!(transaction.world.privacy_commitments.get(&key), None);
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
}

#[test]
fn bootle_lantern_governance_registers_rotates_revokes_and_is_failure_atomic() {
    let state = state_with_exact_bootle_lantern_activation();
    let header = test_header();
    let header_hash = header.hash();
    let mut block = state.block(header);
    let initial = bootle_lantern_policy(1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let key =
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(initial.issuer_id, initial.policy_id)
            .expect("Bootle/Lantern policy key");

    {
        let mut transaction = block.transaction();
        let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("governance permission is mandatory");
        assert_error_contains(&error, "CanEnactGovernance");
        assert_eq!(transaction.world.privacy_commitments.get(&key), None);
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("empty Bootle/Lantern registry"),
            0
        );
        assert_eq!(transaction.privacy_budget_for_testing(), (0, 0, 0, 0));
    }

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        let instruction = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone());
        let encoded_instruction_bytes = u64::try_from(
            norito::to_bytes(&instruction)
                .expect("registration instruction encoding")
                .len(),
        )
        .expect("registration instruction length fits u64");
        instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect("register exact origin policy");
        assert_eq!(
            transaction.privacy_budget_for_testing().0,
            1,
            "registration reserves one action"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing().1,
            encoded_instruction_bytes,
            "governance preflight accounts for the complete ISI encoding"
        );
        assert_eq!(
            load_privacy_bootle_lantern_issuer_policy_v1(
                initial.issuer_id,
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("registered policy"),
            initial
        );
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let count_before =
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments)
                .expect("valid singleton policy registry");
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("duplicate registration must reject");
        assert_parameter_contains(&error, "already registered");
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("duplicate rejection preserves the registry"),
            count_before
        );
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&initial)
        );
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let rotated = rotate_bootle_lantern_policy(&initial);
    {
        let mut transaction = block.transaction();
        RotatePrivacyBootleLanternIssuerPolicyV1::new(initial.record_digest, rotated.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("rotate exactly one active epoch");
        assert_eq!(
            load_privacy_bootle_lantern_issuer_policy_v1(
                initial.issuer_id,
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("rotated policy"),
            rotated
        );
        transaction.apply();
    }

    block
        .commit()
        .expect("commit Bootle/Lantern registration and rotation block");
    let next_header = successor_test_header(header_hash, "non-zero height");
    let mut block = state.block(next_header);

    {
        let mut transaction = block.transaction();
        let count_before =
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments)
                .expect("valid singleton policy registry");
        let budget_before = transaction.privacy_budget_for_testing();
        let stale_successor = rotate_bootle_lantern_policy(&rotated);
        let error =
            RotatePrivacyBootleLanternIssuerPolicyV1::new(initial.record_digest, stale_successor)
                .execute(&ALICE_ID, &mut transaction)
                .expect_err("stale compare-and-swap digest must reject");
        assert_parameter_contains(&error, "stale or substituted");
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("stale CAS rejection preserves the registry"),
            count_before
        );
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&rotated)
        );
    }

    let revoked = revoke_bootle_lantern_policy(&rotated);
    {
        let mut transaction = block.transaction();
        RevokePrivacyBootleLanternIssuerPolicyV1::new(rotated.record_digest, revoked.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("revoke exactly one epoch without changing policy material");
        assert_eq!(
            load_privacy_bootle_lantern_issuer_policy_v1(
                initial.issuer_id,
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("terminal policy"),
            revoked
        );
        transaction.apply();
    }

    {
        let mut post_terminal = revoked.clone();
        post_terminal.epoch += 1;
        post_terminal.lifecycle = BootleLanternIssuerPolicyLifecycleV1::Active;
        post_terminal.issuer_parameter_id.0[0] ^= 1;
        post_terminal.issuer_parameter_digest = post_terminal
            .computed_issuer_parameter_digest()
            .expect("post-terminal issuer matrix");
        post_terminal.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
        post_terminal.record_digest = post_terminal
            .computed_record_digest()
            .expect("post-terminal policy digest");

        let mut transaction = block.transaction();
        let count_before =
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments)
                .expect("valid singleton terminal policy registry");
        let budget_before = transaction.privacy_budget_for_testing();
        let error =
            RotatePrivacyBootleLanternIssuerPolicyV1::new(revoked.record_digest, post_terminal)
                .execute(&ALICE_ID, &mut transaction)
                .expect_err("revoked lineage is terminal");
        assert_parameter_contains(&error, "already revoked");
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("terminal rejection preserves the registry"),
            count_before
        );
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&revoked)
        );
    }
}

#[test]
fn bootle_lantern_governance_rejects_transition_substitution_without_mutation() {
    let state = state_with_exact_bootle_lantern_activation();
    let mut block = state.block(test_header());
    let current = bootle_lantern_policy(1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let key =
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(current.issuer_id, current.policy_id)
            .expect("Bootle/Lantern policy key");

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        RegisterPrivacyBootleLanternIssuerPolicyV1::new(current.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("register transition-test origin");
        transaction.apply();
    }

    let rotated = rotate_bootle_lantern_policy(&current);
    let mut skipped_epoch = rotated.clone();
    skipped_epoch.epoch += 1;
    skipped_epoch.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    skipped_epoch.record_digest = skipped_epoch
        .computed_record_digest()
        .expect("skipped-epoch policy digest");
    let mut unchanged = current.clone();
    unchanged.epoch += 1;
    unchanged.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    unchanged.record_digest = unchanged
        .computed_record_digest()
        .expect("unchanged policy digest");
    let mut substituted_namespace = rotated.clone();
    substituted_namespace.policy_id.0[0] ^= 1;
    substituted_namespace.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    substituted_namespace.record_digest = substituted_namespace
        .computed_record_digest()
        .expect("substituted-namespace policy digest");

    let rotation_cases = [
        (
            "zero compare-and-swap digest",
            RotatePrivacyBootleLanternIssuerPolicyV1::new(
                PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]),
                rotated.clone(),
            ),
            "non-zero",
        ),
        (
            "skipped policy epoch",
            RotatePrivacyBootleLanternIssuerPolicyV1::new(current.record_digest, skipped_epoch),
            "advance exactly once",
        ),
        (
            "unchanged policy material",
            RotatePrivacyBootleLanternIssuerPolicyV1::new(current.record_digest, unchanged),
            "change",
        ),
        (
            "substituted policy namespace",
            RotatePrivacyBootleLanternIssuerPolicyV1::new(
                current.record_digest,
                substituted_namespace,
            ),
            "not registered",
        ),
    ];
    for (label, instruction, expected_message) in rotation_cases {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect_err(label);
        assert_parameter_case(&error, expected_message, label);
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&current),
            "{label} changed the current policy"
        );
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("rejected rotation preserves a valid registry"),
            1,
            "{label} changed the registry count"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "{label} reserved privacy budget"
        );
    }

    let mut mutating_revocation = rotated.clone();
    mutating_revocation.lifecycle = BootleLanternIssuerPolicyLifecycleV1::Revoked;
    mutating_revocation.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    mutating_revocation.record_digest = mutating_revocation
        .computed_record_digest()
        .expect("mutating-revocation policy digest");
    let revocation_cases = [
        (
            "active revocation successor",
            RevokePrivacyBootleLanternIssuerPolicyV1::new(current.record_digest, rotated),
            "revoked",
        ),
        (
            "revocation that rotates issuer material",
            RevokePrivacyBootleLanternIssuerPolicyV1::new(
                current.record_digest,
                mutating_revocation,
            ),
            "preserve",
        ),
    ];
    for (label, instruction, expected_message) in revocation_cases {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect_err(label);
        assert_parameter_case(&error, expected_message, label);
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&current),
            "{label} changed the current policy"
        );
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("rejected revocation preserves a valid registry"),
            1,
            "{label} changed the registry count"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "{label} reserved privacy budget"
        );
    }
}

#[test]
fn bootle_lantern_governance_preflight_and_registry_cap_reject_without_mutation() {
    let initial = bootle_lantern_policy(1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let key =
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(initial.issuer_id, initial.policy_id)
            .expect("Bootle/Lantern policy key");

    let state = state_with_exact_bootle_lantern_activation();
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    transaction
        .reserve_privacy_action(0, 64)
        .expect("consume the sole transaction action");
    let budget_before = transaction.privacy_budget_for_testing();
    let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone())
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("exhausted transaction action budget");
    assert_error_contains(&error, "action count per transaction exceeded");
    assert_eq!(transaction.world.privacy_commitments.get(&key), None);
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);

    let state = state_with_exact_bootle_lantern_activation();
    let mut block = state.block(test_header());
    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        let template = initial.clone();
        for index in 0..(BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1 - 1) {
            let mut policy = template.clone();
            let index = u64::try_from(index).expect("policy index fits u64");
            let mut policy_id = [0; 32];
            policy_id[0] = 0xC1;
            policy_id[1..9].copy_from_slice(&index.to_le_bytes());
            policy.policy_id = PrivacyPolicyIdV1::new(policy_id);
            policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
            policy.record_digest = policy
                .computed_record_digest()
                .expect("bounded policy digest");
            let policy_key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
                policy.issuer_id,
                policy.policy_id,
            )
            .expect("bounded policy key");
            let record =
                PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(policy, 1)
                    .expect("bounded policy record");
            transaction
                .world
                .privacy_commitments
                .insert(policy_key, record);
        }
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("valid registry below the cap"),
            BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1 - 1
        );
        RegisterPrivacyBootleLanternIssuerPolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("the final policy slot is admissible");
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("valid registry exactly at the cap"),
            BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1
        );
        assert_eq!(
            transaction
                .world
                .privacy_commitments
                .get(&key)
                .and_then(PrivacyStateItemRecordV1::bootle_lantern_issuer_policy),
            Some(&initial)
        );
        transaction.apply();
    }

    {
        let mut over_policy = initial;
        over_policy.policy_id = PrivacyPolicyIdV1::new([0xD1; 32]);
        over_policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
        over_policy.record_digest = over_policy
            .computed_record_digest()
            .expect("over-cap policy digest");
        let over_key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            over_policy.issuer_id,
            over_policy.policy_id,
        )
        .expect("over-cap policy key");

        let mut transaction = block.transaction();
        let count_before =
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments)
                .expect("valid registry at the cap");
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyBootleLanternIssuerPolicyV1::new(over_policy)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("policy registry at cap must reject");
        assert_parameter_contains(&error, "registry is full");
        assert_eq!(
            privacy_bootle_lantern_issuer_policy_count_v1(&transaction.world.privacy_commitments,)
                .expect("failed registration preserves a valid capped registry"),
            count_before
        );
        assert_eq!(transaction.world.privacy_commitments.get(&over_key), None);
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }
}

#[test]
fn vega_governance_is_permissioned_exact_append_only_and_failure_atomic() {
    let issuer_id = PrivacyIssuerIdV1::new([0xD1; 32]);
    let origin = vega_issuer_record(
        issuer_id,
        1,
        2,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let origin_key = PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, 1)
        .expect("canonical Vega origin key");

    let unrelated_state = state_with_activation(active_lifecycle());
    let mut unrelated_block = unrelated_state.block(test_header());
    let mut unrelated_transaction = unrelated_block.transaction();
    grant_governance(&mut unrelated_transaction);
    let unrelated_budget = unrelated_transaction.privacy_budget_for_testing();
    let error = RegisterPrivacyVegaIssuerV1::new(origin)
        .execute(&ALICE_ID, &mut unrelated_transaction)
        .expect_err("an unrelated activation cannot admit Vega governance");
    assert_parameter_contains(&error, "not registered");
    assert_eq!(
        unrelated_transaction
            .world
            .privacy_commitments
            .get(&origin_key),
        None
    );
    assert_eq!(
        unrelated_transaction.privacy_budget_for_testing(),
        unrelated_budget
    );

    let state = state_with_exact_vega_activation();
    let mut block = state.block(test_header());
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyVegaIssuerV1::new(origin)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("Vega issuer governance requires CanEnactGovernance");
        assert_error_contains(&error, "CanEnactGovernance");
        assert_eq!(transaction.world.privacy_commitments.get(&origin_key), None);
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        RegisterPrivacyVegaIssuerV1::new(origin)
            .execute(&ALICE_ID, &mut transaction)
            .expect("register exact active Vega issuer origin");
        assert_eq!(
            privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
                .expect("valid singleton Vega registry"),
            1
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("registered Vega issuer"),
            origin
        );
        transaction.apply();
    }

    let rotated = vega_issuer_record(
        issuer_id,
        2,
        3,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let skipped = vega_issuer_record(
        issuer_id,
        3,
        3,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let no_op = vega_issuer_record(
        issuer_id,
        2,
        2,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let terminal_successor = vega_issuer_record(
        issuer_id,
        2,
        2,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    );
    let rotation_cases = [
        (
            "stale compare-and-swap digest",
            RotatePrivacyVegaIssuerV1::new(
                PrivacyVegaIssuerRecordDigestV1::new([0xE1; 32]),
                rotated,
            ),
            "stale or substituted",
        ),
        (
            "skipped successor epoch",
            RotatePrivacyVegaIssuerV1::new(origin.record_digest, skipped),
            "epoch must be",
        ),
        (
            "no-op rotation",
            RotatePrivacyVegaIssuerV1::new(origin.record_digest, no_op),
            "must change",
        ),
        (
            "terminal rotation successor",
            RotatePrivacyVegaIssuerV1::new(origin.record_digest, terminal_successor),
            "must be active",
        ),
    ];
    for (label, instruction, expected_message) in rotation_cases {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect_err(label);
        assert_parameter_case(&error, expected_message, label);
        assert_eq!(
            privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
                .expect("rejected rotation preserves registry"),
            1,
            "{label} changed the registry"
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("origin remains current"),
            origin,
            "{label} changed the current revision"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "{label} reserved privacy budget"
        );
    }

    {
        let mut transaction = block.transaction();
        RotatePrivacyVegaIssuerV1::new(origin.record_digest, rotated)
            .execute(&ALICE_ID, &mut transaction)
            .expect("rotate by exactly one active immutable revision");
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("rotated Vega issuer"),
            rotated
        );
        transaction.apply();
    }

    let mutating_revocation = vega_issuer_record(
        issuer_id,
        3,
        4,
        Some(rotated.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    );
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RevokePrivacyVegaIssuerV1::new(rotated.record_digest, mutating_revocation)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("revocation cannot rotate key or policy material");
        assert_parameter_contains(&error, "changed");
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("failed revocation preserves current revision"),
            rotated
        );
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let revoked = vega_issuer_record(
        issuer_id,
        3,
        3,
        Some(rotated.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    );
    {
        let mut transaction = block.transaction();
        RevokePrivacyVegaIssuerV1::new(rotated.record_digest, revoked)
            .execute(&ALICE_ID, &mut transaction)
            .expect("append exact terminal Vega issuer revision");
        assert_eq!(
            privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
                .expect("valid terminal Vega registry"),
            3
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("terminal Vega issuer"),
            revoked
        );
        transaction.apply();
    }

    let post_terminal = vega_issuer_record(
        issuer_id,
        4,
        4,
        Some(revoked.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let mut transaction = block.transaction();
    let budget_before = transaction.privacy_budget_for_testing();
    let error = RotatePrivacyVegaIssuerV1::new(revoked.record_digest, post_terminal)
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("revoked Vega lineage is terminal");
    assert_parameter_contains(&error, "not active");
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
            .expect("terminal rejection preserves registry"),
        3
    );
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
}

#[test]
fn vega_governance_permanently_owns_keys_and_rejects_off_curve_rotations() {
    let state = state_with_exact_vega_activation();
    let header = test_header();
    let header_hash = header.hash();
    let mut block = state.block(header);
    let first_issuer = PrivacyIssuerIdV1::new([0xD4; 32]);
    let second_issuer = PrivacyIssuerIdV1::new([0xD5; 32]);
    let first = vega_issuer_record(
        first_issuer,
        1,
        2,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let second = vega_issuer_record(
        second_issuer,
        1,
        3,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        RegisterPrivacyVegaIssuerV1::new(first)
            .execute(&ALICE_ID, &mut transaction)
            .expect("register first unique Vega key owner");
        transaction.apply();
    }
    {
        let mut transaction = block.transaction();
        RegisterPrivacyVegaIssuerV1::new(second)
            .execute(&ALICE_ID, &mut transaction)
            .expect("register second unique Vega key owner");
        transaction.apply();
    }
    block
        .commit()
        .expect("commit both canonical Vega key owners");
    let mut block = state.block(successor_test_header(header_hash, "successor height"));
    {
        let transaction = block.transaction();
        assert_eq!(
            privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
                .expect("committed Vega key-owner registry"),
            2
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(first_issuer, &transaction.world.privacy_commitments,)
                .expect("committed first key owner"),
            first
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(second_issuer, &transaction.world.privacy_commitments,)
                .expect("committed second key owner"),
            second
        );
    }

    let alias_issuer = PrivacyIssuerIdV1::new([0xD6; 32]);
    let alias = PrivacyVegaIssuerRecordV1::new(
        alias_issuer,
        1,
        first.issuer_public_key,
        first.document_type,
        first.namespace,
        first.digest_algorithm,
        first.issuer_authentication_algorithm,
        first.device_authentication_algorithm,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("self-consistent cross-lineage key alias");
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyVegaIssuerV1::new(alias)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a Vega key cannot be registered under another issuer id");
        assert_parameter_contains(&error, "permanently owned");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let cross_lineage_rotation = PrivacyVegaIssuerRecordV1::new(
        first_issuer,
        2,
        second.issuer_public_key,
        first.document_type,
        first.namespace,
        first.digest_algorithm,
        first.issuer_authentication_algorithm,
        first.device_authentication_algorithm,
        Some(first.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("self-consistent cross-lineage key rotation");
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RotatePrivacyVegaIssuerV1::new(first.record_digest, cross_lineage_rotation)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a rotation cannot adopt another Vega lineage's key");
        assert_parameter_contains(&error, "permanently owned");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let mut off_curve_key = [u8::MAX; 33];
    off_curve_key[0] = 0x02;
    let off_curve_rotation = PrivacyVegaIssuerRecordV1::new(
        first_issuer,
        2,
        iroha_data_model::privacy::PrivacyP256PointV1::new(off_curve_key),
        first.document_type,
        first.namespace,
        first.digest_algorithm,
        first.issuer_authentication_algorithm,
        first.device_authentication_algorithm,
        Some(first.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("wire-shaped off-curve Vega successor");
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RotatePrivacyVegaIssuerV1::new(first.record_digest, off_curve_rotation)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("off-curve Vega rotation key must reject before storage");
        assert_parameter_contains(&error, "invalid P-256 key");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let transaction = block.transaction();
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
            .expect("failed key substitutions preserve the registry"),
        2
    );
    assert_eq!(
        load_privacy_vega_issuer_v1(first_issuer, &transaction.world.privacy_commitments,)
            .expect("first issuer remains at its origin"),
        first
    );
    assert_eq!(
        load_privacy_vega_issuer_v1(second_issuer, &transaction.world.privacy_commitments,)
            .expect("second issuer remains at its origin"),
        second
    );
}
