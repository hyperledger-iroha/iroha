//! Tests of the TON light client against the synthetic chain of `test_support::ton`.

use super::*;
use crate::{
    light_client::{
        SccpLcAdvanceV1, SccpLcEvidenceV1, SccpSourceProofV1, apply_advance_with_profiles,
        initialize_light_client_with_profiles, is_aged_with_profiles, prepared::PreparedLcFrameV1,
        profile::SccpChainProfilesV1, proof_work, state::SccpLcMemoryStateV1,
        verify_equivocation_with_profiles, verify_proof_with_profiles,
        weak_subjectivity_deadline_ms_admitted, weak_subjectivity_deadline_ms_with_profiles,
    },
    test_support::ton::{SYNTHETIC_STAKE_HELD_FOR, SyntheticTonChainV1, SyntheticTonEventV1},
};
use iroha_data_model::sccp::light_client::SccpLcInitExpectationV1;

use crate::v1::payload::SccpTransferPayloadV1;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonMainnet;
pub(super) const T0: u32 = 1_790_000_000;
const UNTIL0: u32 = T0 + 65_536;
const MINTER: [u8; 32] = [0x4d; 32];
const OWNER: [u8; 32] = [0x0a; 32];
/// A Taira time after every synthetic block of the tests.
const LATER_MS: u64 = (T0 as u64 + 2_000) * 1_000;

pub(super) fn profiles() -> SccpChainProfilesV1 {
    *SccpChainProfilesV1::genesis()
}

fn params() -> SccpLightClientParamsV1 {
    SccpLightClientParamsV1::defaults_for(NETWORK).expect("external")
}

pub(super) fn installed(chain: &SyntheticTonChainV1) -> (SccpLcMemoryStateV1, u64) {
    let now = u64::from(T0) * 1_000 + 60_000;
    let mut memory = SccpLcMemoryStateV1::new();
    let initial = initialize_light_client_with_profiles(
        &profiles(),
        &memory,
        NETWORK,
        SccpLcInitExpectationV1::Absent,
        &params(),
        &chain.bootstrap(100, 0, T0, UNTIL0),
        now,
    )
    .expect("bootstrap verifies");
    memory.install(NETWORK, &initial);
    (memory, now)
}

fn advance(
    memory: &mut SccpLcMemoryStateV1,
    hops: Vec<TonKeyBlockHopV1>,
    now: u64,
) -> Result<SccpLcDeltaV1, SccpLcError> {
    let input = TonLcAdvanceV1 { hops };
    let head = memory.light_client(NETWORK).expect("installed").head;
    let claimed = claims_progress(&input, &head);
    let bytes = SccpLcAdvanceV1::Ton(input).to_bytes().expect("bounded");
    let delta = apply_advance_with_profiles(&profiles(), memory, NETWORK, &bytes, now)?;
    assert_eq!(
        claimed,
        delta.head.is_some(),
        "a verified advance claims progress exactly when it moves the head"
    );
    memory.apply(NETWORK, &delta);
    Ok(delta)
}

#[test]
fn testnet_accepts_its_own_key_blocks_and_refuses_relabelled_mainnet_headers() {
    let testnet = SccpNetworkV1::TonTestnet;
    let chain = SyntheticTonChainV1::testnet([2; 32]);
    let params = SccpLightClientParamsV1::defaults_for(testnet).unwrap();
    let now = u64::from(T0 + 1_000) * 1_000;
    let mut memory = SccpLcMemoryStateV1::new();
    let bootstrap = chain.bootstrap(100, 0, T0, UNTIL0);
    let initial = initialize_light_client_with_profiles(
        &profiles(),
        &memory,
        testnet,
        SccpLcInitExpectationV1::Absent,
        &params,
        &bootstrap,
        now,
    )
    .unwrap();
    memory.install(testnet, &initial);
    assert!(memory.light_client(NETWORK).is_none());
    // A testnet minter burn can carry only the payload of the route it is proven for. Both
    // testnet routes read the one testnet light client.
    let kusd = SccpNetworkV1::TonTestnetKusd;
    assert!(memory.light_client(kusd).is_none());
    let pool = iroha_allocation::AllocationBudget::new(64 << 20);
    let verify_burn = |route, payload_network| {
        let event = SyntheticTonEventV1::Transfer {
            message_id: [7; 32],
            nonce: 3,
            sender: OWNER,
            amount: 5_000_000_000,
            payload: burn_payload(payload_network, 3, 5_000_000_000),
        };
        let proof = SccpSourceProofV1::TonTestnet(event_proof(&chain, event, true))
            .to_bytes()
            .unwrap();
        let detached = verify_proof_with_profiles(&profiles(), &memory, route, &proof, now);
        let admitted = PreparedLcFrameV1::proof(proof.as_bytes(), 4 << 20, &pool)
            .unwrap()
            .verify_proof(&profiles(), &memory, route, now)
            .map(|verified| verified.event.into_detached());
        match (&detached, &admitted) {
            (Ok(detached), Ok(admitted)) => assert_eq!(&detached.event, admitted),
            (Err(_), Err(_)) => {}
            pair => panic!("detached and admitted verification differ: {pair:?}"),
        }
        assert_eq!(proof_work(route, &proof), proof_work(testnet, &proof));
        detached
    };
    for route in [testnet, kusd] {
        assert!(matches!(
            verify_burn(route, route).unwrap().event,
            SccpNormalizedEventV1::TransferToTaira { nonce: 3, .. }
        ));
    }
    for (route, payload_network) in [
        (testnet, NETWORK),
        (testnet, kusd),
        (kusd, testnet),
        (kusd, NETWORK),
    ] {
        assert!(
            matches!(
                verify_burn(route, payload_network),
                Err(SccpLcError::Ton(TonLcError::MalformedEvent))
            ),
            "{payload_network:?} payload on the {route:?} route"
        );
    }
    // The KUSD route has no light client of its own to install, advance or report.
    assert_eq!(
        initialize_light_client_with_profiles(
            &profiles(),
            &memory,
            kusd,
            SccpLcInitExpectationV1::Absent,
            &params,
            &bootstrap,
            now,
        ),
        Err(SccpLcError::UnsupportedNetwork(kusd))
    );

    let hop = chain
        .key_block(200, 100, 0, 1, T0 + 100, T0 + 80_000, 4)
        .hop;
    let advance = |hop| {
        SccpLcAdvanceV1::TonTestnet(TonLcAdvanceV1 { hops: vec![hop] })
            .to_bytes()
            .unwrap()
    };
    assert_eq!(
        apply_advance_with_profiles(&profiles(), &memory, kusd, &advance(hop.clone()), now),
        Err(SccpLcError::UnsupportedNetwork(kusd))
    );
    let delta =
        apply_advance_with_profiles(&profiles(), &memory, testnet, &advance(hop), now).unwrap();
    assert_eq!(delta.head.unwrap().latest_set_id, 200);
    let foreign = SyntheticTonChainV1::new([2; 32])
        .key_block(200, 100, 0, 1, T0 + 100, T0 + 80_000, 4)
        .hop;
    assert!(matches!(
        apply_advance_with_profiles(&profiles(), &memory, testnet, &advance(foreign), now),
        Err(SccpLcError::Ton(TonLcError::Native(
            TonNativeSourceError::WrongNetwork
        )))
    ));
}

