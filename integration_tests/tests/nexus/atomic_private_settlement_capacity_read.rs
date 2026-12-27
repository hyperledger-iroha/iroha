//! Independent Core reader over the recovered owner's canonical journal.
//! This test never publishes State or changes a running validator's budget.
use eyre::{Result, ensure, eyre};
use iroha_allocation::{
    AllocationBudget, AllocationRefusal, AllocationReservation, release::ReleaseRegistration,
};
use std::task::{Context, Waker};

/// Poll the actual refusal twice, then release its owner and require the exact
/// retained wire debit. Neither waiting nor an unrelated refund funds a retry.
fn release_original(
    pool: &AllocationBudget,
    held: AllocationReservation,
    waiter: &mut ReleaseRegistration,
    cause: &AllocationRefusal,
    requested: usize,
    retained: usize,
) -> Result<()> {
    let AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        release,
    } = cause
    else {
        return Err(eyre!("expected reversible original-pool capacity refusal"));
    };
    ensure!(
        *requested_bytes == requested
            && requested > 0
            && *reserved_bytes == *limit_bytes
            && *limit_bytes == pool.limit_bytes()
            && pool.reserved_bytes() == *limit_bytes
            && pool.peak_reserved_bytes() == *limit_bytes
            && held.remaining_bytes() > 0
            && held.belongs_to(pool)
            && waiter.belongs_to(pool)
            && pool.is_source_of(release),
        "unexpected demand, debit or release owner"
    );
    let mut cx = Context::from_waker(Waker::noop());
    ensure!(
        waiter.poll_wait(release, &mut cx).is_pending(),
        "early release"
    );
    let foreign = AllocationBudget::new(1);
    ensure!(
        !foreign.is_source_of(release),
        "foreign release aliases State"
    );
    drop(foreign.try_reserve_bytes(1)?);
    ensure!(
        waiter.poll_wait(release, &mut cx).is_pending() && pool.reserved_bytes() == *limit_bytes,
        "foreign refund woke or funded the reader"
    );
    drop(held);
    ensure!(
        waiter.poll_wait(release, &mut cx).is_ready() && pool.reserved_bytes() == retained,
        "original release did not preserve the admitted frame"
    );
    Ok(())
}

#[test]
fn original_release_rejects_foreign_owner_and_permanent_demand() -> Result<()> {
    let layout = ReleaseRegistration::allocation_layout();
    let pool = AllocationBudget::new(layout.size() + 12);
    let mut prepaid = pool.try_reserve(layout)?;
    let mut waiter = ReleaseRegistration::from_reservation(&mut prepaid)?;
    drop(prepaid);
    let frame = pool.try_reserve_bytes(4)?;
    let retained = pool.reserved_bytes();
    let foreign = AllocationBudget::new(pool.limit_bytes());
    let foreign_hold = foreign.try_reserve_bytes(foreign.limit_bytes())?;
    let foreign_err = foreign.try_reserve_bytes(1).err().unwrap();
    let permanent = pool
        .try_reserve_bytes(pool.limit_bytes() + 1)
        .err()
        .unwrap();
    for wrong in [&foreign_err, &permanent] {
        let held = pool.try_reserve_bytes(8)?;
        assert!(release_original(&pool, held, &mut waiter, wrong, 1, retained).is_err());
    }
    let held = pool.try_reserve_bytes(8)?;
    let actual = pool.try_reserve_bytes(1).err().unwrap();
    release_original(&pool, held, &mut waiter, &actual, 1, retained)?;
    drop(foreign_hold);
    drop(frame);
    drop(waiter);
    ensure!(pool.reserved_bytes() == 0 && foreign.reserved_bytes() == 0);
    Ok(())
}

use iroha_core::{
    execution_attempt::ExecutionAttemptError,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{BlockHashes, FinalizedEventReadError, State, World},
};
use iroha_data_model::{
    NetworkId,
    block::{SharedSignedBlock, SignedBlock, decode_framed_signed_block},
};
use iroha_model_base::chain::ChainId;
use std::num::NonZeroUsize;

