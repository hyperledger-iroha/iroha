//! A published block's check, its evidence and its custody.

use super::{tests::transfer_parent, *};
use crate::isi::{registry, set_instruction_registry};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

// What a test runs before the ordinary decoder on its own thread, and after the
// prepared decoder on the second one.
pub(super) type BesideHooks = (Box<dyn FnOnce()>, Box<dyn FnOnce() + Send>);

// Runs its hook when the second thread leaves the prepared decoder.
pub(super) struct AfterDecode(pub(super) Option<Box<dyn FnOnce() + Send>>);

impl Drop for AfterDecode {
    fn drop(&mut self) {
        if let Some(run) = self.0.take() {
            run();
        }
    }
}

// The worker is another thread. It has to see the reader's registry, so do
// not inherit a test thread's local override.
fn with_shared_registry(check: fn()) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

fn source(wire: &[u8], pool: &AllocationBudget) -> ChargedBuffer<u8> {
    let mut input = ChargedBuffer::new(wire.len(), pool).unwrap();
    input.append(wire).unwrap();
    input
}

// A certified block whose children are funded like the executor's own.
fn resident(count: usize, pool: &AllocationBudget) -> (SharedSignedBlock, Vec<u8>) {
    funded(&transfer_parent(count), pool)
}

// A frame above the size at which both decoders may run at once.
fn large_resident(pool: &AllocationBudget) -> (SharedSignedBlock, Vec<u8>) {
    let mut block = transfer_parent(3);
    block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
        vec![1],
        vec![2],
        vec![3],
        vec![4; MIN_OVERLAP_BYTES],
    )));
    funded(&block, pool)
}

fn funded(block: &SignedBlock, pool: &AllocationBudget) -> (SharedSignedBlock, Vec<u8>) {
    let wire = block.encode_wire().unwrap();
    // The first decode may install the default registry. A check that spans
    // that transition has to refuse.
    drop(CheckedWire::decode(&wire).unwrap());
    let input = source(&wire, pool);
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(pool).unwrap();
    let block = CheckedWire::decode_prepared(&mut decoder, &input)
        .unwrap()
        .into_block();
    (SharedSignedBlock::try_new(block, pool).unwrap(), wire)
}

fn read(
    cache: &ParentWireCache,
    wire: &[u8],
    resident: &SharedSignedBlock,
    pool: &AllocationBudget,
) -> Result<MeasuredBlockWire, core::DecodeAttemptError> {
    cache.decode(
        SharedSignedBlock::reserve(pool).unwrap(),
        wire,
        pool,
        Some(resident.clone()),
    )
}

fn join(cache: &ParentWireCache) {
    let worker = cache.worker.lock().unwrap().take();
    worker.expect("started check").join().unwrap();
    assert!(cache.slots.checking().is_none());
}

