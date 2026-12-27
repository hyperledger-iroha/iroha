//! ML-DSA history across the signed genesis boundary and a restarted phase clock.

use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    isi::Log,
    transaction::TransactionEntrypoint,
};

fn pq_chain(world: World) -> CertifiedTestChain {
    let mut config = TestChainConfig::new(world, 1_000);
    config.genesis_key = KeyPair::from_seed(vec![0x55; 32], Algorithm::MlDsa);
    config.validator_keys = Some(
        (0x56u8..=0x59)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
            .collect(),
    );
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, policy).unwrap();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    assert_eq!(
        chain
            .validated_genesis()
            .public_key()
            .try_algorithm()
            .unwrap(),
        Algorithm::MlDsa
    );
    assert_eq!(chain.validators().len(), 4);
    assert!(
        chain
            .validators()
            .iter()
            .all(|(peer, _)| peer.public_key().try_algorithm().unwrap() == Algorithm::MlDsa)
    );
    chain
}

fn journal(
    chain: &CertifiedTestChain,
    heights: impl Iterator<Item = u64>,
) -> NativeFinalityJournal {
    NativeFinalityJournal {
        blocks: heights
            .map(|height| {
                NativeFinalityArtifact::from_block(chain.committed(height).block(), limits())
                    .unwrap()
            })
            .collect(),
    }
}

fn funded_pq_chain() -> (CertifiedTestChain, KeyPair) {
    // The fixture's built-in clock uses Ed25519. Sign real work under the
    // ML-DSA-only admission policy for every successor instead.
    let signer = KeyPair::from_seed(vec![0x54; 32], Algorithm::MlDsa);
    let account = AccountId::new(signer.public_key().clone());
    let world = World::with([], [Account::new(account.clone()).build(&account)], []);
    (pq_chain(world), signer)
}

fn commit_log(chain: &mut CertifiedTestChain, signer: &KeyPair, at: u64, message: String) {
    let work = chain.sign(
        signer,
        [Log::new(iroha_logger::Level::DEBUG, message).into()],
        at - 1,
    );
    let committed = chain.commit_entrypoints(vec![TransactionEntrypoint::External(work)]);
    assert!(
        committed
            .block()
            .network_execution_output_at(0)
            .unwrap()
            .1
            .result()
            .is_ok()
    );
}

#[test]
fn ml_dsa_paged_history_restores_the_complete_phase_suffix_and_preserves_refusals() {
    let (mut chain, signer) = funded_pq_chain();
    for at in [2_000, 3_000, 4_000, 5_000] {
        commit_log(&mut chain, &signer, at, "phase clock".to_owned());
    }
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let genesis = journal(&chain, 1..=1);
    let second = journal(&chain, 2..=2);
    let chain_id = chain.state().chain_id_ref();
    let read = |id: &ChainId, include_second: bool| {
        norito::core::with_decode_limits_scope(limits().decode_limits().unwrap(), || {
            let walk = CommitteeJournal::new(
                id,
                chain.network_id(),
                limits(),
                &pool,
                limits().block_count,
            )?;
            let no_receipt = |_: &crate::sumeragi::certified_chain::CertifiedBlock,
                              _: &[u8]|
             -> Result<(), NativeJournalError> {
                panic!("genesis has no ordinary receipt")
            };
            if !include_second {
                return walk.finish((&genesis).into(), no_receipt);
            }
            walk.append((&genesis).into(), no_receipt)?
                .finish((&second).into(), |receipt, wire| {
                    assert_eq!(receipt.height(), 2);
                    assert_eq!(wire, second.blocks[0].block_wire.as_slice());
                    Ok(())
                })
        })
    };
    assert!(read(chain_id, false).is_err());
    assert_eq!(pool.reserved_bytes(), 0);
    assert!(read(&ChainId::from("foreign-committee-history"), true).is_err());
    assert_eq!(pool.reserved_bytes(), 0);

    let (receipt, mut clock) = read(chain_id, true).unwrap();
    assert_eq!(receipt.verification(), QcVerification::Verified);
    assert_eq!(receipt.result(), chain.committed(2).result());
    drop(receipt);
    assert!(clock.allocation_budget().same_pool(&pool));
    assert!(clock.journal_height(0).is_err());
    assert!(clock.journal_height(usize::MAX).is_err());
    assert!(clock.journal_height(limits().block_count - 1).is_err());
    assert_eq!(clock.journal_height(2).unwrap(), 4);
    let h2 = chain.committed(2).block_hash();
    let retained = pool.reserved_bytes();
    assert!(retained > 0);
    for invalid in [
        journal(&chain, 4..=4),
        journal(&chain, [3, 3].into_iter()),
        journal(&chain, [3, 5].into_iter()),
        journal(&chain, 1..=3),
    ] {
        assert!(clock.advance((&invalid).into()).is_err());
        assert_eq!(clock.tip().unwrap().block_hash(), h2);
        assert_eq!(pool.reserved_bytes(), retained);
    }

    let restart = journal(&chain, 3..=4);
    let blocker = pool
        .try_reserve_bytes(pool.limit_bytes() - retained)
        .unwrap();
    assert!(matches!(
        clock.advance((&restart).into()),
        Err(NativeJournalError::History(
            ExecutionAttemptError::Deferred(_)
        ))
    ));
    assert_eq!(clock.tip().unwrap().block_hash(), h2);
    drop(blocker);
    assert_eq!(pool.reserved_bytes(), retained);

    // An accepted second phase can be the first checkpoint restored after H2.
    let h4 = chain.committed(4).block_hash();
    assert_eq!(clock.advance((&restart).into()).unwrap().block_hash(), h4);
    let retained = pool.reserved_bytes();
    assert!(clock.advance((&restart).into()).is_err());
    assert_eq!(clock.tip().unwrap().block_hash(), h4);
    assert_eq!(pool.reserved_bytes(), retained);

    let complete = journal(&chain, 3..=5);
    // Every frame matters, including those preceding the retained H4 receipt.
    for index in 0..complete.blocks.len() {
        let mut changed = complete.clone();
        changed.blocks[index].block_wire[0] ^= 1;
        assert!(clock.advance((&changed).into()).is_err());
        assert_eq!(clock.tip().unwrap().block_hash(), h4);
        assert_eq!(pool.reserved_bytes(), retained);
    }
    assert_eq!(clock.journal_height(complete.blocks.len()).unwrap(), 5);
    let tip = clock.advance((&complete).into()).unwrap();
    assert_eq!(tip.block_hash(), chain.committed(5).block_hash());
    assert_eq!(tip.result(), chain.committed(5).result());
    drop(clock);
    assert_eq!(pool.reserved_bytes(), 0);
}

