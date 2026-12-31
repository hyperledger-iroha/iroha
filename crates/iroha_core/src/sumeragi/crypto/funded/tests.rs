//! Exact original-pool credential custody; these fixtures grant no source authority.

use super::*;
use crate::test_allocations::{allocations_during, refuse_one_layout_during};
use iroha_allocation::{ChargedBufferFromChargeError, release::ReleaseRegistration};
use iroha_crypto::bls_normal_pop_prove;
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::types::EpochId;
use std::{
    future::Future as _,
    pin::Pin,
    task::{Context, Waker},
};

fn fixture() -> (Vec<ValidatorCommitteeMemberV1>, Vec<KeyPairSigner>) {
    let pairs: Vec<_> = (31..35)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect();
    let members = pairs
        .iter()
        .map(|pair| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(pair.public_key().clone()),
            proof_of_possession: bls_normal_pop_prove(pair.private_key()).unwrap(),
        })
        .collect();
    let signers = pairs
        .iter()
        .map(|pair| KeyPairSigner::new(pair).unwrap())
        .collect();
    (members, signers)
}
fn message(view: u64) -> Vec<u8> {
    iroha_sumeragi::preimage::vote_preimage(
        iroha_sumeragi::message::VoteKind::Commit,
        &Hash32([0x42; 32]),
        &EpochId {
            epoch: 7,
            context: Hash32([0x51; 32]),
        },
        7,
        view,
        &Hash32([1; 32]),
        &Hash32([2; 32]),
    )
}
fn observed<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    let mut result = None;
    let count = allocations_during(|| result = Some(operation()));
    (result.unwrap(), count)
}

