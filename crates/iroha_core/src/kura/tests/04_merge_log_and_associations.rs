// Current native append capacity, durability, recovery and exact physical accounting.
fn canonical_storage_budget_base_for_test(kura: &Kura) -> u64 {
    let used = kura
        .kura_total_disk_usage_bytes()
        .expect("exact current physical bytes");
    let (persisted, unindexed) = kura.persisted_count_and_unindexed_bytes().unwrap();
    let pending = kura.pending_block_bytes(persisted, unindexed).unwrap();
    used.checked_add(pending)
        .and_then(|bytes| bytes.checked_add(kura.membership_storage.pending_bytes()))
        .expect("current native append base fits u64")
}

/// The single-transfer fixture for quota checks and handoff invalidation.
#[inline(never)]
fn paid_append_frames() -> [iroha_data_model::block::SharedSignedBlock; 2] {
    paid_append_batch(1)
}

/// Produce one original certificate over distinct fee-paying transfer intents.
#[inline(never)]
fn paid_append_batch(count: u32) -> [iroha_data_model::block::SharedSignedBlock; 2] {
    let (mut chain, batch) = paid_append_source(count);
    assert_eq!(chain.commit(batch), vec![true; count as usize]);
    [1, 2].map(|height| chain.committed(height).block().clone())
}

/// Sign enough distinct paid inputs to exercise either writer. Larger fixtures
/// fund every fee and specify their original source envelope in genesis.
fn paid_append_source(
    count: u32,
) -> (
    CertifiedTestChain,
    Vec<iroha_data_model::transaction::SignedTransaction>,
) {
    use crate::sumeragi::test_chain::native_payment::{
        PaymentKind, asset, fee_asset, payment_chain, payment_config, recipient,
    };
    use iroha_data_model::{
        asset::AssetId,
        isi::transfer::Transfer,
        transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
    };

    let (chain, signer) = if count <= 10 {
        payment_chain(PaymentKind::Applied, count + 2)
    } else {
        use iroha_data_model::parameter::{
            FastpqSourcePolicyV1, Parameter, system::BlockParameters,
        };
        let mut config = payment_config(World::new(), PaymentKind::Applied, count + 2, count + 2);
        let mut policy = BlockParameters::new(std::num::NonZeroU64::new(u64::from(count)).unwrap());
        policy.execution_output.max_pipeline_triggers = 1;
        policy.fastpq_source = FastpqSourcePolicyV1::from_sizing(
            policy.execution_output,
            policy.fastpq_source.intrinsic,
            policy.fastpq_source.mandatory,
            count,
        )
        .unwrap();
        config
            .genesis_parameters
            .extend(policy.parameters().map(Parameter::Block));
        config.pipeline.workers = 2;
        let signer = config.genesis_key.clone();
        (CertifiedTestChain::start(config).unwrap(), signer)
    };
    let payer = chain.genesis_account().clone();
    let mut batch = Vec::new();
    for index in 0..count {
        let mut tx = TransactionBuilder::new(
            chain.network_id(),
            payer.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    fee_asset(),
                    1_u32.into(),
                )],
                None,
            ),
        );
        tx.set_creation_time(Duration::from_millis(10_100 + u64::from(index)));
        let transfer = Transfer::asset_quantity(
            AssetId::of(asset("cash"), payer.clone()),
            1_u32,
            recipient(),
        );
        batch.push(tx.with_instructions([transfer]).sign(signer.private_key()));
    }
    (chain, batch)
}

/// Stops before marker publication, faults in marker publication, and success.
#[derive(Clone, Copy, Debug)]
enum PaidAppendStop {
    /// Stop during the data, hashes or index append, in journal order.
    Journal(usize),
    /// Stop before one of the three ordered barriers.
    Barrier(usize),
    /// Refuse the pre-publication marker read.
    OldMarker,
    /// Recover a torn temporary with the old stable marker.
    TornTemporary,
    /// Leave a synced temporary with the old stable marker.
    Temporary,
    /// Refuse replacement before writing the temporary.
    MarkerWrite,
    /// Refuse replacement and the independent readback.
    WriteAndRead,
    /// Fail one or both attempts to sync the directory.
    Directory(u8),
    /// Lose the acknowledgement after replacement.
    Ack,
    /// Lose the acknowledgement and the confirmation read.
    AckAndRead,
    /// Return normally after all barriers.
    Complete,
}

/// Exact contents under the store, including any surviving temporary.
fn paid_journal_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = PathBuf::from(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            for (child, bytes) in paid_journal_files(&entry.path()) {
                files.insert(name.join(child), bytes);
            }
        } else {
            files.insert(name, fs::read(entry.path()).unwrap());
        }
    }
    files
}

/// Simulate lost writes by retaining just the written prefix of the actual
/// append. For barriers issue the actual preceding syncs, then stop. No drop
/// of a batched store can publish the pending marker.
fn stop_paid_append(store: &mut BlockStore, stop: PaidAppendStop, old_data_len: u64) -> Result<()> {
    use PaidAppendStop::*;
    match stop {
        Journal(torn) => {
            store.drop_cached_handles();
            for (index, (name, old)) in [
                (DATA_FILE_NAME, old_data_len),
                (HASHES_FILE_NAME, SIZE_OF_BLOCK_HASH),
                (INDEX_FILE_NAME, BlockIndex::SIZE),
            ]
            .into_iter()
            .enumerate()
            .skip(torn)
            {
                let file = fs::OpenOptions::new()
                    .write(true)
                    .open(store.path_to_blockchain.join(name))
                    .unwrap();
                let retained = if index == torn {
                    old + (file.metadata().unwrap().len() - old) / 2
                } else {
                    old
                };
                file.set_len(retained).unwrap();
            }
            return Ok(());
        }
        Barrier(_) | Temporary | TornTemporary => {
            if matches!(stop, Barrier(0)) {
                return Ok(());
            }
            store.sync_target(FsyncTarget::Data, BlockStore::ensure_data_file)?;
            if matches!(stop, Barrier(1)) {
                return Ok(());
            }
            store.sync_target(FsyncTarget::Hashes, BlockStore::ensure_hashes_file)?;
            if matches!(stop, Barrier(2)) {
                return Ok(());
            }
            store.sync_target(FsyncTarget::Index, BlockStore::ensure_index_file)?;
            if matches!(stop, Temporary | TornTemporary) {
                store
                    .fail_next_commit_marker_after_temp_sync
                    .store(true, Ordering::Release);
                let outcome = store.write_commit_marker(2);
                if matches!(stop, TornTemporary) {
                    let temp = fs::OpenOptions::new()
                        .write(true)
                        .open(store.commit_marker_path().with_extension("norito.tmp"))
                        .unwrap();
                    temp.set_len(temp.metadata().unwrap().len() / 2).unwrap();
                }
                return outcome;
            }
            return Ok(());
        }
        OldMarker => store
            .fail_next_commit_marker_read
            .store(true, Ordering::Release),
        MarkerWrite => store
            .fail_next_commit_marker_write
            .store(true, Ordering::Release),
        WriteAndRead => store
            .fail_next_commit_marker_write_and_readback
            .store(true, Ordering::Release),
        Directory(failures) => FAIL_COMMIT_MARKER_DIR_SYNCS.set(failures),
        Ack => store
            .fail_next_commit_marker_ack_after_persist
            .store(true, Ordering::Release),
        AckAndRead => store
            .fail_next_commit_marker_ack_and_readback
            .store(true, Ordering::Release),
        Complete => {}
    }
    store.flush_pending_fsync(true)
}

/// Only the original, unmodified local execution may reach Kura with its
/// charged result. Revalidation of a byte-identical clone is still required.
#[test]
fn paid_append_consumes_only_the_original_sealed_result() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_consumes_only_the_original_sealed_result",
    ) {
        return;
    }
    for (remeasure, refuse_first, wrong_qc, change_cap) in [
        (false, false, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (false, false, true, false),
        (false, false, false, true),
    ] {
        let (mut chain, batch) = paid_append_source(257);
        let observer = chain.replay_block_store().append_observer_for_test();
        let kura = Arc::clone(chain.kura());
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending
            .inspect(move |view| {
                assert!(view.block.has_sealed_result());
                if remeasure {
                    *view.block = view.block.clone();
                    assert!(!view.block.has_sealed_result());
                }
            })
            .unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        let expected = pending
            .inspect_staged(|block, _| {
                assert_eq!(block.network_entrypoint_count(), 257);
                assert!(block.output_results().all(|result| result.is_ok()));
                block.encode_wire().unwrap()
            })
            .unwrap();
        if refuse_first || wrong_qc {
            let root = kura.block_store.lock().path_to_blockchain.clone();
            let before = paid_journal_files(&root);
            if wrong_qc {
                observer.assert_certificate_refusal_retires_image(&pending);
            } else {
                kura.fail_next_store_for_tests();
                assert!(pending.append_prepared().is_err());
            }
            assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
            assert_eq!(paid_journal_files(&root), before);
        }
        APPEND_PROPOSAL_COMPARISONS.set(0);
        APPEND_RESULT_REUSES.set(0);
        APPEND_PIN_FITS.set(false);
        let saved = norito::core::max_archive_len();
        if change_cap {
            // Isolated process. Still enough room for every certified field.
            let cap = saved - 1;
            assert!(cap > expected.len() as u64);
            norito::core::set_max_archive_len(cap);
        }
        let append = pending.append_prepared();
        norito::core::set_max_archive_len(saved);
        append.unwrap();
        let hit = usize::from(!remeasure && !refuse_first && !wrong_qc && !change_cap);
        assert_eq!(
            APPEND_PROPOSAL_COMPARISONS.get(),
            1 - hit * usize::from(APPEND_PIN_FITS.get())
        );
        assert_eq!(APPEND_RESULT_REUSES.get(), hit);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            expected
        );
        pending.publish(Signers::Quorum).unwrap();
    }
}

