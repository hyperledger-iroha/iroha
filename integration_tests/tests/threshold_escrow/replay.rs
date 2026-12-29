//! Reconcile deposit, release or refund, and charged retry on all four Strict copies.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::Arc,
};

use super::{Action, Paid};
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox::SerializedNetwork;
use iroha_core::{
    executor::kotodama_settlement::{Outcome, Payment, Settlement, verify_payment},
    state::{StorageReadOnly as _, WorldReadOnly as _},
    sumeragi::{
        certified_chain::CertifiedChain,
        node::replay_check::{ReplayCheckInputs, check_replay},
    },
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetId,
    block::lane_admission::RoutingDecision,
    transaction::{Executable, TransactionEntrypoint},
};
use iroha_primitives::numeric::Quantity;
use iroha_test_network::{NetworkPeer, read_on_dedicated_thread};
use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID};

#[path = "../support/retained_state.rs"]
#[expect(
    dead_code,
    reason = "escrow needs intermediate views instead of the tip-only wrapper"
)]
mod retained_state;

#[cfg(unix)]
#[path = "delayed.rs"]
mod delayed;

/// Replay every stopped store against the original signed genesis. Each
/// copy, its intermediate World views and its Kura lock drop before the next.
pub(super) async fn verify_payments(
    network: &SerializedNetwork,
    payments: [Paid; 3],
    artifact: &[u8],
    action: Action,
) -> Result<()> {
    let [deposit, close, retry] = payments.each_ref().map(|row| row.hash);
    let final_height = payments[2].height;
    ensure!(
        1 < payments[0].height
            && payments[0].height < payments[1].height
            && payments[1].height < final_height
    );
    let payments = Arc::new(payments);
    let validators = network.validators();
    ensure!(validators.len() == 4 && validators.iter().all(|peer| !peer.is_running()));
    let voters = validators
        .iter()
        .map(NetworkPeer::id)
        .collect::<BTreeSet<_>>();
    ensure!(voters.len() == 4);
    let mut stores = BTreeSet::new();
    let mut common = None;
    let image_hash = Hash::new(artifact);
    for peer in validators {
        let (config, sora) = peer
            .latest_start_config()
            .ok_or_else(|| eyre!("missing original escrow run configuration"))?;
        ensure!(!sora, "unexpected profile for permissioned escrow fixture");
        let store = peer.kura_store_dir();
        ensure!(stores.insert(store.canonicalize()?), "duplicate Kura store");
        let voters = voters.clone();
        let chain = network.chain_id();
        let genesis = network.genesis();
        let anchor = Hash::from(genesis.0.hash());
        let calls = Arc::clone(&payments);
        let rows = read_on_dedicated_thread(move || {
            let inputs = retained_state::replay_inputs(
                &config,
                &store,
                &genesis,
                &chain,
                &voters,
                final_height,
            )?;
            reconcile(inputs, &calls, image_hash, action)
        })
        .await?;
        if let Some(previous) = &common {
            ensure!(
                &rows == previous,
                "validators disagree on replayed blocks or settlement"
            );
        }
        let block = rows[2].0;
        let identity = Hash::new(peer.id().to_string().as_bytes());
        eprintln!(
            "ESCROW_STORE method={} genesis={anchor} peer={identity} tip={final_height} block={block} deposit={deposit} close={close} retry={retry} rows=3 exits=1",
            action.method()
        );
        common = Some(rows);
    }
    let agreed = common.ok_or_else(|| eyre!("no retained ledger"))?;
    for ((_, settlement, limit), call) in agreed.iter().zip(payments.iter()) {
        let method = if call.hash == deposit {
            "deposit"
        } else {
            action.method()
        };
        let moved = if settlement.outcome == Outcome::Applied {
            action.principal()
        } else {
            0
        };
        eprintln!(
            "{}_REPLAYED method={method} tx={} height={} tip={final_height} principal={moved} fee={} limit={} unused={}",
            action.prefix(),
            call.hash,
            call.height,
            settlement.charge,
            limit,
            settlement.unused_limit
        );
    }
    Ok(())
}

