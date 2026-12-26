//! SDK custody and finality controls with genuine QCs over synthetic outputs.
//! These fixtures do not claim proof generation, World execution or live-network qualification.

use super::*;
use crate::workflow::file_test::FILE_TESTS;
use crate::{
    client::evidence_http_tests::{base_url, client_with_base_url},
    workflow::{FileWorkflowStorage, RoundInputV1},
};
use iroha_data_model::{
    block::{
        BlockSignatures,
        builder::BlockBuilder,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    nexus::{
        AxtPolicySnapshot, PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementMemberSignatureV1,
        PrivateSettlementMlDsa65QuorumV1, PrivateSettlementQuorumSignatureV1,
        private_settlement_proof_digest_v1,
    },
    sumeragi_finality::{VerifiedSumeragiBlock, test_fixtures::NativeFinalityFixture},
    transaction::{
        TransactionBuilder, TransactionResult,
        error::{TransactionLimitError, TransactionRejectionReason},
    },
};
use iroha_test_samples::private_settlement as fixtures;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

mod abort_receipt;
mod leg_overlap;

pub(super) fn prepared(
    client: &Client,
) -> (
    PrivateSettlementRequest,
    Vec<PrivateSettlementSidecarAvailabilityV1>,
) {
    prepared_with_expiry(client, 100)
}

fn prepared_with_expiry(
    client: &Client,
    expiry_height: u64,
) -> (
    PrivateSettlementRequest,
    Vec<PrivateSettlementSidecarAvailabilityV1>,
) {
    let (template, _) =
        fixtures::availability_material_fixture_v1(&client.network_id, &client.account);
    let mut manifest = template.manifest.clone();
    manifest.authority_context_height = 1;
    manifest.expiry_height = expiry_height;
    let mut materials = (0..2)
        .map(|index| {
            let ordinal = u8::try_from(index).expect("two-leg fixture index fits u8");
            let mut material = template.clone();
            let route = manifest.legs[index].route;
            let (authority, _) = fixtures::finalization_authority_v1(route, ordinal);
            let mut policy = template.audit_policy.body.clone();
            policy.dataspace_id = route.dataspace_id;
            policy.activation_height = 1;
            material.audit_policy = PrivateSettlementAuditPolicyV1::new(policy).unwrap();
            manifest.legs[index].audit_policy_digest = material.audit_policy.policy_digest;
            material.committee_authority = authority;
            material
        })
        .collect::<Vec<_>>();
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    for (index, material) in materials.iter_mut().enumerate() {
        let ordinal = u8::try_from(index).expect("two-leg fixture index fits u8");
        let leg = &manifest.legs[index];
        let mut delta = fixtures::finalization_delta_v1(&manifest, index);
        let aad = &mut material.audit_capsule.aad;
        aad.bundle_id = manifest.bundle_id;
        aad.leg_ordinal = ordinal;
        aad.route = leg.route;
        aad.authority_context_height = manifest.authority_context_height;
        aad.authority_digest = material.committee_authority.digest().unwrap();
        aad.audit_policy_digest = material.audit_policy.policy_digest;
        let statement = &mut material.statement;
        statement.bundle_id = manifest.bundle_id;
        statement.leg_ordinal = ordinal;
        statement.route = leg.route;
        statement.authority_context_height = manifest.authority_context_height;
        statement.expiry_height = expiry_height;
        statement.pool_id = leg.pool_id;
        statement.asset_binding_commitment = leg.asset_binding_commitment;
        statement.anchor_root = delta.anchor_root;
        statement.anchor_epoch = delta.anchor_epoch;
        statement.nullifiers = delta.nullifiers.clone();
        statement.output_commitments = delta.output_commitments.clone();
        statement.encrypted_outputs = delta.encrypted_outputs.clone();
        statement.audit_policy_digest = material.audit_policy.policy_digest;
        statement.audit_capsule_digest = material.audit_capsule.digest().unwrap();
        material.proof = format!("restricted-proof-canary-{index}").into_bytes();
        delta.statement_digest = statement.digest().unwrap();
        delta.proof_digest = private_settlement_proof_digest_v1(&material.proof);
        delta.capsule_digest = statement.audit_capsule_digest;
        material.delta = delta;
        material.availability_body.bundle_id = manifest.bundle_id;
        material.availability_body.leg_ordinal = ordinal;
        material.availability_body.route = leg.route;
        material.availability_body.authority_context_height = manifest.authority_context_height;
        material.availability_body.authority_digest =
            material.committee_authority.digest().unwrap();
        material.manifest = manifest.clone();
        manifest.legs[index].delta_digest = material.delta.digest().unwrap();
        manifest.legs[index].payload_digest = material.payload_digest().unwrap();
        material.availability_body.payload_digest = manifest.legs[index].payload_digest;
        material.availability_body.payload_bytes = material
            .sidecar_material_bytes_len()
            .unwrap()
            .try_into()
            .unwrap();
    }
    for material in &mut materials {
        material.manifest = manifest.clone();
        material.validate().unwrap();
    }
    let certificates = materials
        .iter()
        .map(|material| availability(material, &[0, 1, 2]))
        .collect();
    let endpoints = vec![super::super::tests::availability_endpoints_fixture_v1(); 2];
    (
        PrivateSettlementRequest::new(
            materials,
            endpoints,
            PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
        )
        .unwrap(),
        certificates,
    )
}
pub(super) fn availability(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    indices: &[usize],
) -> PrivateSettlementSidecarAvailabilityV1 {
    let (_, keys) = fixtures::finalization_authority_v1(
        material.statement.route,
        material.statement.leg_ordinal,
    );
    let preimage = material.availability_body.signature_preimage().unwrap();
    let shares = indices
        .iter()
        .map(|&index| PrivateSettlementAvailabilityShareV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            body: material.availability_body,
            signer: material.committee_authority.validators[index].clone(),
            signature: PrivateSettlementMemberSignatureV1::sign(&keys[index], &preimage).unwrap(),
        })
        .collect::<Vec<_>>();
    aggregate_availability_shares_v1(
        material.availability_body,
        &material.committee_authority,
        &shares,
    )
    .unwrap()
}
fn phase_certificates(
    request: &PrivateSettlementRequest,
    manifest: &AtomicPrivateSettlementV1,
    phase: PrivateSettlementPhaseV1,
    digest: Hash,
) -> Vec<PrivateSettlementPhaseCertificateV1> {
    request
        .0
        .materials
        .iter()
        .enumerate()
        .map(|(index, material)| {
            let ordinal = u8::try_from(index).expect("fixture leg ordinal fits u8");
            let (authority, keys) =
                fixtures::finalization_authority_v1(material.statement.route, ordinal);
            let body =
                expected_phase_body_v1(manifest, ordinal, &authority, phase, digest).unwrap();
            aggregate_phase_votes_v1(
                &body,
                ordinal,
                &authority,
                &super::super::tests::phase_votes_v1(&authority, &keys, &body, &[0, 1, 2]),
            )
            .unwrap()
        })
        .collect()
}
pub(super) fn complete_round(journal: &mut WorkflowJournalV1, index: usize, bytes: Vec<u8>) {
    let round_id = crate::workflow::round_identity(
        &journal.id(),
        u32::try_from(index).expect("fixture workflow step index fits u32"),
    );
    journal
        .apply_round(index, RoundInputV1::Intent { round_id })
        .unwrap();
    journal
        .apply_round(
            index,
            RoundInputV1::Completed {
                participants: Vec::new(),
                transcript: bytes,
                custody_handles: Vec::new(),
            },
        )
        .unwrap();
}
pub(super) fn checkpoint(
    request: &PrivateSettlementRequest,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
) -> WorkflowJournalV1 {
    let binding = WorkflowBindingV1 {
        network: request.manifest().network_id.to_string(),
        authority: "test-sponsor".into(),
    };
    checkpoint_with_binding(request, certificates, &binding)
}
fn checkpoint_with_binding(
    request: &PrivateSettlementRequest,
    certificates: &[PrivateSettlementSidecarAvailabilityV1],
    binding: &WorkflowBindingV1,
) -> WorkflowJournalV1 {
    let mut journal = WorkflowJournalV1::new(&request.plan(), binding, 1).unwrap();
    complete_round(
        &mut journal,
        AVAILABILITY,
        norito::encode_canonical(&certificates.to_vec()).unwrap(),
    );
    let manifest = request.manifest_with(certificates).unwrap();
    let prepare = phase_certificates(
        request,
        &manifest,
        PrivateSettlementPhaseV1::Prepare,
        private_settlement_reserved_prepared_digest_v1(),
    );
    complete_round(
        &mut journal,
        PREPARE,
        norito::encode_canonical(&prepare).unwrap(),
    );
    journal.sequence = 1;
    journal
}
pub(super) fn bundle(
    request: &PrivateSettlementRequest,
    journal: &WorkflowJournalV1,
) -> (
    PrivateSettlementPrepareBarrierV1,
    PrivateSettlementCommitBundleV1,
) {
    let barrier = request.barrier(journal).unwrap();
    let commits = phase_certificates(
        request,
        &barrier.manifest,
        PrivateSettlementPhaseV1::Commit,
        barrier.prepared_bundle_digest,
    );
    let bundle = build_private_settlement_commit_bundle_v1(&barrier, &commits).unwrap();
    (barrier, bundle)
}
fn certified(
    native: &mut NativeFinalityFixture,
    client: &Client,
    bundle: PrivateSettlementCommitBundleV1,
    rejected: bool,
) -> (
    VerifiedSumeragiBlock,
    iroha_data_model::query::CommittedTransaction,
) {
    certified_instructions(
        native,
        client,
        bundle.manifest.public_fee_intent.clone(),
        vec![FinalizeAtomicPrivateSettlementV1::new(bundle).into()],
        rejected,
    )
}

