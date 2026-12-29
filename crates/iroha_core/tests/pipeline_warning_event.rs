//! Pipeline warning delivery test: inject a mismatching DAG fingerprint sidecar
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! and assert that a Pipeline Warning event is emitted during block processing.

use std::sync::Arc;

use iroha_config::parameters::actual::LaneConfig;
use iroha_core::{
    governance::manifest::LaneManifestRegistry,
    kura::{Kura, PipelineDagSnapshot, PipelineRecoverySidecar, PipelineTxSnapshot},
    query::store::LiveQueryStore,
    state::State,
};
use iroha_data_model::{events::EventBox, prelude::*};

enum SidecarTransactions {
    Matching,
    Stale,
}

fn pipeline_events(sidecar_transactions: SidecarTransactions) -> Vec<EventBox> {
    // Build a persistent Kura in a temp directory so sidecars are writable.
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let (kura, _block_count) = Kura::new(
        &iroha_config::parameters::actual::Kura {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: iroha_config::base::WithOrigin::inline(
                temp_dir.path().to_str().unwrap().into(),
            ),
            max_disk_usage_bytes: iroha_config::parameters::defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: iroha_config::parameters::defaults::kura::BLOCKS_IN_MEMORY,
            block_sync_roster_retention:
                iroha_config::parameters::defaults::kura::BLOCK_SYNC_ROSTER_RETENTION,
            roster_sidecar_retention:
                iroha_config::parameters::defaults::kura::ROSTER_SIDECAR_RETENTION,
            replica_advert: iroha_config::parameters::defaults::kura::REPLICA_ADVERT_POLICY,
            debug_output_new_blocks: false,
            merge_ledger_cache_capacity:
                iroha_config::parameters::defaults::kura::MERGE_LEDGER_CACHE_CAPACITY,
            fsync_mode: iroha_config::kura::FsyncMode::Batched,
            fsync_interval: iroha_config::parameters::defaults::kura::FSYNC_INTERVAL,
        },
        &LaneConfig::default(),
    )
    .expect("kura init");
    let query = LiveQueryStore::start_test();

    // Minimal world: one domain, two accounts, one asset def
    let (alice_id, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let (bob_id, bob_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain: Domain = Domain::new(domain_id.clone()).build(&alice_id);
    let ad: AssetDefinition = AssetDefinition::new(
        iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "coin".parse().unwrap(),
        ),
        NumericSpec::default(),
    )
    .build(&alice_id);
    let acc_a = Account::new(alice_id.clone()).build(&alice_id);
    let acc_b = Account::new(bob_id.clone()).build(&alice_id);
    let world = iroha_core::state::World::with([domain], [acc_a, acc_b], [ad]);
    let chain_id = ChainId::from("chain");
    let state = State::new_with_chain_for_testing(world, kura.clone(), query, chain_id.clone());
    let nexus = state.nexus_snapshot();
    state.install_lane_manifests(&Arc::new(
        LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance),
    ));

    // Build a block with two txs (independent)
    let rose: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let a_coin = AssetId::of(rose.clone(), alice_id.clone());
    let tx1 = TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Mint::asset_quantity(5_u32, a_coin.clone())])
    .sign(alice_keypair.private_key());
    let tx2 = TransactionBuilder::new(
        chain_id.clone(),
        bob_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([SetKeyValue::account(
        bob_id.clone(),
        "k".parse().unwrap(),
        iroha_primitives::json::Json::new("v"),
    )])
    .sign(bob_keypair.private_key());
    let acc: Vec<_> = vec![tx1, tx2]
        .into_iter()
        .map(|t| iroha_core::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(t)))
        .collect();
    let new_block = iroha_core::block::BlockBuilder::new(acc)
        .chain(0, None)
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
        .unpack(|_| {});

    // Inject the requested sidecar for this block height before validation.
    let height = new_block.header().height().get();
    let block_hash = new_block.header().hash();
    let (fingerprint_prefix, sidecar_txs) = match sidecar_transactions {
        SidecarTransactions::Matching => (
            [0xDE, 0xAD, 0xBE, 0xEF],
            new_block
                .transactions()
                .iter()
                .map(|tx| PipelineTxSnapshot::compact(tx.as_ref().hash_as_entrypoint(), 0, 0))
                .collect(),
        ),
        SidecarTransactions::Stale => ([0xBA, 0xAD, 0xF0, 0x0D], Vec::new()),
    };
    let mut fingerprint = [0; 32];
    fingerprint[..4].copy_from_slice(&fingerprint_prefix);
    let sidecar = PipelineRecoverySidecar::new(
        height,
        block_hash,
        PipelineDagSnapshot {
            fingerprint,
            key_count: 0,
        },
        sidecar_txs,
    );
    kura.write_pipeline_metadata(&sidecar);

    // Validate and apply while the temporary Kura directory remains live.
    let mut sb = state.block(new_block.header());
    let vb =
        iroha_core::block::ValidBlock::validate_unchecked(new_block.into(), &mut sb).unpack(|_| {});
    let cb = vb.commit_unchecked().unpack(|_| {});
    sb.apply_without_execution(&cb, Vec::new())
}

fn has_dag_fingerprint_warning(events: &[EventBox]) -> bool {
    events.iter().any(|event| match event {
        EventBox::Pipeline(iroha_data_model::events::pipeline::PipelineEventBox::Warning(w)) => {
            w.kind == "dag_fingerprint_mismatch"
        }
        EventBox::PipelineBatch(batch) => batch.iter().any(|event| {
            matches!(
                event,
                iroha_data_model::events::pipeline::PipelineEventBox::Warning(w)
                    if w.kind == "dag_fingerprint_mismatch"
            )
        }),
        _ => false,
    })
}

#[test]
fn pipeline_warning_emitted_on_dag_mismatch() {
    let events = pipeline_events(SidecarTransactions::Matching);
    assert!(
        has_dag_fingerprint_warning(&events),
        "expected a pipeline warning event for DAG mismatch"
    );
}

#[test]
fn pipeline_warning_ignored_for_stale_sidecar() {
    let events = pipeline_events(SidecarTransactions::Stale);
    assert!(
        !has_dag_fingerprint_warning(&events),
        "expected no pipeline warning for stale sidecar"
    );
}
