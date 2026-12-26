//! Shared certified automatic-reward window for the data model and native verifier.
//! Fixed sample keys sign synthetic accounting records for component tests only.

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    asset::AssetDefinitionId,
    block::{
        BlockHeader, SignedBlock,
        consensus::{ExecKv, ExecWitness},
    },
    fee_evidence::*,
    governance::types::*,
    oracle::{
        FeedConfigVersion, Observation, ObservationBody, ObservationOutcome, ObservationValue,
    },
    smart_contract::ContractAddress,
    sumeragi_finality::{
        SUMERAGI_LANE_STATE_WITNESS_KEY, SumeragiLaneStateCommitment,
        test_fixtures::NativeFinalityFixture,
    },
    sumeragi_lanes::SumeragiLaneState,
    validation_fee::*,
    validation_fee_rewards::*,
};
use iroha_model_base::{
    domain::DomainId,
    name::Name,
    state_path::StatePath,
    topology::{DataSpaceId, LaneId},
};
use iroha_primitives::numeric::{Quantity, XOR_QUANTITY_SCALE};
use std::collections::BTreeMap;

pub(super) const NOW: u64 = 1_793_451_600_000;
pub(super) fn keypair(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}
pub(super) fn account(seed: u8) -> AccountId {
    AccountId::new(keypair(seed).public_key().clone())
}
pub(super) fn binding(network: &NetworkId) -> ValidationFeeTreasuryPayoutBindingV1 {
    let address = |nonce| {
        ContractAddress::derive(network, &account(1), nonce, DataSpaceId::UNIVERSAL).unwrap()
    };
    let asset = |name: &str| {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("fees", "paynet").unwrap(),
            name.parse::<Name>().unwrap(),
        )
    };
    ValidationFeeTreasuryPayoutBindingV1 {
        contract_address: address(1),
        code_hash: [1; 32],
        entrypoint: "autonomous_validation_fee_tick".parse().unwrap(),
        treasury_account_id: address(1).subject_id(),
        ds_asset_id: asset("sbd"),
        xor_asset_id: asset("xor"),
        pool_contract_address: address(2),
        pool_code_hash: [2; 32],
        pool_vault_account_id: address(2).subject_id(),
        reward_pool_account_id: address(3).subject_id(),
        reference_feed_id: "xor_per_sbd".parse().unwrap(),
        reference_feed_config_version: 1,
        reference_provider_accounts: (10..15).map(account).collect(),
        max_sbd_per_attempt_minor: 1_000,
        max_sbd_per_day_minor: 100_000,
        min_interval_ms: 60_000,
        max_source_age_ms: 300_000,
        max_slippage_bps: 100,
        validator_lane_id: LaneId::new(0),
        min_reward_claim_xor_minor: 1,
    }
}
fn policy_jury_body(
    governance_attempt_id: GovernanceAttemptId,
    marker: u8,
    base: u64,
) -> ParliamentBodyCertificateBindingV1 {
    let root = |offset: u8| [marker.wrapping_add(offset); 32];
    let election_attempt_sequence = 0;
    let election_attempt_id = BodyElectionAttemptId::derive_v1(
        governance_attempt_id,
        ParliamentBody::PolicyJury,
        election_attempt_sequence,
    );
    let beacon_session_id = BeaconSessionId::new(root(2));
    let sortition_request = SortitionRequestV1::try_new_canonical(
        governance_attempt_id,
        election_attempt_id,
        ParliamentBody::PolicyJury,
        root(1),
        3,
        3,
        base + 1,
        base + 2,
        beacon_session_id,
        None,
    )
    .expect("canonical validation-fee Policy Jury request");
    let roster_root = root(4);
    let body_instance_id = BodyInstanceId::derive_v1(election_attempt_id, roster_root);
    let ballot_attempt_sequence = 0;
    let ballot_attempt_id = BallotAttemptId::derive_v1(body_instance_id, ballot_attempt_sequence);
    let release_beacon_session_id = BeaconSessionId::new(root(7));
    let tle_key_session_id = TleKeySessionId::new(root(8));
    let release_height = base + 12;
    let tle_session_id = TleSessionId::derive_v1(
        ballot_attempt_id,
        tle_key_session_id,
        release_beacon_session_id,
        release_height,
    );
    let opening_root = root(16);
    let tally = ParliamentAggregateTallyV1 {
        original_seats: 3,
        accepted_ballots: 3,
        aye: 2,
        nay: 1,
        abstain: 0,
    };
    let outcome = ParliamentAggregateOutcomeV1::Approved;
    let result_height = base + 13;
    let result_root = parliament_ballot_result_root_v1(
        governance_attempt_id,
        body_instance_id,
        ballot_attempt_id,
        opening_root,
        tally,
        outcome,
        result_height,
    );
    ParliamentBodyCertificateBindingV1 {
        body_instance_id,
        election_attempt_id,
        election_attempt_sequence,
        sortition_request_id: sortition_request.id,
        sortition_request,
        body: ParliamentBody::PolicyJury,
        original_seats: tally.original_seats,
        beacon_session_id,
        beacon_pulse_id: BeaconPulseId::new(root(3)),
        roster_root,
        assignment_root: root(5),
        result_root,
        result_height,
        public_finding: None,
        ballot: Some(ParliamentBallotCertificateBindingV1 {
            ballot_attempt_id,
            ballot_attempt_sequence,
            tle_session_id,
            tle_key_session_id,
            registration_root: root(9),
            dropout_root: root(10),
            survivor_root: root(11),
            corpus_root: root(12),
            no_recovery_root: root(13),
            timed_commitment_root: root(14),
            release_beacon_session_id,
            registered_at_height: base + 3,
            registration_close_height: base + 7,
            survivor_freeze_height: base + 10,
            commitment_close_height: base + 11,
            registration_closed_at_height: base + 7,
            survivors_frozen_at_height: base + 10,
            commitment_closed_at_height: base + 11,
            max_ballot_retries: 3,
            max_corpus_entries: 3,
            release_height,
            opening_deadline_height: result_height,
            release_pulse_id: BeaconPulseId::new(root(15)),
            opening_height: release_height,
            opening_root,
            tally,
            outcome,
        }),
    }
}
pub(super) fn authorization(
    proposal_operator: AccountId,
    proposal: &ProposalKind,
    enacted_at_height: u64,
) -> ValidationFeeParliamentAuthorizationV1 {
    let proposal_fingerprint = proposal.fingerprint();
    let proposal_content_id = ProposalContentId::new(proposal_fingerprint);
    let governance_attempt_id = GovernanceAttemptId::derive_v1(proposal_content_id, 0);
    let body = policy_jury_body(governance_attempt_id, 20, 0);
    let governance_certificate = GovernanceCertificateV1 {
        proposal_content_id,
        governance_attempt_id,
        governance_attempt_sequence: 0,
        risk_tier: RiskTierV1::Standard,
        certified_at_height: body.result_height,
        body_bindings: vec![body],
        policy_version: 1,
        effect_preimage_hash: [44; 32],
        expected_head: GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
            subject_id: [45; 32],
        }),
        enact_at_height: enacted_at_height,
    };
    governance_certificate.validate().unwrap();
    ValidationFeeParliamentAuthorizationV1 {
        proposal_operator,
        proposal_fingerprint,
        governance_certificate_id: GovernanceCertificateId::derive_v1(&governance_certificate),
        governance_certificate,
        enacted_at_height,
    }
}