fn certified_instructions(
    native: &mut NativeFinalityFixture,
    client: &Client,
    fees: iroha_data_model::transaction::FeePaymentIntent,
    instructions: Vec<iroha_data_model::isi::InstructionBox>,
    rejected: bool,
) -> (
    VerifiedSumeragiBlock,
    iroha_data_model::query::CommittedTransaction,
) {
    let header = native.next_header();
    let mut builder = TransactionBuilder::new(client.network_id, client.account.clone(), fees)
        .with_instructions(instructions);
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let transaction = builder.sign(client.key_pair.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction);
    let mut block = builder.build(BlockSignatures::default());
    let result = TransactionResult::new(if rejected {
        Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "rejected synthetic settlement".into(),
            },
        ))
    } else {
        Ok(Vec::new())
    });
    block
        .set_execution_outputs(
            vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                input_index: 0,
                result,
                completions: Vec::new(),
            })],
            0,
            BTreeMap::default(),
            Vec::new(),
            AxtPolicySnapshot::default(),
            BTreeSet::default(),
            &ExecutionOutputLimits {
                max_outputs: 16,
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 32 * 1024 * 1024,
                max_executed_wire_bytes: 32 * 1024 * 1024,
            },
        )
        .unwrap();
    let mut verifier = native.verifier();
    let proof = native.certify(block);
    let authenticated = verifier.verify(&proof).unwrap();
    let evidence = observation::evidence(authenticated.block(), 0).unwrap();
    (authenticated, evidence)
}

#[test]
fn private_settlement_prepared_legs_reuse_only_immutable_material_bindings() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let direct = |legs: &[PrivateSettlementProvisionalLegMaterialV1]| {
        private_settlement_manifest_with_availability_v1(
            AvailabilityMaterials::Direct(legs),
            &certificates,
        )
    };
    let expected = direct(request.materials()).unwrap();
    let resumed = request.clone();
    for leg in resumed.materials() {
        assert_eq!(
            leg.availability_body.payload_digest,
            leg.payload_digest().unwrap()
        );
    }
    let mut corrupted = request.materials().to_vec();
    corrupted[0].proof[0] ^= 1;
    assert!(direct(&corrupted).is_err());
    assert!(
        PrivateSettlementRequest::new(
            corrupted,
            request.0.endpoints.clone(),
            request.0.max_carrier_bytes,
        )
        .is_err()
    );
    assert_eq!(resumed.manifest_with(&certificates).unwrap(), expected);
    let mut changed = certificates.clone();
    crate::client::private_settlement::tests::corrupt_quorum_signature_v1(
        &mut changed[0].quorum_signature,
    );
    assert!(resumed.manifest_with(&changed).is_err());
    assert!(resumed.manifest_with(&certificates[1..]).is_err());
    changed = certificates.clone();
    changed.reverse();
    assert!(resumed.manifest_with(&changed).is_err());
    assert_eq!(resumed.manifest_with(&certificates).unwrap(), expected);
}

#[test]
fn private_settlement_certificate_checkpoint_is_exact_durable_and_contains_no_restricted_artifact()
{
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    request.plan().validate().unwrap();
    let journal = checkpoint(&request, &certificates);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private-workflow");
    let storage = FileWorkflowStorage::open_or_create(&root).unwrap();
    let record = journal.encode_record().unwrap();
    storage
        .compare_and_store(&journal.id(), None, &record)
        .unwrap();
    drop(storage);
    let storage = FileWorkflowStorage::open_or_create(&root).unwrap();
    let restored =
        WorkflowJournalV1::decode_record(&storage.load(&journal.id()).unwrap().unwrap()).unwrap();
    assert_eq!(
        request.barrier(&restored).unwrap(),
        request.barrier(&journal).unwrap()
    );
    let bytes = record;
    for material in &request.0.materials {
        assert!(
            !bytes
                .windows(material.proof.len())
                .any(|window| window == material.proof)
        );
        assert!(
            !bytes
                .windows(material.audit_capsule.ciphertext.len())
                .any(|window| window == material.audit_capsule.ciphertext)
        );
    }
    let mut changed = certificates.clone();
    changed[0] = availability(&request.0.materials[0], &[0, 1, 3]);
    assert_ne!(
        request.manifest_with(&changed).unwrap(),
        request.manifest_with(&certificates).unwrap(),
        "availability signatures are part of the exact durable manifest"
    );
    assert_eq!(
        transcript::<Vec<PrivateSettlementSidecarAvailabilityV1>>(&restored, AVAILABILITY).unwrap(),
        certificates
    );
}

