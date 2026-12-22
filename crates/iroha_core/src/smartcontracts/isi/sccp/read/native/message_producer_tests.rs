//! Genuine native message execution, certification, proof binding and response custody.
//!
//! Route/generation preconditions are installed in the existing pristine State fixture seam
//! before genesis execution. This qualifies the proof producer, not route establishment:
//! `RegisterRoute` remains fail-closed. No State writes occur after native certification.
//! The adversarial branch control changes only durable certificate bytes after that cut.

use super::*;
use crate::{
    smartcontracts::isi::sccp::{
        escrow,
        generation_record::RetainedSccpGeneration,
        test_support::{ONE_XOR, outbound_record},
    },
    state::World,
    sumeragi::{
        certified_chain::CertifiedChain,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_allocation::{AllocationRefusal, release::ReleaseRegistration};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::block::consensus::SumeragiRootScope;
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountId},
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetId},
    bridge::SccpNetworkV1,
    isi::InstructionBox,
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters},
    },
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
        escrow::sccp_taira_xor_asset_definition_id,
        generation::{SccpCommitteeGenerationV1, SccpGenerationCauseV1},
        params::SccpParametersV1,
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1, SccpRouteV1},
    },
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_sccp::v1::{finality::verify_certificate, payload::SccpTransferPayloadRefV1};
use iroha_sccp::v1::{
    hashes::history_leaf, history::verify_history_inclusion, merkle::verify_block_inclusion,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    task::{Context, Poll, Waker},
};

use super::message_fixture::{ETH, message_chain, sign_paid_messages};

#[inline(never)]
fn with_messages(assert_original: fn(&CertifiedTestChain, [u8; 32], [u8; 32])) {
    let chain = message_chain(false);
    let (first, second) = {
        let view = chain.state().view();
        assert_eq!(*store::degraded_run::get(view.world()), 0);
        (
            *store::outbound_by_nonce::get(view.world(), &(ETH, 1, 2)).unwrap(),
            *store::outbound_by_nonce::get(view.world(), &(ETH, 1, 3)).unwrap(),
        )
    };
    assert_original(&chain, first, second);
}

#[test]
fn native_message_binds_real_odd_leaf_path_and_older_history_to_original_x() {
    with_messages(|chain, first, second| {
        let stop = AtomicBool::new(false);
        let view = chain.state().view();
        let reader = CertifiedChain::new(&view).unwrap();
        let native = reader.certified(3).unwrap();
        assert!(native.certified_result().header().is_active());
        let request = chain.state().ivm_execution_budget();
        let occupied = request.reserved_bytes();
        for (id, expected_height, expected_count, index) in [(first, 2, 3, 2), (second, 3, 1, 0)] {
            let retained = message_proof(
                &view,
                id,
                SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
                &request,
                super::tests::control(&stop),
            )
            .unwrap();
            let proof = retained.data();
            assert_eq!(proof.message_id, id);
            assert_eq!(proof.block.height, expected_height);
            assert_eq!(proof.block.message_count, expected_count);
            assert_eq!(proof.leaf_index, index);
            assert_eq!(proof.certificate.height, native.height());
            assert_eq!(
                &proof.certificate.header,
                native.certified_result().header().as_bytes()
            );
            let decoded = SccpTransferPayloadRefV1::decode(&proof.payload).unwrap();
            assert_eq!(proof.deadline_ms, decoded.deadline_ms);
            assert_eq!(
                message_id(
                    &decoded.lane_bytes(view.network_id().as_bytes()).unwrap(),
                    &payload_hash(&proof.payload)
                ),
                id
            );
            let revision = &store::routes::get(view.world(), &ETH).unwrap().revisions[&1];
            let leaf = transfer_leaf(&id, &revision.destination_word);
            verify_block_inclusion(
                &leaf,
                proof.leaf_index,
                proof.block.message_count,
                &proof.path,
                &proof.block.sccp_root,
            )
            .unwrap();
            if expected_height == native.height() {
                assert_eq!(
                    proof.block.sccp_root,
                    native.certified_result().header().sccp_root()
                );
                assert_eq!(proof.block.history_index, 0);
                assert!(proof.block.history_path.is_empty());
            } else {
                assert_eq!(proof.block.history_index, 0);
                assert!(!proof.block.history_path.is_empty());
                verify_history_inclusion(
                    &history_leaf(expected_height, &proof.block.sccp_root, expected_count),
                    proof.block.history_index,
                    native.certified_result().header().history_size(),
                    &proof.block.history_path,
                    &native.certified_result().header().history_root(),
                )
                .unwrap();
            }
            let verified = verify_certificate(
                &native.commit_qc().unwrap().instance.0,
                &proof.certificate.qc,
                &proof.certificate.header,
                &proof.certificate.aggregate_signature,
                &proof.certificate.committee,
            )
            .unwrap();
            assert_eq!(verified.result, native.result().0);
            let bytes = proof.payload.capacity()
                + 32 * (proof.path.capacity() + proof.block.history_path.capacity())
                + 48 * proof.certificate.committee.capacity();
            assert!(request.reserved_bytes() >= occupied + bytes);
            assert_eq!(
                request.reserved_bytes(),
                occupied
                    + size_of::<SccpMessageProofBundleV1>()
                    + CERTIFICATE_HEAP_BYTES
                    + MAX_PAYLOAD_BYTES
                    + PATH_HEAP_BYTES
            );
            drop(retained);
            assert_eq!(request.reserved_bytes(), occupied);
        }
    });
}