#[inline(never)]
fn reconcile(
    inputs: ReplayCheckInputs,
    payments: &[Paid; 3],
    image_hash: Hash,
    action: Action,
) -> Result<[(Hash, Settlement, Quantity); 3]> {
    let final_height = payments[2].height;
    let state = Arc::clone(&inputs.state);
    // A block between two payments is possible. Never infer the predecessor
    // from the time of the preceding request, even on this isolated network.
    let mut views = BTreeMap::new();
    let report = check_replay(inputs, &mut |height, tip| {
        assert!(height <= final_height && tip == final_height);
        if payments
            .iter()
            .any(|row| height == row.height - 1 || height == row.height)
        {
            views.insert(height, Box::new(state.world_view()));
        }
    })?;
    retained_state::require_complete_replay(
        &report,
        u64::try_from(state.committed_height())?,
        final_height,
    )?;
    let view = state.try_view_once()?;
    let chain = CertifiedChain::new(&view)?;
    let principal = super::sample_asset_definition_id();
    let fee = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let destination = match action {
        Action::Release => &*CARPENTER_ID,
        Action::Refund => &*ALICE_ID,
    };
    let expected = [
        ("deposit", &*ALICE_ID, &*BOB_ID, Outcome::Applied),
        (action.method(), &*BOB_ID, destination, Outcome::Applied),
        (
            action.method(),
            &*BOB_ID,
            destination,
            Outcome::ChargedRejection,
        ),
    ];
    let mut rows = Vec::with_capacity(3);
    for (paid, (method, source, destination, outcome)) in payments.iter().zip(expected) {
        let height = paid.height;
        let hash = paid.hash;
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
        // Compare the certified execution result as well as the header.
        let committed = chain.certified(height)?.into_committed();
        ensure!(committed.block_hash() == block.hash());
        let (_, output) = block
            .network_execution_output_at(0)
            .ok_or_else(|| eyre!("missing replayed {method} output"))?;
        ensure!(
            output.result().nexus_fee_receipt() == Some(&paid.receipt),
            "replayed {method} charge differs from the certified receipt"
        );
        let input = block
            .network_entrypoint_at(0)
            .ok_or_else(|| eyre!("missing {method} input"))?;
        ensure!(Hash::from(input.hash()) == hash);
        let TransactionEntrypoint::External(tx) = input else {
            return Err(eyre!("expected signed external {method}"));
        };
        ensure!(tx.authority() == &*ALICE_ID && tx.network_id() == Some(state.network_id_ref()));
        tx.verify_signature()
            .map_err(|e| eyre!("invalid {method} signature: {e}"))?;
        ensure!(
            tx.fee_payment_intent()
                .gas_limit()
                .map(std::num::NonZeroU64::get)
                == Some(crate::contracts::CONTRACT_STATE_PROBE_GAS_LIMIT)
        );
        let Executable::ContractCall(call) = tx.instructions() else {
            return Err(eyre!("expected direct {method} call"));
        };
        ensure!(call.entrypoint == method && call.contract_address == paid.address);
        if outcome == Outcome::ChargedRejection {
            // Inspect every key of this contract, including ones absent from
            // the public query. A fee can still change system-owned records.
            let scope = Hash::new(paid.address.to_string().as_bytes());
            let prefix = format!("sc/{}/", hex::encode(scope.as_ref()));
            let mut prior = before
                .smart_contract_state()
                .iter()
                .filter(|(key, _)| key.as_ref().starts_with(prefix.as_str()))
                .peekable();
            let current = after
                .smart_contract_state()
                .iter()
                .filter(|(key, _)| key.as_ref().starts_with(prefix.as_str()));
            ensure!(
                prior.peek().is_some() && prior.eq(current),
                "charged retry changed durable escrow storage or the original scope is absent"
            );
        }
        let mut claim = Payment {
            input: input.hash(),
            image_hash,
            route: RoutingDecision::default(),
            source: AssetId::of(principal.clone(), source.clone()),
            destination: AssetId::of(principal.clone(), destination.clone()),
            amount: action.principal().into(),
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
                && settlement.charge == paid.receipt.fee_amount
                && settlement.charge > Quantity::one()
                && limit.max_amount == Quantity::from(501_u32)
                && settlement.payer == Some(AssetId::of(fee.clone(), ALICE_ID.clone()))
                && settlement.charge.checked_add(&settlement.unused_limit)? == limit.max_amount
        );
        // Rejections have no principal delta, but the input and image remain bound.
        if outcome == Outcome::Applied {
            claim.amount = (action.principal() - 1).into();
            ensure!(audit(&claim).is_err());
            claim.amount = action.principal().into();
        }
        claim.image_hash = Hash::new(b"different escrow image");
        ensure!(audit(&claim).is_err());
        rows.push((
            Hash::from(committed.id().0),
            settlement,
            limit.max_amount.clone(),
        ));
    }
    rows.try_into()
        .map_err(|_| eyre!("incomplete retained escrow replay"))
}