#[test]
fn private_settlement_fixed_certificate_maximum_and_plan_fit_original_journal_caps() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let journal = checkpoint(&request, &certificates);
    let barrier = request.barrier(&journal).unwrap();
    let mut availability = certificates[0].clone();
    let mut prepare = barrier.prepare_certificates[0].clone();
    let sizes = |availability: &PrivateSettlementSidecarAvailabilityV1,
                 prepare: &PrivateSettlementPhaseCertificateV1,
                 legs: usize| {
        [
            norito::encode_canonical(&vec![availability.clone(); legs])
                .unwrap()
                .len(),
            norito::encode_canonical(&vec![prepare.clone(); legs])
                .unwrap()
                .len(),
        ]
    };
    for bytes in sizes(&availability, &prepare, 255) {
        assert!(bytes < CERTIFICATE_TRANSCRIPT_BYTES as usize);
    }
    let ml_dsa = PrivateSettlementQuorumSignatureV1::MlDsa65(PrivateSettlementMlDsa65QuorumV1 {
        signatures: core::array::from_fn(|_| {
            [0x5A; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1].into()
        }),
    });
    availability.quorum_signature = ml_dsa.clone();
    prepare.quorum_signature = ml_dsa;
    let fits = |legs| {
        sizes(&availability, &prepare, legs)
            .iter()
            .all(|bytes| *bytes <= CERTIFICATE_TRANSCRIPT_BYTES as usize)
    };
    // Both rounds stop at the same leg count, so the first (availability) round refuses a
    // bundle whose later certificates could not be retained.
    assert!(fits(102));
    for bytes in sizes(&availability, &prepare, 103) {
        assert!(bytes > CERTIFICATE_TRANSCRIPT_BYTES as usize);
    }
    assert_eq!(sizes(&availability, &prepare, 255), [2_597_988, 2_614_818]);
    assert!(
        request.plan().journal_bytes_bound()
            <= crate::workflow::contract::MAX_WORKFLOW_JOURNAL_BYTES_V1
    );
    let mut changed = request.0.materials.clone();
    changed[0].proof[0] ^= 1;
    assert!(
        PrivateSettlementRequest::new(
            changed,
            request.0.endpoints.clone(),
            request.0.max_carrier_bytes
        )
        .is_err()
    );
    assert!(PrivateSettlementRequest::new(Vec::new(), Vec::new(), 1).is_err());
    // Without a plan the account constructor is the ordinary one. A plan is refused for legs that
    // were not proved against it: these pools are not the plan's cohort, and no delta carries its
    // digest.
    assert!(
        PrivateSettlementRequest::with_account_batch(
            request.0.materials.clone(),
            request.0.endpoints.clone(),
            request.0.max_carrier_bytes,
            None,
        )
        .is_ok()
    );
    let network_id = request.0.materials[0].manifest.network_id;
    let domain = iroha_model_base::domain::DomainId::try_new("bank", "universal").unwrap();
    let rows = |owner: u8, base: u8| {
        (0..2_u8)
            .map(
                |index| iroha_data_model::nexus::account_bridge::PrivateSettlementAccountRowV1 {
                    ticket: [base + index; 32],
                    bucket: iroha_data_model::asset::AssetId::new(
                        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                            domain.clone(),
                            format!("asset{index}").parse().unwrap(),
                        ),
                        iroha_data_model::account::AccountId::new(
                            iroha_crypto::KeyPair::from_seed(
                                vec![owner; 32],
                                iroha_crypto::Algorithm::Ed25519,
                            )
                            .public_key()
                            .clone(),
                        ),
                    ),
                    atomic_scale: 0,
                    quantity: iroha_primitives::numeric::Quantity::from(7_u32),
                },
            )
            .collect::<Vec<_>>()
    };
    let batch = iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1 {
        network_id,
        debits: rows(1, 0x10),
        credits: rows(2, 0x20),
    };
    assert!(batch.authorization(2).is_ok(), "a balanced two-leg plan");
    assert!(
        PrivateSettlementRequest::with_account_batch(
            request.0.materials.clone(),
            request.0.endpoints.clone(),
            request.0.max_carrier_bytes,
            Some(batch),
        )
        .is_err()
    );
}

#[test]
fn private_settlement_register_limit_bounds_register_but_not_cleanup() {
    let client = client_with_base_url(base_url());
    let (request, _) = prepared(&client);
    let allowance = request.0.max_carrier_bytes;
    let with = |allowance, register| {
        PrivateSettlementRequest::with_register_limit(
            request.0.materials.clone(),
            request.0.endpoints.clone(),
            allowance,
            register,
        )
    };
    // A small governed Register limit leaves Finalize and Abort at the cleanup frame.
    let limited = with(allowance, 1024).unwrap();
    assert_eq!(limited.carrier_limit(REGISTER), 1024);
    for phase in [FINALIZE, ABORT] {
        assert_eq!(
            limited.carrier_limit(phase),
            allowance.min(PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1)
        );
    }
    // Neither limit changes the request identity.
    assert_eq!(limited.0.digest, request.0.digest);
    // Both stay within a smaller local allowance.
    let small = with(4096, allowance).unwrap();
    for phase in [REGISTER, FINALIZE, ABORT] {
        assert_eq!(small.carrier_limit(phase), 4096);
    }
    // One limit for every carrier through `new`.
    let single = PrivateSettlementRequest::new(
        request.0.materials.clone(),
        request.0.endpoints.clone(),
        4096,
    )
    .unwrap();
    for phase in [REGISTER, FINALIZE, ABORT] {
        assert_eq!(single.carrier_limit(phase), 4096);
    }
    assert!(with(allowance, 0).is_err());
    assert!(with(0, 1024).is_err());
}