#[test]
fn complete_committee_graph_prepaid_once_and_verification_allocates_nothing() {
    let (members, signers) = fixture();
    let (demand, planning_allocations) =
        observed(|| FundedBlsCommittee::allocation_demand(&members).unwrap());
    assert_eq!(planning_allocations, 0);
    let budget = AllocationBudget::new(demand);
    let (owned, allocations) = observed(|| FundedBlsCommittee::admit(&members, &budget).unwrap());
    assert_eq!(
        allocations,
        members.len() + 2,
        "only exact compact keys, credential array and original pairing backing"
    );
    assert_eq!(budget.reserved_bytes(), demand);
    assert!(owned.belongs_to(&budget));
    assert!(!owned.belongs_to(&AllocationBudget::new(demand)));
    let pointers: Vec<_> = owned
        .credentials
        .as_slice()
        .iter()
        .map(|key| key.verified.bls().expect("BLS fixture").payload().as_ptr())
        .collect();
    let keys: Vec<_> = signers.iter().map(Signer::public_key).collect();
    let preimage = message(1);
    let shares: Vec<_> = signers
        .iter()
        .map(|signer| signer.sign(&preimage).unwrap())
        .collect();
    let aggregate = BlsCrypto::new().aggregate(&shares).unwrap();
    // Source deletion cannot retire the privately retained credential graph.
    drop(members);
    // Core enables parking_lot's thread-local deadlock tracker. Initialize that
    // instrumentation with an unrelated lock, leaving the first crypto verification cold.
    drop(parking_lot::Mutex::new(()).lock());
    let (verdict, verification_allocations) =
        observed(|| owned.verify_aggregate(&keys, &preimage, &aggregate));
    assert!(verdict);
    assert_eq!(verification_allocations, 0);
    assert_eq!(budget.reserved_bytes(), demand);
    for (credential, original) in owned.credentials.as_slice().iter().zip(pointers) {
        assert_eq!(
            credential
                .verified
                .bls()
                .expect("BLS fixture")
                .payload()
                .as_ptr(),
            original
        );
        assert!(credential.charge.belongs_to(&budget));
    }
    drop(owned);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn full_pool_refusal_keeps_original_release_and_fresh_retry_uses_same_source() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let waiter_bytes = ReleaseRegistration::allocation_layout().size();
    let budget = AllocationBudget::new(demand + waiter_bytes);
    let mut reserved = budget.try_reserve_bytes(waiter_bytes).unwrap();
    let mut registration = ReleaseRegistration::from_reservation(&mut reserved).unwrap();
    drop(reserved);
    let held = budget.try_reserve_bytes(demand).unwrap();
    let (failure, allocations) =
        observed(|| FundedBlsCommittee::admit(&members, &budget).err().unwrap());
    assert_eq!(
        allocations, 0,
        "capacity refusal precedes every candidate physical allocation"
    );
    let CommitteeAdmissionError::Admission(AllocationRefusal::Capacity {
        release,
        requested_bytes,
        ..
    }) = failure
    else {
        panic!("original capacity refusal required")
    };
    assert_eq!(requested_bytes, demand);
    let mut wait = release.wait_for_release(&mut registration);
    let mut context = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut wait).poll(&mut context).is_pending());
    let unrelated = AllocationBudget::new(demand);
    drop(unrelated.try_reserve_bytes(demand).unwrap());
    assert!(Pin::new(&mut wait).poll(&mut context).is_pending());
    assert_eq!(budget.reserved_bytes(), demand + waiter_bytes);
    drop(held);
    assert!(Pin::new(&mut wait).poll(&mut context).is_ready());
    drop(wait);
    let retry = FundedBlsCommittee::admit(&members, &budget).unwrap();
    assert!(
        retry
            .lookup(signers[0].public_key())
            .unwrap()
            .proof_of_possession_matches(&members[0].proof_of_possession)
    );
    drop(retry);
    drop(registration);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn complete_original_reservation_is_split_without_reacquisition_or_foreign_pool() {
    let (members, _) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand + 13);
    let other = AllocationBudget::new(demand + 13);
    let mut reservation = budget.try_reserve_bytes(demand + 13).unwrap();
    let (failure, allocations) = observed(|| {
        FundedBlsCommittee::from_reservation(&members, &other, &mut reservation)
            .err()
            .unwrap()
    });
    assert!(matches!(failure, CommitteeAdmissionError::ForeignPool));
    assert_eq!(allocations, 0);
    assert_eq!(reservation.remaining_bytes(), demand + 13);
    let owned = FundedBlsCommittee::from_reservation(&members, &budget, &mut reservation).unwrap();
    assert_eq!(
        budget.reserved_bytes(),
        demand + 13,
        "no second pool acquisition or double charge"
    );
    assert_eq!(reservation.remaining_bytes(), 13);
    assert!(owned.belongs_to(&budget));
    drop(owned);
    assert_eq!(budget.reserved_bytes(), 13);
    drop(reservation);
    assert_eq!(budget.reserved_bytes(), 0);
    let mut short = budget.try_reserve_bytes(demand - 1).unwrap();
    let (failure, allocations) = observed(|| {
        FundedBlsCommittee::from_reservation(&members, &budget, &mut short)
            .err()
            .unwrap()
    });
    assert!(matches!(failure, CommitteeAdmissionError::Reservation(_)));
    assert_eq!(allocations, 0);
    assert_eq!(short.remaining_bytes(), demand - 1);
}

