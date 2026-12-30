//! A cold voter must sign paid work. All four then restart on their own stores and extend it.

use super::*;
use iroha_core::sumeragi::certified_chain::{CertifiedBlock, QcVerification};
use iroha_crypto::HashOf;
use iroha_data_model::{isi::Transfer, transaction::SignedTransaction};
use iroha_model_base::peer::PeerId;

/// Signer positions come from the authenticated schedule, never process order.
fn check_returned_vote(block: &CertifiedBlock, returned: &PeerId, stopped: &PeerId) -> Result<()> {
    let committee = &block.commitment().schedule.current.committee;
    let qc = block.commit_qc().ok_or_else(|| eyre!("missing CommitQC"))?;
    ensure!(
        block.verification() == QcVerification::Verified
            && qc.block_hash == block.core_hash()
            && qc.result == block.result()
            && committee.len() == 4
            && qc.signers.is_well_formed(4)
            && qc.signers.count_ones() == 3,
        "paid recovery requires a verified three-of-four decision"
    );
    let signed = |id: &PeerId| -> Result<bool> {
        let position = committee
            .iter()
            .position(|seat| &seat.validator == id)
            .ok_or_else(|| eyre!("process is absent from the signed committee"))?;
        Ok(qc.signers.get(u32::try_from(position)?))
    };
    ensure!(
        signed(returned)? && !signed(stopped)?,
        "recovered validator did not replace the unavailable voter"
    );
    Ok(())
}

/// Honest validators may retain different exact quorums for the same decision.
fn same_execution(local: &CertifiedBlock, expected: &CertifiedBlock) -> Result<()> {
    ensure!(
        local.verification() == QcVerification::Verified
            && local.height() == expected.height()
            && local.id() == expected.id()
            && local.block_hash() == expected.block_hash()
            && local.header() == expected.header()
            && local.certified_result() == expected.certified_result()
            && local.block().external_entrypoints_slice()
                == expected.block().external_entrypoints_slice()
            && local.block().execution_outputs() == expected.block().execution_outputs(),
        "validator disagrees on certified decision, input or result at height {}",
        expected.height()
    );
    Ok(())
}

fn check_payment(
    block: &CertifiedBlock,
    submitted: HashOf<SignedTransaction>,
    asset: &AssetDefinitionId,
    amount: u32,
) -> Result<()> {
    let body = block.block();
    let [input @ TransactionEntrypoint::External(tx)] = body.external_entrypoints_slice() else {
        bail!(
            "expected only the submitted payment at height {}",
            block.height()
        );
    };
    let expected: InstructionBox = Transfer::asset_quantity(
        AssetId::new(asset.clone(), ALICE_ID.clone()),
        amount,
        BOB_ID.clone(),
    )
    .into();
    ensure!(
        tx.hash() == submitted
            && tx.authority() == &*ALICE_ID
            && matches!(tx.instructions(), Executable::Instructions(isi) if isi.as_ref() == [expected]),
        "substituted payment or principal"
    );
    let anchor = block.entry_anchor(&input.hash())?;
    ensure!(
        body.network_execution_proof(&input.hash())
            .is_some_and(|proof| proof.verify(&anchor)),
        "payment is missing its certified execution proof"
    );
    let (_, output) = body
        .network_execution_output_at(0)
        .ok_or_else(|| eyre!("missing payment output"))?;
    ensure!(output.result().is_ok(), "paid transfer did not execute");
    let receipt = output
        .result()
        .nexus_fee_receipt()
        .ok_or_else(|| eyre!("missing payment receipt"))?;
    receipt
        .validate_for_network_input(input, block.height())
        .map_err(|error| eyre!(error))?;
    ensure!(
        &receipt.fee_asset_id == asset
            && receipt.fee_amount == Quantity::from(1_u32)
            && receipt.debit_source == FeeDebitSource::Account(ALICE_ID.clone())
            && matches!(receipt.settlement, NexusFeeSettlementV1::Burn),
        "expected exactly one authority-paid fee burn"
    );
    Ok(())
}

/// Advance the expected balances independently of all peer responses.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Ledger {
    balances: [Quantity; 2],
    supply: Quantity,
}