#[test]
fn private_settlement_verified_receipt_requires_successful_exact_final_tip_execution() {
    for rejected in [false, true] {
        let mut native = NativeFinalityFixture::start("private-settlement-sdk-receipt");
        let mut client = client_with_base_url(base_url());
        client.network_id = native.network_id();
        let (request, certificates) = prepared(&client);
        let (barrier, bundle) = bundle(&request, &checkpoint(&request, &certificates));
        let (block, evidence) = certified(&mut native, &client, bundle, rejected);
        let result =
            VerifiedPrivateSettlementReceipt::verify_recovered(&block, &barrier, evidence.clone());
        if rejected {
            assert!(matches!(
                result,
                Err(PrivateSettlementReceiptError::Rejected)
            ));
            continue;
        }
        let verified = result.unwrap();
        assert_eq!(verified.receipt().finalized_height, block.height());
        assert_eq!(verified.receipt().manifest, barrier.manifest);
        assert!(verified.nexus_fee_receipt().is_none());
        let wrong = HashOf::from_untyped_unchecked(Hash::new(b"different signed carrier"));
        assert!(
            VerifiedPrivateSettlementReceipt::verify(&block, &barrier, wrong, evidence.clone())
                .is_err()
        );
        let mut changed = barrier.clone();
        changed.deltas[0].nullifiers[0] =
            iroha_data_model::privacy::PrivacyNullifierV1::new([99; 32]);
        assert!(
            VerifiedPrivateSettlementReceipt::verify_recovered(&block, &changed, evidence.clone())
                .is_err()
        );
        let mut changed = barrier.clone();
        changed.manifest.network_id =
            iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                Hash::new(b"different independently selected private genesis"),
            ));
        assert_ne!(changed.manifest.network_id, barrier.manifest.network_id);
        assert!(
            VerifiedPrivateSettlementReceipt::verify_recovered(&block, &changed, evidence.clone())
                .is_err()
        );
        let mut changed = evidence.clone();
        changed.output_hash = HashOf::from_untyped_unchecked(Hash::new(b"changed execution"));
        assert!(
            VerifiedPrivateSettlementReceipt::verify_recovered(&block, &barrier, changed).is_err()
        );
    }
}

#[tokio::test]
async fn private_settlement_receipt_locator_recovers_only_successful_matching_finalization() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    use crate::{client::evidence_http_tests::with_mock_http, http::Response};

    for rejected in [false, true] {
        let mut native = NativeFinalityFixture::start("private-settlement-receipt-locator");
        let verifier = native.verifier();
        let mut client = client_with_base_url(base_url());
        client.network_id = native.network_id();
        let (request, certificates) = prepared(&client);
        let journal = checkpoint(&request, &certificates);
        let (barrier, bundle) = bundle(&request, &journal);
        let (block, _) = certified(&mut native, &client, bundle.clone(), rejected);
        // The public locator claims success in both cases. Only authenticated execution
        // of the exact matching finalization may establish a successful receipt.
        let receipt = PrivateSettlementBundleReceiptResponseV1::Finalized(
            bundle.into_receipt(block.height()),
        );
        let proofs = BTreeMap::from([
            (1, native.genesis_proof().clone()),
            (block.height(), native.latest().clone()),
        ]);
        let transport = with_mock_http(
            move |http| {
                let path = http.url.path();
                let (content_type, body) = if path.ends_with("/receipt") {
                    ("application/json", norito::json::to_vec(&receipt)?)
                } else {
                    let height = path.rsplit('/').next().unwrap().parse::<u64>()?;
                    (
                        "application/x-norito",
                        norito::encode_canonical(&proofs[&height])?,
                    )
                };
                Ok(Response::builder()
                    .status(200)
                    .header("content-type", content_type)
                    .body(body)?)
            },
            |transport| transport,
        );
        let client = client.with_test_http_transport(transport);
        crate::client::evidence_http_tests::mark_data_model_compatible(&client);
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(
            FileWorkflowStorage::open_or_create(directory.path().join("journal")).unwrap(),
        );
        let finality = Arc::new(
            FilePrivateSettlementFinality::open(
                directory.path().join("finality"),
                &[51; 32],
                2 * 1024 * 1024,
            )
            .unwrap(),
        )
        .bind(
            journal.identity.workflow_id().unwrap(),
            request.0.digest,
            &verifier,
        )
        .unwrap();
        let ledger = SettlementLedger::new(
            client.account_client().unwrap(),
            request,
            Arc::new(Mutex::new(Some(PublicContext::prepared(
                barrier.clone(),
                FINALIZE,
            )))),
            verifier,
            Arc::new(tokio::sync::Semaphore::new(1)),
            storage,
            finality,
        );
        ledger.begin_call(2).unwrap();
        let recovered = ledger.recover_business(&journal, None).await;
        if rejected {
            assert!(matches!(recovered, Err(PrivateSettlementError::Binding)));
        } else {
            let recovered = recovered.unwrap().unwrap();
            assert_eq!(
                recovered.settled_receipt().unwrap().receipt().manifest,
                barrier.manifest
            );
            assert_eq!(
                recovered
                    .settled_receipt()
                    .unwrap()
                    .receipt()
                    .finalized_height,
                block.height()
            );
        }
    }
}

struct CountingSigner {
    context: AccountWorkflowContext,
    calls: AtomicUsize,
}
impl WorkflowAccount for CountingSigner {
    fn binding(&self) -> WorkflowBindingV1 {
        self.context.binding()
    }
    fn identify(&self, bytes: &[u8]) -> std::result::Result<TransactionIdentityV1, StepFailure> {
        self.context.identify(bytes)
    }
    fn sign<'a>(
        &'a self,
        bytes: &'a [u8],
    ) -> WorkflowFuture<'a, std::result::Result<SignedStepTransaction, StepFailure>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.context.sign(bytes)
    }
}
/// The workflow's guarded signer over fresh finality custody.
///
/// Its only authenticated height is the native fixture's genesis, so the Register window
/// stays open for the fixture expiry. The returned directory must outlive the signer.
fn guarded_signer(
    native: &NativeFinalityFixture,
    client: &Client,
    signer: Arc<dyn WorkflowAccount>,
    request: PrivateSettlementRequest,
    context: PublicContext,
) -> (SettlementAccount, tempfile::TempDir) {
    let state = Arc::new(Mutex::new(Some(context)));
    let verifier = native.verifier();
    let directory = tempfile::tempdir().unwrap();
    let finality = Arc::new(
        FilePrivateSettlementFinality::open(
            directory.path().join("finality"),
            &[53; 32],
            2 * 1024 * 1024,
        )
        .unwrap(),
    )
    .bind(
        WorkflowId::from_bytes([54; 32]),
        request.0.digest,
        &verifier,
    )
    .unwrap();
    let ledger = Arc::new(SettlementLedger::new(
        client.account_client().unwrap(),
        request.clone(),
        state.clone(),
        verifier,
        Arc::new(tokio::sync::Semaphore::new(1)),
        Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("journal")).unwrap()),
        finality,
    ));
    let guarded = SettlementAccount {
        account: signer,
        request,
        state,
        ledger,
    };
    (guarded, directory)
}
#[tokio::test]
async fn private_settlement_restored_unsigned_substitution_never_reaches_signer() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let native = NativeFinalityFixture::start("private-settlement-restored-unsigned");
    let mut client = client_with_base_url(base_url());
    client.network_id = native.network_id();
    let account = client.account_client().unwrap();
    let (request, certificates) = prepared(&client);
    let journal = checkpoint(&request, &certificates);
    let barrier = request.barrier(&journal).unwrap();
    let payload = account
        .prepare_transaction(AccountTransactionDraft::new(
            [InstructionBox::from(
                RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
            )],
            barrier.manifest.public_fee_intent.clone(),
            Metadata::default(),
        ))
        .unwrap();
    let signer = Arc::new(CountingSigner {
        context: AccountWorkflowContext::new(account).unwrap(),
        calls: AtomicUsize::new(0),
    });
    let (guarded, _custody) = guarded_signer(
        &native,
        &client,
        signer.clone(),
        request,
        PublicContext::prepared(barrier, REGISTER),
    );
    for changed in [
        {
            let mut p = payload.clone();
            p.metadata.insert(
                "unapproved".parse().unwrap(),
                iroha_primitives::json::Json::new(true),
            );
            p
        },
        {
            let mut p = payload.clone();
            p.fee_payment = iroha_data_model::transaction::FeePaymentIntent::authority(
                Vec::new(),
                std::num::NonZeroU64::new(1),
            );
            p
        },
    ] {
        let error = guarded
            .sign(&norito::encode_canonical(&changed).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code, WorkflowErrorCode::BindingMismatch);
    }
    assert_eq!(signer.calls.load(Ordering::SeqCst), 0);
    guarded
        .sign(&norito::encode_canonical(&payload).unwrap())
        .await
        .unwrap();
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
}

