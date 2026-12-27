//! Exact selected graph demand, immutable source retry and canonical authority parity.

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    sumeragi_lanes::{SumeragiLaneMember, SumeragiLaneRecord, SumeragiLaneState},
};
use iroha_model_base::{peer::PeerId, topology::DataSpaceId};
use norito::codec::Encode;

use super::*;

fn record() -> (NetworkId, SumeragiLaneRecord) {
    record_for(Algorithm::BlsNormal)
}

fn record_for(algorithm: Algorithm) -> (NetworkId, SumeragiLaneRecord) {
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"original prepaid lane authority",
    )));
    let mut members = (1..=4)
        .map(|seed| {
            let key = KeyPair::try_from_seed(vec![seed; 32], algorithm).unwrap();
            SumeragiLaneMember {
                peer: PeerId::new(key.public_key().clone()),
                pop: iroha_crypto::consensus_pop_prove(key.private_key()).unwrap(),
            }
        })
        .collect::<Vec<_>>();
    members.sort_by(|a, b| a.peer.cmp(&b.peer));
    let mut record = SumeragiLaneRecord {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        lane: LaneId::new(7),
        dataspace: DataSpaceId::new(11),
        incarnation: [17; 32],
        params: iroha_data_model::parameter::system::SumeragiParameters::default(),
        committee: members,
        created_at: 20,
        active_from: 22,
        closing: None,
        anchor_freshness: 16,
        merged: SumeragiLaneFrontier::default(),
        merged_at: 22,
        rescued: 0,
    };
    record.merged = SumeragiLaneFrontier {
        height: 0,
        block_hash: crate::sumeragi::lanes::lane_genesis_hash(&network, &record).0,
        result: crate::sumeragi::lanes::lane_genesis_result(&record).0,
    };
    (network, record)
}
fn source(
    network: NetworkId,
    record: &SumeragiLaneRecord,
    budget: &AllocationBudget,
) -> LanePayload {
    let state = SumeragiLaneState {
        lanes: vec![record.clone()],
        ..SumeragiLaneState::default()
    };
    let encoded = state.encode();
    let mut bytes = ChargedBuffer::new(encoded.len(), budget).unwrap();
    bytes.append(&encoded).unwrap();
    // Only this private fixture can select raw bytes directly. Production LanePayload is
    // constructed exclusively from an independently authenticated original receipt/write root.
    LanePayload {
        bytes,
        range: 0..encoded.len(),
        delta_range: encoded.len()..encoded.len(),
        network,
        height: record.created_at,
        carrier: HashOf::from_untyped_unchecked(Hash::new(b"original creation carrier")),
    }
}

#[test]
fn selected_authority_matches_existing_creation_context_and_exact_original_credentials() {
    assert_selected_authority(Algorithm::BlsNormal);
}

#[test]
fn selected_authority_recovers_the_exact_mldsa_committee_and_proofs() {
    assert_selected_authority(Algorithm::MlDsa);
}