impl Ledger {
    fn after_payment(&self, principal: u32) -> Result<Self> {
        let principal = Quantity::from(principal);
        let fee = Quantity::from(1_u32);
        Ok(Self {
            balances: [
                self.balances[0]
                    .checked_sub(&principal)?
                    .checked_sub(&fee)?,
                self.balances[1].checked_add(&principal)?,
            ],
            supply: self.supply.checked_sub(&fee)?,
        })
    }
}

/// Reload the started node's resolved settings, including profile overrides.
/// Only the public list and fetch sizes are returned or reported.
fn query_limits(peer: &NetworkPeer) -> Result<[u32; 3]> {
    use iroha_config::{
        node_config::{NodeConfigOptions, NodeFile, open_node_config},
        parameters::user::Root,
        sora_profile::SoraProfileSelection,
    };
    let (path, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("missing paid voter's startup configuration"))?;
    let (reader, _) = open_node_config(NodeFile::Path(path), NodeConfigOptions { sora })
        .map_err(|_| eyre!("cannot load paid voter's startup configuration"))?
        .into_parts();
    let profile = SoraProfileSelection::from_reader(&reader);
    let mut config = reader
        .read_and_complete::<Root>()
        .map_err(|_| eyre!("cannot read paid voter's startup configuration"))?
        .parse()
        .map_err(|_| eyre!("cannot resolve paid voter's startup configuration"))?;
    if sora {
        profile.apply(&mut config);
    }
    let api = config.torii.app_api;
    Ok([
        api.default_list_limit.get(),
        api.max_list_limit.get(),
        api.max_fetch_size.get(),
    ])
}

const RESTART_LIMITS: [u32; 3] = [1, 2, 2];

/// Keep all storage and consensus settings. Only the registered voter gets
/// a smaller HTTP query budget at the all-voter restart.
fn reopen(
    network: &Network,
    rt: &Runtime,
    runs: &mut [usize],
    seats: std::ops::Range<usize>,
    limit_voter: Option<usize>,
) -> Result<()> {
    use iroha_config::base::toml::WriteExt as _;
    let deadline = tokio::time::Instant::now() + network.peer_startup_timeout();
    // Start the whole stopped set before waiting for individual readiness.
    // Serial waits charge the last voter for every earlier cold startup.
    let starts = seats.clone().map(|index| async move {
        let peer = &network.validators()[index];
        ensure!(!peer.is_running() && peer.process_id().await.is_none());
        let mut layers = network.config_layers_for_peer(peer).collect::<Vec<_>>();
        if Some(index) == limit_voter {
            let [default_list, max_list, fetch] = RESTART_LIMITS;
            let layer = toml::Table::new()
                .write(
                    ["torii", "app_api_default_list_limit"],
                    i64::from(default_list),
                )
                .write(["torii", "app_api_max_list_limit"], i64::from(max_list))
                .write(["torii", "app_api_max_fetch_size"], i64::from(fetch));
            layers.push(std::borrow::Cow::Owned(layer));
        }
        tokio::time::timeout_at(deadline, peer.start_checked(layers.iter(), None))
            .await
            .map_err(|_| eyre!("voter {index} missed the paid restart deadline"))?
    });
    // Collect every outcome so the exit audit also counts successes after a failure.
    let mut outcome = Ok(());
    for (index, result) in seats.zip(rt.block_on(futures_util::future::join_all(starts))) {
        match result {
            Ok(()) => runs[index] += 1,
            Err(error) => outcome = outcome.and(Err(error)),
        }
    }
    outcome
}