#[path = "online_tests.rs"]
mod online_tests;

#[test]
fn private_settlement_promotion_refuses_substituted_upload_identity_before_prepare() {
    use crate::client::evidence_http_tests::{SnapshotStore, respond_with, with_mock_http};
    use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let journal = checkpoint(&request, &certificates);
    for field in 0..3 {
        let mut response = PrivateSettlementLegUploadResponseV1 {
            bundle_id: request.manifest().bundle_id,
            payload_digest: request.0.materials[0].payload_digest().unwrap(),
            leg_ordinal: 0,
            disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
            lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
        };
        match field {
            0 => response.bundle_id = Hash::new(b"substituted bundle"),
            1 => response.payload_digest = Hash::new(b"substituted payload"),
            _ => response.leg_ordinal = 1,
        }
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let response = Response::builder()
            .status(200)
            .header("Content-Type", APPLICATION_JSON)
            .body(norito::json::to_vec(&response).unwrap())
            .unwrap();
        let result = with_mock_http(respond_with(&snapshots, response), |transport| {
            phases::run(
                &client.clone().with_test_http_transport(transport),
                &request,
                PREPARE,
                &journal,
                false,
            )
        });
        assert!(
            result.is_err(),
            "a substituted promotion cannot authorize Prepare"
        );
        let requests = snapshots.lock().unwrap();
        let n = request.0.materials[0].committee_authority.validators.len();
        // Both legs share one bounded promotion window, so the later leg's committee is
        // also attempted while the first leg is refused; each leg is still attempted once.
        let legs = request.0.materials.len();
        assert_eq!(
            requests
                .iter()
                .filter(|r| r.url.path().ends_with("/legs"))
                .count(),
            n * legs,
            "every leg of the window is uploaded to each endpoint exactly once"
        );
        assert_eq!(
            requests
                .iter()
                .filter(|r| r.url.path().ends_with("/availability-shares"))
                .count(),
            n * legs,
            "at most one exact rehydration request is allowed for each failed endpoint"
        );
        assert!(
            requests.iter().all(|r| r.url.path().ends_with("/legs")
                || r.url.path().ends_with("/availability-shares")),
            "all invalid upload acknowledgements must leave Prepare unrequested"
        );
    }
}

#[test]
fn admission_refusals_do_not_rehydrate_ineligible_replicas_or_hide_a_quorum() {
    use crate::client::evidence_http_tests::with_mock_http;
    use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let legs = request.materials().len();
    // Exercise a refusal alongside quorum, below quorum, and first seen in rehydration.
    for (refusals, during_rehydration) in [(1, false), (2, false), (2, true)] {
        let endpoints = request.0.endpoints[0].clone();
        let counts = Arc::new(Mutex::new((0, 0)));
        let observed = counts.clone();
        let result = with_mock_http(
            move |http| {
                let index = endpoints
                    .iter()
                    .position(|endpoint| endpoint.host_str() == http.url.host_str())
                    .unwrap();
                let rehydrating = http.url.path().ends_with("/availability-shares");
                if rehydrating {
                    observed.lock().unwrap().1 += 1;
                    assert!(during_rehydration && index < refusals);
                } else {
                    assert!(http.url.path().ends_with("/legs"));
                    observed.lock().unwrap().0 += 1;
                }
                let (status, body) = if index >= refusals {
                    let upload: PrivateSettlementLegUploadRequestV1 =
                        norito::json::from_slice(&http.body)?;
                    (
                        200,
                        norito::json::to_vec(&PrivateSettlementLegUploadResponseV1 {
                            bundle_id: upload.manifest.bundle_id,
                            payload_digest: upload.payload.availability.body.payload_digest,
                            leg_ordinal: upload.payload.statement.leg_ordinal,
                            disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
                            lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
                        })?,
                    )
                } else if during_rehydration && !rehydrating {
                    (503, Vec::new())
                } else {
                    let (status, code) = if index + 1 == refusals {
                        (403, "private_settlement_upload_not_admissible")
                    } else {
                        (503, "private_settlement_overloaded")
                    };
                    (
                        status,
                        norito::json::to_vec(&ErrorEnvelope::new(code, "refused"))?,
                    )
                };
                Ok(Response::builder()
                    .status(status)
                    .header("Content-Type", APPLICATION_JSON)
                    .body(body)?)
            },
            |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .promote_private_settlement_legs_v1(
                        request.materials(),
                        &certificates,
                        &request.0.endpoints,
                    )
            },
        );
        if refusals == 1 {
            assert_eq!(result.unwrap().len(), 3 * legs);
        } else {
            assert_eq!(
                result.unwrap_err().downcast_ref(),
                Some(&PrivateSettlementAdmissionError::UploadNotAdmissible)
            );
        }
        assert_eq!(
            *counts.lock().unwrap(),
            (
                4 * legs,
                if during_rehydration {
                    refusals * legs
                } else {
                    0
                }
            )
        );
    }
}