#[test]
fn changed_late_pop_refuses_exact_member_and_preserves_original_credential() {
    let (mut members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand * 2);
    let original = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let key = signers[3].public_key();
    let original_pointer = original.lookup(key).unwrap().payload().as_ptr();
    let proof = members[3].proof_of_possession.clone();
    members[3].proof_of_possession[10] ^= 0x80;
    let failure = FundedBlsCommittee::admit(&members, &budget).err().unwrap();
    assert!(matches!(
        failure,
        CommitteeAdmissionError::Proof { index: 3, .. }
    ));
    assert_eq!(
        budget.reserved_bytes(),
        demand,
        "all rejected candidate backing retired"
    );
    let retained = original.lookup(key).unwrap();
    assert_eq!(retained.payload().as_ptr(), original_pointer);
    assert!(retained.proof_of_possession_matches(&proof));
    assert!(!retained.proof_of_possession_matches(&members[3].proof_of_possession));
    members[3].proof_of_possession = proof;
    let retry = FundedBlsCommittee::admit(&members, &budget).unwrap();
    drop(retry);
    assert_eq!(budget.reserved_bytes(), demand);
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn retained_relations_admit_rotated_committees_with_original_custody_and_verdicts() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand * 2);
    let first = FundedBlsCommittee::admit(&members, &budget).unwrap();
    // Rotate one member: three exact retained relations and one fresh verification.
    let rotated_pair = KeyPair::from_seed(vec![77; 32], Algorithm::BlsNormal);
    let mut rotated = members.clone();
    rotated[1] = ValidatorCommitteeMemberV1 {
        validator: PeerId::new(rotated_pair.public_key().clone()),
        proof_of_possession: bls_normal_pop_prove(rotated_pair.private_key()).unwrap(),
    };
    let mut rotated_signers: Vec<_> = signers.iter().collect();
    let rotated_signer = KeyPairSigner::new(&rotated_pair).unwrap();
    rotated_signers[1] = &rotated_signer;
    for committee_members in [&members, &rotated] {
        let signers = if std::ptr::eq(committee_members, &members) {
            signers.iter().collect::<Vec<_>>()
        } else {
            rotated_signers.clone()
        };
        let (second, allocations) =
            observed(|| FundedBlsCommittee::admit(committee_members, &budget).unwrap());
        assert_eq!(allocations, committee_members.len() + 2);
        assert!(second.belongs_to(&budget));
        let keys: Vec<_> = signers.iter().map(|signer| signer.public_key()).collect();
        let preimage = message(3);
        let shares: Vec<_> = signers
            .iter()
            .map(|signer| signer.sign(&preimage).unwrap())
            .collect();
        let aggregate = BlsCrypto::new().aggregate(&shares).unwrap();
        assert!(second.verify_aggregate(&keys, &preimage, &aggregate));
        assert!(!second.verify_aggregate(&keys, &message(4), &aggregate));
        drop(second);
        assert_eq!(budget.reserved_bytes(), demand);
    }
    // A retained key with another member's proof still fails at its original position.
    let mut swapped = members.clone();
    swapped[2].proof_of_possession = members[0].proof_of_possession.clone();
    assert!(matches!(
        FundedBlsCommittee::admit(&swapped, &budget).err().unwrap(),
        CommitteeAdmissionError::Proof { index: 2, .. }
    ));
    assert_eq!(budget.reserved_bytes(), demand);
    drop(first);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn partial_key_credential_and_complete_unwinds_refund_only_retired_candidate() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand * 2);
    let original = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let pointer = original
        .lookup(signers[0].public_key())
        .unwrap()
        .payload()
        .as_ptr();
    for stage in [
        Checkpoint::Pairing,
        Checkpoint::CredentialBacking,
        Checkpoint::Complete,
    ]
    .into_iter()
    .chain(
        (0..members.len())
            .flat_map(|index| [Checkpoint::Key(index), Checkpoint::Credential(index)]),
    ) {
        UNWIND_AT.with(|selected| selected.set(Some(stage)));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _candidate = FundedBlsCommittee::admit(&members, &budget).unwrap();
        }));
        assert!(failed.is_err());
        assert!(
            UNWIND_AT.with(|selected| selected.get().is_none()),
            "actual partial allocation stage reached"
        );
        assert_eq!(
            budget.reserved_bytes(),
            demand,
            "partial construction cannot leak original credit"
        );
        assert_eq!(
            original
                .lookup(signers[0].public_key())
                .unwrap()
                .payload()
                .as_ptr(),
            pointer
        );
    }
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn physical_key_refusal_refunds_candidate_and_retains_typed_cause() {
    let (members, _) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let layout = members[0]
        .validator
        .public_key()
        .retained_allocation_layout();
    let (result, observed) =
        refuse_one_layout_during(layout, || FundedBlsCommittee::admit(&members, &budget));
    assert!(observed);
    assert!(
        matches!(result, Err(CommitteeAdmissionError::KeyAllocation(PublicKeyAllocationError::Allocation(ChargedBufferFromChargeError::Allocator { layout: actual }))) if actual == layout)
    );
    assert_eq!(budget.reserved_bytes(), 0);
    drop(FundedBlsCommittee::admit(&members, &budget).unwrap());
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn every_compact_key_allocation_failure_retires_only_candidate_custody() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand * 2);
    let original = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let pointer = original
        .lookup(signers[0].public_key())
        .unwrap()
        .payload()
        .as_ptr();
    for (index, member) in members.iter().enumerate() {
        let layout = member.validator.public_key().retained_allocation_layout();
        let (result, observed) =
            refuse_key_allocation_at(index, || FundedBlsCommittee::admit(&members, &budget));
        assert!(observed);
        let failure = result.err().unwrap();
        assert!(matches!(failure, CommitteeAdmissionError::KeyAllocation(
            PublicKeyAllocationError::Allocation(ChargedBufferFromChargeError::Allocator { layout: actual })
        ) if actual == layout));
        assert_eq!(budget.reserved_bytes(), demand);
        assert_eq!(
            original
                .lookup(signers[0].public_key())
                .unwrap()
                .payload()
                .as_ptr(),
            pointer
        );
    }
    let retried = FundedBlsCommittee::admit(&members, &budget).unwrap();
    assert!(retried.belongs_to(&budget));
    drop(retried);
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn physical_pairing_refusal_keeps_original_cause_and_source() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand * 2);
    let original = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let pointer = original
        .lookup(signers[0].public_key())
        .unwrap()
        .payload()
        .as_ptr();
    let layout = pairing_layout();
    let (result, observed) =
        refuse_one_layout_during(layout, || FundedBlsCommittee::admit(&members, &budget));
    assert!(observed, "actual pairing allocator was refused");
    let failure = result.err().expect("injected pairing failure");
    assert!(
        matches!(&failure, CommitteeAdmissionError::PhysicalAllocation(
            PairingBackingError::Allocator(original))
            if original.vec_reserve_error().is_some_and(|(_, actual)| actual == layout)),
        "HC940 physical pairing refusal must retain its original allocator cause and exact layout"
    );
    let CommitteeAdmissionError::PhysicalAllocation(failure) = failure else {
        unreachable!("asserted original pairing cause")
    };
    let deferred = ExecutionDeferred::from(failure);
    assert!(deferred.allocation_refusal().is_none());
    assert_eq!(
        deferred.reason(),
        ivm::error::ExecutionDeferral::AllocationUnavailable
    );
    assert!(
        deferred
            .allocator_refusal()
            .unwrap()
            .vec_reserve_error()
            .is_some()
    );
    assert_eq!(budget.reserved_bytes(), demand);
    assert_eq!(
        original
            .lookup(signers[0].public_key())
            .unwrap()
            .payload()
            .as_ptr(),
        pointer
    );
    let retry = FundedBlsCommittee::admit(&members, &budget).unwrap();
    assert!(retry.belongs_to(&budget));
    assert!(
        retry
            .lookup(signers[0].public_key())
            .unwrap()
            .proof_of_possession_matches(&members[0].proof_of_possession)
    );
    drop(retry);
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn unsupported_pairing_geometry_is_local_verifier_initialization_refusal() {
    let refused = ExecutionDeferred::from(PairingBackingError::Geometry { context_bytes: 0 });
    assert_eq!(
        refused.reason(),
        ivm::error::ExecutionDeferral::VerifierInitializationUnavailable
    );
    assert!(refused.allocation_refusal().is_none());
    assert!(refused.allocator_refusal().is_none());
    let error = CommitteeAdmissionError::PhysicalAllocation(PairingBackingError::Geometry {
        context_bytes: 0,
    });
    assert_eq!(
        error.to_string(),
        "the linked blst pairing context of 0 bytes is unsupported"
    );
    // The linked build is supported, so the real constructor never reaches this arm.
    assert_eq!(BlsCrypto::check_pairing_geometry(), Ok(()));
}

