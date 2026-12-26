//! Reconcile the signed escrow deposit with adjacent ledger views from Strict replay.

use std::{num::NonZeroUsize, sync::Arc};

use eyre::{Result, ensure, eyre};
use integration_tests::sandbox::SerializedNetwork;
use iroha_core::{
    executor::kotodama_settlement::{Outcome, Payment, verify_payment},
    sumeragi::node::replay_check::{ReplayCheckInputs, check_replay},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetId,
    block::lane_admission::RoutingDecision,
    transaction::{Executable, TransactionEntrypoint},
};
use iroha_primitives::numeric::Quantity;
use iroha_test_network::read_on_dedicated_thread;
use iroha_test_samples::{ALICE_ID, BOB_ID};

#[path = "../support/retained_state.rs"]
#[expect(
    dead_code,
    reason = "escrow needs intermediate views instead of the tip-only wrapper"
)]
mod retained_state;

/// The four peers already agreed on the certified outputs. Independently replay one
/// stopped peer's complete store, pinned to the fixture's original signed genesis.
pub(super) async fn verify_deposit(
    network: &SerializedNetwork,
    final_height: u64,
    deposit_height: u64,
    deposit_hash: Hash,
    artifact: &[u8],
) -> Result<()> {
    let validators = network.validators();
    ensure!(validators.len() == 4 && validators.iter().all(|peer| !peer.is_running()));
    let peer = &validators[0];
    let (config, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("missing original escrow run configuration"))?;
    ensure!(!sora, "unexpected profile for permissioned escrow fixture");
    let store = peer.kura_store_dir();
    let voters = validators.iter().map(|peer| peer.id()).collect();
    let chain = network.chain_id();
    let genesis = network.genesis();
    let image_hash = Hash::new(artifact);
    read_on_dedicated_thread(move || {
        let inputs = retained_state::replay_inputs(
            &config,
            &store,
            &genesis,
            &chain,
            &voters,
            final_height,
        )?;
        reconcile(
            inputs,
            final_height,
            deposit_height,
            deposit_hash,
            image_hash,
        )
    })
    .await
}

#[inline(never)]
fn reconcile(
    inputs: ReplayCheckInputs,
    final_height: u64,
    deposit_height: u64,
    deposit_hash: Hash,
    image_hash: Hash,
) -> Result<()> {
    ensure!((2..=final_height).contains(&deposit_height));
    let state = Arc::clone(&inputs.state);
    let mut before = None;
    let mut after = None;
    let report = check_replay(inputs, &mut |height, tip| {
        assert!(height <= final_height && tip == final_height);
        if height == deposit_height - 1 {
            before = Some(Box::new(state.world_view()));
        } else if height == deposit_height {
            after = Some(Box::new(state.world_view()));
        }
    })?;
    retained_state::require_complete_replay(
        &report,
        u64::try_from(state.committed_height())?,
        final_height,
    )?;
    let before = before
        .as_deref()
        .ok_or_else(|| eyre!("missing deposit predecessor"))?;
    let after = after
        .as_deref()
        .ok_or_else(|| eyre!("missing deposit result"))?;
    let height = NonZeroUsize::try_from(usize::try_from(deposit_height)?)?;
    let block = state
        .block_by_height(height)
        .map_err(|error| eyre!("read replayed deposit block: {error:?}"))?
        .ok_or_else(|| eyre!("missing deposit block"))?;
    ensure!(
        block.header().height().get() == deposit_height && block.network_entrypoint_count() == 1
    );
    let input = block
        .network_entrypoint_at(0)
        .ok_or_else(|| eyre!("missing deposit input"))?;
    ensure!(Hash::from(input.hash()) == deposit_hash);
    let TransactionEntrypoint::External(tx) = input else {
        return Err(eyre!("expected signed external deposit"));
    };
    ensure!(tx.authority() == &*ALICE_ID);
    ensure!(
        matches!(tx.instructions(), Executable::ContractCall(call) if call.entrypoint == "deposit")
    );
    let principal = super::sample_asset_definition_id();
    let mut claim = Payment {
        input: input.hash(),
        image_hash,
        route: RoutingDecision::default(),
        source: AssetId::of(principal.clone(), ALICE_ID.clone()),
        destination: AssetId::of(principal, BOB_ID.clone()),
        amount: 10_u32.into(),
    };
    let settlement = verify_payment(before, after, &block, 0, &claim)
        .map_err(|error| eyre!("escrow deposit reconciliation: {error}"))?;
    let fee = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    ensure!(
        settlement.outcome == Outcome::Applied
            && settlement.charge > Quantity::one()
            && settlement.payer == Some(AssetId::of(fee, ALICE_ID.clone()))
    );
    claim.amount = 9_u32.into();
    ensure!(verify_payment(before, after, &block, 0, &claim).is_err());
    eprintln!(
        "KOTODAMA_REPLAYED method=deposit tx={deposit_hash} height={deposit_height} tip={final_height} principal=10 fee={}",
        settlement.charge
    );
    Ok(())
}