/// Suspend the owner inside inspection while a bad QC for the same staged
/// decision is refused. No retry can ever acquire that result, even on unwind.
#[test]
fn paid_append_withdraws_before_inspection_and_concurrent_certificate_refusal() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_withdraws_before_inspection_and_concurrent_certificate_refusal",
    ) {
        return;
    }
    for unwind in [false, true] {
        let (mut chain, batch) = paid_append_source(257);
        let observer = chain.replay_block_store().append_observer_for_test();
        let kura = Arc::clone(chain.kura());
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        let expected = pending
            .inspect_staged(|block, _| block.encode_wire().unwrap())
            .unwrap();
        APPEND_PROPOSAL_COMPARISONS.set(0);
        APPEND_RESULT_REUSES.set(0);
        APPEND_PIN_FITS.set(false);
        observer.refuse_during_inspection(&mut pending, unwind);
        assert_eq!(
            APPEND_PROPOSAL_COMPARISONS.get(),
            usize::from(!unwind && !APPEND_PIN_FITS.get())
        );
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(!unwind));
        if unwind {
            assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
            pending.append_prepared().unwrap();
            assert_eq!(APPEND_PROPOSAL_COMPARISONS.get(), 1);
            assert_eq!(APPEND_RESULT_REUSES.get(), 0);
        }
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 2);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            expected
        );
        pending.publish(Signers::Quorum).unwrap();
    }
}

std::thread_local! {
    /// Layout eligibility observed after the original slot has been withdrawn.
    pub(crate) static APPEND_PIN_FITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Full comparisons performed on this append thread.
    pub(crate) static APPEND_PROPOSAL_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// One controlled unwind under the original journal and writer guards.
    static UNWIND_IN_JOURNAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Distinguish the controlled journal unwind from an assertion failure.
struct JournalUnwind;

/// Exercise unwinding with physical guards live, before any write.
pub(super) fn unwind_after_append_journal_lock() {
    if UNWIND_IN_JOURNAL.replace(false) {
        std::panic::panic_any(JournalUnwind);
    }
}

/// The canonical fence waiter must see a same-pool refund before returning
/// to the append. Poll once after the refund so a regression cannot hang.
#[test]
fn paid_append_fence_callback_observes_its_own_execution_refund() {
    use crate::{sumeragi::test_chain::Signers, unit_test_support::release_registration};
    use iroha_allocation::{AllocationBudget, AllocationRefusal};
    use std::{
        sync::atomic::AtomicBool,
        task::{Context, Wake, Waker},
    };
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_fence_callback_observes_its_own_execution_refund",
    ) {
        return;
    }

    /// Reenter the original execution pool synchronously at fence release.
    struct Refund {
        /// Check that this is the release following resident publication.
        kura: Arc<Kura>,
        /// The very pool used by the witnessed append.
        pool: AllocationBudget,
        /// Only a ready second poll counts as a successful wake.
        observed: AtomicBool,
    }
    impl Wake for Refund {
        fn wake(self: Arc<Self>) {
            if !self
                .kura
                .block_data
                .try_lock()
                .is_some_and(|data| data.len() == 2)
            {
                return;
            }
            let mut waiter = release_registration(&self.pool);
            let credit = self.pool.try_reserve_bytes(1).unwrap();
            let Err(AllocationRefusal::Capacity { release, .. }) =
                self.pool.try_reserve_bytes(self.pool.limit_bytes())
            else {
                panic!("expected the original pool to have live owners");
            };
            let mut cx = Context::from_waker(Waker::noop());
            assert!(waiter.poll_wait(&release, &mut cx).is_pending());
            drop(credit);
            self.observed.store(
                waiter.poll_wait(&release, &mut cx).is_ready(),
                Ordering::SeqCst,
            );
        }
    }

    let (mut chain, batch) = paid_append_source(257);
    let refund = Arc::new(Refund {
        kura: chain.kura().clone(),
        pool: chain.execution_budget(),
        observed: AtomicBool::new(false),
    });
    let proposal = chain.proposal(None, batch);
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    pending.prepare(Signers::Quorum).unwrap();
    let mut registration = release_registration(&refund.pool);
    let release = refund.kura.canonical_chain_lock.observe_release();
    let waker = Waker::from(refund.clone());
    assert!(
        registration
            .poll_wait(&release, &mut Context::from_waker(&waker))
            .is_pending()
    );
    pending.append_prepared().unwrap();
    assert!(refund.observed.load(Ordering::SeqCst));
}

/// Queue a synchronous execution-pool waiter after worker shutdown leaves
/// the image as the last owner of P. The append uses a distinct, equal Q.
#[test]
fn paid_append_payload_refund_can_reenter_resident_index() {
    use crate::sumeragi::test_chain::Signers;
    use iroha_allocation::AllocationRefusal;
    use std::{
        cell::Cell,
        rc::Rc,
        task::{Context, Wake, Waker},
    };
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_payload_refund_can_reenter_resident_index",
    ) {
        return;
    }

    /// Set when Kura has dispatched the notifications of its chain fence.
    #[derive(Default)]
    struct FenceReleased(std::sync::atomic::AtomicBool);
    impl Wake for FenceReleased {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Try first so a regression fails the test instead of wedging it.
    struct ReadHeight {
        /// Original Kura whose resident guard protects this append.
        kura: Arc<Kura>,
        /// The payload refund must follow the deferred fence notifications.
        fence: Arc<FenceReleased>,
        /// Height visible at the instant the waiter ran.
        height: std::sync::atomic::AtomicUsize,
    }
    impl Wake for ReadHeight {
        fn wake(self: Arc<Self>) {
            // A blocked probe during unwind must report failure outside the
            // callback, without panicking twice or waiting on the same mutex.
            let free = self.fence.0.load(Ordering::SeqCst)
                && self
                    .kura
                    .publication_fences_for_test()
                    .iter()
                    .all(|(_, lock)| lock.try_lock().is_some())
                && self.kura.block_store_write_lock.try_lock().is_some()
                && self.kura.block_store.try_lock().is_some()
                && self.kura.block_data.try_lock().is_some()
                && self.kura.block_plain_text_path.try_lock().is_some();
            if free {
                let lease = self.kura.try_publication_lease();
                if !matches!(lease, Err(KuraPublicationPreparationError::Busy { .. })) {
                    drop(lease);
                    self.height
                        .store(self.kura.blocks_count(), Ordering::SeqCst);
                }
            }
        }
    }

    for (refuse, unwind) in [(false, false), (true, false), (false, true)] {
        let (mut chain, batch) = paid_append_source(257);
        let pool = chain.execution_budget();
        let observer = chain.replay_block_store().append_observer_for_test();
        let waiter = Arc::new(ReadHeight {
            kura: chain.kura().clone(),
            fence: Arc::default(),
            height: std::sync::atomic::AtomicUsize::new(0),
        });
        let waker = Waker::from(waiter.clone());
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        let commit = pending.prepared_commit_for_test();
        let expected = pending
            .inspect_staged(|block, _| block.encode_wire().unwrap())
            .unwrap();
        let payload_len = commit.block.payload().as_slice().len();
        drop(pending);
        let mut registration = crate::unit_test_support::release_registration(&pool);
        let mut fence_registration = crate::unit_test_support::release_registration(&pool);
        let kura = waiter.kura.clone();
        let fence_waker = Waker::from(waiter.fence.clone());
        let registered = Rc::new(Cell::new(None));
        let retained = registered.clone();
        let original = pool.clone();
        APPEND_PIN_FITS.set(false);
        APPEND_PROPOSAL_COMPARISONS.set(0);
        APPEND_RESULT_REUSES.set(0);
        if refuse {
            waiter.kura.fail_next_store_for_tests();
        }
        UNWIND_IN_JOURNAL.set(unwind);
        let (replacement, outcome) =
            observer.append_equal_body_for_test(commit.block, &commit.qc, move || {
                // Discard leaves a prepared decision live. Joining the worker now
                // retires all its other references before the release observation.
                drop(chain);
                // Stopping the worker may release the fence, so observe it only now.
                let fence = kura.canonical_chain_lock.observe_release();
                assert!(
                    fence_registration
                        .poll_wait(&fence, &mut Context::from_waker(&fence_waker))
                        .is_pending()
                );
                let Err(AllocationRefusal::Capacity { release, .. }) =
                    original.try_reserve_bytes(original.limit_bytes())
                else {
                    panic!("expected a live execution-pool owner");
                };
                assert!(
                    registration
                        .poll_wait(&release, &mut Context::from_waker(&waker))
                        .is_pending()
                );
                retained.set(Some((
                    registration,
                    fence_registration,
                    original.reserved_bytes(),
                )));
            });
        let (_registration, _fence_registration, before) = registered.take().unwrap();
        assert_eq!(APPEND_PROPOSAL_COMPARISONS.get(), 1);
        let published = !refuse && !unwind;
        let height = if published { 2 } else { 1 };
        if unwind {
            assert!(outcome.unwrap_err().is::<JournalUnwind>());
        } else {
            assert_eq!(outcome.unwrap().is_err(), refuse);
        }
        assert!(!UNWIND_IN_JOURNAL.get());
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(published));
        if APPEND_PIN_FITS.get() {
            assert!(pool.reserved_bytes() + payload_len <= before);
            assert_eq!(waiter.height.load(Ordering::SeqCst), height);
        }
        assert_eq!(waiter.kura.blocks_count(), height);
        assert_eq!(waiter.kura.exact_durable_blocks_count().unwrap(), height);
        if published {
            assert_eq!(
                waiter
                    .kura
                    .canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                    .unwrap(),
                expected
            );
        }
        drop(replacement);
    }
}