#[test]
fn freshness_requires_the_exact_current_epoch_in_the_original_pool() {
    use iroha_allocation::AllocationBudget;

    let chain = SyntheticTonChainV1::new([0x53; 32]);
    let (view, now) = installed(&chain);
    let client = view.light_client(NETWORK).unwrap();
    let maximum = 1024 * 1024;
    let pool = AllocationBudget::new(8 * maximum);
    let bootstrap = chain.bootstrap(100, 0, T0, UNTIL0);
    let frame = PreparedLcFrameV1::bootstrap(&bootstrap.bytes, maximum, &pool).unwrap();
    let retained = pool.reserved_bytes();
    let deadline = |view: &SccpLcMemoryStateV1| {
        weak_subjectivity_deadline_ms_admitted(&profiles(), view, NETWORK, &client, &pool, maximum)
    };
    let expected =
        weak_subjectivity_deadline_ms_with_profiles(&profiles(), &view, NETWORK).unwrap();
    assert_eq!(deadline(&view).unwrap(), expected);
    assert_eq!(
        frame
            .recovery_deadline_ms(&profiles(), &view, &client)
            .unwrap(),
        expected
    );
    let mut earlier = profiles();
    earlier.ton.freshness_margin_ms += 1;
    assert_eq!(
        weak_subjectivity_deadline_ms_admitted(&earlier, &view, NETWORK, &client, &pool, maximum)
            .unwrap(),
        expected - 1
    );
    assert!(matches!(
        weak_subjectivity_deadline_ms_admitted(
            &profiles(),
            &view,
            SccpNetworkV1::TonTestnet,
            &client,
            &pool,
            maximum
        ),
        Err(SccpLcAttemptErrorV1::Protocol(
            SccpLcError::NetworkMismatch { .. }
        ))
    ));
    let full = pool
        .try_reserve_bytes(pool.limit_bytes() - retained)
        .unwrap();
    assert!(matches!(
        deadline(&view),
        Err(SccpLcAttemptErrorV1::Admission(_))
    ));
    assert!(matches!(
        frame.recovery_deadline_ms(&profiles(), &view, &client),
        Err(SccpLcAttemptErrorV1::Admission(_))
    ));
    drop(full);
    assert_eq!(deadline(&view).unwrap(), expected);
    assert_eq!(pool.reserved_bytes(), retained);

    let mut missing = SccpLcMemoryStateV1::new();
    missing.set_light_client(NETWORK, client);
    let mut superseded = view.clone();
    superseded.apply(
        NETWORK,
        &SccpLcDeltaV1 {
            superseded_sets: vec![SccpLcSupersessionV1 {
                set_id: 100,
                superseded_at_source_ms: now,
            }],
            ..Default::default()
        },
    );
    let mut malformed = view.clone();
    malformed.apply(
        NETWORK,
        &SccpLcDeltaV1 {
            new_sets: vec![iroha_data_model::sccp::light_client::SccpLcConsensusSetV1 {
                set_id: 100,
                valid_from_source_height: 101,
                superseded_at_source_ms: None,
                set_bytes: vec![0x07],
            }],
            ..Default::default()
        },
    );
    for invalid in [missing, superseded, malformed] {
        assert!(is_aged_with_profiles(&profiles(), &invalid, NETWORK, now).is_err());
        assert!(
            weak_subjectivity_deadline_ms_with_profiles(&profiles(), &invalid, NETWORK).is_err()
        );
        assert!(matches!(
            deadline(&invalid),
            Err(SccpLcAttemptErrorV1::Protocol(_))
        ));
        assert_eq!(pool.reserved_bytes(), retained);
    }
}