#[test]
fn published_parent_serves_both_readers_and_returns_every_charge() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(8 << 20);
        let images = AllocationBudget::new(8 << 20);
        let (resident, wire) = resident(3, &pool);
        let input = source(&wire, &pool);
        let cache = ParentWireCache::default();
        assert!(
            cache
                .reuse_prepared(resident.clone(), &input, &pool)
                .is_none()
        );
        cache.start(&resident, &images);
        // The first reader itself waits until the whole check has ended.
        PUBLISHED_HITS.set(0);
        let prepared = cache
            .reuse_prepared(resident.clone(), &input, &pool)
            .unwrap();
        let ordinary = read(&cache, &wire, &resident, &pool).unwrap();
        assert_eq!(PUBLISHED_HITS.get(), 2);
        let expected = proposal_wire(&resident).unwrap();
        for hit in [&prepared, &ordinary] {
            assert!(SharedSignedBlock::ptr_eq(hit.block(), &resident));
            assert_eq!(
                hit.proposal_identity(),
                Some(MeasuredBlockWire::identities(&wire).unwrap().proposal)
            );
            assert_eq!(
                hit.executed_identity().unwrap(),
                resident.executed_block_wire_identity().unwrap()
            );
            let mut bytes = vec![0x55; expected.len()];
            assert!(hit.try_write_parent_proposal_into(&resident, &mut bytes));
            assert_eq!(bytes, expected);
        }
        join(&cache);
        assert!(images.reserved_bytes() >= wire.len());
        drop((prepared, ordinary, cache));
        assert_eq!(images.reserved_bytes(), 0);
        drop((input, resident));
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn published_parent_refuses_other_bytes_certificates_pools_scopes_and_registries() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(8 << 20);
        let images = AllocationBudget::new(8 << 20);
        let (resident, wire) = resident(2, &pool);
        let input = source(&wire, &pool);
        let cache = ParentWireCache::default();
        cache.start(&resident, &images);
        join(&cache);
        PUBLISHED_HITS.set(0);

        // The version, header, body and certificate all belong to the evidence.
        for offset in [0, 1, wire.len() / 2, wire.len() - 1] {
            let mut changed = wire.clone();
            changed[offset] ^= 1;
            let refused = read(&cache, &changed, &resident, &pool)
                .err()
                .expect("changed frame");
            let expected = CheckedWire::decode(&changed).err().expect("changed frame");
            assert_eq!(refused.kind(), expected.kind());
            assert_eq!(refused.to_string(), expected.to_string());
            let changed = source(&changed, &pool);
            assert!(
                cache
                    .reuse_prepared(resident.clone(), &changed, &pool)
                    .is_none()
            );
        }

        // A valid frame of the same header with another certificate, both as
        // the source and as the resident.
        let mut changed = resident.as_ref().clone();
        changed.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![9],
            vec![2],
            vec![3],
            vec![4],
        )));
        let other = SharedSignedBlock::try_new(changed, &pool).unwrap();
        assert_eq!(other.hash(), resident.hash());
        let other_wire = other.encode_wire().unwrap();
        assert_eq!(other_wire.len(), wire.len());
        for (block, bytes) in [
            (&other, &wire),
            (&resident, &other_wire),
            (&other, &other_wire),
        ] {
            assert!(cache.reuse(block.clone(), bytes, &pool, false).is_none());
        }
        assert_eq!(
            read(&cache, &wire, &other, &pool).unwrap().block(),
            &resident
        );

        norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            assert!(cache.reuse(resident.clone(), &wire, &pool, false).is_none());
            assert!(
                cache
                    .reuse_prepared(resident.clone(), &input, &pool)
                    .is_none()
            );
        });
        {
            let _flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
            assert!(cache.reuse(resident.clone(), &wire, &pool, false).is_none());
        }
        assert!(
            cache
                .reuse(resident.clone(), &wire, &images, false)
                .is_none()
        );
        assert_eq!(PUBLISHED_HITS.get(), 0);
        assert!(cache.reuse(resident.clone(), &wire, &pool, false).is_some());
        assert_eq!(PUBLISHED_HITS.get(), 1);

        // The same frame under a new installation needs a new decode.
        set_instruction_registry(registry::default());
        assert!(cache.reuse(resident.clone(), &wire, &pool, false).is_none());
        assert!(
            cache
                .reuse_prepared(resident.clone(), &input, &pool)
                .is_none()
        );
        let fresh = read(&cache, &wire, &resident, &pool).unwrap();
        assert!(!SharedSignedBlock::ptr_eq(fresh.block(), &resident));
        assert_eq!(fresh.block(), &resident);
        assert_eq!(PUBLISHED_HITS.get(), 1);
        // A check cannot vouch for a registry its own thread does not use.
        let stale = ParentWireCache::default();
        stale.start(&resident, &images);
        join(&stale);
        let height = resident.header().height().get();
        assert!(stale.slots.witness(height).lock().unwrap().is_none());

        drop((cache, stale, fresh, input, other, resident));
        assert_eq!(images.reserved_bytes(), 0);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn published_parent_without_storage_leaves_both_original_decoders() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(8 << 20);
        let (resident, wire) = resident(2, &pool);
        let input = source(&wire, &pool);
        let image = wire.len() + Image::allocation_layout().size();
        // The last pool funds the image but not the prepared decoder.
        for (bytes, ordinary) in [(0, false), (image - 1, false), (image, true)] {
            let images = AllocationBudget::new(bytes);
            let cache = ParentWireCache::default();
            cache.start(&resident, &images);
            join(&cache);
            let hit = cache.reuse(resident.clone(), &wire, &pool, false);
            assert_eq!(hit.is_some(), ordinary);
            assert!(
                cache
                    .reuse_prepared(resident.clone(), &input, &pool)
                    .is_none()
            );
            let plain = read(&cache, &wire, &resident, &pool).unwrap();
            assert_eq!(plain.block(), &resident);
            let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
            let height = resident.header().height().get();
            let paid = cache
                .decode_prepared(height, &mut decoder, &input, Some(&resident))
                .unwrap()
                .into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
            assert_eq!(paid.block(), &resident);
            drop((hit, plain, paid, decoder, cache));
            assert_eq!(images.reserved_bytes(), 0);
        }
        drop((input, resident));
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn publishing_starts_only_for_a_large_block_in_an_unmetered_scope() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(64 << 20);
        let cache = ParentWireCache::default();
        let (small, _) = resident(1, &pool);
        cache.publish(&small);
        assert!(cache.worker.lock().unwrap().is_none());
        let (large, wire) = resident(MIN_PUBLISHED_ENTRIES, &pool);
        norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            cache.publish(&large);
        });
        assert!(cache.worker.lock().unwrap().is_none());
        cache.publish(&large);
        join(&cache);
        PUBLISHED_HITS.set(0);
        let hit = read(&cache, &wire, &large, &pool).unwrap();
        assert!(SharedSignedBlock::ptr_eq(hit.block(), &large));
        assert_eq!(PUBLISHED_HITS.get(), 1);

        // A later block of the same slot releases the older graph, whether it
        // is too small to check or its own check refuses it.
        let height = large.header().height().get();
        assert_eq!(small.header().height().get(), height);
        let kept = || cache.slots.witness(height).lock().unwrap().is_some();
        assert!(kept());
        cache.publish(&small);
        assert!(!kept());
        cache.publish(&large);
        join(&cache);
        assert!(kept());
        let mut open = large.as_ref().clone();
        open.set_commit_certificate(None);
        let open = SharedSignedBlock::try_new(open, &pool).unwrap();
        cache.publish(&open);
        join(&cache);
        assert!(!kept());
        drop((hit, cache, small, large, open));
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn ended_check_releases_only_its_own_readers() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(8 << 20);
        let (resident, _) = resident(1, &pool);
        let twin = SharedSignedBlock::try_new(resident.as_ref().clone(), &pool).unwrap();
        let slots = Arc::new(Slots::default());
        let check = PublishedCheck::begin(&slots, &resident);
        // An equal block in another allocation never waits.
        slots.settle(&twin, true);
        std::thread::scope(|scope| {
            let ordinary = scope.spawn(|| slots.settle(&resident, false));
            let prepared = scope.spawn(|| slots.settle(&resident, true));
            assert!(!ordinary.is_finished() && !prepared.is_finished());
            check.settle_ordinary();
            ordinary.join().unwrap();
            assert!(!prepared.is_finished());
            // A panic or a thread that never started ends in this drop.
            drop(check);
            prepared.join().unwrap();
        });
        assert!(slots.checking().is_none());
        drop((slots, twin, resident));
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn both_decoders_of_a_large_parent_run_at_once_only_with_credit() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let input = source(&wire, &pool);
        let height = resident.header().height().get();
        let credit = wire.len() * GRAPH_BYTES_PER_WIRE_BYTE;
        for (funds, beside) in [(credit, 1), (credit - 1, 0), (0, 0)] {
            let images = AllocationBudget::new(32 << 20);
            let graphs = AllocationBudget::new(funds);
            let cache = ParentWireCache::default();
            let check = PublishedCheck::begin(&cache.slots, &resident);
            CHECKED_BESIDE.set(0);
            check.run(Registry::capture(), &images, &graphs).unwrap();
            assert_eq!(CHECKED_BESIDE.get(), beside);
            assert_eq!(graphs.reserved_bytes(), 0);
            assert!(cache.slots.checking().is_none());
            {
                let slot = cache.slots.witness(height).lock().unwrap();
                let witness = slot.as_ref().unwrap();
                assert!(witness.ordinary && witness.prepared);
                // There is no digest when another test holds the hasher.
                assert!(
                    witness
                        .source_digest
                        .is_none_or(|digest| digest == Hash::new(&wire))
                );
            }
            let prepared = cache
                .reuse_prepared(resident.clone(), &input, &pool)
                .unwrap();
            let ordinary = read(&cache, &wire, &resident, &pool).unwrap();
            for hit in [&prepared, &ordinary] {
                assert!(SharedSignedBlock::ptr_eq(hit.block(), &resident));
                assert_eq!(
                    hit.executed_identity().unwrap(),
                    resident.executed_block_wire_identity().unwrap()
                );
            }
            drop((check, prepared, ordinary, cache));
            assert_eq!(images.reserved_bytes(), 0);
        }
        drop((input, resident));
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn a_refused_decoder_beside_another_leaves_the_marks_of_the_serial_order() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let height = resident.header().height().get();
        let credit = wire.len() * GRAPH_BYTES_PER_WIRE_BYTE;
        let image = wire.len() + Image::allocation_layout().size();
        // What a check left: whether it passed, and the modes it marked.
        let check = |wire: Option<&[u8]>, images: usize, graphs: usize| {
            let images = AllocationBudget::new(images);
            let graphs = AllocationBudget::new(graphs);
            let slots = Arc::new(Slots::default());
            let check = PublishedCheck::begin(&slots, &resident);
            let passed = match wire {
                None => check.run(Registry::capture(), &images, &graphs),
                Some(wire) => save_image(wire, Registry::capture(), &images)
                    .and_then(|image| check.check(&image, &images, &graphs)),
            };
            let marks = slots
                .witness(height)
                .lock()
                .unwrap()
                .as_ref()
                .map(|witness| (witness.ordinary, witness.prepared));
            drop((check, slots));
            assert_eq!(images.reserved_bytes(), 0);
            assert_eq!(graphs.reserved_bytes(), 0);
            (passed.is_some(), marks)
        };
        // The certificate copy alone needs more than the last pool that refuses.
        for (images, expected) in [
            (image - 1, (false, None)),
            (image, (false, Some((true, false)))),
            (image + 4096, (false, Some((true, false)))),
            (image + MIN_OVERLAP_BYTES, (false, Some((true, false)))),
            (32 << 20, (true, Some((true, true)))),
        ] {
            assert_eq!(check(None, images, 0), expected);
            assert_eq!(
                check(None, images, credit),
                expected,
                "a refused prepared decoder must not mark its mode"
            );
        }
        // A frame that neither decoder accepts leaves no witness at all.
        let mut changed = wire.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        for graphs in [0, credit] {
            assert_eq!(check(Some(&changed), 32 << 20, graphs), (false, None));
        }
        drop(resident);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn a_second_decoder_returns_its_own_graph_or_no_verdict() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let images = AllocationBudget::new(32 << 20);
        let image = save_image(&wire, Registry::capture(), &images).unwrap();
        let (ordinary, prepared) = decode_beside(&image, &images, || 7);
        assert_eq!(ordinary, 7);
        assert_eq!(&prepared.unwrap(), resident.as_ref());
        // No pool left for the prepared decoder; the caller's own result stands.
        let held = images
            .try_reserve_bytes(images.limit_bytes() - images.reserved_bytes())
            .unwrap();
        let (ordinary, prepared) = decode_beside(&image, &images, || 8);
        assert_eq!(ordinary, 8);
        assert!(prepared.is_none());
        drop((held, image, resident));
        assert_eq!(images.reserved_bytes(), 0);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn an_ordinary_reader_is_served_while_the_prepared_decoder_still_runs() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let height = resident.header().height().get();
        let credit = wire.len() * GRAPH_BYTES_PER_WIRE_BYTE;
        let images = AllocationBudget::new(32 << 20);
        let graphs = AllocationBudget::new(credit);
        let cache = ParentWireCache::default();
        let check = PublishedCheck::begin(&cache.slots, &resident);
        let marks = || {
            let slot = cache.slots.witness(height).lock().unwrap();
            let witness = slot.as_ref().unwrap();
            (witness.ordinary, witness.prepared)
        };
        let running = Arc::new(AtomicBool::new(true));
        let (release, released) = mpsc::channel();
        let hold: Box<dyn FnOnce() + Send> = Box::new({
            let running = Arc::clone(&running);
            move || {
                // The limit only ends a check that joins this thread too early.
                let _ = released.recv_timeout(Duration::from_secs(60));
                running.store(false, Ordering::SeqCst);
            }
        });
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                BESIDE_HOOKS.set(Some((Box::new(|| {}), hold)));
                let passed = check.run(Registry::capture(), &images, &graphs);
                (passed, CHECKED_BESIDE.get())
            });
            PUBLISHED_HITS.set(0);
            let served = read(&cache, &wire, &resident, &pool).unwrap();
            assert!(
                running.load(Ordering::SeqCst),
                "an ordinary reader must not wait for the prepared decoder"
            );
            assert!(SharedSignedBlock::ptr_eq(served.block(), &resident));
            assert_eq!(PUBLISHED_HITS.get(), 1);
            assert_eq!(marks(), (true, false));
            assert_eq!(graphs.reserved_bytes(), credit);
            release.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), (Some(()), 1));
        });
        assert_eq!(marks(), (true, true));
        assert_eq!(graphs.reserved_bytes(), 0);
        drop((check, cache));
        assert_eq!(images.reserved_bytes(), 0);
        drop(resident);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn a_refused_ordinary_decoder_discards_a_prepared_verdict_that_came_first() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let height = resident.header().height().get();
        // Too small for this frame. They bind only the thread that enters them.
        let limits = norito::canonical_decode_limits(1);
        norito::with_decode_limits_scope(limits, || {
            assert!(crate::block::decode_parent_candidate(&wire, Some(&resident)).is_err());
        });
        for refused in [false, true] {
            let images = AllocationBudget::new(32 << 20);
            let graphs = AllocationBudget::new(wire.len() * GRAPH_BYTES_PER_WIRE_BYTE);
            let slots = Arc::new(Slots::default());
            let check = PublishedCheck::begin(&slots, &resident);
            let image = save_image(&wire, Registry::capture(), &images).unwrap();
            assert!(decode_saved(&image, &images, ResultOverlap::Serial).is_some());
            let (ended, prepared) = mpsc::channel();
            BESIDE_HOOKS.set(Some((
                Box::new(move || prepared.recv().unwrap()),
                Box::new(move || ended.send(()).unwrap()),
            )));
            let run = || check.check(&image, &images, &graphs);
            let passed = if refused {
                norito::with_decode_limits_scope(limits, run)
            } else {
                run()
            };
            assert_eq!(passed.is_none(), refused);
            assert!(slots.checking().is_none());
            let marks = slots
                .witness(height)
                .lock()
                .unwrap()
                .as_ref()
                .map(|witness| (witness.ordinary, witness.prepared));
            assert_eq!(
                marks,
                (!refused).then_some((true, true)),
                "a prepared verdict must not outlive the refusal of the ordinary decoder"
            );
            assert_eq!(graphs.reserved_bytes(), 0);
            drop((check, image, slots));
            assert_eq!(images.reserved_bytes(), 0);
        }
        drop(resident);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn a_refused_ordinary_decoder_releases_readers_while_the_prepared_decoder_runs() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let height = resident.header().height().get();
        let images = AllocationBudget::new(32 << 20);
        let graphs = AllocationBudget::new(wire.len() * GRAPH_BYTES_PER_WIRE_BYTE);
        let slots = Arc::new(Slots::default());
        let check = PublishedCheck::begin(&slots, &resident);
        let image = save_image(&wire, Registry::capture(), &images).unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let (release, released) = mpsc::channel();
        let hold: Box<dyn FnOnce() + Send> = Box::new({
            let running = Arc::clone(&running);
            move || {
                // The limit only ends a check that keeps its readers too long.
                let _ = released.recv_timeout(Duration::from_secs(60));
                running.store(false, Ordering::SeqCst);
            }
        });
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                BESIDE_HOOKS.set(Some((Box::new(|| {}), hold)));
                // Too small for this frame. They bind only this thread.
                norito::with_decode_limits_scope(norito::canonical_decode_limits(1), || {
                    check.check(&image, &images, &graphs)
                })
            });
            slots.settle(&resident, true);
            assert!(
                running.load(Ordering::SeqCst),
                "a refusal must release readers before the prepared decoder ends"
            );
            assert!(slots.checking().is_none());
            release.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), None);
        });
        assert!(slots.witness(height).lock().unwrap().is_none());
        assert_eq!(graphs.reserved_bytes(), 0);
        drop((check, image, slots));
        assert_eq!(images.reserved_bytes(), 0);
        drop(resident);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}

#[test]
fn a_panicked_prepared_decoder_leaves_the_serial_decode() {
    with_shared_registry(|| {
        let pool = AllocationBudget::new(32 << 20);
        let (resident, wire) = large_resident(&pool);
        let height = resident.header().height().get();
        let images = AllocationBudget::new(32 << 20);
        let graphs = AllocationBudget::new(wire.len() * GRAPH_BYTES_PER_WIRE_BYTE);
        let slots = Arc::new(Slots::default());
        let check = PublishedCheck::begin(&slots, &resident);
        BESIDE_HOOKS.set(Some((
            Box::new(|| {}),
            Box::new(|| panic!("the prepared decoder of this test panics")),
        )));
        CHECKED_BESIDE.set(0);
        check.run(Registry::capture(), &images, &graphs).unwrap();
        assert_eq!(CHECKED_BESIDE.get(), 0);
        assert!(slots.checking().is_none());
        {
            let slot = slots.witness(height).lock().unwrap();
            let witness = slot.as_ref().unwrap();
            assert!(witness.ordinary && witness.prepared);
        }
        assert_eq!(graphs.reserved_bytes(), 0);
        // The hook panics after the decode, so its finished graph may leak. The
        // charges of `images` are therefore not compared here.
    });
}
