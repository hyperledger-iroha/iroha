//! Genuine native message execution, certification, proof binding and response custody.
//!
//! Route/generation preconditions are installed in the existing pristine State fixture seam
//! before genesis execution. This qualifies the proof producer, not route establishment:
//! `RegisterRoute` remains fail-closed. No State writes occur after native certification.
//! The adversarial branch control changes only durable certificate bytes after that cut.

use super::*;
use crate::{
    smartcontracts::isi::sccp::test_support::{ONE_XOR, outbound_record},
    sumeragi::{certified_chain::CertifiedChain, test_chain::CertifiedTestChain},
};
use iroha_allocation::{AllocationRefusal, release::ReleaseRegistration};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    bridge::SccpNetworkV1,
    isi::InstructionBox,
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_sccp::v1::{finality::verify_certificate, payload::SccpTransferPayloadRefV1};
use iroha_sccp::v1::{
    hashes::history_leaf, history::verify_history_inclusion, merkle::verify_block_inclusion,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    task::{Context, Poll, Waker},
};

const ETH: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

#[inline(never)]
fn message_chain(branch: bool) -> Box<CertifiedTestChain> {
    let key = KeyPair::from_seed(vec![0xce; 32], Algorithm::Ed25519);
    let sender = AccountId::new(key.public_key().clone());
    let (prepared, _) = exposure_fixture::prepare_routes(&key, 100 * ONE_XOR, &[ETH]);
    let mut chain =
        CertifiedTestChain::from_prepared(prepared).expect("execute and certify original genesis");
    let first = sign_paid_messages(
        &chain,
        &key,
        [
            outbound_record(1, [0x11; 20]).into(),
            outbound_record(2, [0x12; 20]).into(),
            outbound_record(3, [0x13; 20]).into(),
        ],
        2_000,
    );
    assert_eq!(
        chain.commit_at(2_000, vec![first]),
        [true],
        "original transaction output: {:?}",
        chain.committed(2).block().network_output_at(0)
    );
    let second = sign_paid_messages(
        &chain,
        &key,
        [
            outbound_record(4, [0x14; 20]).into(),
            iroha_data_model::isi::Log::new(
                iroha_logger::Level::INFO,
                if branch {
                    "alternate certified branch"
                } else {
                    "original certified branch"
                }
                .to_owned(),
            )
            .into(),
        ],
        3_000,
    );
    assert_eq!(
        chain.commit_at(3_000, vec![second]),
        [true],
        "original transaction output: {:?}",
        chain.committed(3).block().network_output_at(0)
    );
    for height in [2, 3] {
        let committed = chain.committed(height);
        let output = committed.block().network_output_at(0).unwrap().1;
        let fee = output
            .result
            .nexus_fee_receipt()
            .expect("signed message work pays its fee");
        assert_eq!(fee.block_height, height);
        assert_eq!(fee.fee_asset_id, sccp_taira_xor_asset_definition_id());
        assert_eq!(
            fee.debit_source,
            iroha_data_model::nexus::FeeDebitSource::Account(sender.clone())
        );
        assert_eq!(
            fee.settlement,
            iroha_data_model::block::consensus::NexusFeeSettlementV1::Burn
        );
        assert!(!fee.fee_amount.is_zero());
    }
    Box::new(chain)
}

fn sign_paid_messages(
    chain: &CertifiedTestChain,
    key: &KeyPair,
    instructions: impl IntoIterator<Item = InstructionBox>,
    created_ms: u64,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions);
    builder.set_creation_time(std::time::Duration::from_millis(created_ms));
    let draft = builder.clone().sign(key.private_key());
    let view = chain.state().view();
    let quote = crate::executor::quote_nexus_fee_admission_draft(
        view.world(),
        view.nexus(),
        view.pipeline(),
        &view.zk().gas,
        draft.payload(),
        &iroha_data_model::account::AuthorityWitness::try_from_key(key.public_key())
            .expect("signer witness"),
        created_ms,
        crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
            .expect("original committed fixture time"),
        chain.height() + 1,
        Some(iroha_model_base::topology::DataSpaceId::UNIVERSAL),
    )
    .expect("the original funded sender can pay exact signed message fee bounds");
    assert!(!quote.recommended_intent.charge_limits().is_empty());
    builder
        .with_fee_payment_intent(quote.recommended_intent)
        .sign(key.private_key())
}

#[inline(never)]
fn with_messages(assert_original: fn(&CertifiedTestChain, [u8; 32], [u8; 32])) {
    // Every caller measures exact refunds in the original State pool. Pin
    // before genesis so a retired fixture generation cannot credit that pool
    // between the baseline, proof admission and final owner drop.
    let _fixture_epoch = crossbeam_epoch::pin();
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
        crate::unit_test_support::exercise_fixture_reclamation();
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