fn promotion_with_returning_replica(returning: bool, substituted_signer: bool) {
    use crate::client::evidence_http_tests::{SnapshotStore, with_mock_http};
    use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let recorded = snapshots.clone();
    let expected = certificates.clone();
    let endpoints = request.0.endpoints.clone();
    let materials = request.0.materials.clone();
    let promotion_started = Mutex::new(std::collections::BTreeSet::new());
    let provisional = Mutex::new(std::collections::BTreeSet::new());
    let result = with_mock_http(
        move |request| {
            let mut promotion_started = promotion_started.lock().unwrap();
            let mut provisional = provisional.lock().unwrap();
            let host = request.url.host_str().unwrap();
            let index = endpoints[0]
                .iter()
                .position(|endpoint| endpoint.host_str() == Some(host))
                .unwrap();
            let (status, body) = if request.url.path().ends_with("/availability-shares") {
                let upload: PrivateSettlementAvailabilityShareRequestV1 =
                    norito::json::from_slice(&request.body)?;
                assert!(
                    request.body == norito::json::to_vec(&upload)?,
                    "every endpoint and rehydration uses the canonical provisional request bytes"
                );
                let material = upload.material;
                let ordinal = material.statement.leg_ordinal;
                assert_eq!(
                    material,
                    materials[usize::from(ordinal)],
                    "rehydration must retain exact original prepared artifacts"
                );
                let promoting = promotion_started.contains(&ordinal);
                if (returning && index == 3 && !promoting) || (index == 0 && promoting) {
                    recorded.lock().unwrap().push(request);
                    return Ok(Response::builder()
                        .status(503)
                        .header("Content-Type", APPLICATION_JSON)
                        .body(Vec::new())?);
                }
                provisional.insert((ordinal, index));
                let (_, keys) = fixtures::finalization_authority_v1(
                    material.statement.route,
                    material.statement.leg_ordinal,
                );
                let signer_index = if promoting && index == 3 && substituted_signer {
                    2
                } else {
                    index
                };
                let share = PrivateSettlementAvailabilityShareV1 {
                    version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                    body: material.availability_body,
                    signer: material.committee_authority.validators[signer_index].clone(),
                    signature: PrivateSettlementMemberSignatureV1::sign(
                        &keys[signer_index],
                        &material.availability_body.signature_preimage()?,
                    )
                    .map_err(|_| eyre!("fixture availability signature"))?,
                };
                (
                    200,
                    norito::json::to_vec(&PrivateSettlementAvailabilityShareResponseV1 {
                        bundle_id: share.body.bundle_id,
                        payload_digest: share.body.payload_digest,
                        leg_ordinal: share.body.leg_ordinal,
                        disposition: PrivateSettlementLegUploadDispositionV1::Stored,
                        share,
                    })?,
                )
            } else {
                assert!(request.url.path().ends_with("/legs"));
                let upload: PrivateSettlementLegUploadRequestV1 =
                    norito::json::from_slice(&request.body)?;
                let ordinal = upload.payload.statement.leg_ordinal;
                promotion_started.insert(ordinal);
                assert_eq!(
                    upload.payload.availability,
                    expected[usize::from(ordinal)],
                    "promotion must retain the original exact availability certificate"
                );
                if index == 0 || !provisional.contains(&(ordinal, index)) {
                    if index == 0 {
                        assert_ne!(upload.payload.availability.signers_bitmap & 1, 0);
                    }
                    (
                        503,
                        br#"{"code":"private_settlement_service_unavailable","message":"offline"}"#
                            .to_vec(),
                    )
                } else {
                    (
                        200,
                        norito::json::to_vec(&PrivateSettlementLegUploadResponseV1 {
                            bundle_id: upload.manifest.bundle_id,
                            payload_digest: upload.payload.availability.body.payload_digest,
                            leg_ordinal: ordinal,
                            disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
                            lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
                        })?,
                    )
                }
            };
            recorded.lock().unwrap().push(request);
            Ok(Response::builder()
                .status(status)
                .header("Content-Type", APPLICATION_JSON)
                .body(body)?)
        },
        |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .certify_and_upload_private_settlement_legs_v1(
                    &request.0.materials,
                    &request.0.endpoints,
                )
        },
    );
    if substituted_signer {
        assert!(returning);
        assert!(
            result.is_err(),
            "a different member's valid rehydration signature cannot authorize upload retry"
        );
        let captured = snapshots.lock().unwrap();
        let n = request.0.materials[0].committee_authority.validators.len();
        // Both legs share one bounded promotion window: each is uploaded once to every
        // endpoint and rehydrates its own two failed endpoints once before refusal.
        let legs = request.0.materials.len();
        assert_eq!(
            captured
                .iter()
                .filter(|r| r.url.path().ends_with("/legs"))
                .count(),
            legs * n,
            "a substituted responder must not trigger another upload for any leg"
        );
        assert_eq!(
            captured
                .iter()
                .filter(|r| r.url.path().ends_with("/availability-shares"))
                .count(),
            legs * (n + 2),
            "each leg's two failed endpoints are rehydrated at most once before refusal"
        );
        return;
    }
    let promoted = result.expect(if returning {
        "a returned healthy replica must recover original provisional custody without changing the availability certificate"
    } else {
        "one original availability signer going offline must not strand an alternate healthy promoted quorum"
    });
    let n = request.0.materials[0].committee_authority.validators.len();
    let q = n - (n - 1) / 3;
    assert_eq!(promoted.len(), request.0.materials.len() * q);
    let captured = snapshots.lock().unwrap();
    assert_eq!(
        captured
            .iter()
            .filter(|r| r.url.path().ends_with("/availability-shares"))
            .count(),
        request.0.materials.len() * (n + if returning { 2 } else { 0 }),
        "only failed replicas may receive the original provisional bytes after a promotion shortfall"
    );
    assert_eq!(
        captured
            .iter()
            .filter(|r| r.url.path().ends_with("/legs"))
            .count(),
        request.0.materials.len() * (n + usize::from(returning)),
        "all authorized replicas must be attempted and only a successfully rehydrated replica is retried"
    );
}

#[test]
fn private_settlement_promotion_survives_original_availability_signer_offline_without_reselection()
{
    promotion_with_returning_replica(false, false);
}