/// Exercise the four-seat case on the very same processes that acquired the signed H2 rows.
pub(super) fn exercise(
    receiver: std::net::TcpListener,
    network: &Network,
    rt: &Runtime,
    anchor: &rs16_hold::FinalityAnchor,
    registration: &CertifiedBlock,
    asset: AssetDefinitionId,
    runs: &mut [usize],
) -> Result<()> {
    let peers = network.validators();
    ensure!(peers.len() == 4 && runs == [1, 1, 1, 2] && registration.height() == 2);
    let ids = [
        AssetId::new(asset.clone(), ALICE_ID.clone()),
        AssetId::new(asset.clone(), BOB_ID.clone()),
    ];
    let read_ledger = |deadline| -> Result<Ledger> {
        Ok(Ledger {
            balances: rs16_hold::balances(network, &ids, deadline)?,
            supply: rs16_hold::supply(network, &asset, deadline)?,
        })
    };
    let submit = |amount: u32, deadline| {
        peers[0].client().with_request_deadline(deadline)?.submit(
            Transfer::asset_quantity(ids[0].clone(), amount, BOB_ID.clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
    };
    let read = |peer, height, deadline| {
        rs16_hold::certified_at_with_anchor(network, peer, height, deadline, anchor)
    };
    let window = Duration::from_secs(180);
    let deadline = Instant::now() + window;
    let before = read_ledger(deadline)?;
    // Register only Bob on the voter about to miss the first payment.
    let root = paid_push::notification::register(
        &peers[2],
        rt,
        &registration.block().header(),
        deadline,
        &BOB_ID,
        &iroha_test_samples::BOB_KEYPAIR,
    )?;
    let listener = rt.block_on(async { tokio::net::TcpListener::from_std(receiver) })?;
    let mut push = paid_push::Probe::start(rt, std::sync::Arc::new(listener), root, BOB_ID.clone());
    let after = before.after_payment(7)?;
    // No bytes of this transfer exist until the other seat is offline.
    rt.block_on(peers[2].shutdown());
    ensure!(!peers[2].is_running() && rt.block_on(peers[2].process_id()).is_none());
    let deadline = Instant::now() + window;
    let first = submit(7, deadline)?;
    rs16_hold::wait_applied_on(network, &[&peers[0], &peers[1], &peers[3]], 3, deadline)?;
    let payment = read(&peers[0], 3, deadline)?;
    ensure!(payment.extends(registration));
    check_returned_vote(&payment, &peers[3].id(), &peers[2].id())?;
    check_payment(&payment, first, &asset, 7)?;
    reopen(network, rt, runs, 2..3, None)?;

    // Verify each peer independently from signed genesis. Local projections
    // supplement client queries, which can route to a different validator.
    let snapshot = |deadline| -> Result<Vec<[Vec<u8>; 2]>> {
        rs16_hold::wait_applied(network, 3, deadline, false)?;
        ensure!(
            read_ledger(deadline)? == after,
            "payment or fee was lost or applied twice"
        );
        peers
            .iter()
            .map(|peer| {
                let parent = read(peer, 2, deadline)?;
                let tip = read(peer, 3, deadline)?;
                same_execution(&parent, registration)?;
                same_execution(&tip, &payment)?;
                check_returned_vote(&tip, &peers[3].id(), &peers[2].id())?;
                ensure!(
                    rs16_local_state::balances(peer, rt, &ids, &tip, deadline)? == after.balances
                );
                Ok([parent.block().encode_wire()?, tip.block().encode_wire()?])
            })
            .collect()
    };
    let deadline = Instant::now() + window;
    let original = snapshot(deadline)?;
    let delivered = push.observe(rt, &payment, deadline)?;
    let previous_limits = query_limits(&peers[2])?;
    let live = rs16_hold::exact_processes(network, rt)?;
    for peer in peers {
        rt.block_on(peer.shutdown());
    }
    ensure!(
        peers
            .iter()
            .all(|peer| !peer.is_running() && rt.block_on(peer.process_id()).is_none()),
        "all validators must stop before any restarts"
    );
    let pending = push.stopped(&payment, &delivered)?;
    reopen(network, rt, runs, 0..4, Some(2))?;
    let limits = query_limits(&peers[2])?;
    ensure!(
        limits == RESTART_LIMITS
            && limits[2] < previous_limits[2]
            && u64::from(limits[2]) < payment.height(),
        "paid restart must lower the HTTP fetch size below the durable cursor"
    );
    eprintln!(
        "RS16_PAID_LIMITS cursor={} previous_fetch={} default_list={} max_list={} max_fetch={}",
        payment.height(),
        previous_limits[2],
        limits[0],
        limits[1],
        limits[2]
    );
    let restored = rs16_hold::exact_processes(network, rt)?;
    for ((pid, run), (next_pid, next_run)) in live.into_iter().zip(restored) {
        ensure!(
            pid != next_pid && next_run == run + 1,
            "missing fresh peer process"
        );
    }
    let deadline = Instant::now() + window;
    ensure!(
        snapshot(deadline)? == original,
        "restart rewrote a validator's own certified wire"
    );
    // Only delivery waits use the original job's persisted retry schedule.
    // No push delay extends the consensus or ledger observation deadlines.
    pending.retry_and_drain(&mut push, rt, &payment, &delivered)?;

    let deadline = Instant::now() + window;
    let second = submit(11, deadline)?;
    ensure!(second != first);
    rs16_hold::wait_applied(network, 4, deadline, false)?;
    let extended = after.after_payment(11)?;
    ensure!(
        read_ledger(deadline)? == extended,
        "post-restart ledger does not extend the original payment"
    );
    let successor = read(&peers[0], 4, deadline)?;
    ensure!(successor.extends(&payment));
    check_payment(&successor, second, &asset, 11)?;
    push.observe(rt, &successor, deadline)?;
    push.finish(rt)?;
    for (index, peer) in peers.iter().enumerate() {
        let tip = if index == 0 {
            successor.clone()
        } else {
            read(peer, 4, deadline)?
        };
        same_execution(&tip, &successor)?;
        ensure!(rs16_local_state::balances(peer, rt, &ids, &tip, deadline)? == extended.balances);
    }
    Ok(())
}

#[test]
fn exact_balances_include_principal_and_burn_and_refuse_insufficient_funds() -> Result<()> {
    let before = Ledger {
        balances: [21_u32.into(), 40_u32.into()],
        supply: 100_u32.into(),
    };
    let after = before.after_payment(7)?;
    ensure!(after.balances == [13_u32.into(), 47_u32.into()] && after.supply == 99_u32.into());
    let extended = after.after_payment(11)?;
    ensure!(extended.balances == [1_u32.into(), 58_u32.into()] && extended.supply == 98_u32.into());
    assert!(before.after_payment(21).is_err(), "principal leaves no fee");
    Ok(())
}

#[test]
fn pinned_quorum_requires_the_named_returning_voter_and_original_execution() -> Result<()> {
    use iroha_core::sumeragi::certified_chain::CertifiedPrefix;
    use iroha_data_model::block::{SharedSignedBlock, decode_framed_signed_block};
    use iroha_model_base::chain::ChainId;
    use std::path::Path;

    iroha_genesis::init_instruction_registry();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/core/first_release_history");
    let budget = iroha_core::state::AllocationBudget::new(32 * 1024 * 1024);
    let load = |height| -> Result<SharedSignedBlock> {
        let wire = std::fs::read(root.join(format!("block-{height}.wire")))?;
        SharedSignedBlock::try_new(decode_framed_signed_block(&wire)?, &budget)
            .map_err(|(_, error)| eyre!(error))
    };
    let genesis = load(1)?;
    let mut prefix = CertifiedPrefix::new(
        &ChainId::from("sumeragi-node-test"),
        NetworkId::from_genesis_hash(genesis.hash()),
        genesis,
    )?;
    let first = prefix.push(load(2)?)?.into_parts().0;
    let next = prefix.push(load(3)?)?.into_parts().0;
    let seats = &first.commitment().schedule.current.committee;
    let signals = &first.commit_qc().unwrap().signers;
    let seat = |voted: bool| {
        let index = (0..4).find(|&index| signals.get(index) == voted).unwrap();
        &seats[index as usize].validator
    };
    check_returned_vote(&first, seat(true), seat(false))?;
    assert!(check_returned_vote(&first, seat(false), seat(true)).is_err());
    assert!(check_returned_vote(&first, seat(true), seat(true)).is_err());
    let other = PeerId::new(iroha_test_samples::ALICE_KEYPAIR.public_key().clone());
    assert!(check_returned_vote(&first, &other, seat(false)).is_err());
    same_execution(&first, &first)?;
    assert!(same_execution(&first, &next).is_err());
    let input = first.block().external_transactions().next().unwrap();
    let fee_asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    assert!(
        check_payment(&first, input.hash(), &fee_asset, 7).is_err(),
        "a certified log is not a payment"
    );
    Ok(())
}