/// Qualify the same authenticated walk used by selection and custody with
/// executed, signed work. Fixed validators isolate transport from the beacon.
#[test]
#[ignore = "executes and authenticates over 64 MiB of original ML-DSA history"]
fn ml_dsa_committee_walk_exceeds_a_single_journal() {
    use iroha_data_model::sumeragi::finality::NATIVE_FINALITY_MAX_JOURNAL_BYTES;
    let (mut chain, signer) = funded_pq_chain();
    let bounds = NativeFinalityLimits {
        block_count: 4,
        allocated_bytes: 2 * 1024 * 1024 * 1024,
        ..limits()
    };
    let mut pages = Vec::new();
    let mut total = 0usize;
    for first in (1..=87u64).step_by(4) {
        let last = (first + 3).min(87);
        for height in first.max(2)..=last {
            commit_log(&mut chain, &signer, height * 1000, "x".repeat(768 * 1024));
        }
        let wire = norito::encode_canonical(&journal(&chain, first..=last)).unwrap();
        assert!(wire.len() <= bounds.journal_bytes);
        total += wire.len();
        pages.push(wire);
    }
    assert!(total > NATIVE_FINALITY_MAX_JOURNAL_BYTES);
    let pool = AllocationBudget::new(bounds.allocated_bytes);
    let count = pages.len();
    let ((tip, clock), usage) = norito::core::with_decode_limits_measured(
        CommitteeJournal::history_limits(bounds, total).unwrap(),
        || {
            let mut walk = CommitteeJournal::new(
                chain.state().chain_id_ref(),
                chain.network_id(),
                bounds,
                &pool,
                87,
            )
            .unwrap();
            let terminal = pages.pop().unwrap();
            for bytes in pages {
                let page = NativeFinalityJournal::decode(&bytes, bounds).unwrap();
                drop(bytes);
                walk = walk.append((&page).into(), |_, _| Ok(())).unwrap();
            }
            let tail = NativeFinalityJournal::decode(&terminal, bounds).unwrap();
            walk.finish((&tail).into(), |_, _| Ok(())).unwrap()
        },
    );
    eprintln!(
        "ML-DSA history pages={count} bytes={total} cumulative_decode_bytes={}",
        usage.total_allocated_bytes()
    );
    assert_eq!(tip.height(), 87);
    assert_eq!(
        clock.tip().unwrap().block_hash(),
        chain.committed(87).block_hash()
    );
    drop((tip, clock));
    assert_eq!(pool.reserved_bytes(), 0);
}
