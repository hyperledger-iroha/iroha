//! Solana light client against blocks and validator sets recorded from public Solana testnet.
//!
//! Slot 482636255 ended epoch 1129. Slot 482636256 began epoch 1130. In slot 482761977 somebody
//! spent a durable nonce.

use super::*;
use crate::{
    light_client::{SccpLcBootstrapDataV1, profile::SOLANA_TESTNET, state::SccpLcMemoryStateV1},
    solana_native::{Positioned, transactions},
    solana_source::{SolanaShredBlockV1, SolanaWitnessV1, rank_voters, recorded_set, voters_of},
    test_support::ethereum::plain_hex,
};

const ROUTE: SccpNetworkV1 = SccpNetworkV1::SolanaTestnet;
const PROGRAM: [u8; 32] = [0x5c; 32];
const FIRST_OF_1130: u64 = 482_636_256;

macro_rules! recorded {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../../../fixtures/sccp/solana_testnet/",
            $file
        ))
        .as_slice()
    };
}

fn block(shreds: &[u8]) -> SolanaShredBlockV1 {
    SolanaShredBlockV1::new(shreds.chunks_exact(1_203).map(<[u8]>::to_vec).collect())
        .expect("complete block")
}

fn last_of_1129() -> SolanaShredBlockV1 {
    block(recorded!("482636255.shreds"))
}

fn first_of_1130() -> SolanaShredBlockV1 {
    block(recorded!("482636256.shreds"))
}

fn accounts(epoch: u64) -> &'static [u8] {
    match epoch {
        1129 => recorded!("validators-1129.bin"),
        1130 => recorded!("validators-1130.bin"),
        _ => panic!("epoch {epoch} is not recorded"),
    }
}

fn set(epoch: u64) -> SolanaEpochV1 {
    recorded_set(epoch, PROGRAM, 35_908, accounts(epoch))
}

/// The certificate that the footer of `carrier` holds for an earlier block.
fn carried(carrier: &SolanaShredBlockV1, epoch: u64) -> SolanaCertificateV1 {
    carrier
        .carried_certificate()
        .expect("footer")
        .expect("certificate")
        .resolve(&rank_voters(&voters_of(accounts(epoch))), &set(epoch))
        .expect("known signers")
}

/// `last_of_1129` was finalized by one round of votes, `first_of_1130` by two.
fn certificates() -> [SolanaCertificateV1; 2] {
    [
        carried(&first_of_1130(), 1129),
        carried(&block(recorded!("482636259.shreds")), 1130),
    ]
}

fn solana(error: SolanaLcError) -> SccpLcError {
    error.into()
}

#[test]
fn testnet_validators_finalized_the_blocks_that_were_read() {
    let [fast, slow] = certificates();
    assert!(matches!(fast.votes, SolanaVotesV1::Fast(_)));
    assert!(matches!(slow.votes, SolanaVotesV1::Slow(_)));
    for (block, certificate, epoch) in [(last_of_1129(), fast, 1129), (first_of_1130(), slow, 1130)]
    {
        assert_eq!(SOLANA_TESTNET.epoch_of(block.slot()), Some(epoch));
        assert_eq!(block.shred_version(), 35_908);
        assert_eq!(certificate.slot, block.slot());
        assert_eq!(certificate.block_id, block.block_id());
        check_certificate(&set(epoch), None, &certificate).expect("finalized");
        // The other epoch, another cluster and another block.
        assert!(check_certificate(&set(2_259 - epoch), None, &certificate).is_err());
        let mut other = set(epoch);
        other.shred_version += 1;
        assert_eq!(
            check_certificate(&other, None, &certificate),
            Err(solana(SolanaLcError::InvalidAggregateSignature))
        );
        let mut other = certificate;
        other.block_id[0] ^= 1;
        assert_eq!(
            check_certificate(&set(epoch), None, &other),
            Err(solana(SolanaLcError::InvalidAggregateSignature))
        );
    }
    assert_eq!(
        first_of_1130().parent(),
        (FIRST_OF_1130 - 1, last_of_1129().block_id())
    );
}

#[test]
fn a_light_client_starts_from_a_testnet_block() {
    let params = SccpLightClientParamsV1::defaults_for(ROUTE).expect("parameters");
    let [fast, slow] = certificates();
    let now = 1_798_728_600_000; // 2026-12-31 14:50 UTC
    let install = |set: SolanaEpochV1, block: SolanaBlockProofV1| {
        let bootstrap = SolanaLcBootstrapV1 { set, block };
        let state = verify_bootstrap(&SOLANA_TESTNET, &params, &bootstrap, now)?;
        Ok::<_, SccpLcError>((bootstrap, state))
    };
    let old = last_of_1129()
        .block_proof(fast, Vec::new())
        .expect("block proof");
    let first = first_of_1130()
        .block_proof(slow.clone(), Vec::new())
        .expect("block proof");

    let (bootstrap, initial) = install(set(1129), old).expect("the last block of epoch 1129");
    let head = initial.light_client.head.latest_finalized;
    assert_eq!(head.source_height, FIRST_OF_1130 - 1);
    assert_eq!(head.block_hash, last_of_1129().block_id());
    let frame = SccpLcBootstrapDataV1::SolanaTestnet(bootstrap)
        .to_frame()
        .expect("frame");
    assert!(frame.len() < 65_536, "{} bytes", frame.len());

    // The set of epoch 1129 cannot vouch for a block of epoch 1130.
    let mut state = SccpLcMemoryStateV1::new();
    state.install(ROUTE, &initial);
    let client = state.light_client(ROUTE).expect("installed");
    assert!(
        apply_advance(
            &SOLANA_TESTNET,
            &state,
            &client,
            &SolanaLcAdvanceV1::Finalized(first.clone()),
            now,
        )
        .is_err()
    );

    // The first block of epoch 1130 also proves its parent.
    let ancestor = last_of_1129()
        .block_proof(slow, vec![first_of_1130().link()])
        .expect("block proof");
    let (_, initial) = install(set(1130), ancestor).expect("the parent of a certified block");
    let head = initial.light_client.head.latest_finalized;
    assert_eq!(head.source_height, FIRST_OF_1130 - 1);
    let (_, initial) = install(set(1130), first).expect("the first block of epoch 1130");
    let head = initial.light_client.head.latest_finalized;
    assert_eq!(head.source_height, FIRST_OF_1130);
    assert_eq!(initial.light_client.head.latest_set_id, 1130);
}