/// The slot is sampled after source resolution, including on an early QC refusal.
#[test]
fn paid_append_observes_staging_changes_during_authority_resolution() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_observes_staging_changes_during_authority_resolution",
    ) {
        return;
    }
    for (clear, refuse) in [(true, false), (false, false), (false, true)] {
        let (mut chain, batch) = paid_append_source(257);
        let observer = chain.replay_block_store().append_observer_for_test();
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        observer.change_staging_during_authority(&pending, clear, refuse);
    }
}

/// Challenge the final allocation gate with a live image for each substitution.
#[test]
fn paid_append_rejects_substitutes_with_a_real_withdrawal() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::paid_append_rejects_substitutes_with_a_real_withdrawal",
    ) {
        return;
    }
    for certificate in [false, true] {
        let (mut chain, batch) = paid_append_source(257);
        let staging = chain.replay_block_store().staging().clone();
        let budget = chain.execution_budget();
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        staging.assert_rejected_paid_substitute(&mut pending, &budget, certificate);
    }
}

/// Run independent journals through the same stops and strict restart.
#[test]
fn compared_paid_append_matches_typed_journals_at_every_publication_boundary() {
    use PaidAppendStop::*;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::compared_paid_append_matches_typed_journals_at_every_publication_boundary",
    ) {
        return;
    }
    use crate::sumeragi::test_chain::Signers;
    let (mut chain, batch) = paid_append_source(257);
    let genesis = chain.committed(1).block().clone();
    let proposal = chain.proposal(None, batch);
    let staging = chain.replay_block_store().staging().clone();
    let kura = Arc::clone(chain.kura());
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    pending.prepare(Signers::Quorum).unwrap();
    APPEND_RESULT_REUSES.set(0);
    let body = pending.prepared_commit_for_test().block;
    let (paid, result, sealed, _pin) =
        staging.assert_paid_append_binding(&pending, body.payload().as_slice());
    let installed = sealed
        .as_ref()
        .map(|proof| result.journal_comparison(proof));
    assert_eq!(APPEND_RESULT_REUSES.get(), 0);
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
    assert_eq!(paid.fastpq_transcripts().len(), 257);
    let original = paid
        .canonical_resultless_proposal()
        .unwrap()
        .encode_wire()
        .unwrap();
    let compared = ComparedProposal::compare(&paid, &original)
        .unwrap()
        .unwrap();
    assert!(compared.covers_stored_wire(&paid));
    let expected = paid.encode_wire().unwrap();
    assert_eq!(
        result
            .try_wire(&paid, retained_result::Comparison::fresh(&compared))
            .unwrap()
            .as_framed(),
        expected
    );
    // Already withdrawn for the crash matrix. The actual retry must now
    // succeed with the original writer and the identical certified bytes.
    pending.append_prepared().unwrap();
    assert_eq!(APPEND_RESULT_REUSES.get(), 0);
    assert_eq!(
        kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
            .unwrap(),
        expected
    );
    pending.publish(Signers::Quorum).unwrap();
    drop(pending);
    assert_eq!(
        paid.canonical_wire_with_proposal(Some(&compared))
            .unwrap()
            .as_framed(),
        expected
    );
    let roundtrip = decode_framed_signed_block(&expected).unwrap();
    assert_eq!(roundtrip.encode_wire().unwrap(), expected);
    let other = ComparedProposal::compare(&roundtrip, &original)
        .unwrap()
        .unwrap();
    assert!(
        result
            .try_wire(&roundtrip, retained_result::Comparison::fresh(&other))
            .is_none()
    );
    assert!(
        result
            .try_wire(&paid, retained_result::Comparison::fresh(&other))
            .is_none()
    );
    // This test runs in a dedicated process. Compare fresh borrows at the
    // actual payload limit and one byte below it, including the error values.
    let saved_limit = norito::core::max_archive_len();
    let length = (expected.len() - 1 - norito::core::Header::SIZE) as u64;
    for limit in [length, length - 1] {
        norito::core::set_max_archive_len(limit);
        let bounded = ComparedProposal::compare(&paid, &original)
            .unwrap()
            .unwrap();
        assert!(bounded.covers_stored_wire(&paid));
        assert!(
            result
                .try_wire(&paid, retained_result::Comparison::fresh(&bounded))
                .is_none()
        );
        let typed = paid.encode_wire().map_err(|error| format!("{error:?}"));
        let projected = paid
            .canonical_wire_with_proposal(Some(&bounded))
            .map(|wire| wire.into_vec())
            .map_err(|error| format!("{error:?}"));
        assert_eq!(typed.is_ok(), limit == length);
        assert_eq!(projected, typed);
    }
    norito::core::set_max_archive_len(saved_limit);
    let mut corrupt = original.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(!matches!(
        ComparedProposal::compare(&paid, &corrupt),
        Ok(Some(_))
    ));
    // Exercise both comparisons at the actual disk boundary. Only the
    // proof varies. Each journal gets independent one-shot result handles.
    let quota = |proposal: Option<retained_result::Comparison<'_>>,
                 image: bool,
                 change_profile: bool,
                 contend: bool| {
        use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
        let mut kura = Kura::blank_kura_for_testing();
        kura.store_block(genesis.clone()).unwrap();
        let root = kura.block_store.lock().path_to_blockchain.clone();
        let before = paid_journal_files(&root);
        let exact = canonical_storage_budget_base_for_test(&kura)
            + expected.len() as u64
            + BlockIndex::SIZE
            + SIZE_OF_BLOCK_HASH;
        let handoff = || {
            proposal.map(|compared| AppendProposal {
                compared,
                result: image.then(|| result.for_journal()),
                opening: None,
                budgeted: None,
            })
        };
        let mut short = handoff();
        APPEND_RESULT_REUSES.set(0);
        Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact - 1;
        assert!(matches!(
            kura.check_storage_budget(&paid, short.as_mut()),
            Err(Error::StorageBudgetExceeded { required, limit, .. })
                if required == exact && limit == exact - 1
        ));
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(image));
        assert!(
            short
                .as_ref()
                .is_none_or(|p| p.budgeted.is_none() && p.result.is_none())
        );
        assert_eq!(paid_journal_files(&root), before);
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
        Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact;
        let mut handoff = handoff();
        APPEND_RESULT_REUSES.set(0);
        kura.check_storage_budget(&paid, handoff.as_mut()).unwrap();
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(image));
        if let Some(handoff) = &handoff {
            assert!(handoff.result.is_none());
            assert_eq!(handoff.budgeted.as_ref().unwrap().as_framed(), expected);
        }
        APPEND_FRAME_REUSES.set(0);
        APPEND_RESULT_REUSES.set(0);
        {
            let _profile = change_profile
                .then(|| ChainDiscriminantGuard::enter(chain_discriminant().wrapping_add(1)));
            // Keep the real writer busy until the blocking branch is reached.
            // That branch must discard the funded frame before waiting.
            let held = contend.then(|| kura.lock_block_store_for_write());
            let writer = acquire_for_append(
                &mut handoff,
                || kura.block_store_write_lock.try_lock(),
                || {
                    drop(held);
                    kura.lock_block_store_for_write()
                },
            );
            if contend {
                let handoff = handoff.as_ref().unwrap();
                assert!(handoff.budgeted.is_none() && handoff.result.is_none());
            }
            kura.persist_block_at_height_while_locked(&paid, 2, &writer, handoff)
                .unwrap();
        }
        assert_eq!(
            APPEND_FRAME_REUSES.get(),
            usize::from(proposal.is_some() && !change_profile && !contend)
        );
        assert_eq!(APPEND_RESULT_REUSES.get(), 0);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            expected
        );
    };
    let fresh = retained_result::Comparison::fresh(&compared);
    quota(None, false, false, false);
    quota(Some(fresh), false, false, false);
    for proof in [Some(fresh), installed].into_iter().flatten() {
        for (change_profile, contend) in [(false, false), (true, false), (false, true)] {
            quota(Some(proof), true, change_profile, contend);
        }
    }
    let run = |stop, reuse: bool, sealed: bool, use_installed: bool| {
        let temp = TempDir::new().unwrap();
        let dir = primary_blocks_dir(&temp);
        let mut store = BlockStore::with_fsync(&dir, FsyncMode::Batched, Duration::from_secs(3600));
        store.create_files_if_they_do_not_exist().unwrap();
        store.append_block_to_chain(&genesis).unwrap();
        store.flush_pending_fsync(true).unwrap();
        let old = store.data_file_len().unwrap();
        APPEND_RESULT_REUSES.set(0);
        let mut append = |proof: retained_result::Comparison<'_>| {
            let proposal = reuse.then_some(AppendProposal {
                compared: proof,
                result: sealed.then(|| result.for_journal()),
                opening: None,
                budgeted: None,
            });
            store
                .append_block_batch_at(1, std::slice::from_ref(&paid), 0, proposal)
                .unwrap();
        };
        append(if use_installed {
            installed.unwrap()
        } else {
            fresh
        });
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(sealed));
        assert_eq!(store.commit_marker_count, 1);
        let outcome = stop_paid_append(&mut store, stop, old);
        assert_eq!(FAIL_COMMIT_MARKER_DIR_SYNCS.get(), 0);
        let visible = store.commit_marker_count;
        // Normalize only the random directory name. Compare the full failure,
        // including error kind, journal name and any reconciliation detail.
        let sandbox = temp.path().file_name().unwrap().to_string_lossy();
        let error = outcome
            .err()
            .map(|error| format!("{error:?}").replace(sandbox.as_ref(), "<store>"));
        let confirmed = matches!(stop, Directory(1) | Ack | Complete);
        assert_eq!(visible, if confirmed { 2 } else { 1 });
        assert_eq!(
            error.is_some(),
            matches!(
                stop,
                OldMarker
                    | TornTemporary
                    | Temporary
                    | MarkerWrite
                    | WriteAndRead
                    | Directory(2)
                    | AckAndRead
            )
        );
        drop(store);
        let before = paid_journal_files(&dir);
        let mut restored = BlockStore::new(&dir);
        restored.create_files_if_they_do_not_exist().unwrap();
        let height = restored.read_exact_durable_index_count().unwrap();
        let published = matches!(stop, Directory(_) | Ack | AckAndRead | Complete);
        assert_eq!(height, if published { 2 } else { 1 });
        let tip = restored.read_commit_marker().unwrap().unwrap().tip_hash;
        assert_eq!(
            tip,
            Some(if published {
                paid.hash()
            } else {
                genesis.hash()
            })
        );
        drop(restored);
        (
            visible,
            error,
            before,
            height,
            tip,
            paid_journal_files(&dir),
        )
    };
    for stop in [
        Journal(0),
        Journal(1),
        Journal(2),
        Barrier(0),
        Barrier(1),
        Barrier(2),
        Barrier(3),
        OldMarker,
        TornTemporary,
        Temporary,
        MarkerWrite,
        WriteAndRead,
        Directory(1),
        Directory(2),
        Ack,
        AckAndRead,
        Complete,
    ] {
        let typed = run(stop, false, false, false);
        assert_eq!(run(stop, true, false, false), typed, "{stop:?}");
        assert_eq!(run(stop, true, true, false), typed, "{stop:?}");
        if installed.is_some() {
            assert_eq!(run(stop, true, true, true), typed, "{stop:?}");
        }
    }
}

