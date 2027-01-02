//! Genuine Worker publication, restart, complete-source tamper and finite-custody controls.

use super::*;
use crate::{
    state::World,
    sumeragi::{
        certified_chain::CertifiedChain,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_data_model::prelude::*;
use iroha_model_base::domain::DomainId;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use std::sync::Arc;

fn fixture() -> (CertifiedTestChain, AssetId) {
    let domain_id = DomainId::try_new("fastpq-durable", "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let definition_id =
        AssetDefinitionId::derive_from_components(domain_id, "principal".parse().unwrap());
    let definition = AssetDefinition::new(
        definition_id.clone(),
        "Durable source principal",
        NumericSpec::default(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&ALICE_ID);
    let asset = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    let world = World::with_assets(
        [domain],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(BOB_ID.clone()).build(&ALICE_ID),
        ],
        [definition],
        [
            Asset::new(asset.clone(), Quantity::from(100_u32)),
            Asset::new(
                AssetId::new(definition_id, BOB_ID.clone()),
                Quantity::from(10_u32),
            ),
        ],
        [],
    );
    (
        CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap(),
        asset,
    )
}
fn transfer(chain: &mut CertifiedTestChain, asset: &AssetId, time: u64) {
    let transaction = chain.sign(
        &ALICE_KEYPAIR,
        [Transfer::asset_quantity(asset.clone(), 3_u32, BOB_ID.clone()).into()],
        time - 1,
    );
    assert_eq!(chain.commit_at(time, vec![transaction]), [true]);
}
fn limits() -> SourceReadLimits {
    SourceReadLimits {
        max_entries: 64,
        max_statements: 64,
        max_effects_per_statement: 128,
    }
}
fn reader(
    chain: &CertifiedTestChain,
    height: u64,
    pool: &AllocationBudget,
) -> NativeFastpqSourceRead {
    let view = chain.state().view();
    let native = CertifiedChain::new(&view)
        .unwrap()
        .authenticated_execution(height)
        .unwrap();
    NativeFastpqSourceRead::new(Arc::clone(chain.kura()), native, pool.clone(), limits())
}
fn complete(
    read: &mut NativeFastpqSourceRead,
) -> Result<AuthenticatedRecoveredFastpqSource, SourceReadError> {
    for _ in 0..64 {
        if let Some(source) = read.poll()? {
            return Ok(source);
        }
    }
    panic!("bounded fixture source did not complete");
}
fn source_file(chain: &CertifiedTestChain, height: u64) -> ArchiveFile {
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    open_named_record(
        &directory,
        &RecordName::fastpq(height, chain.committed(height).block_hash(), false),
    )
    .unwrap()
}
#[cfg(unix)]
fn rewrite_source(chain: &CertifiedTestChain, height: u64, bytes: &[u8]) {
    use rustix::fs::{Mode, OFlags};
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    let name = RecordName::fastpq(height, chain.committed(height).block_hash(), false);
    let mut file = File::from(
        rustix::fs::openat(
            &directory,
            name.as_str(),
            OFlags::WRONLY | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap(),
    );
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

#[cfg(windows)]
fn source_directory_owner(original: &ArchiveDirectory) -> iroha_fs::OwnerDirectory {
    let ArchiveDirectory::Owner(owner) = original else {
        panic!("source fault fixture requires the retained original writer")
    };
    owner.retain().unwrap()
}

#[cfg(windows)]
fn rewrite_source(chain: &CertifiedTestChain, height: u64, bytes: &[u8]) {
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    let owner = source_directory_owner(&directory);
    let name = RecordName::fastpq(height, chain.committed(height).block_hash(), false);
    // This is explicit local-disk corruption in a test. Keep the production reader's
    // admission and authentication assertions; publish through the canonical owner.
    owner
        .write_atomic(name.as_str(), bytes, iroha_fs::PublishMode::Replace)
        .unwrap();
    owner.revalidate().unwrap();
}

#[test]
fn transport_lower_bound_only_rejects_provably_oversized_tapes() {
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let mut bytes = Vec::new();
    source_file(&chain, 2).read_to_end(&mut bytes).unwrap();
    let record: SourceRecord = norito::decode_canonical(&bytes).unwrap();
    let [leaf] = record.leaves.as_slice() else {
        panic!("payment should produce exactly one statement")
    };
    let minimum = leaf.entry_hash.as_ref().len()
        + leaf.effects_digest.len()
        + leaf.perm_root.len()
        + leaf.tx_set_hash.len();
    assert!(leaves_exceed_transport(1, minimum - 1));
    assert!(!leaves_exceed_transport(1, minimum));
    assert!(!leaves_exceed_transport(0, 0));
    assert!(leaves_exceed_transport(usize::MAX, usize::MAX));
    for count in [1, 127, 128, 20_000] {
        let leaves = vec![*leaf; count];
        let length = norito::canonical_frame_len(&leaves).unwrap();
        assert!(length > norito::core::Header::SIZE + minimum * count);
        assert!(!leaves_exceed_transport(count, length));
    }
}

#[test]
fn axt_archive_rejects_wrong_call_excess_work_and_pre_activation_payment() {
    use crate::{
        fastpq::FastpqSourceOpeningBuildLimits, state::FinalizedAxtSourceTransferErrorV1 as Error,
    };

    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    transfer(&mut chain, &asset, 3_000);
    let committed = chain.committed(2);
    let call = Hash::from(
        committed
            .block()
            .network_entrypoint_at(0)
            .unwrap()
            .execution_call_hash(),
    );
    let limits = FastpqSourceOpeningBuildLimits {
        max_ordinary_writes: 1_024,
        max_ordinary_write_bytes: 1 << 20,
        max_executed_entries: 16,
        max_statements: 16,
        manifest_decode: norito::DecodeLimits::new(1_024, 32_768, 65_536, 524_288, 32),
    };
    let open = |index, call, limits, blocks, bytes| {
        chain
            .state()
            .axt_transfer_evidence_v1(2, index, call, limits, blocks, bytes)
    };
    let bytes = 4 * 1024 * 1024;
    assert!(matches!(
        open(1, call, limits, 2, bytes),
        Err(Error::SourceExecution)
    ));
    assert!(matches!(
        open(0, Hash::new(b"other"), limits, 2, bytes),
        Err(Error::SourceExecution)
    ));
    assert!(open(0, call, limits, 1, bytes).is_err());
    assert!(open(0, call, limits, 2, 1).is_err());
    let mut tiny = limits;
    tiny.max_ordinary_write_bytes = 1;
    assert!(matches!(
        open(0, call, tiny, 2, bytes),
        Err(Error::OrdinaryEffects)
    ));
    // The authentic transfer and complete D7 tape predate receipt service selection.
    // No current State value or local certificate can create the missing write.
    assert!(matches!(
        open(0, call, limits, 2, bytes),
        Err(Error::SourceReceipt)
    ));
}

#[test]
fn actual_worker_persists_complete_tape_and_recovers_historical_source_after_next_payment() {
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    transfer(&mut chain, &asset, 3_000);
    let mut canonical = Vec::new();
    source_file(&chain, 2).read_to_end(&mut canonical).unwrap();
    let record: SourceRecord = norito::decode_canonical(&canonical).unwrap();
    assert_eq!(norito::encode_canonical(&record).unwrap(), canonical);
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&chain, 2, &pool);
    let source = complete(&mut read).unwrap();
    assert_eq!(source.manifest(), &record.manifest);
    assert_eq!(source.leaves(), record.leaves.as_slice());
    assert_eq!(source.entry(0).unwrap().0, &record.tapes[0]);
    assert_eq!(source.native().committed().height(), 2);
    assert_eq!(
        source.native().committed().block_hash(),
        chain.committed(2).block_hash()
    );
    assert_eq!(source.manifest().statement_count, 1);
    assert_eq!(source.leaves().len(), 1);
    assert_eq!(source.entry(0).unwrap().0.context.source.height, 2);
    assert!(source.pool().same_pool(&pool));
    assert!(read.poll().is_err(), "completed opaque source moves once");
    drop(read);
    assert_eq!(
        pool.reserved_bytes(),
        match &source.contents {
            SourceContents::Complete(funded) => funded.allocation_bytes().unwrap(),
            SourceContents::Empty(_) => panic!("actual paid source is nonempty"),
        },
        "every retained array, controller and Quantity retains its exact original charge"
    );
    drop(source);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn actual_certified_final_tip_replay_recreates_tapes_without_successor() {
    use crate::sumeragi::{node::NativeReplaySeed, test_chain::PreparedTestChainConfig};
    use iroha_config::{
        kura::{FsyncMode, InitMode},
        parameters::{actual, defaults},
    };
    use std::time::{Duration, Instant};

    fn prepared() -> (PreparedTestChainConfig, AssetId, AccountId) {
        // Isolated recovery starts from the original signed genesis, so every
        // business row must come from its instructions rather than fixture prestate.
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.clock_bootstrap_in_genesis = true;
        let genesis_account = AccountId::new(config.genesis_key.public_key().clone());
        let domain = DomainId::try_new("fastpq-durable", "universal").unwrap();
        let definition =
            AssetDefinitionId::derive_from_components(domain.clone(), "principal".parse().unwrap());
        let asset = AssetId::new(definition.clone(), ALICE_ID.clone());
        config.genesis_instructions = vec![
            Register::account(Account::new(ALICE_ID.clone())).into(),
            Register::account(Account::new(BOB_ID.clone())).into(),
            Register::domain(Domain::new(domain)).into(),
            Register::asset_definition(AssetDefinition::new(
                definition.clone(),
                "Durable source principal",
                NumericSpec::default(),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            Mint::asset_quantity(100_u32, asset.clone()).into(),
            Mint::asset_quantity(10_u32, AssetId::new(definition, BOB_ID.clone())).into(),
        ];
        (
            CertifiedTestChain::prepare(config).unwrap(),
            asset,
            genesis_account,
        )
    }

    let (original, asset, _) = prepared();
    let mut original = CertifiedTestChain::from_prepared(original).unwrap();
    transfer(&mut original, &asset, 2_000);
    let (restarted, _, genesis_account) = prepared();
    let store = actual::Kura {
        init_mode: InitMode::Strict,
        store_dir: iroha_config_base::WithOrigin::inline(restarted.kura.store_root()),
        max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
        native_context_archive_max_bytes: defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
        history_checkpoint_cache_capacity: defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::kura::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::kura::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::kura::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::kura::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::kura::FASTPQ_ARTIFACT_POLICY,
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: defaults::kura::FSYNC_INTERVAL,
    };
    let seed = NativeReplaySeed::capture(
        &restarted.state,
        store,
        genesis_account,
        iroha_data_model::parameter::system::ConsensusMode::Permissioned,
    )
    .unwrap();
    let mut restarted = CertifiedTestChain::from_prepared(restarted).unwrap();
    assert_eq!(original.network_id(), restarted.network_id());
    restarted.replay_from(&original).unwrap();
    let hash = original.committed(2).block_hash();
    drop(original);
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&restarted, 2, &pool);
    // Ordinary startup replay restores certified State but does not regenerate
    // optional FASTPQ transport. Recover that exact final source in isolation.
    assert!(matches!(
        complete(&mut read),
        Err(SourceReadError::Archive(NativeContextArchiveError::Io(ref error)))
            if error.kind() == io::ErrorKind::NotFound
    ));
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut replay = seed.begin(read.native().unwrap(), deadline).unwrap();
    let transport = replay
        .advance(read.native().unwrap(), deadline, 64)
        .unwrap()
        .expect("the exact certified final tip completes without a successor");
    read.use_replayed_transport(transport).unwrap();
    let source = complete(&mut read).unwrap();
    assert_eq!(source.native().committed().block_hash(), hash);
    assert_eq!(source.entry(0).unwrap().0.context.source.height, 2);
    assert_eq!(
        restarted.height(),
        2,
        "proof recovery cannot require another payment"
    );
}

#[test]
fn complete_source_rejects_tape_inventory_context_and_effect_tampering() {
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let mut original = Vec::new();
    source_file(&chain, 2).read_to_end(&mut original).unwrap();
    for mutation in 0..5 {
        let mut record: SourceRecord = norito::decode_canonical(&original).unwrap();
        match mutation {
            0 => record.tapes.clear(),
            1 => record.entries.clear(),
            2 => record.tapes[0].context.source.height += 1,
            3 => record.tapes[0].effects[0].ordinal += 1,
            _ => {
                record.carrier =
                    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"another carrier"))
            }
        }
        rewrite_source(&chain, 2, &norito::to_bytes(&record).unwrap());
        let pool = AllocationBudget::new(16 * 1024 * 1024);
        let mut read = reader(&chain, 2, &pool);
        assert!(
            complete(&mut read).is_err(),
            "tampered transport must never become opaque source: {mutation}"
        );
        assert!(
            complete(&mut read).is_err(),
            "failed source cannot skip or advance after retry"
        );
        drop(read);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    rewrite_source(&chain, 2, &original);
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    complete(&mut reader(&chain, 2, &pool)).unwrap();
}

#[test]
fn source_capacity_refusal_retains_same_context_descriptor_and_resumes_without_reselection() {
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let pool = AllocationBudget::new(0);
    let mut read = reader(&chain, 2, &pool);
    let cause = match read.poll() {
        Err(cause) => cause,
        Ok(_) => panic!("zero pool must refuse"),
    };
    assert!(matches!(
        cause,
        SourceReadError::Archive(NativeContextArchiveError::Allocation(_))
    ));
    assert!(read.context_read.as_ref().unwrap().has_pinned_source());
    pool.set_limit_bytes(16 * 1024 * 1024);
    let source = complete(&mut read).unwrap();
    assert_eq!(source.native().committed().height(), 2);
    drop((source, read));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn concrete_source_backing_refusal_keeps_original_bytes_and_cannot_be_relabelled_as_invalidity() {
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&chain, 2, &pool);
    while read.tape_bytes.is_none() {
        assert!(read.poll().unwrap().is_none());
    }
    let original_pointer = read.tape_bytes.as_ref().unwrap().as_slice().as_ptr();
    let used = pool.reserved_bytes();
    let blocker = pool.try_reserve_bytes(16 * 1024 * 1024 - used).unwrap();
    let cause = match read.poll() {
        Err(cause) => cause,
        Ok(_) => panic!("graph admission must refuse"),
    };
    assert!(matches!(
        cause,
        SourceReadError::Buffer(ChargedBufferError::Admission(
            AllocationRefusal::Capacity { .. }
        ))
    ));
    assert!(
        read.destination.is_some(),
        "retain the exact original partial destination"
    );
    assert!(read.decoded.is_none());
    assert_eq!(
        read.tape_bytes.as_ref().unwrap().as_slice().as_ptr(),
        original_pointer
    );
    drop(blocker);
    let source = complete(&mut read).unwrap();
    drop((source, read));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn absent_original_tape_stays_unresolved_until_the_same_record_is_available() {
    #[cfg(unix)]
    use rustix::fs::{AtFlags, Mode, OFlags};
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    let name = RecordName::fastpq(2, chain.committed(2).block_hash(), false);
    let mut original = Vec::new();
    source_file(&chain, 2).read_to_end(&mut original).unwrap();
    #[cfg(unix)]
    rustix::fs::unlinkat(&directory, name.as_str(), AtFlags::empty()).unwrap();
    #[cfg(windows)]
    let owner = source_directory_owner(&directory);
    #[cfg(windows)]
    assert!(owner.remove_private(name.as_str()).unwrap());
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&chain, 2, &pool);
    for _ in 0..2 {
        let cause = match complete(&mut read) {
            Err(cause) => cause,
            Ok(_) => panic!("absent tape cannot become completion or durable cursor advance"),
        };
        assert!(
            matches!(cause, SourceReadError::Archive(NativeContextArchiveError::Io(ref error))
            if error.kind() == io::ErrorKind::NotFound)
        );
        assert_eq!(read.native.as_ref().unwrap().committed().height(), 2);
        assert!(
            read.manifest.is_some(),
            "the authenticated complete D7 remains retained"
        );
        assert!(read.decoded.is_none());
    }
    #[cfg(unix)]
    {
        let mut file = File::from(
            rustix::fs::openat(
                &directory,
                name.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .unwrap(),
        );
        file.write_all(&original).unwrap();
        file.sync_all().unwrap();
        directory.sync_all().unwrap();
    }
    #[cfg(windows)]
    owner
        .write_atomic(name.as_str(), &original, iroha_fs::PublishMode::CreateNew)
        .unwrap();
    let source = complete(&mut read).unwrap();
    assert_eq!(source.native().committed().height(), 2);
    assert_eq!(
        chain.height(),
        2,
        "source recovery must not synthesize a successor"
    );
    drop((source, read));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn optional_artifact_store_refusal_cannot_strand_actual_paid_native_publication() {
    let (mut chain, asset) = fixture();
    // Occupy one canonical source file beyond its local artifact object cap. The
    // existing aggregate inventory owner must refuse further optional storage.
    // Native context storage and the actual signed payment remain unchanged.
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    let name = RecordName::fastpq(1, chain.committed(1).block_hash(), false);
    let file = open_named_record(&directory, &name).unwrap();
    // Reopen the existing genuine file for the explicit local-disk fault injection.
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        let writable = File::from(
            rustix::fs::openat(
                &directory,
                name.as_str(),
                OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .unwrap(),
        );
        writable
            .set_len(chain.kura().fastpq_object_max_bytes().get() as u64 + 1)
            .unwrap();
        writable.sync_all().unwrap();
    }
    drop(file);
    #[cfg(windows)]
    {
        let owner = source_directory_owner(&directory);
        let writable = owner.open_existing_lock(name.as_str()).unwrap();
        writable
            .set_len(chain.kura().fastpq_object_max_bytes().get() as u64 + 1)
            .unwrap();
        writable.sync_all().unwrap();
        owner.require_same_lock(name.as_str(), &writable).unwrap();
    }
    assert!(chain.kura().fastpq_source_archive_root().is_err());
    transfer(&mut chain, &asset, 2_000);
    assert_eq!(
        chain.state().view().height(),
        2,
        "optional proof transport did not strand publication"
    );
    let view = chain.state().view();
    let native = CertifiedChain::new(&view)
        .unwrap()
        .authenticated_execution(2)
        .unwrap();
    assert_eq!(native.committed().result(), chain.committed(2).result());
    assert_eq!(native.block().as_ref().failed_outputs().count(), 0);
    assert!(
        source_file_if_present(&chain, 2).is_err(),
        "no fake source or cursor was emitted"
    );
}

#[cfg(unix)]
#[test]
fn full_artifact_store_commits_blocks_without_optional_tapes() {
    let (mut chain, asset) = fixture();
    let kura = Arc::clone(chain.kura());
    kura.fill_fastpq_artifact_records_for_testing();
    assert!(matches!(
        kura.persist_fastpq_artifact(b"one more"),
        Err(crate::kura::Error::FastpqArtifactQuota { .. })
    ));
    let directory = kura.store_root().join(Kura::fastpq_source_namespace());
    let retained = std::fs::read_dir(&directory).unwrap().count();
    for (height, time) in [(2, 2_000), (3, 3_000)] {
        transfer(&mut chain, &asset, time);
        assert_eq!(chain.height(), height);
        assert!(source_file_if_present(&chain, height).is_err());
        assert!(kura.disk_usage_bytes().unwrap() > 0);
    }
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), retained);
}

fn source_file_if_present(chain: &CertifiedTestChain, height: u64) -> io::Result<ArchiveFile> {
    let root = chain
        .kura()
        .native_context_archive_root()
        .map_err(io::Error::other)?;
    let directory = open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false)?;
    open_named_record(
        &directory,
        &RecordName::fastpq(height, chain.committed(height).block_hash(), false),
    )
}

#[test]
fn actual_empty_genesis_manifest_advances_without_optional_tape() {
    #[cfg(unix)]
    use rustix::fs::AtFlags;
    let (mut chain, asset) = fixture();
    transfer(&mut chain, &asset, 2_000);
    let root = chain.kura().native_context_archive_root().unwrap();
    let directory =
        open_archive_directory_named(&root, Kura::fastpq_source_namespace(), false).unwrap();
    let name = RecordName::fastpq(1, chain.committed(1).block_hash(), false);
    #[cfg(unix)]
    rustix::fs::unlinkat(&directory, name.as_str(), AtFlags::empty()).unwrap();
    #[cfg(windows)]
    assert!(
        source_directory_owner(&directory)
            .remove_private(name.as_str())
            .unwrap()
    );
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&chain, 1, &pool);
    let source = complete(&mut read).unwrap();
    assert_eq!(source.native().committed().height(), 1);
    assert_eq!(
        source.native().committed().result(),
        chain.committed(1).result()
    );
    assert_eq!(source.manifest().statement_count, 0);
    assert!(source.leaves().is_empty() && source.entry(0).is_none());
    assert!(
        read.tape_read.is_none(),
        "complete empty D7 needs no optional tape advertisement"
    );
    assert!(read.poll().is_err(), "actual source authority moves once");
    drop((source, read));
    assert_eq!(pool.reserved_bytes(), 0);
    assert_eq!(chain.height(), 2, "no unrelated traffic or empty block");
}

#[test]
fn complete_source_takes_multiple_original_tapes_in_order_without_allocation() {
    let (mut chain, asset) = fixture();
    let first = chain.sign(
        &ALICE_KEYPAIR,
        [Transfer::asset_quantity(asset.clone(), 3_u32, BOB_ID.clone()).into()],
        1_998,
    );
    let second = chain.sign(
        &ALICE_KEYPAIR,
        [Transfer::asset_quantity(asset, 4_u32, BOB_ID.clone()).into()],
        1_999,
    );
    assert_eq!(chain.commit_at(2_000, vec![first, second]), [true, true]);
    let pool = AllocationBudget::new(16 * 1024 * 1024);
    let mut read = reader(&chain, 2, &pool);
    while read.tape_bytes.is_none() {
        assert!(read.poll().unwrap().is_none());
    }
    let bytes = read.tape_bytes.as_ref().unwrap();
    let record: SourceRecord = norito::decode_canonical(bytes.as_slice()).unwrap();
    assert_eq!(record.tapes.len(), 2);
    let mut destination = SourceDestination::new(&pool, limits());
    let address = std::ptr::from_ref(&destination);
    let before = pool.reserved_bytes();
    let mut refused = None;
    let allocations = crate::test_allocations::allocations_during(|| {
        refused = Some(destination.take_complete());
    });
    assert_eq!(allocations, 0);
    assert!(matches!(
        refused.unwrap(),
        Err(SourceReadError::Source(
            "incomplete retained source destination"
        ))
    ));
    assert_eq!(std::ptr::from_ref(&destination), address);
    assert_eq!(pool.reserved_bytes(), before);
    destination
        .decode(bytes, read.workspace.as_mut().unwrap())
        .unwrap();
    let mut completed = None;
    let allocations = crate::test_allocations::allocations_during(|| {
        completed = Some(destination.take_complete());
    });
    assert_eq!(
        allocations, 0,
        "completion moves only original funded graphs"
    );
    let funded = completed.unwrap().unwrap();
    assert_eq!(funded.height, record.height);
    assert_eq!(funded.carrier, record.carrier);
    assert_eq!(funded.manifest, record.manifest);
    assert_eq!(funded.entries.as_slice(), record.entries.as_slice());
    assert_eq!(funded.leaves.as_slice(), record.leaves.as_slice());
    assert_eq!(funded.tapes.as_slice().len(), record.tapes.len());
    for (actual, expected) in funded.tapes.as_slice().iter().zip(&record.tapes) {
        assert_eq!(actual.canonical(), expected);
    }
    assert!(funded.belongs_to(&pool));
    assert!(destination.take_complete().is_err());
    drop((destination, read));
    assert_eq!(pool.reserved_bytes(), funded.allocation_bytes().unwrap());
    drop(funded);
    assert_eq!(pool.reserved_bytes(), 0);
}