fn assert_selected_authority(algorithm: Algorithm) {
    let (network, record) = record_for(algorithm);
    let encoded = record.encode();
    let raw = RawAuthority::parse(&encoded).unwrap();
    assert_eq!(raw.context().unwrap().0, record.merged.result);
    assert_eq!(raw.frontier().unwrap(), record.merged);
    assert_eq!(
        raw.params,
        crate::sumeragi::schedule::ChainParamsRecord::from_parameters(&record.params)
    );
    let expected = crate::sumeragi::lanes::lane_height_config(&record).unwrap();
    let budget = AllocationBudget::new(1 << 20);
    let source = source(network, &record, &budget);
    let held = budget.reserved_bytes();
    let demand = raw.demand().unwrap().with_shell().unwrap().bytes;
    let owner = LaneAuthorityRead::new(source, record.incarnation)
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("selected original authority: {error}"));
    assert_eq!(owner.config(), &expected);
    assert_eq!(owner.lane(), record.lane);
    assert!(owner.belongs_to(&budget));
    assert_eq!(budget.reserved_bytes(), held + demand);
    let mut index = 0;
    owner
        .visit_members(|suite, key, pop| {
            assert_eq!(suite, algorithm);
            assert_eq!(
                key,
                record.committee[index]
                    .peer
                    .public_key()
                    .try_to_bytes()
                    .unwrap()
                    .1
            );
            assert_eq!(pop, record.committee[index].pop);
            index += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(index, record.committee.len());
    let crypto = crate::sumeragi::crypto::BlsCrypto::new();
    // An exhausted original pool defers the lookup before any member key is admitted.
    let full = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    let refused =
        crate::sumeragi::runtime_availability::admit_lane_authority(&crypto, &owner, &budget);
    assert!(
        matches!(
            refused,
            Err(crate::execution_attempt::ExecutionAttemptError::Deferred(_))
        ),
        "HC1048 lane member keys must be charged to the original pool"
    );
    assert_eq!(crypto.admitted_len(), 0);
    drop(full);
    crate::sumeragi::runtime_availability::admit_lane_authority(&crypto, &owner, &budget).unwrap();
    assert_eq!(budget.reserved_bytes(), held + demand);
    for (selected, original) in owner
        .config()
        .committee
        .members()
        .iter()
        .zip(&record.committee)
    {
        assert!(crypto.is_admitted(selected));
        assert_eq!(
            &crate::sumeragi::crypto::iroha_key(selected).unwrap(),
            original.peer.public_key()
        );
    }
    drop(owner);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn original_roster_rejects_mixed_suites_and_invalid_pop_without_partial_admission() {
    let (_, mut mixed) = record();
    mixed.committee[3] = record_for(Algorithm::MlDsa).1.committee.remove(0);
    assert!(matches!(
        RawAuthority::parse(&mixed.encode()),
        Err(LanePayloadError::Source)
    ));

    for algorithm in [Algorithm::BlsNormal, Algorithm::MlDsa] {
        let (network, mut record) = record_for(algorithm);
        // Commit the damaged last proof to the creation context. Recovery must
        // still independently validate it before publishing any admitted key.
        record.committee[3].pop[0] ^= 1;
        record.merged.result = crate::sumeragi::lanes::lane_genesis_result(&record).0;
        let budget = AllocationBudget::new(1 << 20);
        let owner = LaneAuthorityRead::new(source(network, &record, &budget), record.incarnation)
            .complete(&budget)
            .unwrap_or_else(|(_, error)| panic!("selected original authority: {error}"));
        let crypto = crate::sumeragi::crypto::BlsCrypto::new();
        assert!(
            crate::sumeragi::runtime_availability::admit_lane_authority(&crypto, &owner, &budget)
                .is_err()
        );
        assert_eq!(crypto.admitted_len(), 0);
        drop(owner);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

#[test]
fn selected_authority_preserves_all_current_parameter_coordinates_and_original_context() {
    use std::num::{NonZeroU32, NonZeroU64};

    let (network, mut record) = record();
    record.params = iroha_data_model::parameter::system::SumeragiParameters {
        block_cadence_ms: NonZeroU64::new(1_001).unwrap(),
        max_clock_drift_ms: 123,
        due_work_max_lag_ms: NonZeroU64::new(65_432).unwrap(),
        key_activation_lead_blocks: 71,
        key_overlap_grace_blocks: 73,
        key_expiry_grace_blocks: 79,
        key_allowed_algorithms: vec![Algorithm::BlsNormal],
        payload_retry_interval_ms: NonZeroU64::new(6_001).unwrap(),
        exec_budget_ms: NonZeroU64::new(4_001).unwrap(),
        apply_budget_ms: NonZeroU64::new(1_003).unwrap(),
        max_block_bytes: NonZeroU32::new(8 * 1024 * 1024).unwrap(),
        epoch_length_blocks: NonZeroU64::new(3_691).unwrap(),
        demotion_window: NonZeroU64::new(131).unwrap(),
    };
    record.params.validate_clock_policy().unwrap();
    record.merged.result = crate::sumeragi::lanes::lane_genesis_result(&record).0;
    let encoded = record.encode();
    let decoded =
        <SumeragiLaneRecord as norito::codec::DecodeAll>::decode_all(&mut encoded.as_slice())
            .unwrap();
    assert_eq!(decoded, record);
    let raw = RawAuthority::parse(&encoded).unwrap();
    assert_eq!(
        raw.params,
        crate::sumeragi::schedule::ChainParamsRecord::from_parameters(&record.params)
    );
    assert_eq!(raw.demotion_window, record.params.demotion_window.get());
    assert_eq!(raw.context().unwrap().0, record.merged.result);
    assert_eq!(raw.frontier().unwrap(), record.merged);

    // The clock policy stays authenticated even though it is not a ChainParams field.
    let mut changed = record.clone();
    changed.params.due_work_max_lag_ms = NonZeroU64::new(65_433).unwrap();
    let changed_bytes = changed.encode();
    let changed_raw = RawAuthority::parse(&changed_bytes).unwrap();
    assert_eq!(changed_raw.params, raw.params);
    assert_eq!(
        changed_raw.context().unwrap(),
        crate::sumeragi::lanes::lane_genesis_result(&changed)
    );
    assert_ne!(changed_raw.context().unwrap(), raw.context().unwrap());

    let expected = crate::sumeragi::lanes::lane_height_config(&record).unwrap();
    let budget = AllocationBudget::new(1 << 20);
    let source = source(network, &record, &budget);
    let original = source.bytes.as_slice().as_ptr();
    let held = budget.reserved_bytes();
    let demand = raw.demand().unwrap().with_shell().unwrap().bytes;
    let owner = LaneAuthorityRead::new(source, record.incarnation)
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("selected current parameter authority: {error}"));
    assert_eq!(owner.config(), &expected);
    assert_eq!(owner.demotion_window(), record.params.demotion_window.get());
    assert_eq!(owner.source.bytes.as_slice().as_ptr(), original);
    assert!(owner.belongs_to(&budget));
    assert_eq!(budget.reserved_bytes(), held + demand);
    drop(owner);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn selected_authority_requires_exact_current_parameter_field_count() {
    use crate::query::native_receipts::lane_payload::select::fields;

    // Only construct malformed fixtures here: production accepts the exact current layout.
    let encode_fields = |fields: &[&[u8]]| {
        let mut bytes = Vec::new();
        for field in fields {
            norito::core::write_len_with_flags(
                &mut bytes,
                u64::try_from(field.len()).unwrap(),
                norito::core::default_encode_flags(),
            )
            .unwrap();
            bytes.extend_from_slice(field);
        }
        bytes
    };
    let (_, record) = record();
    let encoded = record.encode();
    let current = fields::<13>(&encoded).unwrap();
    let parameters = fields::<13>(current[4]).unwrap();
    assert_eq!(encode_fields(&current), encoded);
    assert_eq!(encode_fields(&parameters), record.params.encode());
    RawAuthority::parse(&encoded).unwrap();

    let mut missing_clock_policy = parameters.to_vec();
    missing_clock_policy.remove(2);
    let mut extra_parameter = parameters.to_vec();
    extra_parameter.push(parameters[12]);
    for malformed in [missing_clock_policy, extra_parameter] {
        let parameter_bytes = encode_fields(&malformed);
        let mut altered = current;
        altered[4] = &parameter_bytes;
        assert!(matches!(
            RawAuthority::parse(&encode_fields(&altered)),
            Err(LanePayloadError::Codec(norito::Error::LengthMismatch))
        ));
    }
}

#[test]
fn selected_authority_refuses_before_graph_allocation_then_retries_same_source_at_exact_demand() {
    let (network, record) = record();
    let budget = AllocationBudget::new(1 << 20);
    let source = source(network, &record, &budget);
    let pointer = source.bytes.as_slice().as_ptr();
    let held = budget.reserved_bytes();
    let demand = RawAuthority::parse(&record.encode())
        .unwrap()
        .demand()
        .unwrap()
        .with_shell()
        .unwrap()
        .bytes;
    let read = LaneAuthorityRead::new(source, record.incarnation);
    let foreign = AllocationBudget::new(1 << 20);
    let (read, error) = read
        .complete(&foreign)
        .err()
        .expect("foreign source refused");
    assert!(matches!(error, LanePayloadError::Source));
    assert_eq!(foreign.reserved_bytes(), 0);
    budget.set_limit_bytes(held + demand - 1);
    let (read, error) = read
        .complete(&budget)
        .err()
        .expect("one byte under exact demand");
    assert!(error.is_local_refusal());
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(read.source.bytes.as_slice().as_ptr(), pointer);
    budget.set_limit_bytes(held + demand);
    let owner = read
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("same source retry: {error}"));
    assert_eq!(owner.source.bytes.as_slice().as_ptr(), pointer);
    assert_eq!(budget.reserved_bytes(), held + demand);
    budget.set_limit_bytes(0);
    assert_eq!(owner.config().committee.n(), 4);
    drop(owner);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn selected_authority_rejects_noncreation_or_changed_geometry_before_reserving_graph() {
    let (network, original) = record();
    for case in 0..7 {
        let mut record = original.clone();
        match case {
            0 => record.committee.swap(0, 1),
            1 => record.committee[1] = record.committee[0].clone(),
            2 => {
                record.committee.pop();
            }
            3 => record.closing = Some(record.created_at + 1),
            4 => record.merged.result = Hash::new(b"foreign creation result").into(),
            5 => record.active_from += 1,
            6 => record.da_layout.chunk_size_bytes = 0,
            _ => unreachable!(),
        }
        let budget = AllocationBudget::new(1 << 20);
        let source = source(network, &record, &budget);
        let held = budget.reserved_bytes();
        let (read, error) = LaneAuthorityRead::new(source, record.incarnation)
            .complete(&budget)
            .err()
            .expect("invalid independent creation authority");
        assert!(!error.is_local_refusal());
        assert_eq!(budget.reserved_bytes(), held);
        drop(read);
        assert_eq!(budget.reserved_bytes(), 0);
    }
    let budget = AllocationBudget::new(1 << 20);
    let mut source = source(network, &original, &budget);
    source.height += 1;
    let (read, error) = LaneAuthorityRead::new(source, original.incarnation)
        .complete(&budget)
        .err()
        .expect("newer carrier cannot substitute the original creation receipt");
    assert!(matches!(error, LanePayloadError::Source));
    drop(read);
    assert_eq!(budget.reserved_bytes(), 0);
}

fn custody_source(
    network: NetworkId,
    record: &SumeragiLaneRecord,
    row: Option<iroha_data_model::sumeragi_lanes::SumeragiLaneCustody>,
    height: u64,
    budget: &AllocationBudget,
) -> LanePayload {
    let state = SumeragiLaneState {
        lanes: (height == record.created_at)
            .then(|| record.clone())
            .into_iter()
            .collect(),
        custody: row.into_iter().collect(),
        ..SumeragiLaneState::default()
    };
    let encoded = state.encode();
    let mut bytes = ChargedBuffer::new(encoded.len(), budget).unwrap();
    bytes.append(&encoded).unwrap();
    LanePayload {
        bytes,
        range: 0..encoded.len(),
        delta_range: encoded.len()..encoded.len(),
        network,
        height,
        carrier: HashOf::from_untyped_unchecked(Hash::new(height.to_le_bytes())),
    }
}

#[test]
fn original_custody_binding_survives_retirement_and_rejects_later_tenure_or_policy_substitution() {
    use iroha_data_model::sumeragi_lanes::{
        SumeragiLaneCustody, SumeragiLaneSignerCustody, SumeragiLaneStakeBinding,
    };
    let (network, record) = record();
    let instance = Hash32([9; 32]);
    let original = SumeragiLaneCustody {
        lane: record.lane,
        incarnation: record.incarnation,
        instance: instance.0,
        created_at: record.created_at,
        merged: record.merged,
        signer_count: 4,
        signers: vec![SumeragiLaneSignerCustody {
            signer: 2,
            binding: SumeragiLaneStakeBinding {
                owner_lane: LaneId::SINGLE,
                validator: Hash::new(b"original account"),
                activation_height: 17,
                tenure: Hash::new(b"original registration and escrow"),
            },
        }]
        .try_into()
        .unwrap(),
        evidence_horizon: 7,
        slashing_delay: 3,
        retired_at: None,
    };
    let budget = AllocationBudget::new(1 << 20);
    let creation = custody_source(
        network,
        &record,
        Some(original.clone()),
        record.created_at,
        &budget,
    );
    let owner = LaneAuthorityRead::new(creation, record.incarnation)
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("original custody creation: {error}"));
    for case in 0..9 {
        let mut row = original.clone();
        row.retired_at = Some(30);
        row.merged = SumeragiLaneFrontier {
            height: 9_999,
            block_hash: [31; 32],
            result: [32; 32],
        };
        match case {
            0 => {}
            1 => row.instance[0] ^= 1,
            2 => row.created_at += 1,
            3 => row.signer_count = 7,
            4 => row.evidence_horizon += 1,
            5 => row.slashing_delay += 1,
            6 => row.retired_at = Some(41),
            7 => {
                let mut signer = row.signers.as_slice()[0];
                signer.binding.tenure = Hash::new(b"later registration and escrow");
                row.signers = vec![signer].try_into().unwrap();
            }
            8 => {
                row.signers =
                    iroha_data_model::sumeragi_lanes::SumeragiLaneCustodySigners::default()
            }
            _ => unreachable!(),
        }
        let source = custody_source(network, &record, Some(row), 40, &budget);
        let held = budget.reserved_bytes();
        let result = owner.validate_custody(&source, instance, Some((7, 3)), &budget);
        assert_eq!(result.is_ok(), case == 0, "case {case}");
        assert_eq!(
            budget.reserved_bytes(),
            held,
            "borrowed comparison allocates no graph"
        );
    }
    let foreign = AllocationBudget::new(1 << 20);
    let foreign_source = custody_source(network, &record, Some(original), 40, &foreign);
    let original_held = budget.reserved_bytes();
    let foreign_held = foreign.reserved_bytes();
    assert!(matches!(
        owner.validate_custody(&foreign_source, instance, Some((7, 3)), &budget),
        Err(LanePayloadError::Source)
    ));
    assert!(matches!(
        owner.validate_custody(&foreign_source, instance, Some((7, 3)), &foreign),
        Err(LanePayloadError::Source)
    ));
    assert_eq!(budget.reserved_bytes(), original_held);
    assert_eq!(foreign.reserved_bytes(), foreign_held);
    drop(foreign_source);
    assert_eq!(foreign.reserved_bytes(), 0);
    let reclaimed = custody_source(network, &record, None, 40, &budget);
    assert!(
        owner
            .validate_custody(&reclaimed, instance, Some((7, 3)), &budget)
            .is_ok(),
        "reclaimed original custody grants only historical storage authority"
    );
    assert!(
        reclaimed
            .custody_record(&record.incarnation)
            .unwrap()
            .is_none()
    );
    drop(reclaimed);
    drop(owner);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn native_ancestry_returns_the_exact_funded_authority_on_uncovered_subject_without_cloning() {
    use crate::sumeragi::lanes::evidence::{LaneAncestry, LaneAncestryError};
    let (network, record) = record();
    let budget = AllocationBudget::new(1 << 20);
    let input = source(network, &record, &budget);
    let pointer = input.bytes.as_slice().as_ptr();
    let authority = LaneAuthorityRead::new(input, record.incarnation)
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("original authority: {error}"));
    let held = budget.reserved_bytes();
    let genesis = authority.genesis();
    let window = record.params.demotion_window.get();
    budget.set_limit_bytes(0);
    let (authority, error) =
        LaneAncestry::new(Hash32([2; 32]), authority, genesis, genesis, 2, window)
            .err()
            .expect("an uncovered native parent retains its original owner");
    assert_eq!(error, LaneAncestryError::Uncovered);
    assert_eq!(authority.source.bytes.as_slice().as_ptr(), pointer);
    assert_eq!(budget.reserved_bytes(), held);
    let cursor = LaneAncestry::new(Hash32([2; 32]), authority, genesis, genesis, 1, window)
        .unwrap_or_else(|(_, error)| panic!("original genesis selection: {error}"));
    assert_eq!(cursor.config().committee.n(), 4);
    assert_eq!(cursor.next_height(), None);
    assert_eq!(budget.reserved_bytes(), held);
    drop(cursor);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn selected_authority_copy_prepays_second_graph_in_original_pool_and_refunds_exactly() {
    let (network, record) = record();
    let budget = AllocationBudget::new(1 << 20);
    let source = source(network, &record, &budget);
    let source_pointer = source.bytes.as_slice().as_ptr();
    let source_bytes = budget.reserved_bytes();
    let demand = RawAuthority::parse(&record.encode())
        .unwrap()
        .demand()
        .unwrap();
    let shared = demand.with_shell().unwrap().bytes;
    let demand = demand.bytes;
    let owner = LaneAuthorityRead::new(source, record.incarnation)
        .complete(&budget)
        .unwrap_or_else(|(_, error)| panic!("original authority: {error}"));
    let original_epoch = std::ptr::from_ref(owner.config().epoch.as_ref());
    let held = source_bytes + shared;
    assert_eq!(budget.reserved_bytes(), held);
    let foreign = AllocationBudget::new(1 << 20);
    assert!(matches!(
        owner.copy_config(&foreign),
        Err(LanePayloadError::Source)
    ));
    assert_eq!(foreign.reserved_bytes(), 0);
    budget.set_limit_bytes(held + demand - 1);
    let error = owner
        .copy_config(&budget)
        .err()
        .expect("one byte below second graph");
    assert!(error.is_local_refusal());
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(owner.source.bytes.as_slice().as_ptr(), source_pointer);
    assert_eq!(
        std::ptr::from_ref(owner.config().epoch.as_ref()),
        original_epoch
    );
    budget.set_limit_bytes(held + demand);
    let copy = owner.copy_config(&budget).unwrap();
    assert!(copy.belongs_to(&budget));
    assert_eq!(copy.get(), owner.config());
    assert_ne!(
        std::ptr::from_ref(copy.get().epoch.as_ref()),
        original_epoch
    );
    assert_eq!(budget.reserved_bytes(), held + demand);
    drop(copy);
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(owner.source.bytes.as_slice().as_ptr(), source_pointer);
    drop(owner);
    assert_eq!(budget.reserved_bytes(), 0);
}
