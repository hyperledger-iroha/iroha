//! Metadata answers after decoded bodies left memory, over genuine certified appends.

use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    Level,
    isi::{InstructionBox, Log},
};

/// A chain whose executor and block store appended every block above genesis.
fn chain(blocks: u64) -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000))
        .expect("signed native genesis");
    while chain.height() < blocks {
        chain.commit(Vec::new());
    }
    chain
}

/// Commit the next block with 1 MiB of log messages.
fn commit_logs(chain: &mut CertifiedTestChain, key: &KeyPair) {
    let time_ms = (chain.height() + 1) * 1_000;
    let work = (0..8)
        .map(|index| {
            let message = format!("{index}:{}", "x".repeat(128 * 1024));
            let log = InstructionBox::from(Log::new(Level::TRACE, message));
            chain.sign(key, [log], time_ms - 1)
        })
        .collect();
    assert_eq!(chain.commit_at(time_ms, work), vec![true; 8]);
}

fn certificate_bytes(store: &KuraBlockStore, height: u64) -> u64 {
    let block = store.stored(height).unwrap().unwrap();
    u64::try_from(block.commit_certificate().unwrap().payload_len()).unwrap()
}

fn forget_body(store: &KuraBlockStore, height: usize) {
    store
        .kura
        .forget_cached_block_for_testing(NonZeroUsize::new(height).unwrap())
        .unwrap();
}

/// How many answers `read` took from kept certificates on this thread.
fn certificate_answers<T>(read: impl FnOnce() -> T) -> (T, usize) {
    let before = CERTIFICATE_ENTRIES.get();
    let value = read();
    (value, CERTIFICATE_ENTRIES.get() - before)
}

#[test]
fn evicted_heights_give_the_same_metadata_from_their_certificates() {
    // Keep retired fixture State generations from reopening the original pool. Only the
    // reads below may change its reserved bytes.
    let _epoch = crossbeam_epoch::pin();
    let chain = chain(5);
    let store = chain.replay_block_store();
    let budget = &store.execution_budget;
    let (resident, used) = certificate_answers(|| store.entries(2, 8, u32::MAX).unwrap());
    assert_eq!(resident.len(), 4);
    assert_eq!(used, 0, "a body in memory answers as before");

    for height in 2..=5 {
        forget_body(store, height);
    }
    let reserved = budget.reserved_bytes();
    let (evicted, used) = certificate_answers(|| store.entries(2, 8, u32::MAX).unwrap());
    assert_eq!(evicted, resident);
    assert_eq!(used, 4, "no height decodes its block");
    drop(evicted);
    assert_eq!(budget.reserved_bytes(), reserved);
    assert_eq!(
        store.header(3).unwrap().as_ref(),
        Some(&resident[1].manifest.header)
    );
    assert_eq!(store.tip().unwrap().as_ref(), resident.last());
    assert!(store.entry(1).unwrap().is_none(), "genesis has no quorum");
    assert!(store.entry(6).unwrap().is_none(), "nothing above the tip");

    // The body itself still comes from storage, with every check.
    let (body, qc) = store.committed_body(3).unwrap().unwrap();
    assert_eq!(body.header(), &resident[1].manifest.header);
    assert_eq!(qc, resident[1].commit_qc);
}

