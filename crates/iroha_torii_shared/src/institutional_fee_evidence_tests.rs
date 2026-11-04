//! Portable verifier vectors with genuine native test certificates and synthetic accounting rows.
//! These do not execute governance or monetary settlement. Actual native-handler capture is
//! tested separately in Core; this fixture qualifies only verification and refusal behavior.
use super::*;
use crate::validation_fee_api::compaction_tests::{ordinary_path, registry};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::{AccountId, MultisigMember, MultisigPolicy},
    asset::AssetId,
    block::consensus::{ExecKv, ExecWitness},
    fee_evidence::*,
    institutional_fee::*,
    institutional_fee_evidence::*,
    institutional_fee_projection::*,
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
    validation_fee_rewards::{ValidationFeeRewardsState, validation_fee_reward_state_key},
};
use iroha_executor_data_model::isi::multisig::MultisigSpec;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU16, NonZeroU64},
    sync::OnceLock,
};
const NOW: u64 = 1_793_451_600_000 + 1000;
fn actor(n: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}
fn fixture() -> &'static (FeeEvidenceWindowProofV2, FeeEvidenceTrustAnchorV1) {
    static FIXTURE: OnceLock<(FeeEvidenceWindowProofV2, FeeEvidenceTrustAnchorV1)> =
        OnceLock::new();
    FIXTURE.get_or_init(|| {
        let mut chain = NativeFinalityFixture::new();
        while chain.checkpoint().height() < 1024 {
            chain.certify(chain.block_with_submitted_work(chain.next_header()));
        }
        let network = chain.network_id();
        let registry = registry(network);
        let policy = &registry.registered_policies[0].policy;
        let binding = registry
            .payout_policies
            .head()
            .unwrap()
            .payout_binding
            .clone();
        let spec = MultisigSpec::new(
            BTreeMap::from([(actor(21), 1), (actor(22), 1)]),
            NonZeroU16::new(2).unwrap(),
            NonZeroU64::new(86_400_000).unwrap(),
        );
        let payer = AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                [21, 22]
                    .into_iter()
                    .map(|n| {
                        MultisigMember::new(
                            actor(n).controller().single_signatory().unwrap().clone(),
                            1,
                        )
                        .unwrap()
                    })
                    .collect(),
            )
            .unwrap(),
        );
        let selector = InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: network,
            max_approval_window_ms: 86_400_000,
            institutional_multisig_accounts: vec![payer.clone()],
        };
        let bindings: Vec<_> = ["approve", "cancel", "propose"]
            .into_iter()
            .map(|verb| BindingV1 {
                wire_id: format!("iroha.institutional_fee.{verb}_payment.v1"),
                interface: DefinitionId([9; 32]),
                implementation: DefinitionId([8; 32]),
            })
            .collect();
        let expectation = ExpectationV1 {
            bindings: bindings.clone(),
            services_profile: DefinitionId([5; 32]),
            kernel: DefinitionId([6; 32]),
            commitment_profile: DefinitionId([7; 32]),
            definitions: vec![],
            exact_bindings: true,
        };
        let frame = norito::encode_canonical(&spec).unwrap();
        let selected = InstitutionalSelectedProtocolV1 {
            protocol_definition_id: protocol_descriptor_v1().unwrap().id().unwrap(),
            implementation_definition_id: DefinitionId([8; 32]),
            selector_definition_id: selector_descriptor_v1(&selector).unwrap().id().unwrap(),
            selector_hash: selector.selector_hash().unwrap(),
            execution_expectation_hash: institutional_execution_expectation_hash_v1(&expectation)
                .unwrap(),
            selector: selector.clone(),
            bindings: ["approve", "cancel", "propose"]
                .into_iter()
                .map(|verb| BindingV1 {
                    wire_id: format!("iroha.institutional_fee.{verb}_payment.v1"),
                    interface: DefinitionId([9; 32]),
                    implementation: DefinitionId([8; 32]),
                })
                .collect(),
            account_eligibility: vec![InstitutionalAccountEligibilityV1 {
                account_id: payer.clone(),
                retail_enrolled: false,
                multisig_spec: InstitutionalMultisigSpecV1::Present {
                    canonical_frame: frame.clone(),
                },
            }],
        };
        let source = AssetId::new(policy.ds_asset_id.clone(), payer.clone());
        let terms = InstitutionalFeeTermsV1 {
            schema_version: 1,
            network_id: network,
            selector_definition_id: selected.selector_definition_id,
            selector_hash: selected.selector_hash,
            execution_expectation: expectation,
            account_id: payer.clone(),
            multisig_spec_hash: Hash::new(&frame),
            source_asset_id: source.clone(),
            destination_account_id: actor(24),
            principal_minor_units: 100,
            fee_source_asset_id: source,
            fee_destination_asset_id: AssetId::new(
                policy.ds_asset_id.clone(),
                policy.treasury_account_id.clone(),
            ),
            pricing_policy_hash: Hash::from_marked_bytes(policy.policy_hash().unwrap()).unwrap(),
            pricing_policy_revision: 1,
            billing_month_start_ms: NOW - 1000,
            fee_minor_units: 10,
            expires_at_ms: NOW + 86_400_000,
        };
        let occurrence = institutional_proposal_id_v1(&network, &payer, &[1; 32]).unwrap();
        let terms_hash = terms.terms_hash().unwrap();
        let proposal = InstitutionalFeeProposalV1 {
            schema_version: 1,
            proposal_id: occurrence,
            proposal_nonce: [1; 32],
            terms: terms.clone(),
            original_multisig_spec: frame,
            terms_hash,
            proposer: actor(21),
            proposal_transaction_hash: Hash::new(b"proposal-locator"),
            proposed_at_ms: NOW,
            proposal_expires_at_ms: NOW + 86_400_000,
            approvals: BTreeSet::from([actor(21), actor(22)]),
            status: InstitutionalFeeProposalStatusV1::Executed,
        };
        let mut base = Vec::new();
        let mut cuts = Vec::new();
        let mut opening = None;
        for index in 0..2 {
            let mut header = chain.next_header();
            header.creation_time_ms = NOW + index;
            let height = header.height().get();
            let records = if index == 0 {
                vec![]
            } else {
                let txhash = Hash::new(b"execution-locator");
                vec![InstitutionalFeeEvidenceRecordV1 {
                    proposal: proposal.clone(),
                    receipt: InstitutionalFeeReceiptV1 {
                        schema_version: 1,
                        network_id: network,
                        account_id: payer.clone(),
                        sequence: 1,
                        previous_receipt_hash: None,
                        receipt_id: institutional_receipt_id_v1(occurrence, txhash).unwrap(),
                        proposal_id: occurrence,
                        terms_hash,
                        terms: terms.clone(),
                        proposal_transaction_hash: proposal.proposal_transaction_hash,
                        execution_transaction_hash: txhash,
                        proposed_at_ms: NOW,
                        proposal_expires_at_ms: NOW + 86_400_000,
                        recorded_at_height: height,
                        recorded_at_ms: NOW + index,
                        scheduled_minor_units: 10,
                        collected_minor_units: 10,
                        waived_minor_units: 0,
                    },
                }]
            };
            let heads = records
                .iter()
                .map(|r| InstitutionalFeeHeadV1 {
                    schema_version: 1,
                    account_id: payer.clone(),
                    sequence: 1,
                    receipt_hash: r.receipt.receipt_hash().unwrap(),
                })
                .collect();
            let mut accounting = InstitutionalFeeEvidenceSnapshotV1 {
                version: 1,
                network_id: network,
                root_scope: RootScopeV1::Universal,
                evaluated_height: height,
                evaluated_timestamp_ms: NOW + index,
                selection_id: SelectionId([10; 32]),
                services_profile_id: DefinitionId([5; 32]),
                protocol_definition_id: selected.protocol_definition_id,
                implementation_definition_id: selected.implementation_definition_id,
                bindings: bindings.clone(),
                selector_definition_id: selected.selector_definition_id,
                selector: selector.clone(),
                execution_expectation_hash: selected.execution_expectation_hash,
                account_heads: heads,
                records_root: Hash::new(b"iroha.institutional_fee.accounting.empty.v1"),
                records_count: 0,
            };
            accounting.bind_records(&records).unwrap();
            let runtime = InstitutionalRuntimeSelectionCommitmentV1 {
                schema_version: 1,
                network_id: network,
                evaluated_height: height,
                evaluated_timestamp_ms: NOW + index,
                root_scope: RootScopeV1::Universal,
                selection_id: accounting.selection_id,
                services_profile_id: accounting.services_profile_id,
                institutional_protocol: InstitutionalProtocolStateV1::Selected(selected.clone()),
            };
            let mut fee_records = vec![
                FeeEvidenceRecordV1 {
                    key: "native_fee_registry_v1".parse().unwrap(),
                    recorded_at_height: height,
                    payload: FeeEvidencePayloadV1::PolicyRegistry(registry.clone()),
                },
                FeeEvidenceRecordV1 {
                    key: validation_fee_reward_state_key(&binding, "State").unwrap(),
                    recorded_at_height: height,
                    payload: FeeEvidencePayloadV1::RewardCustody(FeeRewardCustodySnapshotV1 {
                        binding: binding.clone(),
                        state: ValidationFeeRewardsState {
                            pending_sbd_total: u128::from(index) * 10,
                            ..Default::default()
                        },
                        treasury_sbd_minor: 1000 + u128::from(index) * 10,
                        reward_pool_xor_minor: 0,
                        xor_scale: 2,
                    }),
                },
            ];
            fee_records.sort_by(|a, b| a.key.cmp(&b.key));
            let fee_snapshot = FeeEvidenceSnapshotV1::from_records(height, &fee_records).unwrap();
            let policy_snapshot = ValidationFeePolicySnapshotCommitmentV1::from_registry(
                height,
                NOW + index,
                Some(&registry),
            );
            let lanes = SumeragiLaneStateCommitment::from_state(
                network,
                height,
                &SumeragiLaneState::default(),
            )
            .unwrap();
            let witness = ExecWitness {
                writes: vec![
                    ExecKv {
                        key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
                        value: norito::encode_canonical(&lanes).unwrap(),
                    },
                    ExecKv {
                        key: VALIDATION_FEE_POLICY_WITNESS_KEY_V1.to_vec(),
                        value: norito::encode_canonical(&policy_snapshot).unwrap(),
                    },
                    ExecKv {
                        key: FEE_EVIDENCE_WITNESS_KEY_V1.to_vec(),
                        value: norito::encode_canonical(&fee_snapshot).unwrap(),
                    },
                    ExecKv {
                        key: INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec(),
                        value: norito::encode_canonical(&runtime).unwrap(),
                    },
                    ExecKv {
                        key: INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1.to_vec(),
                        value: norito::encode_canonical(&accounting).unwrap(),
                    },
                ],
                ..Default::default()
            };
            let path = ordinary_path(&witness, FEE_EVIDENCE_WITNESS_KEY_V1);
            let evidence = FeeEvidenceBlockProofV1 {
                snapshot_witness: FeeEvidenceWitnessProofV1 {
                    key: path.key,
                    value: path.value,
                    siblings: path.siblings,
                },
                records: fee_records,
            };
            let path = ordinary_path(&witness, INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1);
            let accounting = InstitutionalFeeEvidenceBlockProofV1 {
                snapshot_witness: InstitutionalFeeEvidenceWitnessProofV1 {
                    key: path.key,
                    value: path.value,
                    siblings: path.siblings,
                },
                records,
            };
            let path = ordinary_path(&witness, INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1);
            let runtime_witness = InstitutionalRuntimeSelectionWitnessProofV1 {
                key: path.key,
                value: path.value,
                siblings: path.siblings,
            };
            let finality =
                chain.certify_with_witness(chain.block_with_submitted_work(header), &witness);
            base.push(FeeEvidenceFinalizedBlockV1 {
                finality,
                evidence,
                policy_witness: ordinary_path(&witness, VALIDATION_FEE_POLICY_WITNESS_KEY_V1),
                registry: Some(registry.clone()),
            });
            cuts.push(InstitutionalFeeEvidenceAtCutV1 {
                runtime_witness,
                accounting,
            });
            if index == 0 {
                opening = Some(chain.checkpoint());
            }
        }
        let anchor = FeeEvidenceTrustAnchorV1 {
            network_id: network,
            opening_checkpoint: opening.unwrap(),
            closing_height: base[1].finality.height(),
            closing_block_hash: base[1].header().hash(),
        };
        (
            FeeEvidenceWindowProofV2 {
                version: 2,
                base: FeeEvidenceWindowProofV1 {
                    version: 1,
                    blocks: base,
                },
                institutional: cuts,
            },
            anchor,
        )
    })
}
#[test]
fn v2_portable_window_joins_certificates_exact_originals_and_institutional_conservation() {
    let (proof, anchor) = fixture();
    assert!(
        proof.base.verify(anchor).is_err(),
        "frozen V1 must still refuse an unrepresented institutional credit"
    );
    let verified = verify_window(proof, anchor).unwrap();
    let originals = verified.institutional_records().collect::<Vec<_>>();
    assert_eq!(originals.len(), 1);
    assert_eq!(originals[0].receipt.collected_minor_units, 10);
    assert_eq!(originals[0].receipt.terms.principal_minor_units, 100);
    let bytes = norito::encode_canonical(proof).unwrap();
    assert_eq!(
        &norito::decode_canonical::<FeeEvidenceWindowProofV2>(&bytes).unwrap(),
        proof
    );
}
#[test]
fn v2_portable_window_refuses_missing_cut_record_changed_principal_quorum_and_trust() {
    let (proof, anchor) = fixture();
    let mut missing = proof.clone();
    missing.institutional.pop();
    assert!(verify_window(&missing, anchor).is_err());
    let mut omitted = proof.clone();
    omitted.institutional[1].accounting.records.clear();
    assert!(verify_window(&omitted, anchor).is_err());
    let mut changed = proof.clone();
    changed.institutional[1].accounting.records[0]
        .receipt
        .terms
        .principal_minor_units += 1;
    assert!(verify_window(&changed, anchor).is_err());
    let mut no_runtime = proof.clone();
    no_runtime.institutional[1].runtime_witness.value.clear();
    assert!(verify_window(&no_runtime, anchor).is_err());
    let mut wrong_cut = proof.clone();
    wrong_cut.institutional.swap(0, 1);
    assert!(verify_window(&wrong_cut, anchor).is_err());
    let mut unilateral = proof.institutional[1].accounting.records[0].clone();
    unilateral.proposal.approvals = BTreeSet::from([actor(21)]);
    assert!(validate_original_quorum(&unilateral).is_err());
    let mut stranger = proof.institutional[1].accounting.records[0].clone();
    stranger.proposal.approvals = BTreeSet::from([actor(21), actor(99)]);
    assert!(validate_original_quorum(&stranger).is_err());
    let mut expired = proof.institutional[1].accounting.records[0].clone();
    expired.receipt.recorded_at_ms = expired.receipt.terms.expires_at_ms;
    assert!(validate_original_quorum(&expired).is_err());
    let mut trust = anchor.clone();
    trust.closing_block_hash = proof.base.blocks[0].header().hash();
    assert!(verify_window(proof, &trust).is_err());
}
