//! A real observer daemon crosses its per-stripe RS16 threshold on one original row.

use super::*;
use iroha_core::sumeragi::certified_chain::CertifiedBlock;
use iroha_data_model::transaction::FeePaymentIntent;
use iroha_model_base::metadata::Metadata;
use iroha_test_network::ObserverP2pBootstrap;
use iroha_test_samples::BOB_ID;

const CASE: &str = "observer_recovers_on_the_last_required_signed_row";
pub(super) const PHASE: Duration = Duration::from_secs(120);

#[test]
fn observer_recovers_on_the_last_required_signed_row() -> Result<()> {
    run_with_last_row(4)
}

#[test]
#[ignore = "one larger committee per process on the signed-row qualification runner"]
fn production_committee_recovers_on_the_last_required_signed_row() -> Result<()> {
    run_with_last_row(rs16_validator_loss::qualification_committee()?)
}

fn run_with_last_row(n: usize) -> Result<()> {
    with_network(CASE, n, |network, rt, runs| {
        let observer = &network.observers()[0];
        let signer = &network.validators()[0];
        let initial = rs16_threshold_evidence::process_run(network, observer, rt)?;
        let baseline = warm(network, rt)?;
        rt.block_on(observer.shutdown());
        ensure!(!observer.is_running());
        let (account, target) = certify_registration(network, 3, Metadata::default())?;
        let committee = &target.committed().commitment().schedule.current.committee;
        let qc = target
            .commit_qc()
            .ok_or_else(|| eyre!("missing CommitQC"))?;
        ensure!(committee.len() == n && qc.signers.count_ones() == n - (n - 1) / 3);
        let rows = rs16_row_source::Rows::from_certified(&baseline, &target)?;
        eprintln!(
            "RS16_LAST_ROW certified committee={n} height={} block={} k={} width={} stripes={}",
            target.committed().height(),
            target.committed().core_hash(),
            rows.k,
            rows.width,
            rows.stripes
        );
        let original = restart_observer(network, rt, initial, runs)?;
        let receiver = rs16_threshold_evidence::Receiver::new(
            network,
            observer,
            original,
            &target,
            &rows,
            &signer.id(),
        )?;
        let mut source = rt.block_on(rs16_row_source::Source::connect(
            network,
            signer,
            observer,
            Instant::now() + PHASE,
        ))?;
        let scenario = drive(
            network,
            rt,
            &mut source,
            &rows,
            &receiver,
            &target,
            &account,
        );
        let stopped = rt.block_on(source.shutdown());
        scenario.and(stopped)
    })
}

pub(super) fn with_network(
    case: &str,
    n: usize,
    scenario: impl FnOnce(&Network, &Runtime, &mut [usize]) -> Result<()>,
) -> Result<()> {
    init_instruction_registry();
    let recipe = builder_with_fee(n, BOB_ID.clone(), "1")
        .with_base_seed(case)
        .with_observer_p2p_bootstrap(ObserverP2pBootstrap::new(1)?)?
        .with_config_layer(|layer| {
            layer.write(["logger", "format"], "json");
        });
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(recipe, case)? else {
        bail!("the final-row test requires real daemon processes");
    };
    let mut exits = network
        .all_peers()
        .map(NetworkPeer::events)
        .collect::<Vec<_>>();
    let mut runs = vec![1; n + 1];
    let result = if network.validators().len() == n && network.observers().len() == 1 {
        scenario(&network, &rt, &mut runs)
    } else {
        Err(eyre!("unexpected last-row validator or observer count"))
    };
    rt.block_on(network.shutdown());
    let closure = rs16_hold::clean_exits(&network, &rt, &mut exits, &runs);
    result.and(closure)
}

/// Reach an independently certified warm checkpoint on every original process.
pub(super) fn warm(network: &Network, rt: &Runtime) -> Result<CertifiedBlock> {
    let observer = &network.observers()[0];
    let deadline = Instant::now() + PHASE;
    rs16_hold::wait_applied(network, 1, deadline, true)?;
    let (warm, _) = gen_account_in("wonderland");
    network.validators()[0]
        .client()
        .with_request_deadline(deadline)?
        .submit(
            Register::account(Account::new(warm.clone())),
            FeePaymentIntent::authority(Vec::new(), None),
        )?;
    rs16_hold::wait_applied(network, 2, deadline, true)?;
    let baseline = rs16_hold::certified_at(network, observer, 2, deadline)?;
    ensure!(rs16_local_state::account_present(
        observer, rt, &warm, &baseline, deadline
    )?);
    Ok(baseline)
}