#[test]
fn consensus_appends_evict_by_bytes_and_metadata_needs_no_decode() {
    // Room for one of these blocks, and for the certificates of all of them.
    const LIMIT_BYTES: u64 = 3 * 512 * 1024;
    let config = TestChainConfig::new(World::new(), 1_000);
    let key = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).expect("signed native genesis");
    chain
        .kura()
        .set_resident_block_bytes_for_testing(LIMIT_BYTES);
    for _ in 2..=5 {
        commit_logs(&mut chain, &key);
    }
    let store = chain.replay_block_store();
    let resident: Vec<_> = (2..=5)
        .map(|height| store.body_is_in_memory(height))
        .collect();
    assert_eq!(
        resident,
        [false, false, true, true],
        "the newest two stay although they exceed the limit"
    );
    assert!(
        (2..=5)
            .map(|height| certificate_bytes(store, height))
            .sum::<u64>()
            <= LIMIT_BYTES / 16,
        "this fixture needs room for every certificate"
    );

    let (kept, used) = certificate_answers(|| store.entries(2, 8, u32::MAX).unwrap());
    assert_eq!(kept.len(), 4);
    assert_eq!(used, 2);
    // Without the certificates each answer decodes its block, and one response decodes
    // no more than one of them.
    for height in [2, 3] {
        store.kura.set_certificate_for_tests(height, None);
    }
    let (first, used) = certificate_answers(|| store.entries(2, 8, u32::MAX).unwrap());
    assert_eq!(first, kept[..1]);
    assert_eq!(used, 0);
    let (rest, used) = certificate_answers(|| store.entries(3, 8, u32::MAX).unwrap());
    assert_eq!(rest, kept[1..]);
    assert_eq!(used, 0);
}

#[test]
fn kept_certificates_take_a_sixteenth_of_the_byte_limit() {
    let mut chain = chain(5);
    let limit = {
        let store = chain.replay_block_store();
        let [fourth, fifth] = [4, 5].map(|height| certificate_bytes(store, height));
        // Room for the newest two certificates and half of a third one.
        16 * (fourth + fifth + fifth / 2)
    };
    chain.kura().set_resident_block_bytes_for_testing(limit);
    chain.commit(Vec::new());
    let store = chain.replay_block_store();
    let resident: Vec<_> = (4..=6)
        .map(|height| store.entry(height).unwrap().unwrap())
        .collect();
    for (height, resident) in (4_u64..).zip(resident) {
        if store.body_is_in_memory(height) {
            forget_body(store, usize::try_from(height).unwrap());
        }
        let (evicted, used) = certificate_answers(|| store.entry(height).unwrap().unwrap());
        assert_eq!(evicted, resident);
        assert_eq!(used, usize::from(height > 4), "height {height}");
    }
}

#[test]
fn a_store_names_the_cost_of_a_read_before_it_decodes() {
    let chain = chain(3);
    let store = chain.replay_block_store();
    let second = NonZeroUsize::new(2).unwrap();
    assert!(store.body_is_in_memory(2));
    assert_eq!(store.entry_decode_bytes(2), 0);
    forget_body(store, 2);
    assert!(!store.body_is_in_memory(2));
    assert_eq!(store.entry_decode_bytes(2), 0, "its certificate answers");
    store.kura.set_certificate_for_tests(2, None);
    assert_eq!(
        store.entry_decode_bytes(2),
        store.kura.stored_wire_bytes_for_tests(second)
    );
    // Heights that no read can decode.
    for height in [0, 4, u64::MAX] {
        assert!(store.body_is_in_memory(height));
        assert_eq!(store.entry_decode_bytes(height), 0);
    }
}

#[test]
fn a_kept_certificate_never_hides_a_corrupted_fixture() {
    let chain = chain(3);
    let store = chain.replay_block_store();
    forget_body(store, 2);
    let (_, used) = certificate_answers(|| store.entry(2).unwrap());
    assert_eq!(used, 1);
    store
        .kura
        .corrupt_commit_certificate_for_testing(NonZeroUsize::new(2).unwrap(), None)
        .unwrap();
    let (read, used) = certificate_answers(|| store.entry(2));
    assert_eq!(read.unwrap_err().io_kind(), io::ErrorKind::InvalidData);
    assert_eq!(used, 0);
}

#[test]
fn heights_without_a_kept_certificate_are_read_from_storage() {
    let chain = chain(3);
    let store = chain.replay_block_store();
    let resident = store.entry(2).unwrap().unwrap();
    forget_body(store, 2);
    store.kura.set_certificate_for_tests(2, None);
    let (stored, used) = certificate_answers(|| store.entry(2).unwrap().unwrap());
    assert_eq!(stored, resident);
    assert_eq!(used, 0);
}

