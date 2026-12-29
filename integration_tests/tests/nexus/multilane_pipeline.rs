#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Multi-lane routing and storage provisioning integration.

use super::multilane_fixture::{kura_config, new_state, sample_dataspaces, sample_lanes};

use std::{num::NonZeroU32, sync::Arc, time::Duration};

use eyre::Result;
use iroha_config::parameters::actual::{
    Crypto, LaneConfig as LaneDerivedConfig, LaneRoutingMatcher, LaneRoutingPolicy, LaneRoutingRule,
};
use iroha_core::{
    kura::Kura,
    queue::{ConfigLaneRouter, LaneRouter, RoutingDecision},
    tx::AcceptedTransaction,
};
use iroha_data_model::{
    isi::{InstructionBox, prelude::SetKeyValue},
    metadata::Metadata,
    nexus::{DataSpaceCatalog, DataSpaceId, LaneCatalog, LaneId},
    prelude::*,
    transaction::TransactionBuilder,
};
use iroha_primitives::json::Json;
use iroha_test_samples::gen_account_in;
use nonzero_ext::nonzero;
use tempfile::tempdir;

const TEST_CHAIN_ID: &str = "00000000-0000-0000-0000-000000000000";

fn sample_transaction(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    instructions: Vec<InstructionBox>,
) -> AcceptedTransaction<'static> {
    let chain_id = ChainId::from(TEST_CHAIN_ID);
    let tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .with_metadata(Metadata::default())
    .sign(signer);
    let default_limits = TransactionParameters::default();
    let params = TransactionParameters::with_max_signatures(
        nonzero!(16_u64),
        nonzero!(4096_u64),
        nonzero!(4096_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let crypto_cfg = Crypto::default();
    AcceptedTransaction::accept(tx, &chain_id, Duration::from_secs(30), params, &crypto_cfg)
        .expect("transaction should be accepted")
}

#[test]
#[allow(clippy::too_many_lines)]
fn multilane_catalog_sets_up_storage_and_routing() -> Result<()> {
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(3).expect("non-zero lane count"),
        sample_lanes(),
    )
    .expect("static multi-lane catalog");
    let lane_config = LaneDerivedConfig::from_catalog(&lane_catalog);
    let dataspace_catalog =
        DataSpaceCatalog::new(sample_dataspaces(false)).expect("static multi-dataspace catalog");
    let temp = tempdir()?;
    let kura_cfg = kura_config(temp.path().to_path_buf());

    let (kura, block_count) =
        Kura::new_with_configured_lane_catalog(&kura_cfg, &lane_config, &lane_catalog)?;
    assert_eq!(block_count.0, 0, "fresh Kura should have no blocks");
    let mut state = new_state(Arc::clone(&kura));
    state.prepare_configured_primary_geometry_anchor(&lane_catalog)?;
    state.restore_kura_lane_segments_before_startup_replay()?;
    state.set_nexus_from_config(iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog: lane_catalog.clone(),
        configured_lane_catalog: lane_catalog.clone(),
        lane_config: lane_config.clone(),
        dataspace_catalog: dataspace_catalog.clone(),
        routing_policy: LaneRoutingPolicy::default(),
        ..Default::default()
    })?;

    for entry in lane_config.entries() {
        let blocks_dir = entry.blocks_dir(temp.path());
        assert!(
            blocks_dir.is_dir(),
            "expected blocks dir for lane {} at {}",
            entry.alias,
            blocks_dir.display()
        );
        let merge_log = entry.merge_log_path(temp.path());
        assert!(
            merge_log.is_file(),
            "expected merge log for lane {} at {}",
            entry.alias,
            merge_log.display()
        );
    }

    let (core_account, core_keys) = gen_account_in("core");
    let (gov_account, gov_keys) = gen_account_in("governance");
    let (zk_account, zk_keys) = gen_account_in("zk");

    let routing_policy = LaneRoutingPolicy {
        default_lane: LaneId::new(0),
        default_dataspace: DataSpaceId::UNIVERSAL,
        rules: vec![
            LaneRoutingRule {
                lane: LaneId::new(1),
                dataspace: Some(DataSpaceId::new(1)),
                matcher: LaneRoutingMatcher {
                    account: Some(gov_account.to_string()),
                    instruction: None,
                    description: Some("route governance account to lane 1".to_string()),
                },
            },
            LaneRoutingRule {
                lane: LaneId::new(2),
                dataspace: Some(DataSpaceId::new(2)),
                matcher: LaneRoutingMatcher {
                    account: Some(zk_account.to_string()),
                    instruction: None,
                    description: Some("route zk account to lane 2".to_string()),
                },
            },
        ],
    };

    let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
        routing_policy.clone(),
        dataspace_catalog,
        lane_catalog.clone(),
    ));
    let tx_core = sample_transaction(
        &core_account,
        core_keys.private_key(),
        vec![InstructionBox::from(SetKeyValue::account(
            core_account.clone(),
            "k0".parse().expect("metadata key"),
            Json::new("v0"),
        ))],
    );
    let tx_gov = sample_transaction(
        &gov_account,
        gov_keys.private_key(),
        vec![InstructionBox::from(SetKeyValue::account(
            gov_account.clone(),
            "gk".parse().expect("metadata key"),
            Json::new("gv"),
        ))],
    );
    let tx_zk = sample_transaction(
        &zk_account,
        zk_keys.private_key(),
        vec![InstructionBox::from(SetKeyValue::account(
            zk_account.clone(),
            "zk".parse().expect("metadata key"),
            Json::new("zv"),
        ))],
    );

    let decision_core = router.route(&tx_core);
    assert_eq!(
        decision_core,
        RoutingDecision::new(LaneId::new(0), DataSpaceId::UNIVERSAL)
    );

    let decision_gov = router.route(&tx_gov);
    assert_eq!(
        decision_gov,
        RoutingDecision::new(LaneId::new(1), DataSpaceId::new(1))
    );

    let decision_zk = router.route(&tx_zk);
    assert_eq!(
        decision_zk,
        RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2))
    );

    Ok(())
}