#[test]
fn private_settlement_returned_replica_rehydrates_exact_original_material_without_certificate_reselection()
 {
    promotion_with_returning_replica(true, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_cancelled_phase_retains_shared_dispatch_capacity() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    use crate::client::evidence_http_tests::with_mock_http;
    let native = NativeFinalityFixture::start("private-settlement-cancelled-phase");
    let mut client = client_with_base_url(base_url());
    client.network_id = native.network_id();
    let (request, certificates) = prepared(&client);
    let journal = checkpoint(&request, &certificates);
    let barrier = request.barrier(&journal).unwrap();
    let (started, entered) = tokio::sync::oneshot::channel();
    let started = Mutex::new(Some(started));
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let transport = with_mock_http(
        move |_| {
            let signal = started.lock().unwrap().take();
            if let Some(started) = signal {
                started.send(()).unwrap();
                wait.lock().unwrap().recv().unwrap();
            }
            Err(eyre!("original phase I/O stopped after test release"))
        },
        |transport| transport,
    );
    let client = client.with_test_http_transport(transport);
    let account = client.account_client().unwrap();
    let transaction = account
        .prepare_transaction(AccountTransactionDraft::new(
            [InstructionBox::from(
                RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
            )],
            barrier.manifest.public_fee_intent.clone(),
            Metadata::default(),
        ))
        .and_then(|payload| account.sign_transaction(payload))
        .unwrap();
    let bytes = transaction.encode_wire_v1().unwrap();
    let worker = Arc::new(tokio::sync::Semaphore::new(1));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("phase-custody");
    let storage = Arc::new(FileWorkflowStorage::open_or_create(&path).unwrap());
    let phases = OnlinePhases::new(
        client.clone(),
        request.clone(),
        worker.clone(),
        storage.clone(),
        PrivateSettlementLegEvidence::default(),
    );
    let mut endpoints = request.0.endpoints.clone();
    for committee in &mut endpoints {
        committee.reverse();
    }
    let reopened = OnlinePhases::new(
        client,
        PrivateSettlementRequest::new(
            request.materials().to_vec(),
            endpoints,
            request.0.max_carrier_bytes,
        )
        .unwrap(),
        Arc::new(tokio::sync::Semaphore::new(1)),
        Arc::new(FileWorkflowStorage::open_or_create(&path).unwrap()),
        PrivateSettlementLegEvidence::default(),
    );
    let verifier = native.verifier();
    let finality = Arc::new(
        FilePrivateSettlementFinality::open(
            directory.path().join("finality"),
            &[52; 32],
            2 * 1024 * 1024,
        )
        .unwrap(),
    )
    .bind(
        journal.identity.workflow_id().unwrap(),
        request.0.digest,
        &verifier,
    )
    .unwrap();
    let ledger = SettlementLedger::new(
        account,
        request,
        Arc::new(Mutex::new(Some(PublicContext::prepared(barrier, REGISTER)))),
        verifier,
        worker.clone(),
        storage,
        finality,
    );
    let original_journal = journal.clone();
    let active = tokio::spawn(async move {
        phases
            .run(COMMIT, original_journal, PhasePass::Active)
            .await
            .result
    });
    entered.await.unwrap();
    active.abort();
    assert!(active.await.unwrap_err().is_cancelled());
    let reopened_error = reopened
        .run(COMMIT, journal, PhasePass::Active)
        .await
        .result;
    assert!(
        matches!(
            ledger.dispatch(&bytes, &identity(&transaction)).await,
            DispatchOutcome::NotAdmitted {
                code: WorkflowErrorCode::LocalResourceUnavailable,
                ..
            }
        ),
        "a cancelled certificate phase must keep its original capacity away from dispatch"
    );
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if worker.clone().try_acquire_owned().is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("phase exit returns its original shared capacity");
    assert!(
        matches!(
            reopened_error,
            Err(PrivateSettlementError::Custody(
                crate::workflow::WorkflowStorageError {
                    kind: crate::workflow::WorkflowStorageErrorKind::Busy,
                    ..
                }
            ))
        ),
        "a reconstructed operation with new endpoints and a new semaphore must retain original phase exclusion"
    );
}

#[test]
fn private_settlement_rehydration_rejects_valid_share_from_a_different_endpoint_member() {
    promotion_with_returning_replica(true, true);
}

#[test]
fn private_settlement_promotion_counts_only_three_exact_acknowledgements_after_one_substitution() {
    use crate::client::evidence_http_tests::{SnapshotStore, with_mock_http};
    use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let recorded = snapshots.clone();
    let endpoints = request.0.endpoints.clone();
    let expected = certificates.clone();
    // Each leg's four promotion requests must be in flight together.
    let overlap = Arc::new(crate::client::private_settlement::tests::CommitteeOverlap::default());
    let entered = Arc::clone(&overlap);
    let result = with_mock_http(move |http| {
        assert!(http.url.path().ends_with("/legs"), "a sufficient initial promotion set needs no rehydration or new certificate");
        entered.enter("promotion")?;
        let upload: PrivateSettlementLegUploadRequestV1 = norito::json::from_slice(&http.body)?;
        let ordinal = upload.payload.statement.leg_ordinal;
        let index = endpoints[usize::from(ordinal)].iter()
            .position(|endpoint| endpoint.host_str() == http.url.host_str()).unwrap();
        assert_eq!(upload.payload.availability, expected[usize::from(ordinal)]);
        let response = PrivateSettlementLegUploadResponseV1 {
            bundle_id: if index == 0 { Hash::new(b"substituted promotion bundle") } else { upload.manifest.bundle_id },
            payload_digest: upload.payload.availability.body.payload_digest,
            leg_ordinal: ordinal,
            disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
            lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
        };
        recorded.lock().unwrap().push(http);
        Ok(Response::builder().status(200).header("Content-Type", APPLICATION_JSON)
            .body(norito::json::to_vec(&response)?)?)
    }, |transport| {
        client.clone().with_test_http_transport(transport).promote_private_settlement_legs_v1(
            &request.0.materials, &certificates, &request.0.endpoints)
    }).expect("three exact acknowledgements suffice for Prepare preflight; only its later QC grants phase authority");
    let n = request.0.materials[0].committee_authority.validators.len();
    let q = n - (n - 1) / 3;
    assert_eq!(result.len(), q * request.0.materials.len());
    assert!(
        result
            .iter()
            .all(|ack| ack.bundle_id == request.manifest().bundle_id)
    );
    assert_eq!(
        snapshots.lock().unwrap().len(),
        n * request.0.materials.len()
    );
}

#[test]
fn private_settlement_advanced_material_accessor_borrows_exact_public_encrypted_owner() {
    let client = client_with_base_url(base_url());
    let (request, _) = prepared(&client);
    let original = request.0.materials.as_slice();
    let exposed = request.materials();
    assert_eq!(exposed.len(), original.len());
    assert!(
        std::ptr::eq(exposed.as_ptr(), original.as_ptr()),
        "advanced inspection must borrow the original encrypted/public material allocation"
    );
    assert_eq!(exposed, original);
    for material in exposed {
        material.validate().unwrap();
    }
    // The closed material type has no wallet witness, spending secret or plaintext audit
    // field. This accessor does not alter that schema or grant proof/finality authority.
}

#[test]
fn private_settlement_network_indices_preserve_binding_error_classification() {
    assert_eq!(observation::network_index(0).unwrap(), 0);
    let maximum = usize::try_from(u32::MAX).expect("supported pointer width represents u32");
    assert_eq!(observation::network_index(maximum).unwrap(), u32::MAX);
    if let Some(overflow) = maximum.checked_add(1) {
        assert!(matches!(
            observation::network_index(overflow),
            Err(PrivateSettlementError::Binding)
        ));
        assert!(matches!(
            observation::network_index(usize::MAX),
            Err(PrivateSettlementError::Binding)
        ));
    }
}

#[test]
fn private_settlement_step_failure_keeps_binding_and_local_resource_codes() {
    for (error, code) in [
        (
            PrivateSettlementError::Binding,
            WorkflowErrorCode::BindingMismatch,
        ),
        (
            PrivateSettlementError::Worker(NativeWorkerError::Panicked),
            WorkflowErrorCode::LocalResourceUnavailable,
        ),
        (
            PrivateSettlementError::ReadBudget,
            WorkflowErrorCode::LocalResourceUnavailable,
        ),
    ] {
        let converted = failure(&error);
        assert_eq!(converted.code, code);
        assert_eq!(converted.detail, error.to_string());
    }
}

#[test]
fn prepared_material_data_export_counts_exact_frame_before_allocation() {
    let client = client_with_base_url(base_url());
    let (request, _) = prepared(&client);
    let expected = norito::encode_canonical(&request.0.materials).unwrap();
    assert!(matches!(
        request.encode_materials(expected.len() - 1),
        Err(PrivateSettlementError::Capacity)
    ));
    assert_eq!(request.encode_materials(expected.len()).unwrap(), expected);
    let decoded: Vec<PrivateSettlementProvisionalLegMaterialV1> =
        norito::decode_canonical(&expected).unwrap();
    assert_eq!(decoded, request.materials());
    assert_eq!(request.encode_materials(expected.len()).unwrap(), expected);
}

// Run one call against a recording transport: the requests it sent, and its
// error, its success or its panic.
fn requests_sent_by(client: &Client, call: impl FnOnce(&Client) -> Result<()>) -> (usize, String) {
    use crate::client::evidence_http_tests::{SnapshotStore, respond_with, with_mock_http};
    let requests: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let empty = Response::builder().status(200).body(Vec::new()).unwrap();
    let outcome = with_mock_http(respond_with(&requests, empty), |transport| {
        let client = client.clone().with_test_http_transport(transport);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(&client)))
    });
    let outcome = match outcome {
        Err(_) => "panicked".to_owned(),
        Ok(Ok(())) => "succeeded".to_owned(),
        Ok(Err(error)) => format!("{error:#}"),
    };
    (requests.lock().unwrap().len(), outcome)
}