#[test]
fn quota_checked_frame_reaches_the_durable_writer_only_on_the_same_unmetered_graph() {
    // Concurrent genesis fixtures replace the process-wide instruction
    // registry, which intentionally invalidates the compared frame.
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::quota_checked_frame_reaches_the_durable_writer_only_on_the_same_unmetered_graph",
    ) {
        return;
    }
    let [genesis, paid] = paid_append_frames();
    let wire = paid.encode_wire().unwrap();
    let original = paid
        .canonical_resultless_proposal()
        .unwrap()
        .encode_wire()
        .unwrap();
    let compared = ComparedProposal::compare(&paid, &original)
        .unwrap()
        .unwrap();
    let independent = share_storage_fixture(paid.as_ref().clone());
    assert!(compared.covers_stored_wire(&paid));
    for (block, nested, replace_registry, reuses) in [
        (&paid, false, false, 1),
        (&independent, false, false, 0),
        (&paid, true, false, 0),
        (&paid, false, true, 0),
    ] {
        let mut kura = Kura::blank_kura_for_testing();
        kura.store_block(genesis.clone()).unwrap();
        let exact = canonical_storage_budget_base_for_test(&kura)
            + u64::try_from(wire.len()).unwrap()
            + BlockIndex::SIZE
            + SIZE_OF_BLOCK_HASH;
        let mut proposal = AppendProposal {
            compared: retained_result::Comparison::fresh(&compared),
            result: None,
            opening: None,
            budgeted: None,
        };
        Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact - 1;
        assert!(matches!(
            kura.check_storage_budget(&paid, Some(&mut proposal)),
            Err(Error::StorageBudgetExceeded { required, .. }) if required == exact
        ));
        assert!(proposal.budgeted.is_none());
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
        Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact;
        kura.check_storage_budget(&paid, Some(&mut proposal))
            .unwrap();
        assert_eq!(proposal.budgeted.as_ref().unwrap().as_framed(), wire);
        if replace_registry {
            iroha_data_model::isi::set_instruction_registry(
                iroha_data_model::instruction_registry::default(),
            );
            assert!(!compared.covers_stored_wire(&paid));
        }
        APPEND_FRAME_REUSES.set(0);
        {
            let _scope = nested.then(|| {
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags())
            });
            let writer = kura.lock_block_store_for_write();
            kura.persist_block_at_height_while_locked(block, 2, &writer, Some(proposal))
                .unwrap();
        }
        assert_eq!(APPEND_FRAME_REUSES.get(), reuses);
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 2);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            wire
        );
    }
}

#[test]
fn quota_checked_frame_retires_on_contention_and_never_skips_metered_work() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::quota_checked_frame_retires_on_contention_and_never_skips_metered_work",
    ) {
        return;
    }
    let [_, paid] = paid_append_frames();
    let original = paid
        .canonical_resultless_proposal()
        .unwrap()
        .encode_wire()
        .unwrap();
    let compared = ComparedProposal::compare(&paid, &original)
        .unwrap()
        .unwrap();
    let mut proposal = Some(AppendProposal {
        compared: retained_result::Comparison::fresh(&compared),
        result: None,
        opening: None,
        budgeted: None,
    });
    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || Kura::block_required_bytes(&paid, proposal.as_mut()).unwrap(),
    );
    assert!(proposal.as_ref().unwrap().budgeted.is_none());
    Kura::block_required_bytes(&paid, proposal.as_mut()).unwrap();
    assert!(acquire_for_append(&mut proposal, || Some(true), || false));
    assert!(proposal.as_ref().unwrap().budgeted.is_some());
    assert!(acquire_for_append(&mut proposal, || None, || true));
    assert!(proposal.as_ref().unwrap().budgeted.is_none());
    assert!(acquire_for_append(
        &mut proposal,
        || panic!("no frame left"),
        || true
    ));
}

#[test]
fn native_frame_metadata_requires_durable_marker_and_does_not_grant_authority() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_mode = FsyncMode::Batched;
    config.fsync_interval = Duration::from_secs(3600);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("kura init");
    let block = NativeBlocks::new().next();
    let block_hash = block.hash();
    {
        let mut store = kura.block_store.lock();
        store
            .append_block_to_chain(block.as_ref())
            .expect("append block without forced fsync");
        assert_eq!(store.read_index_count().expect("index count"), 1);
        assert_eq!(
            store
                .read_durable_index_count()
                .expect("durable index count"),
            0,
            "batched append should leave the commit marker behind"
        );
    }
    kura.block_data
        .lock()
        .push((block_hash, Some((block).clone())));
    kura.set_block_height_index_entry(1, block_hash);
    assert!(
        kura.native_frame_read(1, block_hash).unwrap().is_none(),
        "an uncommitted body cannot supply a native frame receipt"
    );
    {
        let mut store = kura.block_store.lock();
        store
            .flush_pending_fsync(true)
            .expect("force pending fsync");
    }
    let metadata = kura
        .native_frame_read(1, block_hash)
        .unwrap()
        .expect("exact durable frame");
    let wire = block.encode_wire().unwrap();
    assert_eq!(metadata.wire_len(), wire.len() as u64);
    assert_eq!(
        metadata
            .read(
                wire.len() as u64,
                &crate::state::AllocationBudget::new(64 * 1024 * 1024)
            )
            .unwrap()
            .unwrap()
            .as_slice(),
        wire
    );
    let hashes = vec![block_hash];
    let chain_id = ChainId::from("sumeragi-certified-test-chain");
    let network = native_storage_network_id();
    let history_budget = crate::state::AllocationBudget::new(64 * 1024 * 1024);
    let chain = CertifiedChain::from_pinned(&chain_id, &network, &hashes, &kura, &history_budget)
        .expect("independently pinned native genesis");
    assert!(
        chain.authenticated_execution(1).is_err(),
        "the durable genesis frame has no successor certificate for its execution"
    );
}