#[test]
fn testnet_transactions_are_read() {
    let read = |block: &SolanaShredBlockV1| {
        block
            .batches()
            .map(|batch| transactions(&batch).count())
            .sum::<usize>()
    };
    assert_eq!(read(&last_of_1129()), 7);
    assert_eq!(read(&first_of_1130()), 0);
}

/// Four old transactions and `53hgcxUibcCv875TgtemfoHRLm6P69UB9ttz1WnS5TDfDC8jy9zouASsHbPExgY2qoMhihWgm6wxunDhRTbSpm6E`,
/// the fourth of the block, in version 1. The validators signed the id of the block in slot
/// 482816761.
#[test]
fn a_testnet_block_with_a_transaction_of_version_1_is_read_to_its_end() {
    let block = block(recorded!("482816760.shreds"));
    let id = plain_hex("4cfcc65e3092f0a2ae330f5f590a63b15dcce6af311857f1cc95a6e1fbcbbca5");
    assert_eq!(block.block_id().as_slice(), id);
    let known: Vec<_> = block
        .batches()
        .flat_map(|batch| {
            transactions(&batch)
                .map(|found| found.transaction.is_some())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(known, [true, true, true, false, true]);
}

#[test]
fn a_testnet_set_holds_every_admitted_validator() {
    for (epoch, count) in [(1129, 485), (1130, 484)] {
        let set = set(epoch);
        assert_eq!(accounts(epoch).len(), 120 * count);
        assert_eq!(set.validators.len(), 56 * count);
        assert!(total_stake(&set.validators).is_some());
        let event = crate::solana_source::set_event(epoch, accounts(epoch)).expect("event");
        assert_eq!(read_set_event(&event, accounts(epoch)), Ok(epoch));
    }
}

/// The account `FMRTYo92NijMAW4PAmUStvhP4kSCmLmMpkfgbkEmATe1` was advanced in slot 482346004, after
/// the blockhash `7Pq2wdo8Xwy2nCm5UuyFAb31g4fS4WVA2NMRhdsDr5tw`, and next in slot 482761977.
#[test]
fn a_nonce_that_was_spent_on_testnet_is_found_in_its_block() {
    let account = plain_hex("d53ee3392c4fd43e73cf1ed216a28e045623cc5face160f4e21ff47855faba12");
    let blockhash = plain_hex("5eff360365976383916bc608d54c55b633e870a879b4c3f83ac0b997c55dc8fc");
    let witness = SolanaWitnessV1 {
        program: PROGRAM,
        bridge: [1; 32],
        event: vec![1],
        authority: [2; 32],
        nonce_preimage: blockhash.try_into().expect("32 bytes"),
    };
    let block = block(recorded!("482761977.shreds"));
    let certificate = carried(&self::block(recorded!("482761978.shreds")), 1130);
    let finalized = block
        .block_proof(certificate, Vec::new())
        .expect("block proof");
    let proof = block
        .spend_proof(finalized.clone(), &witness, |found| {
            (found == account).then_some(255)
        })
        .expect("spend");

    // The light client reaches the transaction and finds the account of somebody else.
    let params = SccpLightClientParamsV1::defaults_for(ROUTE).expect("parameters");
    let now = 1_798_728_600_000;
    let bootstrap = SolanaLcBootstrapV1 {
        set: set(1130),
        block: finalized,
    };
    let initial = verify_bootstrap(&SOLANA_TESTNET, &params, &bootstrap, now).expect("bootstrap");
    let mut state = SccpLcMemoryStateV1::new();
    state.install(ROUTE, &initial);
    let client = state.light_client(ROUTE).expect("installed");
    let verify = |proof: &SolanaSourceProofV1| {
        verify_proof(&SOLANA_TESTNET, &state, &client, ROUTE, proof, now).map(|_| ())
    };
    assert_eq!(verify(&proof), Err(solana(SolanaLcError::WitnessMismatch)));

    fn nonce(found: Positioned<'_>) -> Option<(&[u8], [u8; 32])> {
        found.transaction?.spent_nonce()
    }
    let batch = block
        .batches()
        .find(|batch| transactions(batch).any(|found| nonce(found).is_some()))
        .expect("batch");
    let found: Vec<_> = transactions(&batch).filter_map(nonce).collect();
    assert_eq!(found, [(account.as_slice(), witness.nonce())]);
}