#[test]
fn physical_credential_backing_refusal_refunds_pairing_and_keeps_original_pool() {
    let (members, _) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let layout = Layout::array::<Credential>(members.len()).unwrap();
    let (result, observed) =
        refuse_one_layout_during(layout, || FundedBlsCommittee::admit(&members, &budget));
    assert!(observed);
    assert!(matches!(result, Err(CommitteeAdmissionError::Buffer(
        PrepaidBufferError::Allocation(iroha_allocation::ChargedBufferError::Allocator {
            requested_bytes
        })
    )) if requested_bytes == layout.size()));
    assert_eq!(budget.reserved_bytes(), 0);
    let retry = FundedBlsCommittee::admit(&members, &budget).unwrap();
    assert!(retry.belongs_to(&budget));
    drop(retry);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn funded_parent_workers_borrow_exact_committee_and_join_before_return() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let mut funded = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap(),
    );
    assert!(funded.availability_workers().is_none());
    let data = message(1);
    let other = message(2);
    let signature = signers[0].sign(&data).unwrap();
    let proposer = signers[0].public_key();
    let original = std::ptr::from_ref(funded.lookup(proposer).unwrap());
    funded.set_availability_pool(Some(Arc::clone(&pool)));
    budget.set_limit_bytes(0);
    let workers = funded.availability_workers().unwrap();
    let verifier: &dyn Crypto = &funded;
    assert!(std::ptr::addr_eq(verifier, workers));
    let mut payload =
        iroha_sumeragi::availability::PayloadBytes::from_untrusted(vec![9; 257]).unwrap();
    payload.admit(&AllocationBudget::new(4096)).unwrap();
    let digest = iroha_sumeragi::preimage::payload_hash(verifier, payload.as_slice());
    assert_eq!(funded.hash_payload(&payload), digest);
    assert_eq!(workers.hash_payload(&payload), digest);
    let seen = [const { AtomicUsize::new(0) }; 65];
    workers.for_each_row(seen.len(), &|index| {
        assert!(pool.current_thread_index().is_some());
        assert!(workers.availability_workers().is_none());
        let valid = index % 9 != 3;
        let bytes = if valid { &data } else { &other };
        assert_eq!(workers.verify(proposer, bytes, &signature), valid);
        seen[index].fetch_add(1, Ordering::Relaxed);
    });
    assert!(seen.iter().all(|count| count.load(Ordering::Relaxed) == 1));
    // The calling thread runs its own work while the pool visits the rows, and both are
    // finished on return. The receive below would time out if one waited for the other.
    let caller = std::thread::current().id();
    let (visited, first) = std::sync::mpsc::channel();
    let mut beside = 0;
    workers.for_each_row_beside(
        seen.len(),
        &|index| {
            assert!(pool.current_thread_index().is_some());
            seen[index].fetch_add(1, Ordering::Relaxed);
            visited.send(()).unwrap();
        },
        &mut || {
            assert_eq!(std::thread::current().id(), caller);
            first
                .recv_timeout(std::time::Duration::from_secs(60))
                .unwrap();
            beside += 1;
        },
    );
    assert_eq!(beside, 1);
    assert!(seen.iter().all(|count| count.load(Ordering::Relaxed) == 2));
    // A caller that is itself a pool worker submits nothing and does both in turn.
    assert!(pool.install(|| {
        let worker = std::thread::current().id();
        let mut ran = false;
        workers.for_each_row_beside(
            3,
            &|_| assert_eq!(std::thread::current().id(), worker),
            &mut || ran = true,
        );
        ran
    }));
    assert_eq!(budget.reserved_bytes(), demand);
    assert!(funded.belongs_to(&budget));
    assert_eq!(
        original,
        std::ptr::from_ref(funded.lookup(proposer).unwrap())
    );
    funded.set_availability_pool(None);
    assert!(funded.availability_workers().is_none());
    assert!(funded.verify(proposer, &data, &signature));
    drop(funded);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn funded_individual_verification_matches_fresh_key_parsing_without_allocating() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let funded = FundedBlsCommittee::admit(&members, &budget).unwrap();
    drop(members);
    budget.set_limit_bytes(0);
    let parser = BlsCrypto::new();
    let message_a = message(11);
    let message_b = message(12);
    let outsider =
        KeyPairSigner::new(&KeyPair::from_seed(vec![93; 32], Algorithm::BlsNormal)).unwrap();
    let invalid = PublicKey::new(vec![0; 48]).unwrap();
    let malformed = Signature([0xff; iroha_sumeragi::types::SIGNATURE_LEN]);
    for signer in signers.iter().chain([&outsider]) {
        let key = signer.public_key();
        let signature = signer.sign(&message_a).unwrap();
        let other = if key == signers[0].public_key() {
            signers[1].public_key()
        } else {
            signers[0].public_key()
        };
        assert_eq!(funded.lookup(key).is_some(), key != outsider.public_key());
        for (candidate, bytes, share, expected) in [
            (key, message_a.as_slice(), &signature, true),
            (key, message_b.as_slice(), &signature, false),
            (key, &[][..], &signature, false),
            (key, message_a.as_slice(), &malformed, false),
            (other, message_a.as_slice(), &signature, false),
            (&invalid, message_a.as_slice(), &signature, false),
        ] {
            assert_eq!(parser.verify(candidate, bytes, share), expected);
            assert_eq!(
                observed(|| funded.verify(candidate, bytes, share)),
                (expected, 0)
            );
        }
        // A mismatched point cannot authenticate a statement for a different key.
        assert!(!verify_individual(
            other,
            &message_a,
            &signature,
            funded.lookup(key)
        ));
        assert!(verify_individual(
            key,
            &message_a,
            &signature,
            funded.lookup(other)
        ));
        assert_eq!(budget.reserved_bytes(), demand);
    }
    drop(funded);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn shared_node_and_funded_kernels_preserve_grouped_and_invalid_verdicts() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let funded = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let node = BlsCrypto::new();
    node.admit_committee(
        members
            .iter()
            .map(|m| (m.validator.public_key(), m.proof_of_possession.as_slice())),
    )
    .unwrap();
    let keys: Vec<_> = signers.iter().map(Signer::public_key).collect();
    let a = message(1);
    let b = message(2);
    let shares: Vec<_> = signers
        .iter()
        .map(|signer| signer.sign(&a).unwrap())
        .collect();
    let aggregate = node.aggregate(&shares).unwrap();
    let pair = KeyPair::from_seed(vec![93; 32], Algorithm::BlsNormal);
    let unadmitted = KeyPairSigner::new(&pair).unwrap();
    for (selected, preimage, expected) in [
        (keys.as_slice(), a.as_slice(), true),
        (keys.as_slice(), b.as_slice(), false),
        (&keys[..3], a.as_slice(), false),
        (&[][..], a.as_slice(), false),
        (&[keys[0], keys[0]][..], a.as_slice(), false),
        (&[unadmitted.public_key()][..], a.as_slice(), false),
        (keys.as_slice(), &[][..], false),
    ] {
        assert_eq!(
            node.verify_aggregate(selected, preimage, &aggregate),
            expected
        );
        let (verdict, allocations) =
            observed(|| funded.verify_aggregate(selected, preimage, &aggregate));
        assert_eq!(verdict, expected);
        assert_eq!(allocations, 0);
    }
    let grouped = vec![
        (keys[..2].to_vec(), a.clone()),
        (keys[2..].to_vec(), b.clone()),
    ];
    let grouped_shares: Vec<_> = signers
        .iter()
        .enumerate()
        .map(|(i, s)| s.sign(if i < 2 { &a } else { &b }).unwrap())
        .collect();
    let combined = node.aggregate(&grouped_shares).unwrap();
    assert!(node.verify_aggregate_multi(&grouped, &combined));
    let (verdict, allocations) = observed(|| funded.verify_aggregate_multi(&grouped, &combined));
    assert!(verdict);
    assert_eq!(allocations, 0);
    let invalid = vec![(keys[..2].to_vec(), a.clone()), (keys[2..].to_vec(), a)];
    assert!(!node.verify_aggregate_multi(&invalid, &combined));
    let (verdict, allocations) = observed(|| funded.verify_aggregate_multi(&invalid, &combined));
    assert!(!verdict);
    assert_eq!(allocations, 0);
    assert_eq!(budget.reserved_bytes(), demand);
}