#[test]
fn store_block_exact_retry_requires_durable_marker() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_mode = FsyncMode::Batched;
    config.fsync_interval = Duration::from_secs(3600);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("kura init");
    let block = NativeBlocks::new().next();
    let block_hash = block.hash();
    {
        let mut store = kura.block_store.lock();
        store
            .append_block_to_chain(block.as_ref())
            .expect("append block without forced fsync");
    }
    kura.block_data
        .lock()
        .push((block_hash, Some((block).clone())));
    kura.set_block_height_index_entry(1, block_hash);
    let err = kura
        .store_block((block).clone())
        .expect_err("exact original retry still needs durable Kura marker");
    assert!(matches!(
        err,
        Error::CanonicalBlockWireMismatch { height: 1 }
    ));
    {
        let mut store = kura.block_store.lock();
        store
            .flush_pending_fsync(true)
            .expect("force pending fsync");
    }
    kura.store_block(block)
        .expect("exact original retry succeeds after durable marker");
    assert_eq!(kura.blocks_count(), 1);
    assert_eq!(
        kura.get_durable_block_hash(nonzero!(1_usize)),
        Some(block_hash)
    );
}

#[test]
fn store_block_is_durable_before_return() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_interval = Duration::from_secs(3600);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let block = NativeBlocks::new().next();
    let block_hash = block.hash();
    kura.store_block(block).expect("store block");
    let mut store = kura.block_store.lock();
    assert_eq!(store.read_index_count().expect("index count"), 1);
    assert_eq!(
        store
            .read_durable_index_count()
            .expect("durable index count"),
        1,
        "commit marker must advance before store_block returns"
    );
    assert_eq!(
        store.read_block_hashes(0, 1).expect("stored hash"),
        vec![block_hash]
    );
}

#[test]
fn store_block_is_idempotent_for_same_height_and_hash() {
    let (kura, block) = blank_kura_with_next_block();
    let block_hash = block.hash();
    kura.store_block((block).clone()).expect("store block");
    let (index_len, data_len, hashes_len) = {
        let mut store = kura.block_store.lock();
        (
            store.index_file_len().expect("index len"),
            store.data_file_len().expect("data len"),
            store.hashes_file_len().expect("hashes len"),
        )
    };
    kura.store_block(block).expect("idempotent store");
    assert_eq!(kura.blocks_count(), 1);
    let mut store = kura.block_store.lock();
    assert_eq!(store.index_file_len().expect("index len"), index_len);
    assert_eq!(store.data_file_len().expect("data len"), data_len);
    assert_eq!(store.hashes_file_len().expect("hashes len"), hashes_len);
    assert_eq!(
        store.read_block_hashes(0, 1).expect("stored hash"),
        vec![block_hash]
    );
}

#[test]
fn store_block_rejects_height_gap() {
    let kura = Kura::blank_kura_for_testing();
    let block = (native_storage_frames(2)[1]).clone();
    let err = kura.store_block(block).expect_err("height gap");
    assert!(matches!(
        err,
        Error::BlockHeightGap {
            expected_next_height: 1,
            actual_height: 2,
        }
    ));
    assert_eq!(kura.blocks_count(), 0);
}

#[test]
fn store_block_rejects_same_height_different_hash() {
    let (kura, block) = blank_kura_with_next_block();
    let stored_hash = block.hash();
    kura.store_block(block).expect("store first block");
    let foreign = CertifiedTestChain::start(TestChainConfig::new(World::new(), 2_000)).unwrap();
    let conflicting = (foreign.committed(1).block()).clone();
    let conflicting_hash = conflicting.hash();
    assert_ne!(stored_hash, conflicting_hash);
    let err = kura
        .store_block(conflicting)
        .expect_err("same-height different hash must fail");
    assert!(matches!(
        err,
        Error::BlockHeightConflict {
            height: 1,
            expected,
            actual,
        } if expected == stored_hash && actual == conflicting_hash
    ));
    assert_eq!(kura.blocks_count(), 1);
}

#[test]
fn store_block_injected_failure_aborts_sync_append() {
    let (kura, block) = blank_kura_with_next_block();
    let before = snapshot_regular_files_recursively(&kura.store_root());
    kura.fail_next_store_for_tests();
    let result = kura.store_block(block.clone());
    assert!(result.is_err());
    assert_eq!(
        kura.blocks_count(),
        0,
        "failing append should not expose the block in memory"
    );
    assert_eq!(
        snapshot_regular_files_recursively(&kura.store_root()),
        before
    );
    assert!(!kura.canonical_storage_poisoned.load(Ordering::Acquire));
    kura.store_block(block)
        .expect("retry the unchanged original after prewrite failure");
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 1);
}

#[test]
fn store_block_rejects_when_budget_exceeded() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let kura_cfg = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    let (mut kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let baseline = canonical_storage_budget_base_for_test(&kura);
    Arc::get_mut(&mut kura)
        .expect("exclusive kura handle")
        .max_disk_usage_bytes = baseline.saturating_add(1);
    let block = NativeBlocks::new().next();
    let expected_required = baseline + Kura::block_required_bytes(&block, None).unwrap();
    let metrics = Arc::new(Metrics::default());
    let telemetry = StateTelemetry::new(metrics.clone(), true);
    kura.attach_telemetry(telemetry);
    let err = kura
        .store_block(block)
        .expect_err("budgeted kura should reject new blocks");
    assert!(matches!(err, Error::StorageBudgetExceeded { .. }));
    assert_eq!(kura.blocks_count(), 0);
    assert_eq!(canonical_storage_budget_base_for_test(&kura), baseline);
    assert_eq!(
        metrics
            .storage_budget_bytes_used
            .with_label_values(&["kura"])
            .get(),
        expected_required
    );
    assert_eq!(
        metrics
            .storage_budget_bytes_limit
            .with_label_values(&["kura"])
            .get(),
        kura.max_disk_usage_bytes
    );
    assert_eq!(
        metrics
            .storage_budget_exceeded_total
            .with_label_values(&["kura"])
            .get(),
        1
    );
}

#[test]
fn durable_budget_snapshot_avoids_repeated_metadata_reads() {
    let kura = Kura::blank_kura_for_testing();
    kura.invalidate_durable_budget_snapshot();
    assert_eq!(
        kura.durable_budget_metadata_reads.load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        kura.persisted_count_and_unindexed_bytes()
            .expect("cold durable budget snapshot"),
        (0, 0)
    );
    assert_eq!(
        kura.durable_budget_metadata_reads.load(Ordering::Relaxed),
        1,
        "cold snapshot should use one raw metadata read"
    );
    assert_eq!(
        kura.persisted_count_and_unindexed_bytes()
            .expect("cached durable budget snapshot"),
        (0, 0)
    );
    assert_eq!(
        kura.durable_budget_metadata_reads.load(Ordering::Relaxed),
        1,
        "cached snapshot should avoid repeated raw metadata reads"
    );
    let block = NativeBlocks::new().next();
    kura.persist_block_immediate_for_tests(&block);
    assert_eq!(
        kura.persisted_count_and_unindexed_bytes()
            .expect("published durable budget snapshot"),
        (1, 0)
    );
    assert_eq!(
        kura.durable_budget_metadata_reads.load(Ordering::Relaxed),
        1,
        "successful append should publish durable budget metadata directly"
    );
}

#[test]
fn kura_budget_check_scales_with_pending_depth() {
    const PENDING_DEPTH: usize = 128;
    let mut kura = Kura::blank_kura_for_testing();
    Arc::get_mut(&mut kura)
        .expect("exclusive test Kura")
        .max_disk_usage_bytes = u64::MAX / 4;
    let mut blocks = NativeBlocks::new();
    for _ in 0..PENDING_DEPTH {
        kura.append_pending_block_for_bench(blocks.next());
    }
    assert_eq!(kura.pending_budget_raw_scans.load(Ordering::Relaxed), 0);
    let candidate = blocks.next();
    for _ in 0..16 {
        kura.check_storage_budget_for_bench(candidate.as_ref())
            .expect("budget check should fit within the large test limit");
    }
    assert_eq!(
        kura.pending_budget_raw_scans.load(Ordering::Relaxed),
        1,
        "cached pending bytes should avoid repeated raw pending-queue scans"
    );
    let cached_pending_bytes = kura.pending_budget_bytes.load(Ordering::Relaxed);
    assert!(
        cached_pending_bytes > 0,
        "pending budget cache should include queued blocks"
    );
    let extra_pending = blocks.next();
    kura.append_pending_block_for_bench(extra_pending);
    let replacement_candidate = blocks.next();
    kura.check_storage_budget_for_bench(replacement_candidate.as_ref())
        .expect("budget check should still fit after adding one pending block");
    assert_eq!(
        kura.pending_budget_raw_scans.load(Ordering::Relaxed),
        2,
        "cache invalidation should force exactly one fresh raw pending scan"
    );
    assert!(
        kura.pending_budget_bytes.load(Ordering::Relaxed) > cached_pending_bytes,
        "fresh pending cache should include the additional pending block"
    );
}