#[test]
fn a_kept_certificate_proves_nothing_by_itself() {
    let chain = chain(3);
    let store = chain.replay_block_store();
    let resident = store.entry(2).unwrap().unwrap();
    let block = store.stored(2).unwrap().unwrap();
    let original = block.commit_certificate().unwrap();
    forget_body(store, 2);
    for mutation in 0..4 {
        let mut header = resident.manifest.header.clone();
        let mut qc = resident.commit_qc.clone();
        let mut result = original.result_preimage().to_vec();
        let mut table = resident.manifest.availability.as_slice().to_vec();
        match mutation {
            0 => qc.agg_sig.0[0] ^= 1,
            1 => result[0] ^= 1,
            2 => *table.last_mut().unwrap() ^= 1,
            _ => header.payload_hash.0[0] ^= 1,
        }
        let table = iroha_sumeragi::availability::AvailabilityFrame::from_untrusted(table).unwrap();
        let changed = commit_certificate(
            &header,
            &qc,
            result,
            norito::encode_canonical(&table).unwrap(),
        )
        .unwrap();
        store.kura.set_certificate_for_tests(2, Some(changed));
        let (read, used) = certificate_answers(|| store.entry(2));
        assert_eq!(
            read.unwrap_err().io_kind(),
            io::ErrorKind::InvalidData,
            "mutation {mutation}"
        );
        assert_eq!(used, 1);
    }
    store
        .kura
        .set_certificate_for_tests(2, Some(original.clone()));
    assert_eq!(store.entry(2).unwrap().unwrap(), resident);
}

#[test]
fn a_local_refusal_is_retryable_and_retains_nothing() {
    // Keep retired fixture State generations from reopening the original pool. Only the
    // reads below may change its reserved bytes.
    let _epoch = crossbeam_epoch::pin();
    let chain = chain(3);
    let store = chain.replay_block_store();
    let resident = store.entry(2).unwrap().unwrap();
    forget_body(store, 2);
    let budget = &store.execution_budget;
    let limit = budget.limit_bytes();
    let reserved = budget.reserved_bytes();
    budget.set_limit_bytes(reserved);
    let (refused, used) = certificate_answers(|| store.entry(2));
    budget.set_limit_bytes(limit);
    assert_eq!(refused.unwrap_err().io_kind(), io::ErrorKind::WouldBlock);
    assert_eq!(used, 1);
    assert_eq!(budget.reserved_bytes(), reserved);
    assert!(store.read.lock().is_none());
    assert_eq!(store.entry(2).unwrap().unwrap(), resident);
}

#[test]
fn an_unfinished_or_running_read_keeps_its_turn() {
    let chain = chain(4);
    let store = chain.replay_block_store();
    let resident = store.entry(3).unwrap().unwrap();
    forget_body(store, 3);

    let running = store.read.lock();
    assert_eq!(
        store.entry(3).unwrap_err().io_kind(),
        io::ErrorKind::WouldBlock
    );
    drop(running);

    *store.read.lock() = Some(CommittedRead::new(
        store.stored(2).unwrap().unwrap(),
        2,
        store.execution_budget.clone(),
        store.hasher.clone(),
        store.schedule.clone(),
        store.root_scope,
    ));
    let (stored, used) = certificate_answers(|| store.entry(3).unwrap().unwrap());
    assert_eq!(stored, resident);
    assert_eq!(used, 0, "the ordinary reader finished both reads");
    assert!(store.read.lock().is_none());
    let (kept, used) = certificate_answers(|| store.entry(3).unwrap().unwrap());
    assert_eq!(kept, resident);
    assert_eq!(used, 1);
}

#[test]
fn certificate_refusals_keep_their_kind() {
    use certificate_read::CertificateReadError;
    use iroha_sumeragi::message::ByteAdmissionError;

    for (error, kind) in [
        (
            CertificateReadError::MissingCertificate,
            io::ErrorKind::InvalidData,
        ),
        (
            CertificateReadError::Decode(norito::Error::LengthMismatch),
            io::ErrorKind::InvalidData,
        ),
        (
            CertificateReadError::Admission(ByteAdmissionError::ForeignBudget),
            io::ErrorKind::InvalidData,
        ),
    ] {
        assert_eq!(certificate_error(error).io_kind(), kind);
    }
}