/// Read-only history fixture. The copied hash generation selects candidate
/// frames only. Core authenticates every certificate and result from the pinned
/// genesis before returning a carrier. This empty World supplies no authority.
pub(super) fn recovered_state(
    chain_id: &ChainId,
    network_id: NetworkId,
    trusted: &SignedBlock,
    genesis: &[u8],
    prefix: &[Vec<u8>],
    payment: &[u8],
) -> Result<State> {
    ensure!(
        (1..4095).contains(&prefix.len()),
        "expected a bounded prefix through the payment predecessor"
    );
    let height = prefix.len() + 2;
    let budget = AllocationBudget::new(
        iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
    );
    let world = World::try_with_execution_budget([], [], [], &budget)?;
    let mut state = State::try_new_with_chain_and_network_id_with_default_telemetry(
        budget.clone(),
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.clone(),
        network_id,
    )?;
    ensure!(
        state.ivm_execution_budget().same_pool(&budget),
        "reader pool replaced"
    );
    let mut hashes = Vec::with_capacity(height);
    for (index, wire) in std::iter::once(genesis)
        .chain(prefix.iter().map(Vec::as_slice))
        .chain(std::iter::once(payment))
        .enumerate()
    {
        let block = decode_framed_signed_block(wire)?;
        ensure!(
            block.header().height().get() == u64::try_from(index + 1)?
                && block.encode_wire()? == wire,
            "wrong canonical recovery frame"
        );
        if index == 0 {
            ensure!(
                block.canonical_resultless_proposal()?.encode_wire()?
                    == trusted.canonical_resultless_proposal()?.encode_wire()?,
                "owner substituted the independently signed genesis"
            );
        }
        let expected = block.hash();
        let block = SharedSignedBlock::try_new(block, &budget).map_err(|(_, e)| e)?;
        state.kura().store_block(block)?;
        let index = NonZeroUsize::new(index + 1).ok_or_else(|| eyre!("height overflow"))?;
        let durable = state
            .kura()
            .get_durable_block_hash(index)
            .ok_or_else(|| eyre!("missing durable reader hash"))?;
        ensure!(durable == expected, "reader journal hash changed");
        hashes.push(durable);
    }
    ensure!(state.kura().exact_durable_blocks_count()? == height);
    state.block_hashes = BlockHashes::new(hashes);
    Ok(state)
}

pub(super) fn verify_recovered_history(
    chain_id: &ChainId,
    network_id: NetworkId,
    trusted: &SignedBlock,
    genesis: &[u8],
    successors: &[Vec<u8>],
) -> Result<()> {
    let [prefix @ .., payment] = successors else {
        return Err(eyre!("missing payment frame"));
    };
    let deadline = prefix
        .last()
        .ok_or_else(|| eyre!("missing payment predecessor"))?;
    let state = recovered_state(chain_id, network_id, trusted, genesis, prefix, payment)?;
    verify_read(&state, successors.len() + 1, deadline, payment)
}