#[test]
fn store_block_rejects_when_storage_exceeds_budget() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let mut blocks = NativeBlocks::new();
    let first_block = blocks.next();
    let second_block = blocks.next();
    let block1_required =
        Kura::block_required_bytes(&first_block, None).expect("block1 required bytes");
    let block2_required =
        Kura::block_required_bytes(&second_block, None).expect("block2 required bytes");
    let kura_cfg = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    let (mut kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    publish_initial_configured_lane_geometry_for_test(
        &kura,
        &RuntimeLaneConfig::default(),
        &BTreeMap::new(),
    );
    let baseline = canonical_storage_budget_base_for_test(&kura);
    Arc::get_mut(&mut kura)
        .expect("exclusive kura handle")
        .max_disk_usage_bytes = baseline.saturating_add(block1_required.max(block2_required));
    kura.store_block(first_block).expect("store first block");
    let err = kura
        .store_block(second_block)
        .expect_err("stored bytes should exceed budget");
    assert!(
        matches!(err, Error::StorageBudgetExceeded { .. }),
        "unexpected storage rejection: {err:?}"
    );
}

#[test]
fn store_block_rejects_when_single_block_exceeds_budget() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let kura_cfg = kura_config_for_dir(&temp_dir, NonZeroUsize::new(1).expect("non-zero"));
    let (mut kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let used = kura.kura_disk_usage_bytes().expect("baseline usage");
    let overhead = BlockIndex::SIZE.saturating_add(SIZE_OF_BLOCK_HASH);
    let budget_limit = used
        .saturating_add(overhead.saturating_mul(2))
        .saturating_add(1);
    Arc::get_mut(&mut kura)
        .expect("exclusive kura handle")
        .max_disk_usage_bytes = budget_limit;
    let block1 = native_storage_frames(1).pop().unwrap();
    let block1_required = Kura::block_required_bytes(&block1, None).expect("block1 bytes");
    assert!(
        block1_required > budget_limit,
        "expected block to exceed budget"
    );
    let err = kura
        .store_block((block1).clone())
        .expect_err("single block larger than the budget should be rejected");
    assert!(matches!(err, Error::StorageBudgetExceeded { .. }));
    assert_eq!(kura.blocks_count(), 0);
}

#[test]
fn store_block_rejects_when_sidecar_bytes_exceed_budget() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let block = NativeBlocks::new().next();
    let budget_limit = Kura::block_required_bytes(&block, None).expect("block bytes");
    let kura_cfg = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    let (mut kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let exact_limit = canonical_storage_budget_base_for_test(&kura).saturating_add(budget_limit);
    Arc::get_mut(&mut kura)
        .expect("exclusive kura handle")
        .max_disk_usage_bytes = exact_limit;
    let blocks_dir = Kura::canonical_storage_path(temp_dir.path());
    let pipeline_dir = blocks_dir.join(PIPELINE_DIR_NAME);
    std::fs::create_dir_all(&pipeline_dir).expect("create pipeline dir");
    std::fs::write(pipeline_dir.join(PIPELINE_SIDECARS_DATA_FILE), [0u8; 1])
        .expect("write sidecar data");
    kura.refresh_disk_usage_bytes()
        .expect("refresh disk usage after sidecar write");
    let err = kura
        .store_block(block)
        .expect_err("sidecar bytes should exceed budget");
    assert!(matches!(err, Error::StorageBudgetExceeded { .. }));
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 0);
    assert_eq!(
        fs::read(pipeline_dir.join(PIPELINE_SIDECARS_DATA_FILE)).unwrap(),
        [0]
    );
}

#[test]
fn kura_disk_usage_includes_temp_and_debug_files() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let mut kura_cfg = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    kura_cfg.debug_output_new_blocks = true;
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let base = kura.disk_usage_bytes().expect("base usage");
    let blocks_dir = Kura::canonical_storage_path(temp_dir.path());
    let debug_path = kura
        .block_plain_text_path
        .lock()
        .clone()
        .expect("debug path");
    std::fs::write(&debug_path, [0u8; 7]).expect("write debug blocks");
    let temp_marker = blocks_dir
        .join(COUNT_FILE_NAME)
        .with_extension("norito.tmp");
    std::fs::write(&temp_marker, [0u8; 5]).expect("write temp marker");
    let pipeline_dir = blocks_dir.join(PIPELINE_DIR_NAME);
    std::fs::create_dir_all(&pipeline_dir).expect("create pipeline dir");
    let temp_sidecar = pipeline_dir
        .join(PIPELINE_SIDECARS_DATA_FILE)
        .with_extension("norito.tmp");
    std::fs::write(&temp_sidecar, [0u8; 3]).expect("write temp sidecar");
    let updated = kura.refresh_disk_usage_bytes().expect("usage with extras");
    let extra = 7u64 + 5 + 3;
    assert_eq!(updated, base.saturating_add(extra));
}

#[test]
fn combined_blocks_root_scan_separates_enforced_and_total_only_bytes() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let blocks_root = temp_dir.path().join("blocks");
    let blocks_dir = blocks_root.join("canonical");
    std::fs::create_dir_all(&blocks_dir).expect("create block store");
    std::fs::write(blocks_dir.join(DATA_FILE_NAME), [0u8; 11]).expect("write budgeted block bytes");
    let retained_dir = blocks_dir.join(DA_BLOCKS_DIR_NAME);
    std::fs::create_dir_all(&retained_dir).expect("create actual DA custody directory");
    std::fs::write(retained_dir.join("accounting.norito"), [0u8; 7])
        .expect("write total-only DA bytes");

    let (enforced, total) = Kura::blocks_root_usage_bytes(&blocks_root)
        .expect("scan enforced and total usage together");
    assert_eq!(enforced, 11);
    assert_eq!(total, 18);
}

#[test]
fn total_disk_usage_scan_retries_across_replacement_and_unfinished_mutation() {
    let (temp_dir, _config, kura) = kura_root_fixture(BLOCKS_IN_MEMORY);
    let pipeline_dir = Kura::canonical_storage_path(temp_dir.path()).join(PIPELINE_DIR_NAME);
    std::fs::create_dir_all(&pipeline_dir).expect("create actual pipeline accounting directory");
    let path = pipeline_dir.join("accounting-race.norito");
    std::fs::write(&path, [0_u8; 4]).expect("seed existing accounted file");
    let enforced_baseline = kura
        .refresh_disk_usage_bytes()
        .expect("establish enforced-usage baseline");
    let baseline = kura
        .refresh_total_disk_usage_bytes()
        .expect("establish total-usage baseline");
    kura.pause_next_total_disk_usage_scan_after_scan_for_tests();
    let scan_kura = Arc::clone(&kura);
    let (scan_tx, scan_rx) = mpsc::channel();
    let scan = thread::spawn(move || {
        scan_tx
            .send(scan_kura.refresh_total_disk_usage_bytes())
            .expect("report total-usage scan result");
    });
    let deadline = Instant::now() + crate::unit_test_support::HANG_LIMIT;
    while !kura.total_disk_usage_scan_paused_for_tests() {
        assert!(
            Instant::now() < deadline,
            "total-usage scan did not reach its publication barrier"
        );
        thread::yield_now();
    }
    let accounting_mutation = kura.begin_total_disk_usage_mutation();
    std::fs::write(&path, [0_u8; 9]).expect("replace existing accounted file");
    kura.update_disk_usage_delta(4, 9);
    accounting_mutation.finish();
    assert!(
        matches!(
            scan_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ),
        "a stale scan must not publish before its deterministic barrier is released"
    );
    kura.resume_total_disk_usage_scan_for_tests();
    let refreshed = scan_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("total-usage scan must retry")
        .expect("retried total-usage scan succeeds");
    scan.join().expect("join total-usage scan");
    let exact_after_replacement = kura
        .kura_total_disk_usage_bytes()
        .expect("rescan after replacement");
    assert_eq!(exact_after_replacement, baseline.saturating_add(5));
    assert_eq!(refreshed, exact_after_replacement);
    assert_eq!(
        kura.disk_usage_total.load(Ordering::Relaxed),
        exact_after_replacement,
        "generation change must force the stale scan to retry before publication"
    );
    assert_eq!(
        kura.disk_usage.load(Ordering::Relaxed),
        enforced_baseline.saturating_add(5)
    );
    kura.pause_next_total_disk_usage_scan_after_scan_for_tests();
    let budget_scan_kura = Arc::clone(&kura);
    let (budget_tx, budget_rx) = mpsc::channel();
    let budget_scan = thread::spawn(move || {
        budget_tx
            .send(budget_scan_kura.refresh_disk_usage_bytes())
            .expect("report enforced-usage scan result");
    });
    let deadline = Instant::now() + crate::unit_test_support::HANG_LIMIT;
    while !kura.total_disk_usage_scan_paused_for_tests() {
        assert!(
            Instant::now() < deadline,
            "enforced-usage scan did not reach its publication barrier"
        );
        thread::yield_now();
    }
    let budget_mutation = kura.begin_total_disk_usage_mutation();
    std::fs::write(&path, [0_u8; 11]).expect("replace existing budgeted file");
    kura.update_disk_usage_delta(9, 11);
    budget_mutation.finish();
    assert!(matches!(
        budget_rx.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    ));
    kura.resume_total_disk_usage_scan_for_tests();
    let refreshed_enforced = budget_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("enforced-usage scan must retry")
        .expect("retried enforced-usage scan succeeds");
    budget_scan.join().expect("join enforced-usage scan");
    let exact_enforced = kura
        .kura_disk_usage_bytes()
        .expect("rescan enforced usage after replacement");
    let exact_total = kura
        .kura_total_disk_usage_bytes()
        .expect("rescan total usage after budget replacement");
    assert_eq!(refreshed_enforced, exact_enforced);
    assert_eq!(
        kura.disk_usage.load(Ordering::Relaxed),
        exact_enforced,
        "stale enforced scan must retry before publication"
    );
    assert_eq!(
        kura.disk_usage_total.load(Ordering::Relaxed),
        exact_total,
        "combined refresh must publish total usage from the same stable generation"
    );
    let unfinished = kura.begin_total_disk_usage_mutation();
    std::fs::write(&path, [0_u8; 13]).expect("simulate a partially accounted replacement");
    drop(unfinished);
    assert!(
        !kura.disk_usage_total_initialized.load(Ordering::Relaxed),
        "an unfinished mutation must invalidate the total cache"
    );
    assert!(
        !kura.disk_usage_initialized.load(Ordering::Relaxed),
        "an unfinished mutation must invalidate the enforced cache"
    );
    let exact_after_unfinished = kura
        .kura_total_disk_usage_bytes()
        .expect("rescan unfinished replacement");
    let exact_enforced_after_unfinished = kura
        .kura_disk_usage_bytes()
        .expect("rescan enforced usage after unfinished replacement");
    assert_eq!(exact_after_unfinished, exact_total.saturating_add(2));
    assert_eq!(
        kura.refresh_disk_usage_bytes()
            .expect("invalidated enforced cache must refresh on demand"),
        exact_enforced_after_unfinished
    );
    assert_eq!(
        kura.disk_usage_bytes()
            .expect("combined refresh must restore the total cache"),
        exact_after_unfinished
    );
    assert!(kura.disk_usage_initialized.load(Ordering::Relaxed));
    assert!(kura.disk_usage_total_initialized.load(Ordering::Relaxed));
}