#[test]
fn bootstrap_installs_the_key_block_epoch_until_its_stake_is_released() {
    let chain = SyntheticTonChainV1::new([1; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    let light_client = memory.light_client(NETWORK).expect("installed");
    assert_eq!(light_client.head.latest_set_id, 100);
    let epoch = decode_epoch(&memory.consensus_set(NETWORK, 100).expect("epoch")).expect("decodes");
    assert_eq!(epoch.validators.validators.len(), 5);
    assert_eq!(epoch.stake_held_for, SYNTHETIC_STAKE_HELD_FOR);
    let deadline =
        weak_subjectivity_deadline_ms_with_profiles(&profiles(), &memory, NETWORK).unwrap();
    assert_eq!(
        deadline,
        (u64::from(UNTIL0) + u64::from(SYNTHETIC_STAKE_HELD_FOR)) * 1_000 - 3_600_000
    );
    assert_eq!(
        is_aged_with_profiles(&profiles(), &memory, NETWORK, now),
        Ok(false)
    );
    assert_eq!(
        is_aged_with_profiles(&profiles(), &memory, NETWORK, deadline),
        Ok(true)
    );
    assert!(
        aged_supersession_native(&memory, &light_client, &LcMemory::detached())
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        initialize_light_client_with_profiles(
            &profiles(),
            &SccpLcMemoryStateV1::new(),
            NETWORK,
            SccpLcInitExpectationV1::Absent,
            &params(),
            &chain.bootstrap(100, 0, T0, UNTIL0),
            deadline,
        ),
        Err(SccpLcError::StaleSigningSet { set_id: 100, .. })
    ));
}

#[test]
fn key_block_hops_are_signed_by_the_previous_epoch_in_order() {
    let chain = SyntheticTonChainV1::new([2; 32]);
    let (mut memory, now) = installed(&chain);
    let first = chain.key_block(200, 100, 0, 1, T0 + 1_000, T0 + 80_000, 4);
    let second = chain.key_block(300, 200, 1, 2, T0 + 2_000, T0 + 90_000, 4);
    let later = now + 2_000_000;
    let delta = advance(
        &mut memory,
        vec![first.hop.clone(), second.hop.clone()],
        later,
    )
    .expect("two hops");
    assert_eq!(delta.new_sets.len(), 2);
    assert_eq!(
        delta.new_sets[0].superseded_at_source_ms,
        Some(u64::from(T0 + 2_000) * 1_000)
    );
    assert_eq!(delta.superseded_sets[0].set_id, 100);
    let head = delta.head.expect("moved");
    assert_eq!(head.latest_set_id, 300);
    assert_eq!(head.latest_finalized.source_height, 300);
    let again = advance(&mut memory, vec![second.hop], later).expect("idempotent re-proof");
    assert_eq!(again.new_sets, []);
}

#[test]
fn hops_need_a_quorum_and_the_next_key_block() {
    let chain = SyntheticTonChainV1::new([3; 32]);
    let (mut memory, _) = installed(&chain);
    let now = LATER_MS;
    let thin = chain.key_block(200, 100, 0, 1, T0 + 1_000, T0 + 80_000, 3);
    assert_eq!(
        advance(&mut memory, vec![thin.hop], now),
        Err(TonLcError::Native(TonNativeSourceError::InvalidSignatures).into())
    );
    let skipping = chain.key_block(300, 150, 0, 1, T0 + 1_000, T0 + 80_000, 5);
    assert!(matches!(
        advance(&mut memory, vec![skipping.hop], now),
        Err(SccpLcError::UnknownSigningSet { set_id: 150 })
    ));
    let wrong_signers = chain.key_block(200, 100, 1, 1, T0 + 1_000, T0 + 80_000, 5);
    assert!(advance(&mut memory, vec![wrong_signers.hop], now).is_err());
    assert!(matches!(
        advance(&mut memory, Vec::new(), now),
        Err(SccpLcError::TooFewItems { .. })
    ));
}

/// The payload the minter builds for a burn of `amount` by `OWNER` under `nonce` (§5.3.4).
fn burn_payload(network: SccpNetworkV1, nonce: u64, amount: u128) -> Vec<u8> {
    let mut sender = vec![0_u8; 4];
    sender.extend_from_slice(&OWNER);
    let recipient = crate::test_support::taira_account(0x5a);
    SccpTransferPayloadV1::inbound(network, nonce, 1, amount, sender, recipient)
        .and_then(|payload| payload.encode())
        .expect("valid payload")
}

fn transfer() -> SyntheticTonEventV1 {
    SyntheticTonEventV1::Transfer {
        message_id: [7; 32],
        nonce: 3,
        sender: OWNER,
        amount: 5_000_000_000,
        payload: burn_payload(NETWORK, 3, 5_000_000_000),
    }
}

/// A proof of `event` in shard block 10 under shard block 11, registered by masterchain block
/// 150 signed by epoch 0.
fn event_proof(
    chain: &SyntheticTonChainV1,
    event: SyntheticTonEventV1,
    succeed: bool,
) -> TonSourceProofV1 {
    let anchor_ref = chain.genesis_shard();
    let genesis = chain.genesis_shard();
    let event_block = chain.shard_block(
        10,
        &genesis,
        &anchor_ref,
        &MINTER,
        Some(&(500, event, succeed)),
    );
    let top = chain.shard_block(11, &event_block.link.block_id, &anchor_ref, &MINTER, None);
    let (master, _) = chain.master_block(150, 100, 0, T0 + 500, &top.link.block_id, &[], 4);
    TonSourceProofV1 {
        masterchain: TonMasterchainAnchorV1::Signed(master),
        shard_blocks: vec![top.link, event_block.link.clone()],
        event_block_proof: event_block.link.header_proof,
        transaction: event_block.transaction.expect("transaction"),
        transaction_lt: 500,
        message_index: 0,
        minter: MINTER,
    }
}

fn verify(
    memory: &SccpLcMemoryStateV1,
    proof: &TonSourceProofV1,
    now: u64,
) -> Result<SccpVerifiedProofV1, SccpLcError> {
    let bytes = SccpSourceProofV1::Ton(proof.clone())
        .to_bytes()
        .expect("bounded");
    verify_proof_with_profiles(&profiles(), memory, NETWORK, &bytes, now)
}

#[test]
fn proofs_walk_the_shard_chain_to_the_minter_transaction() {
    let chain = SyntheticTonChainV1::new([4; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    let proof = event_proof(&chain, transfer(), true);
    let verified = verify(&memory, &proof, now).expect("proof verifies");
    let SccpNormalizedEventV1::TransferToTaira {
        emitter,
        message_id,
        sender,
        nonce,
        payload_hash: hash,
        locator,
    } = verified.event
    else {
        panic!("transfer expected");
    };
    assert_eq!(emitter, SccpSourceEmitterV1::Ton(MINTER));
    assert_eq!(message_id, [7; 32]);
    assert_eq!(nonce, 3);
    assert_eq!(sender.codec, CODEC_TON_ACCOUNT36);
    assert_eq!(&sender.bytes[4..], &OWNER);
    assert_eq!(hash, payload_hash(&burn_payload(NETWORK, 3, 5_000_000_000)));
    assert_eq!(locator.source_height, 10);
    let mut swapped = proof.clone();
    swapped.shard_blocks.reverse();
    assert_eq!(
        verify(&memory, &swapped, now),
        Err(TonLcError::BrokenShardWalk { index: 0 }.into())
    );
    let mut other_minter = proof;
    other_minter.minter = [0x4e; 32];
    assert!(matches!(
        verify(&memory, &other_minter, now),
        Err(SccpLcError::Ton(TonLcError::Native(_)))
    ));
}

#[test]
fn ton_rotation_requires_the_installing_checkpoint_in_the_same_minter_transaction() {
    let chain = SyntheticTonChainV1::new([0x54; 32]);
    let (memory, _) = installed(&chain);
    let rotation = |checkpoint| SyntheticTonEventV1::Rotation {
        generation: 9,
        committee_root: [0x42; 32],
        start_height: 101,
        until_ms: LATER_MS + 2_000,
        now: T0 + 3,
        checkpoint,
    };
    let pair = Some((MINTER, 100, [0x21; 32]));
    let frame = chain.signed_event_proof(MINTER, rotation(pair), T0 + 500);
    let verify_frame = |bytes: &iroha_data_model::sccp::inbound::SccpSourceProofBytesV1| {
        verify_proof_with_profiles(&profiles(), &memory, NETWORK, bytes, LATER_MS)
    };
    let opened = verify_frame(&frame).unwrap();
    let pool = iroha_allocation::AllocationBudget::new(32 << 20);
    {
        let prepared = PreparedLcFrameV1::proof(frame.as_bytes(), 4 << 20, &pool).unwrap();
        let native = prepared
            .verify_proof(&profiles(), &memory, NETWORK, LATER_MS)
            .unwrap();
        assert_eq!(native.finality.source_height, 150);
        assert_ne!(
            native.finality.block_hash,
            opened.event.locator().block_hash
        );
        assert_eq!(native.event.into_detached(), opened.event);
    }
    assert_eq!(pool.reserved_bytes(), 0);
    assert_eq!(opened.event.emitter(), &SccpSourceEmitterV1::Ton(MINTER));
    assert_eq!(opened.event.locator().index_in_block, 1);
    assert!(matches!(opened.event, SccpNormalizedEventV1::Rotation {
        generation: 9, committee_root, until_ms, start_height: 101, checkpoint_id,
        source_time_ms, ..
    } if committee_root == [0x42; 32] && checkpoint_id == [0x21; 32]
        && until_ms == LATER_MS + 2_000 && source_time_ms == u64::from(T0 + 3) * 1_000));

    for checkpoint in [
        None,
        Some(([0x44; 32], 100, [0x21; 32])),
        Some((MINTER, 99, [0x21; 32])),
        Some((MINTER, u64::MAX, [0x21; 32])),
        Some((MINTER, 100, [0; 32])),
    ] {
        let bad = chain.signed_event_proof(MINTER, rotation(checkpoint), T0 + 500);
        assert!(matches!(
            verify_frame(&bad),
            Err(SccpLcError::Ton(TonLcError::Native(
                TonNativeSourceError::InvalidOutboundMessage
            )))
        ));
    }
    let mut failed = event_proof(&chain, rotation(pair), false);
    failed.message_index = 1;
    assert_eq!(
        verify(&memory, &failed, LATER_MS),
        Err(TonLcError::Native(TonNativeSourceError::UnsuccessfulTransaction).into())
    );
    let checkpoint_only = event_proof(&chain, rotation(pair), true);
    assert!(verify(&memory, &checkpoint_only, LATER_MS).is_err());
}

#[test]
fn failed_transactions_and_void_events_are_classified() {
    let chain = SyntheticTonChainV1::new([5; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    assert_eq!(
        verify(&memory, &event_proof(&chain, transfer(), false), now),
        Err(TonLcError::Native(TonNativeSourceError::UnsuccessfulTransaction).into())
    );
    let void = SyntheticTonEventV1::Voided {
        message_id: [0; 32],
        first_nonce: 4,
        count: 2,
    };
    let verified = verify(&memory, &event_proof(&chain, void, true), now).expect("void");
    assert!(matches!(
        verified.event,
        SccpNormalizedEventV1::Void {
            kind: SccpVoidKindV1::Frozen,
            first_nonce: 4,
            count: 2,
            ..
        }
    ));
}

#[test]
fn finalized_proof_binds_the_minter_transaction_without_inventing_an_amount() {
    let chain = SyntheticTonChainV1::new([5; 32]);
    let (memory, _) = installed(&chain);
    let event = SyntheticTonEventV1::Finalized {
        message_id: [0x73; 32],
        nonce: 19,
    };
    let proof = event_proof(&chain, event.clone(), true);
    let verified = verify(&memory, &proof, LATER_MS).expect("finalized source proof");
    assert!(matches!(verified.event, SccpNormalizedEventV1::Finalized {
        emitter: SccpSourceEmitterV1::Ton(MINTER), message_id, nonce: 19,
        amount: None, locator: SccpSourceLocatorV1 { source_height: 10, .. },
    } if message_id == [0x73; 32]));
    assert_eq!(
        verify(&memory, &event_proof(&chain, event, false), LATER_MS),
        Err(TonLcError::Native(TonNativeSourceError::UnsuccessfulTransaction).into())
    );
    let mut other = proof;
    other.minter = [9; 32];
    assert!(verify(&memory, &other, LATER_MS).is_err());
}

/// Taira → TON testnet receipts: the testnet minter's `SccpFinalizedEvent` and an expiry
/// `sccp_voided` verify through the testnet light client only, framed as testnet proofs.
#[test]
fn testnet_finalized_and_expiry_receipts_verify_only_under_the_testnet_profile() {
    let testnet = SccpNetworkV1::TonTestnet;
    let chain = SyntheticTonChainV1::testnet([8; 32]);
    let mut memory = SccpLcMemoryStateV1::new();
    let initial = initialize_light_client_with_profiles(
        &profiles(),
        &memory,
        testnet,
        SccpLcInitExpectationV1::Absent,
        &SccpLightClientParamsV1::defaults_for(testnet).unwrap(),
        &chain.bootstrap(100, 0, T0, UNTIL0),
        u64::from(T0) * 1_000 + 60_000,
    )
    .expect("testnet bootstrap verifies");
    memory.install(testnet, &initial);
    let finalized = SyntheticTonEventV1::Finalized {
        message_id: [0x73; 32],
        nonce: 19,
    };
    let as_testnet = |event| {
        SccpSourceProofV1::TonTestnet(event_proof(&chain, event, true))
            .to_bytes()
            .expect("bounded")
    };
    let verify_on = |network, bytes: &iroha_data_model::sccp::inbound::SccpSourceProofBytesV1| {
        verify_proof_with_profiles(&profiles(), &memory, network, bytes, LATER_MS)
    };
    let verified = verify_on(testnet, &as_testnet(finalized.clone())).expect("testnet receipt");
    assert!(matches!(verified.event, SccpNormalizedEventV1::Finalized {
        emitter: SccpSourceEmitterV1::Ton(MINTER), message_id, nonce: 19,
        amount: None, locator: SccpSourceLocatorV1 { source_height: 10, .. },
    } if message_id == [0x73; 32]));
    // The same transaction framed as a TON mainnet proof, or checked against TON mainnet
    // (which has no light client here), is no testnet receipt.
    let as_mainnet = SccpSourceProofV1::Ton(event_proof(&chain, finalized.clone(), true))
        .to_bytes()
        .expect("bounded");
    assert!(verify_on(testnet, &as_mainnet).is_err());
    assert!(verify_on(NETWORK, &as_testnet(finalized)).is_err());
    let expired = SyntheticTonEventV1::Voided {
        message_id: [0x74; 32],
        first_nonce: 20,
        count: 1,
    };
    let verified = verify_on(testnet, &as_testnet(expired)).expect("testnet expiry receipt");
    assert!(matches!(
        verified.event,
        SccpNormalizedEventV1::Void {
            kind: SccpVoidKindV1::Expired,
            first_nonce: 20,
            count: 1,
            ..
        }
    ));
}

#[test]
fn back_links_reach_older_masterchain_blocks() {
    let chain = SyntheticTonChainV1::new([6; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    let proof = event_proof(&chain, transfer(), true);
    let TonMasterchainAnchorV1::Signed(old) = proof.masterchain.clone() else {
        panic!("signed anchor");
    };
    let (fresh, state_proof) = chain.master_block(
        180,
        100,
        0,
        T0 + 900,
        &chain.genesis_shard(),
        &[old.block_id],
        4,
    );
    let mut linked = proof.clone();
    linked.masterchain = TonMasterchainAnchorV1::BackLink(TonBackLinkV1 {
        fresh: fresh.clone(),
        state_proof: state_proof.clone(),
        block_id: old.block_id,
        header_proof: old.header_proof.clone(),
    });
    let verified = verify(&memory, &linked, now).expect("back-linked proof");
    assert_eq!(verified.event.locator().source_height, 10);
    let (_, registered) = verify_proof_native(
        &profiles().ton,
        &memory,
        NETWORK,
        &linked,
        now,
        &LcMemory::detached(),
    )
    .unwrap();
    assert_eq!(registered.source_height, 150);
    assert_eq!(registered.block_hash, old.block_id.root_hash);
    assert_ne!(registered.block_hash, fresh.block_id.root_hash);
    let mut wrong = linked;
    let TonMasterchainAnchorV1::BackLink(link) = &mut wrong.masterchain else {
        panic!("back link");
    };
    link.block_id.seqno = 151;
    assert!(verify(&memory, &wrong, now).is_err());
}

#[test]
fn conflicting_signed_blocks_freeze_the_light_client() {
    let chain = SyntheticTonChainV1::new([7; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    let (a, _) = chain.master_block(150, 100, 0, T0 + 500, &chain.genesis_shard(), &[], 4);
    let other_shard = chain.shard_block(
        2,
        &chain.genesis_shard(),
        &chain.genesis_shard(),
        &MINTER,
        None,
    );
    let (b, _) = chain.master_block(150, 100, 0, T0 + 500, &other_shard.link.block_id, &[], 4);
    let first = SccpLcEvidenceV1::Ton(TonLcEvidenceV1 { block: a.clone() })
        .to_bytes()
        .expect("bounded");
    let second = SccpLcEvidenceV1::Ton(TonLcEvidenceV1 { block: b })
        .to_bytes()
        .expect("bounded");
    let reason =
        verify_equivocation_with_profiles(&profiles(), &memory, NETWORK, &first, &second, now)
            .expect("conflict");
    assert!(matches!(reason, SccpLcFreezeReasonV1::Equivocation(_)));
    assert_eq!(
        verify_equivocation_with_profiles(&profiles(), &memory, NETWORK, &first, &first, now),
        Err(SccpLcError::EvidenceNotConflicting)
    );
    let work = evidence_work(&TonLcEvidenceV1 { block: a });
    assert_eq!(work.ed25519_signature_checks, 4);
}

#[test]
fn transfer_events_must_carry_their_own_payload_fields() {
    let chain = SyntheticTonChainV1::new([8; 32]);
    let (memory, _) = installed(&chain);
    let now = LATER_MS;
    let mismatched = |nonce: u64, sender: [u8; 32], amount: u128, payload: Vec<u8>| {
        SyntheticTonEventV1::Transfer {
            message_id: [7; 32],
            nonce,
            sender,
            amount,
            payload,
        }
    };
    for (label, event) in [
        (
            "amount",
            mismatched(
                3,
                OWNER,
                4_999_999_999,
                burn_payload(NETWORK, 3, 5_000_000_000),
            ),
        ),
        (
            "nonce",
            mismatched(
                4,
                OWNER,
                5_000_000_000,
                burn_payload(NETWORK, 3, 5_000_000_000),
            ),
        ),
        (
            "sender",
            mismatched(
                3,
                [0x0b; 32],
                5_000_000_000,
                burn_payload(NETWORK, 3, 5_000_000_000),
            ),
        ),
        (
            "payload",
            mismatched(3, OWNER, 5_000_000_000, (0..200_u8).collect()),
        ),
    ] {
        assert_eq!(
            verify(&memory, &event_proof(&chain, event, true), now),
            Err(TonLcError::MalformedEvent.into()),
            "{label}"
        );
    }
    assert!(verify(&memory, &event_proof(&chain, transfer(), true), now).is_ok());
}

#[test]
fn captured_mainnet_key_block_bootstraps_and_its_epoch_verifies_a_signed_block() {
    use crate::test_support::ton_capture::{
        CAPTURED_ACCOUNT, CAPTURED_BLOCK_SEQNO, CAPTURED_KEY_BLOCK_SEQNO, CAPTURED_TRANSACTION_LT,
        forward_link, full_block, key_block_bootstrap, transaction,
    };
    let link = forward_link("get_block_proof_forward");
    assert_eq!(link.to.seqno, CAPTURED_BLOCK_SEQNO);
    let block = TonSignedBlockV1 {
        block_id: link.to,
        header_proof: link.dest_proof.clone(),
        signatures: link.signatures.clone(),
    };
    let (header, _) = crate::ton_native::ton_open_masterchain_block(
        iroha_data_model::bridge::SccpNetworkV1::TonMainnet,
        block.block_id,
        &block.header_proof,
        None,
    )
    .expect("header");
    let now = u64::from(header.gen_utime) * 1_000 + 60_000;
    let bootstrap = crate::light_client::SccpLcBootstrapDataV1::Ton(key_block_bootstrap())
        .to_bootstrap()
        .expect("frame");
    let mut memory = SccpLcMemoryStateV1::new();
    let initial = initialize_light_client_with_profiles(
        &profiles(),
        &memory,
        NETWORK,
        SccpLcInitExpectationV1::Absent,
        &params(),
        &bootstrap,
        now,
    )
    .expect("the captured key block bootstraps");
    memory.install(NETWORK, &initial);
    let light_client = memory.light_client(NETWORK).expect("installed");
    assert_eq!(
        light_client.head.latest_set_id,
        u64::from(CAPTURED_KEY_BLOCK_SEQNO)
    );
    // Fresh until (utime_until + stake_held_for) · 1000 − 1 h.
    assert_eq!(
        weak_subjectivity_deadline_ms_with_profiles(&profiles(), &memory, NETWORK).unwrap(),
        (1_790_529_288 + 32_768) * 1_000 - 3_600_000
    );

    // Two records of the same block with different header proofs (the liteserver's pruned
    // header proof and the full block): both verify under the stored epoch and do not conflict.
    let (full_id, full) = full_block();
    assert_eq!(full_id, block.block_id);
    let record = |block: TonSignedBlockV1| {
        SccpLcEvidenceV1::Ton(TonLcEvidenceV1 { block })
            .to_bytes()
            .expect("bounded")
    };
    let pruned = record(block.clone());
    let complete = record(TonSignedBlockV1 {
        header_proof: full.clone(),
        ..block.clone()
    });
    assert_eq!(
        verify_equivocation_with_profiles(&profiles(), &memory, NETWORK, &pruned, &complete, now),
        Err(SccpLcError::EvidenceNotConflicting)
    );
    let TonBlockSignaturesV1::Simplex(mut forged) = link.signatures.clone() else {
        panic!("mainnet signs under Simplex");
    };
    forged.signatures[0].signature[1] ^= 1;
    let forged = record(TonSignedBlockV1 {
        signatures: TonBlockSignaturesV1::Simplex(forged),
        ..block.clone()
    });
    assert_eq!(
        verify_equivocation_with_profiles(&profiles(), &memory, NETWORK, &pruned, &forged, now),
        Err(TonLcError::Native(TonNativeSourceError::InvalidSignatures).into())
    );

    // A proof anchored at the signed full block passes the signatures and the shard
    // registration; the recorded transaction's block is not the shard's top block in `B`.
    let transaction = transaction();
    let proof = TonSourceProofV1 {
        masterchain: TonMasterchainAnchorV1::Signed(TonSignedBlockV1 {
            header_proof: full,
            ..block
        }),
        shard_blocks: vec![TonShardLinkV1 {
            block_id: transaction.block,
            header_proof: transaction.proof.clone(),
        }],
        event_block_proof: transaction.proof,
        transaction: transaction.transaction,
        transaction_lt: CAPTURED_TRANSACTION_LT,
        message_index: 0,
        minter: CAPTURED_ACCOUNT,
    };
    assert_eq!(
        verify(&memory, &proof, now),
        Err(TonLcError::BrokenShardWalk { index: 0 }.into())
    );
}

#[test]
fn original_pool_refusal_preserves_prepared_ton_proof_for_retry_without_source_clone() {
    use iroha_allocation::AllocationBudget;
    let chain = SyntheticTonChainV1::new([0x61; 32]);
    let (view, _) = installed(&chain);
    let proof = event_proof(&chain, transfer(), true);
    let expected = verify(&view, &proof, LATER_MS).unwrap().event;
    let wire = SccpSourceProofV1::Ton(proof).to_frame().unwrap();
    let budget = AllocationBudget::new(8 * 1024 * 1024);
    let prepared = PreparedLcFrameV1::proof(&wire, wire.len(), &budget).unwrap();
    let retained = budget.reserved_bytes();
    let SccpSourceProofV1::Ton(input) = prepared.get() else {
        panic!("TON")
    };
    let original = input.transaction.as_ptr();
    let memory = LcMemory::admitted(&budget, wire.len());
    let blocked = budget
        .try_reserve_bytes(budget.limit_bytes() - retained)
        .unwrap();
    assert!(matches!(
        verify_proof_native(&profiles().ton, &view, NETWORK, input, LATER_MS, &memory),
        Err(SccpLcAttemptErrorV1::Buffer(_))
    ));
    assert_eq!(input.transaction.as_ptr(), original);
    let unrelated = AllocationBudget::new(1024);
    let unrelated_grant = unrelated.try_reserve_bytes(1024).unwrap();
    drop(unrelated_grant);
    assert!(matches!(
        verify_proof_native(&profiles().ton, &view, NETWORK, input, LATER_MS, &memory),
        Err(SccpLcAttemptErrorV1::Buffer(_))
    ));
    drop(blocked);
    assert_eq!(budget.reserved_bytes(), retained);
    let (event, master) =
        verify_proof_native(&profiles().ton, &view, NETWORK, input, LATER_MS, &memory).unwrap();
    assert_eq!(master.source_height, 150);
    let TonMasterchainAnchorV1::Signed(block) = &input.masterchain else {
        panic!("signed masterchain fixture");
    };
    assert_eq!(master.block_hash, block.block_id.root_hash);
    assert_eq!(event.locator().source_height, 10);
    assert_eq!(input.transaction.as_ptr(), original);
    assert_eq!(event.into_detached(), expected);
    assert_eq!(
        budget.reserved_bytes(),
        retained,
        "all native graph, roster, signatures and payload scratch have retired"
    );
    drop(prepared);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn admitted_ton_hops_match_detached_bytes_and_keep_output_custody_until_drop() {
    use crate::light_client::{
        prepared::PreparedLcFrameV1,
        state::admitted::{SccpLcDeltaBuilderV1, SccpLcDeltaCapacityV1, SccpLcDeltaReadV1},
    };
    use iroha_allocation::AllocationBudget;
    let chain = SyntheticTonChainV1::new([0x62; 32]);
    let (view, _) = installed(&chain);
    let first = chain.key_block(200, 100, 0, 1, T0 + 1000, T0 + 80000, 4);
    let second = chain.key_block(300, 200, 1, 2, T0 + 2000, T0 + 90000, 4);
    let input = TonLcAdvanceV1 {
        hops: vec![first.hop, second.hop],
    };
    let lc = view.light_client(NETWORK).unwrap();
    let expected = apply_advance(&profiles().ton, &view, &lc, &input, LATER_MS).unwrap();
    let wire = SccpLcAdvanceV1::Ton(input).to_frame().unwrap();
    let budget = AllocationBudget::new(8 * 1024 * 1024);
    let prepared = PreparedLcFrameV1::advance(&wire, wire.len(), &budget).unwrap();
    let source_bytes = budget.reserved_bytes();
    let SccpLcAdvanceV1::Ton(input) = prepared.get() else {
        panic!("TON")
    };
    let capacity = SccpLcDeltaCapacityV1 {
        new_sets: 2,
        superseded_sets: 2,
        checkpoints: 0,
        set_bytes: wire.len(),
    };
    let memory = LcMemory::admitted(&budget, wire.len());
    let mut output = SccpLcDeltaBuilderV1::new(capacity, &budget).unwrap();
    let head = apply_advance_into(
        &profiles().ton,
        &view,
        &lc,
        input,
        LATER_MS,
        &memory,
        &mut output,
    )
    .unwrap();
    let output = output.finish(head);
    assert_eq!(output.head(), expected.head);
    assert_eq!(output.set_count(), expected.new_sets.len());
    assert_eq!(output.superseded(), expected.superseded_sets);
    for (index, expected) in expected.new_sets.iter().enumerate() {
        let actual = output.set(index).unwrap();
        assert_eq!(actual.set_id, expected.set_id);
        assert_eq!(actual.set_bytes, expected.set_bytes);
        assert_eq!(
            actual.superseded_at_source_ms,
            expected.superseded_at_source_ms
        );
    }
    assert!(budget.reserved_bytes() > source_bytes);
    drop(prepared);
    assert!(
        budget.reserved_bytes() > 0,
        "output retains its own actual backing after source retirement"
    );
    drop(output);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn parliament_bootstrap_needs_a_current_key_block_and_a_fresh_epoch_through_enactment() {
    use iroha_allocation::AllocationBudget;

    let source_ms = u64::from(T0) * 1_000;
    let stale_from = (u64::from(UNTIL0) + u64::from(SYNTHETIC_STAKE_HELD_FOR)) * 1_000
        - profiles().ton.freshness_margin_ms;
    let chain = SyntheticTonChainV1::new([0x72; 32]);
    let bootstrap = chain.bootstrap(100, 0, T0, UNTIL0);
    let maximum = 1024 * 1024;
    let pool = AllocationBudget::new(8 * maximum);
    let prepared = PreparedLcFrameV1::bootstrap(&bootstrap.bytes, maximum, &pool).unwrap();
    let source_charge = pool.reserved_bytes();
    let check =
        |now, through| prepared.verify_ton_bootstrap_through(&profiles(), NETWORK, now, through);
    check(source_ms, stale_from - 1).expect("fresh through the last permissible millisecond");
    for (now, through) in [(source_ms, stale_from), (stale_from, source_ms)] {
        assert!(matches!(
            check(now, through),
            Err(SccpLcAttemptErrorV1::Protocol(SccpLcError::StaleSigningSet {
                set_id: 100, stale_from_ms
            })) if stale_from_ms == stale_from
        ));
    }
    assert!(matches!(
        check(source_ms - MAX_SOURCE_FUTURE_MS - 1, stale_from - 1),
        Err(SccpLcAttemptErrorV1::Protocol(
            SccpLcError::SourceTimeInFuture { .. }
        ))
    ));
    assert!(matches!(
        prepared.verify_ton_bootstrap_through(
            &profiles(),
            SccpNetworkV1::TonTestnet,
            source_ms,
            source_ms
        ),
        Err(SccpLcAttemptErrorV1::Protocol(
            SccpLcError::NetworkMismatch { .. }
        ))
    ));
    assert_eq!(pool.reserved_bytes(), source_charge);
    let full = pool
        .try_reserve_bytes(pool.limit_bytes() - source_charge)
        .unwrap();
    assert!(matches!(
        check(source_ms, stale_from - 1),
        Err(SccpLcAttemptErrorV1::Buffer(_))
    ));
    drop(full);
    check(source_ms, stale_from - 1).expect("original input can be retried");
    assert_eq!(pool.reserved_bytes(), source_charge);
}

#[test]
fn ton_bootstrap_original_pool_refusal_retry_and_output_custody() {
    use crate::light_client::{
        SccpLcBootstrapDataV1,
        prepared::PreparedLcFrameV1,
        state::admitted::{SccpLcDeltaBuilderV1, SccpLcDeltaCapacityV1, SccpLcDeltaReadV1},
    };
    use iroha_allocation::AllocationBudget;
    let chain = SyntheticTonChainV1::new([0x71; 32]);
    let bootstrap = chain.bootstrap(100, 0, T0, UNTIL0);
    let maximum = 1024 * 1024;
    assert!(matches!(
        PreparedLcFrameV1::bootstrap(&bootstrap.bytes, maximum, &AllocationBudget::new(0)),
        Err(SccpLcAttemptErrorV1::Admission(_))
    ));
    let pool = AllocationBudget::new(8 * maximum);
    let prepared = PreparedLcFrameV1::bootstrap(&bootstrap.bytes, maximum, &pool).unwrap();
    let source_charge = pool.reserved_bytes();
    let SccpLcBootstrapDataV1::Ton(input) = prepared.get() else {
        panic!("TON")
    };
    let original = input.config_proof.as_ptr();
    let expected = verify_bootstrap(&profiles().ton, &params(), input, LATER_MS).unwrap();
    let mut output = SccpLcDeltaBuilderV1::new(
        SccpLcDeltaCapacityV1 {
            new_sets: 1,
            superseded_sets: 0,
            checkpoints: 0,
            set_bytes: maximum,
        },
        &pool,
    )
    .unwrap();
    let owned = pool.reserved_bytes();
    let blocked = pool.try_reserve_bytes(pool.limit_bytes() - owned).unwrap();
    let memory = LcMemory::admitted(&pool, maximum);
    for _ in 0..2 {
        assert!(matches!(
            verify_bootstrap_into(
                &profiles().ton,
                &params(),
                input,
                LATER_MS,
                &memory,
                &mut output
            ),
            Err(SccpLcAttemptErrorV1::Buffer(_))
        ));
        assert_eq!(output.set_count(), 0);
        assert_eq!(input.config_proof.as_ptr(), original);
        let unrelated = AllocationBudget::new(1024);
        drop(unrelated.try_reserve_bytes(1024).unwrap());
    }
    drop(blocked);
    assert_eq!(pool.reserved_bytes(), owned);
    let head = verify_bootstrap_into(
        &profiles().ton,
        &params(),
        input,
        LATER_MS,
        &memory,
        &mut output,
    )
    .unwrap();
    assert_eq!(head, expected.light_client.head);
    assert_eq!(input.config_proof.as_ptr(), original);
    let output = output.finish(Some(head));
    assert_eq!(output.set(0).unwrap(), (&expected.sets[0]).into());
    let retained = pool.reserved_bytes();
    drop(prepared);
    assert_eq!(pool.reserved_bytes(), retained - source_charge);
    assert!(pool.reserved_bytes() > 0, "canonical epoch remains owned");
    drop(output);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn ton_evidence_and_freshness_refusal_use_original_pool_and_retry_exact_sources() {
    use crate::light_client::prepared::PreparedLcEvidencePairV1;
    use iroha_allocation::AllocationBudget;
    let chain = SyntheticTonChainV1::new([0x72; 32]);
    let (view, _) = installed(&chain);
    let lc = view.light_client(NETWORK).unwrap();
    let (a, _) = chain.master_block(150, 100, 0, T0 + 500, &chain.genesis_shard(), &[], 4);
    let shard = chain.shard_block(
        2,
        &chain.genesis_shard(),
        &chain.genesis_shard(),
        &MINTER,
        None,
    );
    let (b, _) = chain.master_block(150, 100, 0, T0 + 500, &shard.link.block_id, &[], 4);
    let first = SccpLcEvidenceV1::Ton(TonLcEvidenceV1 { block: a })
        .to_bytes()
        .unwrap();
    let second = SccpLcEvidenceV1::Ton(TonLcEvidenceV1 { block: b })
        .to_bytes()
        .unwrap();
    let expected =
        verify_equivocation_with_profiles(&profiles(), &view, NETWORK, &first, &second, LATER_MS)
            .unwrap();
    let deadline =
        weak_subjectivity_deadline_ms_with_profiles(&profiles(), &view, NETWORK).unwrap();
    let maximum = 1024 * 1024;
    assert!(matches!(
        PreparedLcEvidencePairV1::new(
            first.as_bytes(),
            second.as_bytes(),
            maximum,
            &AllocationBudget::new(0)
        ),
        Err(SccpLcAttemptErrorV1::Admission(_))
    ));
    let pool = AllocationBudget::new(8 * maximum);
    let pair =
        PreparedLcEvidencePairV1::new(first.as_bytes(), second.as_bytes(), maximum, &pool).unwrap();
    let retained = pool.reserved_bytes();
    let blocked = pool
        .try_reserve_bytes(pool.limit_bytes() - retained)
        .unwrap();
    let memory = LcMemory::admitted(&pool, maximum);
    for _ in 0..2 {
        assert!(matches!(
            pair.verify(&profiles(), &view, NETWORK, LATER_MS),
            Err(SccpLcAttemptErrorV1::Buffer(_))
        ));
        assert!(matches!(
            weak_subjectivity_deadline_ms_native(
                &profiles().ton,
                view.consensus_set(NETWORK, lc.head.latest_set_id),
                &lc,
                &memory
            ),
            Err(SccpLcAttemptErrorV1::Admission(_))
        ));
        assert!(matches!(
            aged_supersession_native(&view, &lc, &memory),
            Err(SccpLcAttemptErrorV1::Admission(_))
        ));
        let unrelated = AllocationBudget::new(1024);
        drop(unrelated.try_reserve_bytes(1024).unwrap());
    }
    drop(blocked);
    assert_eq!(pool.reserved_bytes(), retained);
    assert_eq!(
        pair.verify(&profiles(), &view, NETWORK, LATER_MS).unwrap(),
        expected
    );
    assert_eq!(
        weak_subjectivity_deadline_ms_native(
            &profiles().ton,
            view.consensus_set(NETWORK, lc.head.latest_set_id),
            &lc,
            &memory
        )
        .unwrap(),
        deadline
    );
    assert_eq!(
        aged_supersession_native(&view, &lc, &memory)
            .unwrap()
            .unwrap()
            .superseded_at_source_ms,
        u64::from(UNTIL0) * 1000
    );
    assert_eq!(
        pool.reserved_bytes(),
        retained,
        "epoch, signatures and BoC scratch retired"
    );
    drop(pair);
    assert_eq!(pool.reserved_bytes(), 0);
}