#[test]
fn shared_aggregation_refuses_invalid_shares_without_allocating_or_consuming_inputs() {
    let (members, signers) = fixture();
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let funded = FundedBlsCommittee::admit(&members, &budget).unwrap();
    let node = BlsCrypto::new();
    let preimage = message(1);
    let shares: Vec<_> = signers
        .iter()
        .map(|signer| signer.sign(&preimage).unwrap())
        .collect();
    let original = shares.clone();
    let expected = AggregateSignature(
        consensus::aggregate(shares.iter().map(|sig| sig.bls().unwrap())).unwrap(),
    );
    let keys: Vec<_> = signers.iter().map(Signer::public_key).collect();
    let mut identity = [0; iroha_sumeragi::types::SIGNATURE_LEN];
    identity[0] = 0xc0;
    let zero = [Signature([0; iroha_sumeragi::types::SIGNATURE_LEN])];
    let identity = [Signature(identity)];
    let malformed = [Signature([0xff; iroha_sumeragi::types::SIGNATURE_LEN])];
    let invalid_tail = [shares[0].clone(), malformed[0].clone()];

    // The original credentials stay funded even when new pool admissions are disabled.
    budget.set_limit_bytes(0);
    let readers: [&dyn Crypto; 2] = [&node, &funded];
    for crypto in readers {
        for invalid in [
            &[][..],
            &zero[..],
            &identity[..],
            &malformed[..],
            &invalid_tail[..],
        ] {
            let (result, allocations) = observed(|| crypto.aggregate(invalid));
            assert_eq!(result, Err(AggregationError::Refused));
            assert_eq!(allocations, 0);
            assert_eq!(budget.reserved_bytes(), demand);
        }
        let (result, allocations) = observed(|| crypto.aggregate(&shares));
        assert_eq!(result, Ok(expected.clone()));
        assert_eq!(allocations, 0);
        assert_eq!(shares, original);
        assert!(funded.verify_aggregate(&keys, &preimage, &result.unwrap()));
        assert_eq!(budget.reserved_bytes(), demand);
    }
    drop(funded);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn mldsa_commit_is_independently_checked_by_live_query_and_funded_readers() {
    let mut pairs = (1..=4)
        .map(|n| KeyPair::try_from_seed(vec![n; 32], Algorithm::MlDsa).unwrap())
        .collect::<Vec<_>>();
    pairs.sort_by_key(|key| core_key(key.public_key()).unwrap());
    let members = pairs
        .iter()
        .map(|pair| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(pair.public_key().clone()),
            proof_of_possession: iroha_crypto::consensus_pop_prove(pair.private_key()).unwrap(),
        })
        .collect::<Vec<_>>();
    let node = BlsCrypto::new();
    let roster = node
        .admit_committee(members.iter().map(|member| {
            (
                member.validator.public_key(),
                member.proof_of_possession.as_slice(),
            )
        }))
        .unwrap();
    let query = BlsCrypto::for_query_committee(&members, &mut |_| Ok(())).unwrap();
    assert!(query.aggregate_scratch.is_none());
    let demand = FundedBlsCommittee::allocation_demand(&members).unwrap();
    let budget = AllocationBudget::new(demand);
    let reader = FundedBlsCommittee::admit(&members, &budget).unwrap();
    assert!(reader.scratch.is_none());
    assert_eq!(budget.reserved_bytes(), demand);

    let preimage = message(7);
    let signatures = pairs[..3]
        .iter()
        .map(|pair| {
            let signer = KeyPairSigner::new(pair).unwrap();
            let original = signer.sign(&preimage).unwrap();
            assert_eq!(signer.sign(&preimage).unwrap(), original);
            assert_eq!(iroha_key(signer.public_key()).unwrap(), *pair.public_key());
            original
        })
        .collect::<Vec<_>>();
    let bundle = node.aggregate(&signatures).unwrap();
    let keys = roster[..3].iter().collect::<Vec<_>>();
    let mut forged = bundle.clone();
    forged.0[iroha_crypto::ML_DSA_65_SIGNATURE_BYTES] ^= 1;
    let wrong = roster[1..].iter().collect::<Vec<_>>();
    let owners: [&dyn Crypto; 3] = [&node, &query, &reader];
    for owner in owners {
        assert!(owner.verify(keys[0], &preimage, &signatures[0]));
        assert!(!owner.verify(keys[0], &preimage, &signatures[1]));
        assert!(owner.verify_aggregate(&keys, &preimage, &bundle));
        assert!(!owner.verify_aggregate(&keys, &preimage, &forged));
        assert!(!owner.verify_aggregate(&wrong, &preimage, &bundle));
        assert!(!owner.verify_aggregate(&keys, &message(8), &bundle));
        assert!(!owner.verify_aggregate(&keys, &preimage, &AggregateSignature([0; 96])));
    }
    assert!(!BlsCrypto::new().verify_aggregate(&keys, &preimage, &bundle));
    drop(reader);
    assert_eq!(budget.reserved_bytes(), 0);
    let mut wrong_proof = members;
    wrong_proof[0].proof_of_possession[0] ^= 1;
    assert!(FundedBlsCommittee::admit(&wrong_proof, &budget).is_err());
    assert_eq!(budget.reserved_bytes(), 0);
}