#[test]
fn cached_total_usage_read_waits_for_in_flight_mutation_publication() {
    let (_temp_dir, _config, kura) = kura_root_fixture(BLOCKS_IN_MEMORY);
    kura.refresh_disk_usage_bytes()
        .expect("establish exact disk-usage baseline");
    let baseline_total = kura
        .disk_usage_bytes()
        .expect("read exact total-usage baseline");
    let journal_path = kura
        .store_root()
        .join(crate::query::index_status::QueryIndexJournal::JOURNAL_FILE);
    assert!(!journal_path.exists());
    let accounting_mutation = kura.begin_total_disk_usage_mutation();
    std::fs::write(&journal_path, [0xA5_u8; 17]).expect("write an in-flight counted journal");
    let reader_kura = Arc::clone(&kura);
    let (reader_tx, reader_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        reader_tx
            .send(reader_kura.disk_usage_bytes())
            .expect("report cached total-usage read");
    });
    assert!(
        matches!(
            reader_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ),
        "a cached total read must not observe an in-flight filesystem mutation"
    );
    kura.update_disk_usage_delta(0, 17);
    accounting_mutation.finish();
    let observed = reader_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("cached reader must resume after publication")
        .expect("cached total-usage read succeeds");
    reader.join().expect("join cached total-usage reader");
    assert_eq!(observed, baseline_total.saturating_add(17));
    assert_eq!(
        observed,
        kura.kura_total_disk_usage_bytes()
            .expect("scan exact usage after publication")
    );
}

#[test]
fn total_only_refresh_invalidates_cached_total_on_scan_error() {
    let (_temp_dir, _config, kura) = kura_root_fixture(BLOCKS_IN_MEMORY);
    kura.refresh_disk_usage_bytes()
        .expect("establish exact disk-usage baseline");
    let cached_total = kura.disk_usage_total.load(Ordering::Relaxed);
    let cached_enforced = kura.disk_usage.load(Ordering::Relaxed);
    let blocks_dir = kura.active_blocks_dir.lock().clone();
    let invalid_total_only_directory = blocks_dir.join(DA_BLOCKS_DIR_NAME);
    std::fs::write(&invalid_total_only_directory, b"not a directory")
        .expect("plant invalid total-only directory path");
    assert!(kura.refresh_total_disk_usage_bytes().is_err());
    assert!(
        !kura.disk_usage_total_initialized.load(Ordering::Relaxed),
        "a failed total-only scan must invalidate the old total cache"
    );
    assert!(
        kura.disk_usage_initialized.load(Ordering::Relaxed),
        "a total-only scan failure must not discard an unchanged enforced cache"
    );
    assert_eq!(kura.disk_usage_total.load(Ordering::Relaxed), cached_total);
    assert_eq!(kura.disk_usage.load(Ordering::Relaxed), cached_enforced);
    std::fs::remove_file(&invalid_total_only_directory).expect("remove invalid total-only path");
    assert_eq!(
        kura.disk_usage_bytes()
            .expect("invalidated total cache refreshes on demand"),
        kura.kura_total_disk_usage_bytes()
            .expect("scan exact total usage after recovery")
    );
    assert!(kura.disk_usage_total_initialized.load(Ordering::Relaxed));
}

#[test]
fn combined_disk_usage_refresh_invalidates_both_caches_on_total_scan_error() {
    let (_temp_dir, _config, kura) = kura_root_fixture(BLOCKS_IN_MEMORY);
    let enforced_before = kura
        .refresh_disk_usage_bytes()
        .expect("establish enforced baseline");
    assert!(kura.durable_budget_snapshot().is_some());
    let total_before = kura.disk_usage_total.load(Ordering::Relaxed);
    let blocks_dir = kura.active_blocks_dir.lock().clone();
    let invalid_total_only_directory = blocks_dir.join(DA_BLOCKS_DIR_NAME);
    std::fs::write(&invalid_total_only_directory, b"not a directory")
        .expect("plant invalid total-only directory path");
    assert!(kura.refresh_disk_usage_bytes().is_err());
    assert!(!kura.disk_usage_initialized.load(Ordering::Relaxed));
    assert!(!kura.disk_usage_total_initialized.load(Ordering::Relaxed));
    assert!(
        kura.durable_budget_snapshot().is_none(),
        "a failed combined scan must invalidate the durable-budget snapshot"
    );
    assert_eq!(kura.disk_usage.load(Ordering::Relaxed), enforced_before);
    assert_eq!(
        kura.disk_usage_total.load(Ordering::Relaxed),
        total_before,
        "a failed combined scan must not partially publish either counter"
    );
    std::fs::remove_file(&invalid_total_only_directory).expect("remove invalid total-only path");
    kura.refresh_disk_usage_bytes()
        .expect("combined refresh recovers after invalid path removal");
    assert!(kura.disk_usage_initialized.load(Ordering::Relaxed));
    assert!(kura.disk_usage_total_initialized.load(Ordering::Relaxed));
}

#[test]
fn retained_physical_custody_remains_accounted_without_release_authority() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let kura_cfg = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    let (mut kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &RuntimeLaneConfig::default())
            .expect("initialize kura");
    let baseline = kura.refresh_disk_usage_bytes().expect("baseline usage");
    let geometry_file = temp_dir
        .path()
        .join("retired/lane_geometry/transition/lane_0000000001/blocks/data.norito");
    std::fs::create_dir_all(geometry_file.parent().expect("geometry parent"))
        .expect("create geometry archive");
    std::fs::write(&geometry_file, [0u8; 7]).expect("write geometry evidence");
    let geometry_journal = kura.lane_geometry_journal_path();
    let authenticated_journal = fs::read(&geometry_journal)
        .expect("fresh Kura retains its authenticated configured catalog baseline");
    let with_evidence = kura
        .refresh_disk_usage_bytes()
        .expect("usage with geometry evidence");
    assert_eq!(with_evidence, baseline.saturating_add(7));
    assert_eq!(
        std::fs::read(&geometry_file).expect("geometry evidence retained"),
        [0u8; 7]
    );
    assert_eq!(
        fs::read(&geometry_journal).expect("retained journal"),
        authenticated_journal
    );
    let retired_root = temp_dir.path().join("retired");
    let retired_blocks = retired_root.join("blocks/unowned-accounting-fixture");
    std::fs::create_dir_all(&retired_blocks).expect("create unowned retired blocks");
    std::fs::write(retired_blocks.join(DATA_FILE_NAME), [0u8; 3])
        .expect("write unowned retired block bytes");
    assert_eq!(
        kura.refresh_disk_usage_bytes()
            .expect("usage with unowned retired bytes"),
        baseline.saturating_add(10)
    );
    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = baseline + 10;
    let before = snapshot_regular_files_recursively(&kura.store_root());
    let block = native_storage_frames(1).pop().unwrap();
    // Exhaustion must not turn physically retained bytes into releasable custody.
    assert!(matches!(
        kura.store_block(block),
        Err(Error::StorageBudgetExceeded { .. })
    ));
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 0);
    assert_eq!(
        snapshot_regular_files_recursively(&kura.store_root()),
        before
    );
    assert_eq!(kura.refresh_disk_usage_bytes().unwrap(), baseline + 10);
    assert!(retired_root.join("blocks").is_dir());
    assert!(geometry_file.is_file());
    assert_eq!(fs::read(geometry_journal).unwrap(), authenticated_journal);
}