pub(super) fn registry(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    enacted_at_height: u64,
) -> ValidationFeePolicyRegistryV1 {
    let proposal_operator = account(7);
    let proposal =
        ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
            proposal_operator: proposal_operator.clone(),
            payout_binding: binding.clone(),
        });
    let authorization = authorization(proposal_operator, &proposal, enacted_at_height);
    let proposal_fingerprint = authorization.proposal_fingerprint;
    let registry = ValidationFeePolicyRegistryV1 {
        history: None,
        registered_policies: vec![],
        payout_policies: ValidationFeePayoutPolicyRegistryV1 {
            entries: vec![ValidationFeePayoutPolicyEntryV1 {
                revision: 1,
                proposal_id: proposal_fingerprint,
                lifecycle_seal: binding.lifecycle_seal().unwrap(),
                payout_binding: binding.clone(),
                parliament_authorization: authorization,
            }],
        },
    };
    registry.validate().unwrap();
    registry
}
pub(super) fn record(
    height: u64,
    key: StatePath,
    payload: FeeEvidencePayloadV1,
) -> FeeEvidenceRecordV1 {
    FeeEvidenceRecordV1 {
        key,
        recorded_at_height: height,
        payload,
    }
}
pub(super) fn custody(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    height: u64,
    state: ValidationFeeRewardsState,
) -> FeeEvidenceRecordV1 {
    record(
        height,
        validation_fee_reward_state_key(binding, "State").unwrap(),
        FeeEvidencePayloadV1::RewardCustody(FeeRewardCustodySnapshotV1 {
            binding: binding.clone(),
            treasury_sbd_minor: state.pending_sbd_total,
            reward_pool_xor_minor: state.reserved_xor,
            state,
            xor_scale: XOR_QUANTITY_SCALE,
        }),
    )
}
pub(super) fn alias(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    height: u64,
    owner: u8,
    beneficiary: u8,
) -> FeeEvidenceRecordV1 {
    record(
        height,
        validation_fee_beneficiary_alias_key(binding, &account(owner)).unwrap(),
        FeeEvidencePayloadV1::RewardBeneficiaryAlias(ValidationFeeRewardBeneficiaryAlias {
            account_id: account(owner),
            beneficiary_id: account(beneficiary),
        }),
    )
}
pub(super) fn revision(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    height: u64,
    beneficiary: u8,
    owner: u8,
    previous: Option<u8>,
    number: u64,
) -> FeeEvidenceRecordV1 {
    record(
        height,
        validation_fee_beneficiary_revision_key(binding, &account(beneficiary), number).unwrap(),
        FeeEvidencePayloadV1::RewardBeneficiaryRevision(ValidationFeeRewardBeneficiaryRevision {
            beneficiary_id: account(beneficiary),
            revision: number,
            account_id: account(owner),
            previous_account_id: previous.map(account),
            authorized_at_height: if number == 0 { 18 } else { height },
        }),
    )
}
pub(super) fn vectors(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
) -> Vec<Vec<FeeEvidenceRecordV1>> {
    let period = honiara_month_bounds(NOW - 40 * 86_400_000).unwrap().0;
    let seal = binding.lifecycle_seal().unwrap();
    let mut state = ValidationFeeRewardsState {
        pending_sbd_total: 100,
        ..Default::default()
    };
    let opening = vec![custody(binding, 16, state)];
    let reference_observations = (10..13)
        .map(|seed| {
            let body = ObservationBody {
                feed_id: binding.reference_feed_id.clone(),
                feed_config_version: FeedConfigVersion(1),
                slot: 1,
                provider_id: account(seed),
                connector_id: "signed_xor_per_sbd".into(),
                connector_version: 1,
                request_hash: Hash::new(b"automatic reward evidence"),
                // One SBD buys 100 minor units of scale-nine network XOR.
                outcome: ObservationOutcome::Value(ObservationValue::new(1, 7)),
                timestamp_ms: Some(NOW),
            };
            ValidationFeeReferenceObservation {
                observation: Observation::try_sign(body, keypair(seed).private_key()).unwrap(),
                admitted_height: 16,
                admitted_at_ms: NOW,
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reference_minimum(
            binding,
            &reference_observations,
            NOW + 1,
            17,
            100,
            XOR_QUANTITY_SCALE
        )
        .unwrap(),
        Some(99)
    );
    let allocation = ValidationFeeRewardAllocation {
        sequence: 0,
        lifecycle_seal: seal,
        earning_period_start_ms: period,
        sbd_minor: 100,
        xor_minor: 100,
        converted_at_height: 17,
        converted_at_ms: NOW + 1,
        min_xor_minor: 99,
        reference_observations: reference_observations.clone(),
        service_blocks: BTreeMap::from([(account(1), 1)]),
        gross_shares: BTreeMap::from([(account(1), 100)]),
    };
    state.pending_sbd_total = 0;
    state.reserved_xor = 100;
    state.next_allocation = 1;
    state.last_attempt_height = 17;
    state.last_attempt_ms = Some(NOW + 1);
    state.last_conversion_ms = Some(NOW + 1);
    state.conversion_day = (NOW + 1 + 39_600_000) / 86_400_000;
    state.converted_today_sbd = 100;
    let allocation_record = record(
        17,
        validation_fee_reward_state_key(binding, "Allocation/0").unwrap(),
        FeeEvidencePayloadV1::RewardAllocation(allocation.clone()),
    );
    let converted = vec![
        custody(binding, 17, state),
        allocation_record,
        record(
            17,
            validation_fee_reward_state_key(binding, "Attempt/17").unwrap(),
            FeeEvidencePayloadV1::RewardAttempt(ValidationFeeConversionAttempt {
                attempted_at_height: 17,
                attempted_at_ms: NOW + 1,
                earning_period_start_ms: period,
                sbd_minor: 100,
                min_xor_minor: 99,
                lifecycle_seal: seal,
                reference_observations,
            }),
        ),
        record(
            17,
            validation_fee_reward_state_key(binding, &format!("Service/{period:020}")).unwrap(),
            FeeEvidencePayloadV1::RewardService(ValidationFeeServiceSnapshot {
                earning_period_start_ms: period,
                service_blocks: allocation.service_blocks.clone(),
            }),
        ),
    ];
    let page = ValidationFeeExposurePage {
        earning_period_start_ms: period,
        validator: account(1),
        page_index: 0,
        exposure: vec![ValidationFeeRewardExposure {
            commission_bps: 0,
            service_blocks: 1,
            stakes: BTreeMap::from([
                (account(1), Quantity::from(20u32)),
                (account(2), Quantity::from(30u32)),
                (account(3), Quantity::from(50u32)),
            ]),
        }],
    };
    let entitlement = ValidationFeeRewardEntitlement {
        allocation_sequence: 0,
        validator: account(1),
        page_index: 0,
        service_start: 0,
        service_end: 1,
        recorded_at_height: 18,
        shares: BTreeMap::from([(account(1), 20), (account(2), 30), (account(3), 50)]),
        beneficiaries: (1..4).map(|seed| (account(seed), account(seed))).collect(),
    };
    let mut accrued = vec![
        custody(binding, 18, state),
        record(
            18,
            validation_fee_reward_state_key(binding, "Allocation/0").unwrap(),
            FeeEvidencePayloadV1::RewardAllocationSource(allocation.clone()),
        ),
        record(
            18,
            validation_fee_exposure_page_key(binding, period, &account(1), 0).unwrap(),
            FeeEvidencePayloadV1::RewardExposure(page),
        ),
        record(
            18,
            validation_fee_entitlement_key(binding, 0, &account(1), 0).unwrap(),
            FeeEvidencePayloadV1::RewardEntitlement(entitlement),
        ),
    ];
    accrued.extend((1..4).map(|seed| alias(binding, 18, seed, seed)));
    state.reserved_xor = 0;
    state.next_claim = 3;
    let mut claimed = vec![
        custody(binding, 19, state),
        // Reattaching the same original receipt cannot allocate or reserve again.
        record(
            19,
            validation_fee_reward_state_key(binding, "Allocation/0").unwrap(),
            FeeEvidencePayloadV1::RewardAllocationSource(allocation),
        ),
    ];
    for (sequence, beneficiary, owner, number, amount) in
        [(0, 1, 1, 0, 20), (1, 2, 8, 1, 30), (2, 3, 3, 0, 50)]
    {
        claimed.push(record(
            19,
            validation_fee_reward_state_key(binding, &format!("Claim/{sequence}")).unwrap(),
            FeeEvidencePayloadV1::RewardClaim(ValidationFeeRewardClaim {
                beneficiary_id: account(beneficiary),
                beneficiary_revision: number,
                sequence,
                account_id: account(owner),
                xor_minor: amount,
                claimed_at_height: 19,
                claimed_at_ms: NOW + 3,
                lifecycle_seal: seal,
            }),
        ));
        claimed.push(alias(binding, 19, owner, beneficiary));
        claimed.push(revision(binding, 19, beneficiary, beneficiary, None, 0));
    }
    claimed.push(alias(binding, 19, 2, 2));
    claimed.push(revision(binding, 19, 2, 8, Some(2), 1));
    vec![opening, converted, accrued, claimed]
}

/// Credit the newest page at height 18 and its predecessor before the claims at 19.
pub(super) fn two_page_vectors(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
) -> Vec<Vec<FeeEvidenceRecordV1>> {
    use FeeEvidencePayloadV1::*;
    let mut blocks = vectors(binding);
    for row in blocks.iter_mut().flatten() {
        match &mut row.payload {
            RewardAllocation(a) | RewardAllocationSource(a) => {
                a.service_blocks.insert(account(1), 2);
            }
            RewardService(s) => {
                s.service_blocks.insert(account(1), 2);
            }
            _ => (),
        }
    }
    let mut previous = Vec::new();
    for row in &mut blocks[2] {
        match &mut row.payload {
            RewardExposure(page) => {
                previous.push(record(19, row.key.clone(), RewardExposure(page.clone())));
                page.page_index = 1;
                row.key = validation_fee_exposure_page_key(
                    binding,
                    page.earning_period_start_ms,
                    &page.validator,
                    1,
                )
                .unwrap();
            }
            RewardEntitlement(e) => {
                for amount in e.shares.values_mut() {
                    *amount /= 2;
                }
                let mut first = e.clone();
                first.recorded_at_height = 19;
                previous.push(record(19, row.key.clone(), RewardEntitlement(first)));
                e.page_index = 1;
                e.service_start = 1;
                e.service_end = 2;
                row.key = validation_fee_entitlement_key(binding, 0, &e.validator, 1).unwrap();
            }
            _ => (),
        }
    }
    blocks[3].extend(previous);
    blocks
}

// Independent three-leaf sparse-tree construction. All writes are genuinely
// included in the exact native finality commitment created by the public fixture.
fn siblings(writes: &[ExecKv], key: &[u8]) -> Vec<Hash> {
    let mut nodes: BTreeMap<[u8; 32], Hash> = writes
        .iter()
        .map(|write| {
            let path = Hash::new(&write.key);
            let value = Hash::new(&write.value);
            (
                path.into(),
                Hash::new_from_chunks(&[&[0], path.as_ref(), value.as_ref()]),
            )
        })
        .collect();
    let mut path: [u8; 32] = Hash::new(key).into();
    let empty = Hash::new([]);
    let mut result = Vec::new();
    for level in 0..256 {
        let bit = 255 - level;
        let byte = bit / 8;
        let mask = 1 << (bit % 8);
        let mut sibling = path;
        sibling[byte] ^= mask;
        result.push(nodes.get(&sibling).copied().unwrap_or(empty));
        let mut parents = BTreeMap::new();
        for (node, hash) in &nodes {
            let mut other = *node;
            other[byte] ^= mask;
            let right = node[byte] & mask != 0;
            if right && nodes.contains_key(&other) {
                continue;
            }
            let other_hash = nodes.get(&other).copied().unwrap_or(empty);
            let (left, right) = if right {
                (other_hash, *hash)
            } else {
                (*hash, other_hash)
            };
            let mut parent = *node;
            parent[byte] &= !mask;
            parents.insert(
                parent,
                Hash::new_from_chunks(&[&[1], left.as_ref(), right.as_ref()]),
            );
        }
        path[byte] &= !mask;
        nodes = parents;
    }
    result
}
pub(super) fn prefix() -> NativeFinalityFixture {
    prefix_at(15)
}

pub(super) fn prefix_at(height: u64) -> NativeFinalityFixture {
    let fixture = NativeFinalityFixture::start("automatic-reward-evidence");
    certify_prefix(fixture, height)
}

/// The label selects the finality instance. Use a distinct signed genesis time
/// to select a different network as well (the ordinary fixture starts at 1 ms).
pub(super) fn foreign_prefix(height: u64) -> NativeFinalityFixture {
    let fixture = NativeFinalityFixture::start_at("foreign-reward-evidence", 2);
    certify_prefix(fixture, height)
}

fn certify_prefix(mut fixture: NativeFinalityFixture, height: u64) -> NativeFinalityFixture {
    while fixture.latest().height() < height {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        fixture.certify(block);
    }
    fixture
}
pub(super) fn prove(
    fixture: NativeFinalityFixture,
    records: Vec<Vec<FeeEvidenceRecordV1>>,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let binding = binding(&fixture.network_id());
    prove_with_blocks(
        fixture,
        records,
        &binding,
        NativeFinalityFixture::block_with_submitted_work,
    )
}

/// Certify caller-selected signed work and synthetic results against the supplied policy.
pub(super) fn prove_with_blocks(
    fixture: NativeFinalityFixture,
    records: Vec<Vec<FeeEvidenceRecordV1>>,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    build: impl FnMut(&NativeFinalityFixture, BlockHeader) -> SignedBlock,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let registry = registry(binding, 15);
    let history = records
        .into_iter()
        .enumerate()
        .map(|(index, records)| (NOW + index as u64, registry.clone(), records));
    prove_history(fixture, history, build)
}

/// Certify the original policy and records at each synthetic ledger timestamp.
pub(super) fn prove_history(
    mut fixture: NativeFinalityFixture,
    history: impl IntoIterator<Item = (u64, ValidationFeePolicyRegistryV1, Vec<FeeEvidenceRecordV1>)>,
    mut build: impl FnMut(&NativeFinalityFixture, BlockHeader) -> SignedBlock,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let mut blocks = Vec::new();
    let mut checkpoint = None;
    for (at_ms, registry, mut records) in history {
        let height = fixture.latest().height() + 1;
        records.push(record(
            height,
            "native_fee_registry_v1".parse().unwrap(),
            FeeEvidencePayloadV1::PolicyRegistry(registry.clone()),
        ));
        records.sort_by(|a, b| a.key.cmp(&b.key));
        let snapshot = FeeEvidenceSnapshotV1::from_records(height, &records).unwrap();
        let policy =
            ValidationFeePolicySnapshotCommitmentV1::from_registry(height, at_ms, Some(&registry));
        let lane = SumeragiLaneStateCommitment::from_state(
            fixture.network_id(),
            height,
            &SumeragiLaneState::default(),
        )
        .unwrap();
        let writes = vec![
            ExecKv {
                key: FEE_EVIDENCE_WITNESS_KEY_V1.to_vec(),
                value: norito::encode_canonical(&snapshot).unwrap(),
            },
            ExecKv {
                key: VALIDATION_FEE_POLICY_WITNESS_KEY_V1.to_vec(),
                value: norito::encode_canonical(&policy).unwrap(),
            },
            ExecKv {
                key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
                value: norito::encode_canonical(&lane).unwrap(),
            },
        ];
        let evidence = FeeEvidenceBlockProofV1 {
            snapshot_witness: FeeEvidenceWitnessProofV1 {
                key: writes[0].key.clone(),
                value: writes[0].value.clone(),
                siblings: siblings(&writes, &writes[0].key),
            },
            records,
        };
        let policy_witness = ValidationFeePolicyWitnessProofV1 {
            key: writes[1].key.clone(),
            value: writes[1].value.clone(),
            siblings: siblings(&writes, &writes[1].key),
        };
        let mut header = fixture.next_header();
        header.creation_time_ms = at_ms;
        let block = build(&fixture, header);
        let finality = fixture.certify_with_witness(
            block,
            &ExecWitness {
                writes,
                ..Default::default()
            },
        );
        let root = finality
            .decode_checked(fixture.verifier().root_scope().into())
            .unwrap()
            .execution()
            .ordinary_writes_root;
        assert!(evidence.verify(root));
        assert!(policy_witness.verify(root));
        if checkpoint.is_none() {
            checkpoint = Some(fixture.checkpoint());
        }
        blocks.push(FeeEvidenceFinalizedBlockV1 {
            finality,
            evidence,
            policy_witness,
            registry: Some(registry.clone()),
        });
    }
    let anchor = FeeEvidenceTrustAnchorV1 {
        network_id: fixture.network_id(),
        opening_checkpoint: checkpoint.unwrap(),
        closing_height: fixture.latest().height(),
        closing_block_hash: fixture.latest().block_header.hash(),
    };
    (FeeEvidenceWindowProofV1 { version: 1, blocks }, anchor)
}
/// Split one window into consecutive windows that share the blocks at these inner indices.
pub(super) fn split(
    proof: &FeeEvidenceWindowProofV1,
    boundaries: &[usize],
) -> Vec<FeeEvidenceWindowProofV1> {
    let mut opening = 0;
    boundaries
        .iter()
        .copied()
        .chain([proof.blocks.len() - 1])
        .map(|closing| {
            let blocks = proof.blocks[opening..=closing].to_vec();
            opening = closing;
            FeeEvidenceWindowProofV1 { version: 1, blocks }
        })
        .collect()
}
/// Advance the independent checkpoint by one certified block and repin the suffix.
pub(super) fn advance_opening(
    proof: &FeeEvidenceWindowProofV1,
    anchor: &FeeEvidenceTrustAnchorV1,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let mut verifier =
        iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier::from_trusted_checkpoint(
            &anchor.opening_checkpoint,
            &anchor.network_id,
            anchor.opening_checkpoint.chain_id(),
        )
        .unwrap();
    verifier.verify(&proof.blocks[1].finality).unwrap();
    let later_anchor = FeeEvidenceTrustAnchorV1 {
        opening_checkpoint: verifier
            .export_checkpoint(&proof.blocks[1].finality)
            .unwrap(),
        ..anchor.clone()
    };
    let remaining = FeeEvidenceWindowProofV1 {
        version: 1,
        blocks: proof.blocks[1..].to_vec(),
    };
    (remaining, later_anchor)
}
