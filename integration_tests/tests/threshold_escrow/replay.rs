//! Reconcile the deposit, release and charged rejection with adjacent ledger views from Strict replay.

use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};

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
use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID};

#[path = "../support/retained_state.rs"]
#[expect(
    dead_code,
    reason = "escrow needs intermediate views instead of the tip-only wrapper"
)]
mod retained_state;

/// The four peers already agreed on the certified outputs. Independently replay one
/// stopped peer's complete store, pinned to the fixture's original signed genesis.
pub(super) async fn verify_payments(
    network: &SerializedNetwork,
    payments: [(u64, Hash); 3],
    artifact: &[u8],
) -> Result<()> {
    let final_height = payments[2].0;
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
        reconcile(inputs, payments, image_hash)
    })
    .await
}

#[inline(never)]
fn reconcile(
    inputs: ReplayCheckInputs,
    payments: [(u64, Hash); 3],
    image_hash: Hash,
) -> Result<()> {
    let [(deposit, _), (release, _), (final_height, _)] = payments;
    ensure!(1 < deposit && deposit < release && release < final_height);
    let state = Arc::clone(&inputs.state);
    // A block between two payments is possible. Never infer the predecessor
    // from the time of the preceding request, even on this isolated network.
    let mut views = BTreeMap::new();
    let report = check_replay(inputs, &mut |height, tip| {
        assert!(height <= final_height && tip == final_height);
        if payments
            .iter()
            .any(|&(h, _)| height == h - 1 || height == h)
        {
            views.insert(height, Box::new(state.world_view()));
        }
    })?;
    retained_state::require_complete_replay(
        &report,
        u64::try_from(state.committed_height())?,
        final_height,
    )?;
    let principal = super::sample_asset_definition_id();
    let fee = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let expected = [
        ("deposit", &*ALICE_ID, &*BOB_ID, Outcome::Applied),
        (
            "release_if_ready",
            &*BOB_ID,
            &*CARPENTER_ID,
            Outcome::Applied,
        ),
        (
            "release_if_ready",
            &*BOB_ID,
            &*CARPENTER_ID,
            Outcome::ChargedRejection,
        ),
    ];
    for ((height, hash), (method, source, destination, outcome)) in
        payments.into_iter().zip(expected)
    {
        let before = views
            .get(&(height - 1))
            .ok_or_else(|| eyre!("missing {method} predecessor"))?;
        let after = views
            .get(&height)
            .ok_or_else(|| eyre!("missing {method} result"))?;
        let index = NonZeroUsize::try_from(usize::try_from(height)?)?;
        let block = state
            .block_by_height(index)
            .map_err(|error| eyre!("read replayed {method} block: {error:?}"))?
            .ok_or_else(|| eyre!("missing {method} block"))?;
        ensure!(block.header().height().get() == height && block.network_entrypoint_count() == 1);
        let input = block
            .network_entrypoint_at(0)
            .ok_or_else(|| eyre!("missing {method} input"))?;
        ensure!(Hash::from(input.hash()) == hash);
        let TransactionEntrypoint::External(tx) = input else {
            return Err(eyre!("expected signed external {method}"));
        };
        ensure!(tx.authority() == &*ALICE_ID);
        ensure!(
            matches!(tx.instructions(), Executable::ContractCall(call) if call.entrypoint == method)
        );
        let mut claim = Payment {
            input: input.hash(),
            image_hash,
            route: RoutingDecision::default(),
            source: AssetId::of(principal.clone(), source.clone()),
            destination: AssetId::of(principal.clone(), destination.clone()),
            amount: 10_u32.into(),
        };
        let audit =
            |claim: &Payment| verify_payment(before.as_ref(), after.as_ref(), &block, 0, claim);
        let settlement =
            audit(&claim).map_err(|error| eyre!("escrow {method} reconciliation: {error}"))?;
        let [limit] = tx.fee_payment_intent().charge_limits() else {
            return Err(eyre!("expected a single signed fee limit"));
        };
        ensure!(
            settlement.outcome == outcome
                && settlement.charge > Quantity::one()
                && settlement.payer == Some(AssetId::of(fee.clone(), ALICE_ID.clone()))
                && settlement.charge.checked_add(&settlement.unused_limit)? == limit.max_amount
        );
        // The rejected call has no principal delta to distinguish nine from ten.
        // Its signed input and complete image must still match the original.
        if outcome == Outcome::Applied {
            claim.amount = 9_u32.into();
            ensure!(audit(&claim).is_err());
            claim.amount = 10_u32.into();
        }
        claim.image_hash = Hash::new(b"different escrow image");
        ensure!(audit(&claim).is_err());
        let moved = if outcome == Outcome::Applied { 10 } else { 0 };
        eprintln!(
            "KOTODAMA_REPLAYED method={method} tx={hash} height={height} tip={final_height} principal={moved} fee={} limit={} unused={}",
            settlement.charge, limit.max_amount, settlement.unused_limit
        );
    }
    Ok(())
}