/// Certify one successful authority-paid registration on the original validators.
pub(super) fn certify_registration(
    network: &Network,
    height: u64,
    metadata: Metadata,
) -> Result<(AccountId, CertifiedBlock)> {
    let signer = &network.validators()[0];
    let (account, _) = gen_account_in("wonderland");
    let deadline = Instant::now() + PHASE;
    let registration: InstructionBox =
        Register::account(Account::new(account.clone()).with_metadata(metadata)).into();
    let submission = signer.client().with_request_deadline(deadline)?.submit(
        registration.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )?;
    rs16_hold::wait_applied(network, height, deadline, false)?;
    let target = rs16_hold::certified_at(network, signer, height, deadline)?;
    let block = target.committed().block();
    let mut paid = 0;
    for index in 0..block.network_entrypoint_count() {
        let Some(TransactionEntrypoint::External(input)) = block.network_entrypoint_at(index)
        else {
            continue;
        };
        if input.hash() != submission {
            continue;
        }
        ensure!(
            matches!(input.instructions(), Executable::Instructions(items)
            if items.iter().eq(std::iter::once(&registration))),
            "certified input omitted or changed the requested account or its metadata"
        );
        let (_, output) = block
            .network_output_at(u32::try_from(index)?)
            .ok_or_else(|| eyre!("missing certified registration output"))?;
        let receipt = output
            .result
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("missing certified fee receipt"))?;
        ensure!(
            output.result.0.is_ok()
                && receipt.block_height == height
                && receipt.source_id
                    == *iroha_crypto::Hash::from(input.hash_as_entrypoint()).as_ref()
                && receipt.debit_source
                    == iroha_data_model::nexus::FeeDebitSource::Account(
                        iroha_test_samples::ALICE_ID.clone()
                    )
                && receipt.fee_amount == iroha_primitives::numeric::Quantity::from(1_u32),
            "original certified registration lacks its successful authority-paid receipt"
        );
        paid += 1;
    }
    ensure!(
        paid == 1,
        "original block must contain one paid receipt for the submitted registration"
    );
    Ok((account, target))
}

/// Stop every alternate sender before restarting only the observer from its warm State.
pub(super) fn restart_observer(
    network: &Network,
    rt: &Runtime,
    initial: (u32, usize),
    runs: &mut [usize],
) -> Result<(u32, usize)> {
    let observer = &network.observers()[0];
    rt.block_on(network.shutdown());
    ensure!(network.all_peers().all(|peer| !peer.is_running()));
    let layers = network.config_layers_for_peer(observer).collect::<Vec<_>>();
    rt.block_on(async {
        tokio::time::timeout(
            network.peer_startup_timeout(),
            observer.start_checked(layers.iter(), None),
        )
        .await
    })??;
    runs[network.validators().len()] += 1;
    let original = rs16_threshold_evidence::process_run(network, observer, rt)?;
    ensure!(original.1 == initial.1 + 1);
    rs16_hold::wait_applied_on(network, &[observer], 2, Instant::now() + PHASE)?;
    Ok(original)
}

pub(super) struct Recovery {
    pub(super) acquisition: u64,
    pub(super) latency: Duration,
}

pub(super) fn drive(
    network: &Network,
    rt: &Runtime,
    source: &mut rs16_row_source::Source,
    rows: &rs16_row_source::Rows,
    receiver: &rs16_threshold_evidence::Receiver<'_>,
    target: &CertifiedBlock,
    account: &AccountId,
) -> Result<Recovery> {
    let observer = &network.observers()[0];
    ensure!(
        rows.k >= 2,
        "the hold needs an admitted row before the final release"
    );
    let deadline = Instant::now() + PHASE;
    let prefix = rows.prefix_indices();
    let last = rows.final_index();
    let (pid, _) = rs16_threshold_evidence::process_run(network, observer, rt)?;
    ensure!(!prefix.contains(&last));
    let held = loop {
        ensure!(
            Instant::now() < deadline,
            "observer never admitted the incomplete basis"
        );
        rt.block_on(source.send_metadata(rows, deadline))?;
        for &i in &prefix {
            rt.block_on(source.send_row(rows, i, deadline))?;
        }
        if let Some(held) = receiver.held_now(rt, deadline)? {
            break held;
        }
        std::thread::sleep(Duration::from_millis(150));
    };

    // Poll only after the daemon itself has admitted the incomplete basis.
    // A retransmission of the same indices must leave that acquisition pending.
    let hold_until = Instant::now() + Duration::from_secs(2);
    for &i in &prefix {
        rt.block_on(source.send_row(rows, i, deadline))?;
    }
    loop {
        receiver.still_held(rt, &held, deadline)?;
        rs16_hold::observer_held(observer, target.committed().height() - 1, deadline)?;
        if Instant::now() >= hold_until {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let base =
        rs16_hold::certified_at(network, observer, target.committed().height() - 1, deadline)?;
    ensure!(
        !rs16_local_state::account_present(observer, rt, account, &base, deadline)?,
        "observer exposed the target account before its final row arrived"
    );
    eprintln!(
        "RS16_LAST_ROW held height={} block={} pid={pid} acquisition={} k={} stripes={} admitted={} withheld_index={last}",
        target.committed().height(),
        target.committed().core_hash(),
        held.acquisition,
        rows.k,
        rows.stripes,
        prefix.len()
    );
    let released = Instant::now();
    rt.block_on(source.send_row(rows, last, deadline))?;
    rs16_hold::wait_applied_on(network, &[observer], target.committed().height(), deadline)?;
    let latency = released.elapsed();
    receiver.recovered(rt, &held, deadline)?;
    let recovered =
        rs16_hold::certified_at(network, observer, target.committed().height(), deadline)?;
    ensure!(
        recovered.committed().core_hash() == target.committed().core_hash()
            && recovered.committed().result() == target.committed().result()
            && recovered.committed().block_hash() == target.committed().block_hash(),
        "observer applied a different certified block"
    );
    ensure!(
        rs16_local_state::account_present(observer, rt, account, &recovered, deadline)?,
        "recovered paid transaction missing from observer-local State"
    );
    let recovery = Recovery {
        acquisition: held.acquisition,
        latency,
    };
    eprintln!(
        "RS16_LAST_ROW recovered height={} block={} pid={pid} acquisition={} prefix_rows={} released_index={last} release_to_applied_us={}",
        target.committed().height(),
        target.committed().core_hash(),
        recovery.acquisition,
        prefix.len(),
        recovery.latency.as_micros()
    );
    Ok(recovery)
}