#[test]
fn store_block_rejects_when_other_lane_storage_exceeds_budget() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let store_root = temp_dir.path().to_path_buf();
    let lane_count = NonZeroU32::new(2).expect("non-zero lane count");
    let lane0 = ModelLaneConfig::default();
    let lane1 = ModelLaneConfig {
        id: LaneId::from(1),
        alias: "beta".to_string(),
        ..ModelLaneConfig::default()
    };
    let catalog = LaneCatalog::new(lane_count, vec![lane0, lane1]).expect("lane catalog");
    let lane_config = RuntimeLaneConfig::from_catalog(&catalog);
    let block = NativeBlocks::new().next();
    let budget_limit = Kura::block_required_bytes(&block, None).expect("block bytes");
    let kura_cfg = kura_config_for_path(&store_root, BLOCKS_IN_MEMORY);
    let (mut kura, _) = test_kura_with_default_lane_markers(&kura_cfg, &lane_config);
    let exact_limit = canonical_storage_budget_base_for_test(&kura).saturating_add(budget_limit);
    let lane1_entry = kura
        .lane_storage_entry(LaneId::from(1))
        .expect("exact lane 1 identity");
    let physical_bytes = block.encode_wire().unwrap();
    fs::write(
        lane1_entry.blocks_dir(&store_root).join(DATA_FILE_NAME),
        &physical_bytes,
    )
    .expect("place actual native wire under an independently counted admitted instance");
    let lane1_before = snapshot_regular_files_recursively(&lane1_entry.blocks_dir(&store_root));
    assert!(
        canonical_storage_budget_base_for_test(&kura).saturating_add(budget_limit) > exact_limit
    );
    Arc::get_mut(&mut kura)
        .expect("exclusive kura handle")
        .max_disk_usage_bytes = exact_limit;
    let err = kura
        .store_block(block)
        .expect_err("lane 1 bytes should exceed budget");
    assert!(
        matches!(err, Error::StorageBudgetExceeded { .. }),
        "unexpected storage rejection: {err:?}"
    );
    assert_eq!(
        snapshot_regular_files_recursively(&lane1_entry.blocks_dir(&store_root)),
        lane1_before,
        "budget rejection cannot reclaim live lane-1 evidence"
    );
}

#[test]
fn store_block_does_not_depend_on_writer_channel() {
    let kura = Kura::blank_kura_for_testing();
    kura.block_notify_rx.lock().take();
    let block = NativeBlocks::new().next();
    kura.store_block(block).expect("store block");
    assert_eq!(kura.blocks_count(), 1);
}

#[test]
fn store_block_does_not_depend_on_writer_fault() {
    let kura = Kura::blank_kura_for_testing();
    kura.record_writer_fault("test", &Error::BlockWriterUnavailable);
    let block = NativeBlocks::new().next();
    kura.store_block(block).expect("store block");
    assert_eq!(kura.blocks_count(), 1);
}

#[test]
fn store_block_treats_readable_new_marker_after_ack_failure_as_committed() {
    let temp_dir = TempDir::new().expect("create Kura root");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_mode = FsyncMode::Batched;
    config.fsync_interval = Duration::from_secs(60);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("open Kura");
    kura.block_store
        .lock()
        .fail_next_commit_marker_ack_after_persist
        .store(true, Ordering::Release);
    let block = NativeBlocks::new().next();
    kura.store_block((block).clone())
        .expect("readable new marker is committed success");
    assert_eq!(kura.blocks_count(), 1);
    assert_eq!(
        kura.get_durable_block_hash(nonzero!(1_usize)),
        Some(block.hash())
    );
    assert_eq!(
        kura.get_block(
            nonzero!(1_usize),
            &crate::state::AllocationBudget::new(64 * 1024 * 1024)
        )
        .expect("completed structural storage read")
        .as_deref(),
        Some(block.as_ref())
    );
    assert!(!kura.canonical_storage_poisoned.load(Ordering::Acquire));
}

#[test]
fn unreadable_append_marker_state_poison_gates_live_kura_and_restart_rolls_back() {
    let temp_dir = TempDir::new().expect("create Kura root");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_mode = FsyncMode::Batched;
    config.fsync_interval = Duration::from_secs(60);
    {
        let (kura, _) = test_kura_with_default_lane_markers(&config, &RuntimeLaneConfig::default());
        kura.block_store
            .lock()
            .fail_next_commit_marker_write_and_readback
            .store(true, Ordering::Release);
        let block = NativeBlocks::new().next();
        assert!(matches!(
            kura.store_block(block),
            Err(Error::DaBlockRewriteCommitStateUnknown { .. })
        ));
        assert!(kura.canonical_storage_poisoned.load(Ordering::Acquire));
        assert!(matches!(
            kura.get_block(
                nonzero!(1_usize),
                &crate::state::AllocationBudget::new(64 * 1024 * 1024)
            ),
            Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_))
        ));
        assert!(matches!(
            kura.store_block(NativeBlocks::new().next()),
            Err(Error::CanonicalStoragePoisoned)
        ));
    }
    let (reopened, count) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("old marker prunes the ambiguous unpublished append on restart");
    assert_eq!(count.0, 0);
    assert_eq!(reopened.blocks_count(), 0);
}

#[test]
fn unknown_marker_resolution_selects_exact_native_append_without_publishing_stale_indexes() {
    for new_marker_won in [false, true] {
        let temp_dir = TempDir::new().expect("create Kura root");
        let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
        config.fsync_mode = FsyncMode::Batched;
        config.fsync_interval = Duration::from_secs(60);
        {
            let (kura, _) =
                test_kura_with_default_lane_markers(&config, &RuntimeLaneConfig::default());
            let block = native_storage_frames(1).pop().unwrap();
            let store = kura.block_store.lock();
            if new_marker_won {
                store
                    .fail_next_commit_marker_ack_and_readback
                    .store(true, Ordering::Release);
            } else {
                store
                    .fail_next_commit_marker_write_and_readback
                    .store(true, Ordering::Release);
            }
            drop(store);
            assert!(matches!(
                kura.store_block(block),
                Err(Error::DaBlockRewriteCommitStateUnknown { .. })
            ));
            assert!(kura.canonical_storage_poisoned.load(Ordering::Acquire));
            assert!(kura.block_data.lock().is_empty());
            assert!(kura.block_height_index.lock().is_empty());
            let transaction_index = kura.transaction_entrypoint_index.lock();
            assert!(transaction_index.indexed_heights.is_empty());
            assert!(transaction_index.incomplete_heights.is_empty());
            assert!(transaction_index.heights_by_entrypoint.is_empty());
            drop(transaction_index);
            assert_eq!(
                kura.durable_budget_persisted_count.load(Ordering::Acquire),
                0,
                "fatal publication must not advance process-local budget metadata"
            );
            assert_eq!(
                kura.block_store
                    .lock()
                    .read_commit_marker()
                    .expect("read selected marker")
                    .expect("marker exists")
                    .count,
                u64::from(new_marker_won),
                "the durable marker, not process-local metadata, selects restart recovery"
            );
        }
        let (reopened, count) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("startup resolves exact native append by original durable marker");
        assert_eq!(count.0, usize::from(new_marker_won));
        assert!(reopened.lane_storage_entries.lock().is_empty());
        assert!(!reopened.canonical_storage_poisoned.load(Ordering::Acquire));
        if new_marker_won {
            let original = native_storage_frames(1).pop().unwrap();
            assert_eq!(
                reopened
                    .canonical_block_wire_bytes_for_testing(nonzero!(1_usize))
                    .unwrap(),
                original.encode_wire().unwrap()
            );
        }
    }
}

#[cfg(feature = "xmss-finality")]
#[test]
fn xmss_shares_and_proofs_are_charged_once_across_rescans() {
    let (_dir, _config, kura) = kura_root_fixture(BLOCKS_IN_MEMORY);
    let base = kura.refresh_disk_usage_bytes().unwrap();
    let total = kura.disk_usage_bytes().unwrap();
    let mut added = 0;
    for name in crate::sumeragi::finality::xmss::ARCHIVES {
        let directory =
            iroha_fs::PrivateDirectory::open_or_create(kura.store_root().join(name)).unwrap();
        let bytes = [0x73; 123];
        kura.write_xmss_entry(&directory, "entry", &bytes).unwrap();
        added += bytes.len() as u64;
        assert_eq!(kura.disk_usage_bytes().unwrap(), total + added);
        assert_eq!(kura.refresh_disk_usage_bytes().unwrap(), base + added);
        assert!(kura.write_xmss_entry(&directory, "entry", &bytes).is_err());
        assert_eq!(kura.refresh_disk_usage_bytes().unwrap(), base + added);
        assert_eq!(kura.disk_usage_bytes().unwrap(), total + added);
    }
}