#[test]
fn native_message_capacity_refusal_keeps_original_wait_and_same_receipt_retry() {
    // Pin before genesis so retired fixture State generations cannot alter exact refunds.
    let _fixture_epoch = crossbeam_epoch::pin();
    with_messages(|chain, id, _| {
        let stop = AtomicBool::new(false);
        let view = chain.state().view();
        let reader = CertifiedChain::new(&view).unwrap();
        let native = reader.certified(3).unwrap();
        let original = *native.certified_result().header().as_bytes();
        let budget = chain.state().ivm_execution_budget();
        let mut registration = budget
            .try_reserve(ReleaseRegistration::allocation_layout())
            .unwrap();
        let mut waiter = ReleaseRegistration::from_reservation(&mut registration).unwrap();
        drop(registration);
        let occupied = budget.reserved_bytes();
        let external = budget
            .try_reserve_bytes(budget.limit_bytes() - occupied)
            .unwrap();
        let error = message_proof(
            &view,
            id,
            SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
            &budget,
            super::tests::control(&stop),
        )
        .err()
        .unwrap();
        let SccpNativeReadError::Allocation(AllocationRefusal::Capacity {
            release,
            reserved_bytes,
            limit_bytes,
            ..
        }) = &error
        else {
            panic!("lost original refusal: {error:?}")
        };
        assert_eq!(*reserved_bytes, budget.limit_bytes());
        assert_eq!(*limit_bytes, budget.limit_bytes());
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(waiter.poll_wait(release, &mut cx), Poll::Pending);
        assert_eq!(native.certified_result().header().as_bytes(), &original);
        drop(external);
        assert_eq!(waiter.poll_wait(release, &mut cx), Poll::Ready(()));
        let retained = message_proof(
            &view,
            id,
            SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
            &budget,
            super::tests::control(&stop),
        )
        .unwrap();
        assert_eq!(retained.data().certificate.header, original);
        drop(retained);
        assert_eq!(budget.reserved_bytes(), occupied);
        waiter.cancel();
    });
}

#[test]
fn native_message_missing_or_future_record_refuses_and_final_owner_unwind_refunds() {
    // Pin before genesis so retired fixture State generations cannot alter exact refunds.
    let _fixture_epoch = crossbeam_epoch::pin();
    with_messages(|chain, first, second| {
        let stop = AtomicBool::new(false);
        let view = chain.state().view();
        let reader = CertifiedChain::new(&view).unwrap();
        let native = reader.certified(2).unwrap();
        let budget = chain.state().ivm_execution_budget();
        let occupied = budget.reserved_bytes();
        assert!(matches!(
            message_proof(
                &view,
                [0; 32],
                SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
                &budget,
                super::tests::control(&stop)
            ),
            Err(SccpNativeReadError::NotFound("outbound message"))
        ));
        assert!(matches!(
            message_proof(
                &view,
                second,
                SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
                &budget,
                super::tests::control(&stop)
            ),
            Err(SccpNativeReadError::Request(
                "certificate precedes the record"
            ))
        ));
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let retained = message_proof(
                    &view,
                    first,
                    SccpNativeProofAt::Height(NonZeroU64::new(native.height()).unwrap()),
                    &budget,
                    super::tests::control(&stop),
                )
                .unwrap();
                assert_eq!(retained.data().block.height, 2);
                assert!(budget.reserved_bytes() > occupied);
                panic!("final native message owner unwinds");
            }))
            .is_err()
        );
        assert_eq!(budget.reserved_bytes(), occupied);
    });
}