#[test]
fn availability_checks_every_leg_endpoint_list_before_any_request() {
    let client = client_with_base_url(base_url());
    let (request, _) = prepared(&client);
    // The first leg's list is valid; only the later leg's list is not.
    let mut repeated = request.0.endpoints.clone();
    repeated[1][3] = repeated[1][2].clone();
    let mut malformed = request.0.endpoints.clone();
    malformed[1][3] = Url::parse("http://availability-3.mock/committee").unwrap();
    let outcomes = [("repeated", repeated), ("malformed", malformed)].map(|(list, endpoints)| {
        let outcome = requests_sent_by(&client, |client| {
            client
                .certify_and_upload_private_settlement_legs_v1(&request.0.materials, &endpoints)
                .map(drop)
        });
        (list, outcome)
    });
    assert!(
        outcomes.iter().all(|(_, (requests, outcome))| {
            *requests == 0 && outcome.starts_with("private-settlement committee endpoint")
        }),
        "{outcomes:#?}"
    );
}

#[test]
fn promotion_uses_the_exact_direct_upload_body_for_every_member_of_each_leg() {
    use crate::client::evidence_http_tests::with_mock_http;
    use iroha_torii_shared::private_settlement_api::PrivateSettlementLegUploadDispositionV1;
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let materials = &request.0.materials;
    let manifest = private_settlement_manifest_with_availability_v1(
        AvailabilityMaterials::Direct(materials),
        &certificates,
    )
    .unwrap();
    let expected: Vec<_> = materials
        .iter()
        .zip(&certificates)
        .map(|(leg, certificate)| {
            let upload = PrivateSettlementLegUploadRequestV1 {
                manifest: manifest.clone(),
                audit_policy: leg.audit_policy.clone(),
                committee_authority: leg.committee_authority.clone(),
                payload: leg.payload_with_certificate(certificate.clone()),
            };
            let bytes = norito::json::to_vec(&upload).unwrap();
            assert_eq!(
                client.encode_private_settlement_upload_v1(&upload).unwrap(),
                bytes
            );
            bytes
        })
        .collect();
    let endpoints = request.0.endpoints.clone();
    let seen = Arc::new(Mutex::new(BTreeSet::new()));
    let sent = Arc::clone(&seen);
    with_mock_http(
        move |http| {
            let upload: PrivateSettlementLegUploadRequestV1 = norito::json::from_slice(&http.body)?;
            let leg_ordinal = upload.payload.statement.leg_ordinal;
            let leg = usize::from(leg_ordinal);
            assert_eq!(http.body.as_slice(), expected[leg].as_slice());
            let member = endpoints[leg]
                .iter()
                .position(|base| base.host_str() == http.url.host_str())
                .unwrap();
            assert!(sent.lock().unwrap().insert((leg, member)));
            let reply = PrivateSettlementLegUploadResponseV1 {
                bundle_id: upload.manifest.bundle_id,
                payload_digest: upload.payload.availability.body.payload_digest,
                leg_ordinal,
                disposition: PrivateSettlementLegUploadDispositionV1::AlreadyStored,
                lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
            };
            Ok(Response::builder()
                .status(200)
                .header("Content-Type", APPLICATION_JSON)
                .body(norito::json::to_vec(&reply)?)?)
        },
        |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .promote_private_settlement_legs_v1(materials, &certificates, &request.0.endpoints)
        },
    )
    .unwrap();
    assert_eq!(
        seen.lock().unwrap().len(),
        request.0.endpoints.iter().map(Vec::len).sum::<usize>()
    );
}

#[test]
fn a_direct_leg_upload_refuses_an_invalid_base_without_panicking() {
    let client = client_with_base_url(base_url());
    let (request, certificates) = prepared(&client);
    let materials = &request.0.materials;
    let upload = PrivateSettlementLegUploadRequestV1 {
        manifest: private_settlement_manifest_with_availability_v1(
            AvailabilityMaterials::Direct(materials),
            &certificates,
        )
        .unwrap(),
        audit_policy: materials[1].audit_policy.clone(),
        committee_authority: materials[1].committee_authority.clone(),
        payload: materials[1].payload_with_certificate(certificates[1].clone()),
    };
    let malformed = Url::parse("http://availability-3.mock/committee").unwrap();
    let outcome = requests_sent_by(&client, |client| {
        client
            .upload_private_settlement_leg_to_v1(&malformed, &upload)
            .map(drop)
    });
    assert_eq!(
        outcome,
        (
            0,
            "private-settlement committee endpoint is invalid".to_owned()
        )
    );
}
