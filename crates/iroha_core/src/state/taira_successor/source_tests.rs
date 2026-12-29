use super::*;
use crate::{
    runtime::lifecycle_activation::taira_migration::tests::unsigned_receipt,
    smartcontracts::isi::{
        multisig::{measure_taira_reservations, taira_reservation_rows},
        sccp::test_support::publish_fixture_evidence,
    },
    snapshot::CapturedStateSnapshot,
    state::native_execution_tip::taira_cut_fixture::CutStore,
    sumeragi::{
        evidence::record::{parse_record, sccp_storage_claim_for_testing},
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_config::parameters::defaults;
use iroha_data_model::account::address::chain_discriminant;
use iroha_model_base::state_path::StatePath;
use std::collections::BTreeMap;

/// The settings under which a fixture State executes. No node file is involved.
fn settings(state: &State) -> SourceConfig {
    SourceConfig {
        chain_discriminant: chain_discriminant(),
        nexus: state.nexus_snapshot(),
        oracle: state.oracle.clone(),
        gov: state.gov.clone(),
        crypto: actual::Crypto::clone(&state.crypto.read()),
        zk: state.zk.clone(),
        pipeline: state.pipeline.clone(),
        content: state.content.clone(),
        fraud_monitoring: state.fraud_monitoring.clone(),
        live_query_store: actual::LiveQueryStore::default(),
        kura: actual::Kura {
            init_mode: InitMode::Strict,
            store_dir: iroha_config::base::WithOrigin::inline(std::path::PathBuf::new()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes: defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity: defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes: defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes: defaults::kura::TRANSACTION_HISTORY_BYTES,
            membership_storage: defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: iroha_config::kura::FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        },
    }
}

fn pins(store: &CutStore, converted: &[u8]) -> SourcePins {
    let archived = store.kura().taira_cut_tip().unwrap();
    SourcePins {
        cut: SourceCut {
            height: archived.height(),
            block: *archived.block_hash().as_ref(),
            snapshot_sha256: [1; 32],
        },
        converted_sha256: Sha256::digest(converted).into(),
        reservations: TairaReservationCommitment {
            count: 87,
            sha256: [2; 32],
        },
        published_source: Some([3; 32]),
    }
}

fn decisions(store: &CutStore) -> [&TairaSourceAnchorV1; 2] {
    store.kura().taira_cut_decisions().unwrap().map(Arc::as_ref)
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_the_signed_file_and_the_audited_block_are_opened() {
    let store = CutStore::new();
    let exact = pins(&store, b"converted");
    exact.check(b"converted", decisions(&store)).unwrap();
    let refusal = |pins: SourcePins, file: &[u8]| {
        let error = pins.check(file, decisions(&store)).unwrap_err();
        error.to_string()
    };
    assert!(refusal(exact, b"Converted").contains("value 2"));
    let mut height = exact;
    height.cut.height += 1;
    assert!(refusal(height, b"converted").contains("another block"));
    let mut block = exact;
    block.cut.block[0] ^= 1;
    assert!(refusal(block, b"converted").contains("another block"));
}

/// No vote without value 3, and no State at A over the store of a node.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_ordinary_store_or_pins_without_the_signed_root_open_nothing() {
    let store = CutStore::new();
    let exact = pins(&store, b"converted");
    let config = settings(store.state());
    let budget = AllocationBudget::new(1 << 20);
    let refusal = |pins: &SourcePins, kura: Arc<Kura>| {
        let opened = open(b"converted", pins, &config, kura, &budget);
        opened.err().unwrap().to_string()
    };
    let unsigned = SourcePins {
        published_source: None,
        ..exact
    };
    assert!(refusal(&unsigned, Arc::clone(store.kura())).contains("no root (value 3)"));
    assert!(
        refusal(&exact, Kura::blank_kura_for_testing())
            .contains("was not opened at the end of the archive")
    );
    // The way of a rehearsal needs both too.
    for (pins, kura, reason) in [
        (&unsigned, Arc::clone(store.kura()), "no root (value 3)"),
        (&exact, Kura::blank_kura_for_testing(), "end of the archive"),
    ] {
        let opened =
            open_with_unsigned_receipt_for_tests(b"converted", pins, &config, kura, &budget);
        let text = opened.err().unwrap().to_string();
        assert!(text.contains(reason), "{text}");
    }
    // The exact store passes both checks and stops at the file, which is no State.
    let text = refusal(&exact, Arc::clone(store.kura()));
    assert!(
        !text.contains("value 3") && !text.contains("end of the archive"),
        "{text}"
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_blocks_the_chain_and_the_network_must_be_those_of_the_archive() {
    let store = CutStore::new();
    let pins = pins(&store, b"converted");
    let [_, archived] = decisions(&store);
    let hashes = (1..=archived.height())
        .map(|height| store.archive.proof(height).block_header.hash())
        .collect::<Vec<_>>();
    let budget = AllocationBudget::new(256 << 20);
    let blank = Kura::blank_kura_for_testing();
    let tip =
        |stored: bool, chain: &'static str, network: NetworkId, hashes: &[HashOf<BlockHeader>]| {
            let history = SourceHistory {
                pins: &pins,
                decisions: decisions(&store),
                stored,
                receipt: Receipt::Signed,
            };
            let text = json::to_json(&store.state().native_execution_tip).unwrap();
            let kura = if stored { store.kura() } else { &blank };
            let mut seen = 0;
            let restored = history.restore_tip(
                json::from_str(&text).unwrap(),
                &budget,
                &ChainId::from(chain),
                &network,
                hashes,
                kura,
                &mut |_| {
                    seen += 1;
                    Ok(())
                },
            );
            restored.map(|_| seen).map_err(|error| format!("{error:?}"))
        };
    let network = archived.network_id();
    // The store shows all certified results. Without a store there is nothing to show.
    assert_eq!(
        tip(true, TAIRA_CHAIN_ID_V1, network, &hashes),
        Ok(archived.height())
    );
    assert_eq!(tip(false, TAIRA_CHAIN_ID_V1, network, &hashes), Ok(0));

    let foreign = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([9]));
    let refusal = tip(false, "another-chain", network, &hashes).unwrap_err();
    assert!(
        refusal.contains("does not end at the audited Taira block"),
        "{refusal}"
    );
    let other = NetworkId::from_genesis_hash(foreign);
    assert!(tip(false, TAIRA_CHAIN_ID_V1, other, &hashes).is_err());
    let short = &hashes[..hashes.len() - 1];
    assert!(tip(false, TAIRA_CHAIN_ID_V1, network, short).is_err());
    for index in 0..hashes.len() {
        let mut changed = hashes.clone();
        changed[index] = foreign;
        assert!(tip(false, TAIRA_CHAIN_ID_V1, network, &changed).is_err());
        assert!(tip(true, TAIRA_CHAIN_ID_V1, network, &changed).is_err());
    }
}

/// T7 of the design: a converted State without the receipt of operation 1 is not opened. An
/// ordinary restore accepts a World without a receipt.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_without_the_receipt_or_without_the_keyed_profile_is_refused() {
    let store = CutStore::new();
    let pins = pins(&store, b"converted");
    let history = SourceHistory {
        pins: &pins,
        decisions: decisions(&store),
        stored: false,
        receipt: Receipt::Signed,
    };
    let world = World::default();
    let verify = |keyed, certified| {
        history
            .verify_world(store.kura(), &world.view(), keyed, certified)
            .unwrap_err()
    };
    assert!(matches!(
        verify(false, None),
        StateRestoreError::NativeExecutionReplayRequired
    ));
    assert!(matches!(
        verify(true, Some(KeyedStateRoot([1; 32]))),
        StateRestoreError::NativeExecutionReplayRequired
    ));
    let text = verify(true, None).to_string();
    assert!(
        text.contains("no Taira runtime migration receipt"),
        "{text}"
    );
}

/// The stored rows of one reserved proposal.
fn reservation_table(instructions: [u8; 32]) -> BTreeMap<StatePath, Vec<u8>> {
    let marked = |bytes| iroha_crypto::Hash::from_marked_bytes(bytes).unwrap();
    let [original, mapped] = [1, 3].map(|n| marked([n; 32]));
    let slots = BTreeMap::from([(original, (mapped, marked(instructions)))]);
    taira_reservation_rows(&slots).unwrap()
}

/// The reservation table is compared with the signed value, not only with itself. The receipt
/// here is not a valid one, because only the four original validators can sign it. So the exact
/// table passes its own check and then stops at the receipt.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_reservation_table_than_the_signed_one_is_refused() {
    let table = reservation_table;
    let store = CutStore::new();
    let mut pins = pins(&store, b"converted");
    pins.reservations = measure_taira_reservations(&table([5; 32])).unwrap();
    let refusal = |pins: &SourcePins, instructions| {
        let history = SourceHistory {
            pins,
            decisions: decisions(&store),
            stored: false,
            receipt: Receipt::Signed,
        };
        let mut rows = table(instructions);
        let receipt = taira_migration::CERTIFICATE_PATH.parse().unwrap();
        rows.insert(receipt, vec![1]);
        let mut world = World::default();
        *world.smart_contract_state_mut_for_testing() = rows.into_iter().collect();
        let refused = history.verify_world(store.kura(), &world.view(), true, None);
        refused.unwrap_err().to_string()
    };
    let text = refusal(&pins, [5; 32]);
    assert!(!text.contains("the validators signed"), "{text}");
    // One other byte in the table, then one other byte in the signed value.
    let mut instructions = [5; 32];
    instructions[0] ^= 2;
    let text = refusal(&pins, instructions);
    assert!(text.contains("the validators signed 1 with"), "{text}");
    pins.reservations.sha256[0] ^= 1;
    let text = refusal(&pins, [5; 32]);
    assert!(text.contains("the validators signed 1 with"), "{text}");
}

/// [`open`] refuses the State of a rehearsal, because nobody signed its receipt. Only
/// [`open_with_unsigned_receipt_for_tests`] accepts it, and there every other check stays. A
/// complete converted file exists only on the real archive, so this test asks the two places
/// that read the receipt.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_the_way_of_a_rehearsal_opens_a_state_whose_receipt_nobody_signed() {
    let store = CutStore::new();
    let mut world = World::new();
    let (cut, receipt) = unsigned_receipt(&world.view());
    let mut rows = reservation_table([5; 32]);
    let pins = SourcePins {
        cut,
        reservations: measure_taira_reservations(&rows).unwrap(),
        ..pins(&store, b"converted")
    };
    rows.insert(taira_migration::CERTIFICATE_PATH.parse().unwrap(), receipt);
    *world.smart_contract_state_mut_for_testing() = rows.into_iter().collect();
    let verify = |pins: &SourcePins, receipt| {
        let history = SourceHistory {
            pins,
            decisions: decisions(&store),
            stored: false,
            receipt,
        };
        let verified = history.verify_world(store.kura(), &world.view(), true, None);
        verified.map_err(|error| error.to_string())
    };
    let text = verify(&pins, Receipt::Signed).unwrap_err();
    assert!(text.contains("invalid or misplaced"), "{text}");
    assert_eq!(verify(&pins, Receipt::Unsigned), Ok(()));
    let mut other = pins;
    other.cut.snapshot_sha256[0] ^= 1;
    let text = verify(&other, Receipt::Unsigned).unwrap_err();
    assert!(text.contains("another predecessor cut"), "{text}");
    let mut other = pins;
    other.reservations.count += 1;
    assert!(verify(&other, Receipt::Unsigned).is_err());

    // The lineage. This archive ends far below the height that the receipt names.
    let archived = decisions(&store)[1];
    let lineage = |receipt: Receipt| {
        let verified = receipt.verify_lineage(&world.view(), archived);
        verified.unwrap_err()
    };
    let text = lineage(Receipt::Signed);
    assert!(text.contains("invalid or misplaced"), "{text}");
    let text = lineage(Receipt::Unsigned);
    assert!(text.contains("foreign or premature"), "{text}");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_root_than_the_signed_one_is_refused() {
    let store = CutStore::new();
    let mut pins = pins(&store, b"converted");
    let signed = KeyedStateRoot([3; 32]);
    assert_eq!(pins.check_root(signed).unwrap(), signed);
    let text = pins.check_root(KeyedStateRoot([4; 32])).unwrap_err();
    assert!(text.to_string().contains("is not the signed value 3"));
    pins.published_source = None;
    assert_eq!(pins.check_root(signed).unwrap(), signed);
}

/// A fixture chain at its newest block, which has no certified successor, like A. Its receipt
/// and its decisions cannot be synthetic Taira objects, so only those two checks are left out.
struct NewestBlock;

impl SnapshotHistory for NewestBlock {
    fn last_archived(&self, _: &Kura) -> Option<u64> {
        None
    }

    fn observes(&self, _: u64) -> bool {
        false
    }

    fn restore_tip(
        &self,
        claim: NativeExecutionTipSnapshot,
        budget: &AllocationBudget,
        _: &ChainId,
        _: &NetworkId,
        _: &[HashOf<BlockHeader>],
        _: &Kura,
        _: &mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>,
    ) -> Result<RestoredNativeTip, TipRestoreError> {
        Ok(claim.restore_claimed_for_testing(budget))
    }

    fn verify_world(
        &self,
        _: &Kura,
        _: &impl WorldReadOnly,
        _: bool,
        _: Option<KeyedStateRoot>,
    ) -> Result<(), StateRestoreError> {
        Ok(())
    }

    fn keyed_claim(
        &self,
        _: bool,
        _: Option<KeyedStateRoot>,
    ) -> Result<Option<KeyedStateRoot>, StateRestoreError> {
        Ok(None)
    }
}

/// The steps of [`published_source_of`] over an empty store.
fn opened(snapshot: &str, header: BlockHeader, config: &SourceConfig) -> Box<State> {
    let policies = config.lane_policies().unwrap();
    let mut state = KuraSeed {
        execution_budget: AllocationBudget::new(ROOT_BYTES),
        kura: Kura::blank_kura_for_testing(),
        lane_manifests: Arc::clone(&policies.manifests),
        query_handle: LiveQueryStore::start_test(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    }
    .into_state_with_history(snapshot, &config.nexus, false, &NewestBlock)
    .unwrap();
    *state.latest_block_header.get_mut() = Some(header);
    config.install_policy(&mut state).unwrap();
    policies
        .install_without_store(&mut state, config.nexus.clone())
        .unwrap();
    state
}

fn chain_and_snapshot() -> (CertifiedTestChain, CapturedStateSnapshot) {
    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
    chain.commit(Vec::new());
    let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
    (chain, snapshot)
}

/// Value 3 is the parent root that the next block names. The same file and settings give it
/// again, and one changed number in the settings gives another one.
#[test]
fn value_3_is_the_parent_root_of_the_next_block_and_covers_the_settings() {
    let (mut chain, snapshot) = chain_and_snapshot();
    let header = chain.committed(2).block().header();
    let config = settings(chain.state());
    let root = |config: &SourceConfig| {
        let state = opened(snapshot.as_json(), header, config);
        let root = state.publish_taira_source(header).unwrap();
        assert_eq!(published_source(&state).unwrap(), root);
        root
    };
    let value = root(&config);
    assert_eq!(root(&config), value);
    let mut governance = config.clone();
    governance.gov.max_conviction += 1;
    assert_ne!(root(&governance), value);
    let mut oracle = config.clone();
    oracle.oracle.history_depth = oracle.oracle.history_depth.checked_add(1).unwrap();
    assert_ne!(root(&oracle), value);

    chain.commit(Vec::new());
    let next = chain.committed(3);
    assert_eq!(next.commitment().execution.parent_world_state_root, value);
}

/// An undo row changes the file, so it changes value 2. It never enters the root.
#[test]
fn an_undo_row_does_not_change_value_3() {
    let (chain, snapshot) = chain_and_snapshot();
    let header = chain.committed(2).block().header();
    let state = opened(snapshot.as_json(), header, &settings(chain.state()));
    let text = || json::to_json(&state.world.smart_contract_state).unwrap();
    let (before, value) = (text(), state.publish_taira_source(header).unwrap());
    let path: iroha_model_base::state_path::StatePath = "test/undo".parse().unwrap();
    let mut world = state.world.block();
    world.smart_contract_state.insert(path.clone(), vec![1]);
    world.commit();
    let mut world = state.world.block();
    world.smart_contract_state.remove(path);
    world.commit();
    assert_ne!(text(), before);
    assert_eq!(state.publish_taira_source(header).unwrap(), value);
}

/// Without a published version no block executes, so there is no value to compare either.
#[test]
fn a_state_without_a_published_version_has_no_value_3() {
    let (chain, snapshot) = chain_and_snapshot();
    let header = chain.committed(2).block().header();
    let state = opened(snapshot.as_json(), header, &settings(chain.state()));
    let text = published_source(&state).unwrap_err().to_string();
    assert!(text.contains("no published root"), "{text}");
}

/// A retained row and a row that only the undo image holds are refused alike.
#[test]
fn an_evidence_row_is_refused_also_when_only_the_undo_image_has_it() {
    let world = World::default();
    refuse_evidence(&world).unwrap();
    let source = world.consensus_evidence.allocation_budget().clone();
    let claim = json::to_json(&sccp_storage_claim_for_testing()).unwrap();
    let row = parse_record(&mut json::Parser::new(&claim), &source).unwrap();
    let key = iroha_crypto::Hash::prehashed(row.sccp_evidence_id().unwrap());
    publish_fixture_evidence(&world, key, row);
    assert!(refuse_evidence(&world).is_err());
    let removed = world.consensus_evidence.try_with_admitted_block(|block| {
        block.try_remove_admitted(key).map_err(|(_, error)| error)
    });
    assert!(removed.unwrap().is_some());
    assert!(refuse_evidence(&world).is_err());
}

/// The conversion is no node, so nothing has set the network of its addresses. Every literal in
/// the file counts for the network of the settings, whatever this thread has set.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn addresses_are_read_for_the_network_of_the_settings() {
    let store = CutStore::new();
    let (chain, snapshot) = chain_and_snapshot();
    let converted = snapshot.as_json().as_bytes();
    let pins = pins(&store, converted);
    let mut config = settings(chain.state());
    let refusal = |config: &SourceConfig, thread: u16| {
        let _thread = ChainDiscriminantGuard::enter(thread);
        published_source_of(converted, &pins, decisions(&store), config)
            .unwrap_err()
            .to_string()
    };
    let own = config.chain_discriminant;
    let other = if own == 369 { 753 } else { 369 };
    // The file is another chain than the archive, so it is refused in any case. The reason is a
    // later one than its addresses, and the same one for both threads.
    let text = refusal(&config, own);
    assert_eq!(refusal(&config, other), text);
    config.chain_discriminant = other;
    assert_ne!(refusal(&config, own), text);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn refusing_a_changed_source_restores_the_callers_address_network() {
    let store = CutStore::new();
    let mut config = settings(store.state());
    let caller = chain_discriminant();
    config.chain_discriminant = if caller == 369 { 753 } else { 369 };
    {
        let _network = config.enter();
        assert_eq!(chain_discriminant(), config.chain_discriminant);
    }
    assert_eq!(chain_discriminant(), caller);
    let pins = pins(&store, b"converted");
    let error =
        published_source_of(b"another file", &pins, decisions(&store), &config).unwrap_err();
    assert!(error.to_string().contains("value 2"));
    assert_eq!(chain_discriminant(), caller);
}