/// Exercise the durable carrier operation used by push replay. Retain the
/// authenticated deadline prefix and refuse the successor after its body I/O.
fn verify_read(state: &State, height: usize, deadline: &[u8], payment: &[u8]) -> Result<()> {
    let pool = state.ivm_execution_budget();
    let baseline = pool.reserved_bytes();
    let mut prepaid = pool.try_reserve(ReleaseRegistration::allocation_layout())?;
    let mut waiter = ReleaseRegistration::from_reservation(&mut prepaid)?;
    drop(prepaid);
    let mut prior = state.begin_finalized_execution_carrier_read(
        NonZeroUsize::new(height - 1).ok_or_else(|| eyre!("missing deadline"))?,
    )?;
    for _ in 0..(height - 2) / 2 {
        ensure!(prior.advance()?.is_none(), "deadline authenticated early");
    }
    let confirmed = prior
        .advance()?
        .ok_or_else(|| eyre!("missing deadline carrier"))?;
    ensure!(
        confirmed.block().encode_wire()? == deadline,
        "different deadline wire"
    );
    drop(confirmed);
    let target = NonZeroUsize::new(height).ok_or_else(|| eyre!("missing payment"))?;
    let mut read = state.begin_finalized_execution_carrier_read(target)?;
    read.inherit_prefix(prior);
    let retained = pool
        .reserved_bytes()
        .checked_add(payment.len())
        .ok_or_else(|| eyre!("frame accounting overflow"))?;
    let held = pool.try_reserve_bytes(
        pool.limit_bytes()
            .checked_sub(retained)
            .ok_or_else(|| eyre!("insufficient capacity for one payment wire"))?,
    )?;
    let kura = state.kura();
    kura.reset_canonical_query_reads_for_test();
    let Err(FinalizedEventReadError::Execution(ExecutionAttemptError::Deferred(reason))) =
        read.advance()
    else {
        return Err(eyre!("expected a deferred State carrier read"));
    };
    let counts = (1, u64::try_from(payment.len())?);
    ensure!(
        kura.canonical_query_reads_for_test() == counts && read.height() == target,
        "refusal did not retain just the payment body"
    );
    let cause = reason
        .allocation_refusal()
        .ok_or_else(|| eyre!("missing typed allocation refusal"))?;
    let requested = SharedSignedBlock::allocation_layout().size();
    release_original(&pool, held, &mut waiter, cause, requested, retained)?;
    let recovered = read
        .advance()?
        .ok_or_else(|| eyre!("lost the verified deadline prefix"))?;
    ensure!(
        recovered.block().belongs_to(&pool)
            && recovered.block().encode_wire()? == payment
            && kura.canonical_query_reads_for_test() == counts,
        "changed pool, changed wire or repeated body I/O"
    );
    ensure!(
        matches!(
            read.advance(),
            Err(FinalizedEventReadError::Execution(
                ExecutionAttemptError::Rejected(_)
            ))
        ),
        "completed read was not single-use"
    );
    drop(read);
    drop(waiter);
    drop(recovered);
    ensure!(
        pool.reserved_bytes() == baseline && kura.canonical_query_reads_for_test() == counts,
        "leaked original capacity or read a second body"
    );
    eprintln!(
        "APS_ISOLATED_CORE_READ height={height} wire_bytes={} body_reads=1 refused_bytes={requested} limit={} peak={} baseline={baseline} restored={} foreign_pending=1 original_ready=1",
        counts.1,
        pool.limit_bytes(),
        pool.peak_reserved_bytes(),
        pool.reserved_bytes()
    );
    Ok(())
}

#[test]
fn native_carrier_retains_the_successor_across_pool_exhaustion() {
    std::thread::Builder::new()
        .name("isolated-finalized-carrier".to_owned())
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            use iroha_core::{
                state::StateReadOnly as _,
                sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
            };
            use iroha_data_model::{
                Level, Registrable as _,
                account::Account,
                isi::{InstructionBox, Log},
            };
            use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
            let world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
            let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 10_000)).unwrap();
            for ordinal in 0..3 {
                let tx = chain.sign(
                    &ALICE_KEYPAIR,
                    [InstructionBox::from(Log::new(
                        Level::INFO,
                        format!("carrier {ordinal}"),
                    ))],
                    10_001 + ordinal,
                );
                assert_eq!(chain.commit(vec![tx]), vec![true]);
            }
            let chain_id = chain.state().view().chain_id().clone();
            let frames = (1..=4)
                .map(|height| chain.committed(height).block().encode_wire().unwrap())
                .collect::<Vec<_>>();
            let verify = |tail: &[Vec<u8>]| {
                verify_recovered_history(
                    &chain_id,
                    chain.network_id(),
                    chain.genesis(),
                    &frames[0],
                    tail,
                )
            };
            verify(&frames[1..]).unwrap();
            verify(&frames[1..3]).unwrap();
            assert!(verify(&frames[2..]).is_err());
            assert!(verify(&frames[1..2]).is_err());
        })
        .unwrap()
        .join()
        .unwrap();
}
