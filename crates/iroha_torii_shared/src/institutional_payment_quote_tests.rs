//! Structural quote verification with genuine native certificates and synthetic ordinary writes.
//! These tests execute no Parliament action or monetary settlement.
use super::*;
use crate::validation_fee_api::compaction_tests::{ordinary_path, registry};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    block::consensus::{ExecKv, ExecWitness},
    institutional_fee::{
        InstitutionalFeeWindowPolicyV1, protocol_descriptor_v1, selector_descriptor_v1,
    },
    institutional_fee_projection::{
        INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1, InstitutionalAccountEligibilityV1,
        InstitutionalRuntimeSelectionCommitmentV1, InstitutionalRuntimeSelectionWitnessProofV1,
        InstitutionalSelectedProtocolV1,
    },
    runtime::{
        definition::{BindingV1, DefinitionId, SelectionId},
        lifecycle::{ExpectationV1, RootScopeV1},
    },
    sumeragi_finality::{SUMERAGI_LANE_STATE_WITNESS_KEY, SumeragiLaneStateCommitment},
    sumeragi_lanes::SumeragiLaneState,
    testing::native_finality::NativeFinalityFixture,
    validation_fee::{
        VALIDATION_FEE_POLICY_WITNESS_KEY_V1, ValidationFeePolicySnapshotCommitmentV1,
    },
};
use std::{
    collections::BTreeMap,
    num::{NonZeroU16, NonZeroU64},
    sync::OnceLock,
};
const NOW: u64 = 1_793_451_600_000 + 1_000;
fn key(n: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![n; 32], Algorithm::Ed25519).unwrap()
}
fn account(n: u8) -> AccountId {
    AccountId::new(key(n).public_key().clone())
}
fn spec() -> MultisigSpec {
    MultisigSpec::new(
        BTreeMap::from([(account(21), 1), (account(22), 1)]),
        NonZeroU16::new(2).unwrap(),
        NonZeroU64::new(86_400_000).unwrap(),
    )
}
fn payer() -> AccountId {
    AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            [21, 22]
                .map(|n| MultisigMember::new(key(n).public_key().clone(), 1).unwrap())
                .to_vec(),
        )
        .unwrap(),
    )
}
fn fixture() -> &'static (
    InstitutionalPaymentQuoteRequestV1,
    InstitutionalPaymentQuoteResponseV1,
    SumeragiFinalityCheckpoint,
    [u8; 32],
) {
    static FIXTURE: OnceLock<(
        InstitutionalPaymentQuoteRequestV1,
        InstitutionalPaymentQuoteResponseV1,
        SumeragiFinalityCheckpoint,
        [u8; 32],
    )> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let mut chain = NativeFinalityFixture::new();
        // The synthetic registry's valid Parliament authorization enacts at height1024.
        // Advance with real original native certificates, never fabricate a high checkpoint.
        while chain.checkpoint().height() < 1_024 {
            chain.certify(chain.block_with_submitted_work(chain.next_header()));
        }
        let checkpoint = chain.checkpoint();
        let network = chain.network_id();
        let registry = registry(network);
        let policy = &registry.registered_policies[0].policy;
        let genesis = registry.genesis_policy_hash().unwrap();
        let mut header = chain.next_header();
        header.creation_time_ms = NOW;
        let height = header.height().get();
        let selector = InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: network,
            max_approval_window_ms: 86_400_000,
            institutional_multisig_accounts: vec![payer()],
        };
        let expectation = ExpectationV1 {
            bindings: vec![],
            services_profile: DefinitionId([5; 32]),
            kernel: DefinitionId([6; 32]),
            commitment_profile: DefinitionId([7; 32]),
            definitions: vec![],
            exact_bindings: true,
        };
        let spec_frame = norito::encode_canonical(&spec()).unwrap();
        let protocol = InstitutionalSelectedProtocolV1 {
            protocol_definition_id: protocol_descriptor_v1().unwrap().id().unwrap(),
            implementation_definition_id: DefinitionId([8; 32]),
            selector_definition_id: selector_descriptor_v1(&selector).unwrap().id().unwrap(),
            selector_hash: selector.selector_hash().unwrap(),
            execution_expectation_hash: institutional_execution_expectation_hash_v1(&expectation)
                .unwrap(),
            selector,
            bindings: ["approve", "cancel", "propose"]
                .into_iter()
                .map(|verb| BindingV1 {
                    wire_id: format!("iroha.institutional_fee.{verb}_payment.v1"),
                    interface: DefinitionId([9; 32]),
                    implementation: DefinitionId([8; 32]),
                })
                .collect(),
            account_eligibility: vec![InstitutionalAccountEligibilityV1 {
                account_id: payer(),
                retail_enrolled: false,
                multisig_spec: InstitutionalMultisigSpecV1::Present {
                    canonical_frame: spec_frame.clone(),
                },
            }],
        };
        let source = AssetId::new(policy.ds_asset_id.clone(), payer());
        let terms = InstitutionalFeeTermsV1 {
            schema_version: 1,
            network_id: network,
            selector_definition_id: protocol.selector_definition_id,
            selector_hash: protocol.selector_hash,
            execution_expectation: expectation,
            account_id: payer(),
            multisig_spec_hash: Hash::new(spec_frame),
            source_asset_id: source.clone(),
            destination_account_id: account(24),
            principal_minor_units: 100,
            fee_source_asset_id: source.clone(),
            fee_destination_asset_id: AssetId::new(
                policy.ds_asset_id.clone(),
                policy.treasury_account_id.clone(),
            ),
            pricing_policy_hash: Hash::from_marked_bytes(policy.policy_hash().unwrap()).unwrap(),
            pricing_policy_revision: 1,
            billing_month_start_ms: NOW - 1_000,
            fee_minor_units: 10,
            expires_at_ms: NOW + 86_400_000,
        };
        assert_eq!(policy.fee.to_string(), "0.1");
        let runtime = InstitutionalRuntimeSelectionCommitmentV1 {
            schema_version: 1,
            network_id: network,
            evaluated_height: height,
            evaluated_timestamp_ms: NOW,
            root_scope: RootScopeV1::Universal,
            selection_id: SelectionId([10; 32]),
            services_profile_id: DefinitionId([5; 32]),
            institutional_protocol: InstitutionalProtocolStateV1::Selected(protocol),
        };
        runtime.validate().unwrap();
        let snapshot =
            ValidationFeePolicySnapshotCommitmentV1::from_registry(height, NOW, Some(&registry));
        let lanes =
            SumeragiLaneStateCommitment::from_state(network, height, &SumeragiLaneState::default())
                .unwrap();
        let witness = ExecWitness {
            writes: vec![
                ExecKv {
                    key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
                    value: norito::encode_canonical(&lanes).unwrap(),
                },
                ExecKv {
                    key: VALIDATION_FEE_POLICY_WITNESS_KEY_V1.to_vec(),
                    value: norito::encode_canonical(&snapshot).unwrap(),
                },
                ExecKv {
                    key: INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec(),
                    value: norito::encode_canonical(&runtime).unwrap(),
                },
            ],
            ..ExecWitness::default()
        };
        let runtime_path = ordinary_path(&witness, INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1);
        let certified =
            chain.certify_with_witness(chain.block_with_submitted_work(header), &witness);
        let verified = chain
            .verifier()
            .verify_retained_decision(&certified)
            .unwrap();
        let proof = ValidationFeeCurrentPolicyProofV2 {
            version: 2,
            registry: Some(registry),
            policy_witness: ordinary_path(&witness, VALIDATION_FEE_POLICY_WITNESS_KEY_V1),
            runtime_witness: Some(InstitutionalRuntimeSelectionWitnessProofV1 {
                key: runtime_path.key,
                value: runtime_path.value,
                siblings: runtime_path.siblings,
            }),
            finality_chain: vec![checkpoint.tip().clone(), certified],
            evaluated_context_id: verified.context_id(),
            evaluated_block_height: height,
            evaluated_block_hash: hex::encode(verified.header().hash().as_ref()),
            observed_ledger_tip_height: height,
            more_available: false,
        };
        let request = InstitutionalPaymentQuoteRequestV1 {
            schema_version: 1,
            operation: "institutional_payment".into(),
            trusted_checkpoint_height: checkpoint.height().to_string(),
            source_asset_id: source,
            destination_account_id: account(24),
            principal_minor_units: "100".into(),
        };
        let response = InstitutionalPaymentQuoteResponseV1 {
            schema_version: 1,
            operation: "institutional_payment".into(),
            terms_hash: hex::encode(terms.terms_hash().unwrap().as_ref()),
            terms,
            policy_proof: proof,
        };
        // Optional native fixture producer. The recorded public test keys and synthetic
        // writes confer no World execution or monetary authority. Consumers pin this
        // independently generated checkpoint explicitly rather than trusting the response.
        if let Some(path) = std::env::var_os("IROHA_CAPTURE_INSTITUTIONAL_QUOTE_FIXTURE") {
            let original = norito::encode_canonical(&(
                request.clone(),
                response.clone(),
                checkpoint.encode_canonical().unwrap(),
                genesis,
            ))
            .unwrap();
            std::fs::write(path, original).unwrap();
        }
        (request, response, checkpoint, genesis)
    })
}
#[test]
fn exact_quote_requires_one_complete_certified_payment() {
    let (request, response, checkpoint, genesis) = fixture();
    let verify = |value: &InstitutionalPaymentQuoteResponseV1| {
        value.verify(request, checkpoint.network_id(), *genesis, checkpoint)
    };
    let (verified, promoted) = verify(response).unwrap();
    assert_eq!(verified.terms(), &response.terms);
    assert_eq!(promoted.height(), 1_025);
    assert_eq!(verified.multisig_spec(), &spec());
    assert_eq!(verified.terms().expires_at_ms, NOW + 86_400_000);
    use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
    use std::num::NonZeroU32;
    let prepare = |maker, at| {
        verified.prepare_proposal(
            maker,
            [19; 32],
            at,
            NonZeroU32::new(7).unwrap(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
    };
    let original = prepare(account(21), NOW).unwrap();
    assert_eq!(original.expires_at_ms(), NOW + 60_000);
    let preimages = original.commitment_preimages();
    assert_eq!(
        Hash::new_from_chunks(&[
            b"iroha.institutional_fee.occurrence.v1\0",
            preimages.institutional_occurrence_frame()
        ]),
        original.proposal_id()
    );
    assert!(preimages.cancellation_occurrence_frame().is_none());
    assert!(preimages.cancellation_instructions_frame().is_none());
    assert_eq!(
        norito::decode_canonical::<(NetworkId, AccountId, [u8; 32])>(
            preimages.institutional_occurrence_frame()
        )
        .unwrap(),
        (
            response.terms.network_id,
            response.terms.account_id.clone(),
            [19; 32]
        )
    );
    let decoded = TransactionBuilder::decode_payload(original.payload()).unwrap();
    assert_eq!(&decoded.payload_hash_bytes(), original.signing_message());
    assert_eq!(
        iroha_crypto::Hash::from(decoded.hash_as_entrypoint()),
        original.pipeline_hash()
    );
    assert_eq!(
        original.proposal_id(),
        iroha_data_model::institutional_fee::institutional_proposal_id_v1(
            &response.terms.network_id,
            &response.terms.account_id,
            &[19; 32],
        )
        .unwrap()
    );
    let signed = decoded.try_sign(key(21).private_key()).unwrap();
    signed.verify_signature().unwrap();
    assert_eq!(
        iroha_crypto::Hash::from(signed.hash_as_entrypoint()),
        original.pipeline_hash()
    );
    assert!(prepare(account(23), NOW).is_err());
    assert!(prepare(account(21), NOW - 1).is_err());
    assert!(prepare(account(21), response.terms.expires_at_ms).is_err());
    assert_eq!(
        prepare(account(21), response.terms.expires_at_ms - 1)
            .unwrap()
            .expires_at_ms(),
        response.terms.expires_at_ms
    );
    // Duplicate fee components violate the native canonical fee intent even when
    // the principal quote itself is authentic. They must never reach a signer.
    let duplicate = iroha_data_model::transaction::FeeChargeLimit {
        kind: iroha_data_model::transaction::FeeChargeKind::Nexus,
        asset_definition_id: request.source_asset_id.definition().clone(),
        max_amount: "1".parse().unwrap(),
    };
    assert!(
        verified
            .prepare_proposal(
                account(21),
                [19; 32],
                NOW,
                NonZeroU32::new(7).unwrap(),
                FeePaymentIntent::authority(vec![duplicate.clone(), duplicate], None),
            )
            .is_err()
    );
    let mut unilateral = verified.clone();
    unilateral.multisig_spec.quorum = NonZeroU16::new(1).unwrap();
    assert!(
        unilateral
            .prepare_proposal(
                account(21),
                [19; 32],
                NOW,
                NonZeroU32::new(7).unwrap(),
                FeePaymentIntent::authority(Vec::new(), None)
            )
            .is_err()
    );
    let mutations: [fn(&mut InstitutionalPaymentQuoteResponseV1); 7] = [
        |r| r.terms.fee_minor_units += 1,
        |r| r.terms.principal_minor_units += 1,
        |r| r.terms.expires_at_ms += 1,
        |r| r.terms.destination_account_id = account(25),
        |r| r.terms.execution_expectation.exact_bindings = false,
        |r| r.terms.multisig_spec_hash = Hash::new(b"different spec"),
        |r| r.terms.pricing_policy_revision += 1,
    ];
    for mutate in mutations {
        let mut changed = response.clone();
        mutate(&mut changed);
        changed.terms_hash = hex::encode(changed.terms.terms_hash().unwrap().as_ref());
        assert!(
            verify(&changed).is_err(),
            "rehashing offered terms cannot authorize mutation"
        );
    }
    let mut progress = response.clone();
    progress.policy_proof.more_available = true;
    progress.policy_proof.observed_ledger_tip_height += 1;
    assert!(
        verify(&progress)
            .unwrap_err()
            .contains("complete final policy page")
    );
    let mut wrong_request = request.clone();
    wrong_request.principal_minor_units = "101".into();
    assert!(
        response
            .verify(
                &wrong_request,
                checkpoint.network_id(),
                *genesis,
                checkpoint
            )
            .is_err()
    );
    let mut missing = response.clone();
    missing.policy_proof.runtime_witness = None;
    assert!(verify(&missing).is_err());
    let bytes = norito::encode_canonical(response).unwrap();
    let decoded: InstitutionalPaymentQuoteResponseV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(&decoded, response);
}
#[test]
fn request_amount_and_checkpoint_are_exact_positive_decimal_text() {
    for invalid in [
        "",
        "0",
        "00",
        "01",
        "-1",
        "+1",
        "1.0",
        "1e2",
        "18446744073709551616",
    ] {
        assert!(positive_decimal(invalid, "amount").is_err());
    }
    assert_eq!(
        positive_decimal("18446744073709551615", "amount").unwrap(),
        u64::MAX
    );
    let frame = norito::encode_canonical(&spec()).unwrap();
    assert!(registered_spec(&payer(), &frame).is_ok());
    assert!(registered_spec(&account(21), &frame).is_err());
    let mut trailing = frame;
    trailing.push(0);
    assert!(registered_spec(&payer(), &trailing).is_err());
}