#[test]
fn native_message_selects_its_own_genuine_branch_with_the_same_history_and_instance() {
    with_messages(|chain, id, _| {
        let other = message_chain(true);
        assert_eq!(chain.genesis().hash(), other.genesis().hash());
        let stop = AtomicBool::new(false);
        let view = chain.state().view();
        let other_view = other.state().view();
        let reader = CertifiedChain::new(&view).unwrap();
        let other_reader = CertifiedChain::new(&other_view).unwrap();
        let original = reader.certified(3).unwrap();
        let foreign = other_reader.certified(3).unwrap();
        assert_eq!(
            original.commit_qc().unwrap().instance,
            foreign.commit_qc().unwrap().instance
        );
        assert_ne!(original.block_hash(), foreign.block_hash());
        assert_eq!(
            original.certified_result().header().history_root(),
            foreign.certified_result().header().history_root()
        );
        assert_eq!(
            original.certified_result().header().sccp_root(),
            foreign.certified_result().header().sccp_root()
        );
        let pool = chain.state().ivm_execution_budget();
        let before = pool.reserved_bytes();

        let proof = message_proof(
            &view,
            id,
            SccpNativeProofAt::Height(NonZeroU64::new(original.height()).unwrap()),
            &pool,
            super::tests::control(&stop),
        )
        .unwrap();
        assert_eq!(proof.data().message_id, id);
        assert_eq!(
            QcFixedV1::parse(&proof.data().certificate.qc)
                .unwrap()
                .block_hash,
            original.commit_qc().unwrap().block_hash.0
        );
        assert_ne!(
            QcFixedV1::parse(&proof.data().certificate.qc)
                .unwrap()
                .block_hash,
            foreign.commit_qc().unwrap().block_hash.0
        );
        drop(proof);
        assert_eq!(pool.reserved_bytes(), before);

        // A foreign certificate remains genuinely signed by the same committee and has
        // the same SCCP/history roots. Replace only those bytes in this source's durable
        // frame: ordinary source selection must now reject the crossed execution join.
        chain.kura().replace_native_certificate_for_test(
            std::num::NonZeroUsize::new(3).unwrap(),
            foreign.block().commit_certificate().unwrap().clone(),
        );
        let acquired = read_commit_certificate(
            &view,
            NonZeroU64::new(3).unwrap(),
            &pool,
            super::tests::control(&stop).deadline,
        )
        .unwrap();
        assert_eq!(
            acquired.certificate().commit_qc,
            foreign.certificate().unwrap().commit_qc()
        );
        drop(acquired);
        let error = message_proof(
            &view,
            id,
            SccpNativeProofAt::Height(NonZeroU64::new(original.height()).unwrap()),
            &pool,
            super::tests::control(&stop),
        )
        .err()
        .expect("genuine foreign certificate cannot replace this executed source");
        assert_eq!(
            error.to_string(),
            "invalid native SCCP data: signed execution differs from the original stored frame"
        );
        assert_eq!(pool.reserved_bytes(), before);
        chain.kura().replace_native_certificate_for_test(
            std::num::NonZeroUsize::new(3).unwrap(),
            original.block().commit_certificate().unwrap().clone(),
        );
        let restored = message_proof(
            &view,
            id,
            SccpNativeProofAt::Height(NonZeroU64::new(original.height()).unwrap()),
            &pool,
            super::tests::control(&stop),
        )
        .unwrap();
        assert_eq!(
            QcFixedV1::parse(&restored.data().certificate.qc)
                .unwrap()
                .block_hash,
            original.commit_qc().unwrap().block_hash.0
        );
        drop(restored);
        assert_eq!(pool.reserved_bytes(), before);
    });
}
