//! Real native commit certificates and ML-DSA signatures over synthetic World
//! results. Execution and custody are tested by the ledger, not this fixture.
use super::*;
use iroha_crypto::KeyPair;
use iroha_data_model::{
    account::AccountId,
    asset::AssetDefinitionId,
    block::{BlockSignatures, builder::BlockBuilder},
    execution_proofs::RaceTrackV1,
    game::{
        GameAccessV1, GameAdmissionBodyV1, GameCheckpointV1, GameForcedBatchV1, GameManifestV1,
        GameParticipantV1, GamePayoutClaimV1, GameTranscriptAnchorV1, GameTranscriptV1,
        SignedStockCheckpointV1, game_custody_account_v1, game_message_hash_v1,
        game_roster_hash_v1, replay_game_dispute_root_v1,
    },
    sumeragi_finality::{
        keyed_state::KeyedStateTreeV1, pq::PqChallengeV1, test_fixtures::NativeFinalityFixture,
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::domain::DomainId;

/// First seed of the execution keys. From 100, a committee of 31 would reuse
/// the native fixture's validator keys. This range is free at every size.
const EXECUTION_SEED: u8 = 32;

pub(super) fn key(seed: u8) -> KeyPair {
    let mut material = vec![seed ^ 0x80; 32];
    // Key generation refuses all-zero material. Large committees reach that
    // seed, so give it a value that no other seed produces.
    if seed == 0x80 {
        material[31] = 1;
    }
    KeyPair::try_from_seed(material, Algorithm::MlDsa).unwrap()
}

pub(super) fn synthetic_record(network_id: NetworkId) -> ReplayGameSessionV1 {
    let session_id = Hash::new(b"stock-wallet-synthetic-record");
    let profile_id = stock_replay_profile_id_v1();
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("session", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let manifest = GameManifestV1 {
        version: 1,
        application_id: stock_application_id_v1(),
        profile_id,
        application_parameters: RaceTrackV1::NeonTokyo.encode(),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: 8100,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::NoPayout,
    };
    ReplayGameSessionV1 {
        version: 1,
        network_id,
        session_id,
        profile_id,
        manifest_hash: game_message_hash_v1(&network_id, "session-manifest", &manifest),
        manifest,
        custody: game_custody_account_v1(&network_id, &session_id, &asset_definition),
        asset_definition,
        stake: 0_u32.into(),
        payout_scale: 0,
        liability: 0_u32.into(),
        payout_claims: Vec::new(),
        item_stakes: Vec::new(),
        resources: Vec::new(),
        participants: vec![],
        roster_hash: Hash::new(b"synthetic roster"),
        phase: GamePhaseV1::AwaitingProof,
        revision: 7,
        epoch: 1,
        deadline_height: 3,
        deadline_ms: 0,
        checkpoint: None,
        simulation_state: vec![],
        pending_certificate: None,
        next_tick: 6,
        input_commitments: vec![],
        input_reveals: vec![],
        transcript_anchors: vec![],
        forced_batches: vec![],
        dispute_root: Hash::new(b"synthetic history"),
        verification_id: None,
        terminal_at_height: None,
        result: None,
    }
}

pub(super) struct TestRow {
    pub schema_hash: StockStatePolicyV1,
    pub root: [u8; 32],
    pub row: StockMembershipV1,
}

impl std::ops::Deref for TestRow {
    type Target = StockMembershipV1;
    fn deref(&self) -> &Self::Target {
        &self.row
    }
}

pub(super) fn snapshot(session: &ReplayGameSessionV1) -> TestRow {
    keyed_row(session, "world.replay_game_sessions")
}

fn keyed_row(session: &ReplayGameSessionV1, table: &str) -> TestRow {
    let schema_hash = [0x51; 32];
    let mut tree = KeyedStateTreeV1::new(
        schema_hash,
        &iroha_allocation::AllocationBudget::new(16 * 1024 * 1024),
    );
    let position = StateKeyV1 {
        table: table.into(),
        key: session.session_id.encode(),
    };
    let value = Some(session.encode());
    tree.replace(&position, value.as_deref()).unwrap();
    let witness = tree.prove(&position).unwrap();
    TestRow {
        schema_hash: StockStatePolicyV1::Keyed(schema_hash),
        root: tree.root(),
        row: StockMembershipV1::Keyed(witness),
    }
}

pub(super) fn baseline(session: &ReplayGameSessionV1) -> TestRow {
    world_row(session, "world.replay_game_sessions")
}

fn world_row(session: &ReplayGameSessionV1, table: &str) -> TestRow {
    use iroha_data_model::sumeragi_finality::{
        WorldStateElementKindV1, WorldStateSnapshotEntryV1, world_state_value_hash_v1,
    };
    let snapshot = WorldStateSnapshotV1 {
        schema_hash: Hash::new(b"synthetic schema"),
        entries: vec![WorldStateSnapshotEntryV1 {
            field_id: table.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(world_state_value_hash_v1(&session.session_id).unwrap()),
            value_hash: world_state_value_hash_v1(session).unwrap(),
        }],
    };
    TestRow {
        schema_hash: StockStatePolicyV1::World(snapshot.schema_hash),
        root: snapshot.root().unwrap().into(),
        row: StockMembershipV1::World(norito::encode_canonical(&snapshot).unwrap()),
    }
}

pub(super) fn finality_keys(chain: &NativeFinalityFixture) -> Vec<PublicKey> {
    (0..chain.genesis_proof().committee.len())
        .map(|i| key(EXECUTION_SEED + i as u8).public_key().clone())
        .collect()
}

pub(super) fn pq_verifier(
    chain: &NativeFinalityFixture,
    prefix: &[&SumeragiFinalityProof],
) -> SumeragiPqVerifierV1 {
    let mut verifier = SumeragiPqVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        chain.chain_id(),
        chain.genesis_proof().committee.clone(),
        finality_keys(chain),
    )
    .unwrap();
    verifier.verify_genesis(chain.genesis_proof()).unwrap();
    for proof in prefix {
        advance(&mut verifier, proof);
    }
    verifier
}

pub(super) fn finality_votes(challenge: &PqChallengeV1) -> Vec<(u8, Signature)> {
    (0..challenge.quorum())
        .map(|slot| {
            let index = u8::try_from(slot).unwrap();
            let signer = key(EXECUTION_SEED + index);
            assert_eq!(signer.public_key(), &challenge.keys()[slot]);
            (
                index,
                Signature::new(signer.private_key(), challenge.message()),
            )
        })
        .collect()
}

pub(super) fn advance(
    verifier: &mut SumeragiPqVerifierV1,
    proof: &SumeragiFinalityProof,
) -> Vec<(u8, Signature)> {
    let challenge = verifier.challenge(proof, None).unwrap();
    let votes = finality_votes(&challenge);
    verifier.verify(proof, None, &votes).unwrap();
    votes
}

/// Force removals before the first tick without a voluntary checkpoint signature.
/// One remaining slot wins. If both miss their reveal the two stakes are refunded.
pub(super) fn forced_source(network: NetworkId, dnf_slots: &[u8]) -> ReplayGameSessionV1 {
    let mut row = synthetic_record(network);
    row.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    row.manifest_hash = game_message_hash_v1(&network, "session-manifest", &row.manifest);
    row.stake = 3_u32.into();
    row.liability = 6_u32.into();
    row.participants = (0..2_u8)
        .map(|slot| GameParticipantV1 {
            account: AccountId::new(key(slot + 32).public_key().clone()),
            input_key: key(slot + 16).public_key().clone(),
            application_data: vec![slot],
            dnf_at_tick: None,
        })
        .collect();
    row.roster_hash = game_roster_hash_v1(
        &network,
        &row.session_id,
        &GameAdmissionBodyV1::from_replay_session(&row),
    );
    let transcript_root = game_message_hash_v1(
        &network,
        "input-transcript",
        &GameTranscriptV1 {
            batches: Vec::new(),
            dnf_events: Vec::new(),
        },
    );
    row.checkpoint = Some(SignedStockCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id: row.session_id,
            tick: 0,
            epoch: 0,
            terminal: false,
            transcript_root,
            state_root: execution_proofs::initial_game_state_root_v1(&network, &row.manifest, 2)
                .unwrap(),
        },
        signatures: Vec::new(),
        replay: Vec::new(),
    });
    row.input_commitments = vec![None; 2];
    row.input_reveals = vec![None; 2];
    row.transcript_anchors = vec![GameTranscriptAnchorV1 {
        tick: 0,
        transcript_root,
    }];
    let mut inputs = vec![vec![0; 12]; 2];
    for &slot in dnf_slots {
        row.participants[usize::from(slot)].dnf_at_tick = Some(0);
        inputs[usize::from(slot)].clear();
    }
    row.forced_batches = vec![GameForcedBatchV1 {
        epoch: 0,
        start_tick: 0,
        inputs,
        dnf_slots: dnf_slots.to_vec(),
    }];
    row.epoch = 1;
    row.next_tick = 6;
    row.phase = GamePhaseV1::AwaitingProof;
    row.simulation_state = execution_proofs::initial_stock_state_v1(&row.manifest, 2).unwrap();
    assert!(execution_proofs::advance_stock_state_v1(&mut row).unwrap());
    row.dispute_root = replay_game_dispute_root_v1(&row);
    execution_proofs::validate_retained_stock_history_v1(&row).unwrap();
    row
}

pub(super) fn partially_paid(source: &ReplayGameSessionV1) -> ReplayGameSessionV1 {
    let (proof, outcome) = execution_proofs::derive_stock_settlement_v1(source).unwrap();
    assert_eq!(outcome.terminal_tick, 0);
    assert_eq!(outcome.winner_slots, [0]);
    let statement_hash =
        game_message_hash_v1(&source.network_id, "execution-statement", &proof.statement);
    let mut row = source.clone();
    row.phase = GamePhaseV1::Settled;
    row.result = Some(outcome);
    row.verification_id = Some(game_message_hash_v1(
        &source.network_id,
        "execution-proof-verification",
        &(source.profile_id, statement_hash),
    ));
    row.terminal_at_height = Some(3);
    row.liability = 2_u32.into();
    row.payout_claims = vec![GamePayoutClaimV1 {
        slot: 0,
        amount: 6_u32.into(),
        remaining: 2_u32.into(),
    }];
    row.revision += 2;
    row.dispute_root = replay_game_dispute_root_v1(&row);
    execution_proofs::validate_retained_stock_history_v1(&row).unwrap();
    row
}

fn witnesses(read: &PendingStockReadV1<'_>) -> Vec<(u8, Signature)> {
    let n = read.validators.len();
    (0..(n - (n - 1) / 3) as u8)
        .map(|slot| {
            (
                slot,
                Signature::new(key(slot).private_key(), read.witness_message()),
            )
        })
        .collect()
}

pub(super) fn committed_at(read: &VerifiedStockReadV1<'_>, position: u32) -> CommittedTransaction {
    let block = read.block.block();
    let entrypoint = block
        .network_entrypoint_at(position as usize)
        .unwrap()
        .clone();
    let (index, _) = block.network_execution_output_at(position).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(position).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    }
}

#[test]
fn stock_rejects_certified_identical_bytes_under_the_installed_game_table() {
    for snapshot in [keyed_row, world_row] {
        let mut chain = NativeFinalityFixture::start_pq("stock-finality");
        let source = forced_source(chain.network_id(), &[1]);
        let world = snapshot(&source, "world.game_sessions");
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_with_world_root(block, world.root);
        let validators = proof
            .committee
            .iter()
            .enumerate()
            .map(|(i, v)| (v.public_key.clone(), key(i as u8).public_key().clone()))
            .collect();
        let trust = StockTrustV1::from_pinned_roster(
            source.network_id,
            "stock-finality".into(),
            world.schema_hash,
            2..=3,
            validators,
        )
        .unwrap();
        let verifier = pq_verifier(&chain, &[&proof]);
        let error = trust
            .prepare(&verifier, &proof, &world, source.session_id, &source)
            .err()
            .expect("the original table cannot authenticate the replay row");
        assert!(error.to_string().contains("differs from authenticated"));
    }
}

#[test]
fn stock_requires_authenticated_world_exact_witnesses_and_successful_transaction() {
    let mut chain = NativeFinalityFixture::start_pq("stock-finality");
    let source = forced_source(chain.network_id(), &[1]);
    let world = snapshot(&source);
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_with_world_root(block, world.root);
    let validators = proof
        .committee
        .iter()
        .enumerate()
        .map(|(i, v)| (v.public_key.clone(), key(i as u8).public_key().clone()))
        .collect::<Vec<_>>();
    let pins = |keys| {
        StockTrustV1::from_pinned_roster(
            source.network_id,
            "stock-finality".into(),
            world.schema_hash,
            2..=3,
            keys,
        )
    };
    let mut classical = validators.clone();
    classical[0].0 = KeyPair::try_from_seed(vec![7; 32], Algorithm::BlsNormal)
        .unwrap()
        .public_key()
        .clone();
    assert!(pins(classical).is_err());
    let mut reused = validators.clone();
    reused[1].1 = reused[2].0.clone();
    assert!(pins(reused).is_err());
    let mut repeated = validators.clone();
    repeated[1].1 = repeated[0].1.clone();
    assert!(pins(repeated).is_err());
    let trust = pins(validators.clone()).unwrap();
    let verifier = pq_verifier(&chain, &[&proof]);
    let prepare = || {
        trust
            .prepare(&verifier, &proof, &world, source.session_id, &source)
            .unwrap()
    };
    let votes = witnesses(&prepare());
    assert!(prepare().verify(&votes[1..]).is_err());
    let mut duplicate = votes.clone();
    duplicate[0] = duplicate[1].clone();
    assert!(prepare().verify(&duplicate).is_err());
    let mut superset = votes.clone();
    let slot = votes.len() as u8;
    superset.push((
        slot,
        Signature::new(key(slot).private_key(), prepare().witness_message()),
    ));
    assert!(prepare().verify(&superset).is_err());
    let mut wrong = votes.clone();
    wrong[0].1 = Signature::new(key(0).private_key(), b"wrong record");
    assert!(prepare().verify(&wrong).is_err());
    let mut altered = source.clone();
    altered.revision += 1;
    assert!(
        trust
            .prepare(&verifier, &proof, &world, source.session_id, &altered)
            .is_err()
    );
    assert!(
        trust
            .prepare(
                &verifier,
                &proof,
                &snapshot(&altered),
                source.session_id,
                &altered
            )
            .is_err()
    );
    let mut permuted = validators;
    permuted.swap(0, 1);
    assert!(
        pins(permuted)
            .unwrap()
            .prepare(&verifier, &proof, &world, source.session_id, &source)
            .is_err()
    );
    let before = prepare().verify(&votes).unwrap();
    assert_eq!(before.settlement_source().unwrap(), source.encode());

    let (proposal, outcome) = execution_proofs::derive_stock_settlement_v1(&source).unwrap();
    let settled = partially_paid(&source);
    let final_world = snapshot(&settled);
    let header = chain.next_header();
    let signer = key(90);
    let mut tx = TransactionBuilder::new(
        source.network_id,
        AccountId::new(signer.public_key().clone()),
        FeePaymentIntent::authority(vec![], None),
    );
    tx.set_creation_time(std::time::Duration::from_millis(
        header.creation_time_ms - 1,
    ));
    let signed = tx
        .with_instructions([SettleStockSessionV1::new(
            source.session_id,
            proposal,
            outcome,
        )])
        .sign(signer.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(signed);
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
    let final_proof = chain.certify_with_world_root(block, final_world.root);
    let tip = pq_verifier(&chain, &[&proof, &final_proof]);
    assert!(
        trust
            .prepare(&tip, &proof, &world, source.session_id, &source)
            .is_err()
    );
    let finish = || {
        trust
            .prepare(
                &tip,
                &final_proof,
                &final_world,
                source.session_id,
                &settled,
            )
            .unwrap()
    };
    assert!(finish().verify(&votes).is_err());
    let after = finish().verify(&witnesses(&finish())).unwrap();
    assert!(after.settlement_source().is_err());
    let committed = committed_at(&after, 0);
    after
        .verify_settlement(&before, *committed.entrypoint_hash(), &committed)
        .unwrap();
    let different = HashOf::from_untyped_unchecked(Hash::new(b"other transaction"));
    assert!(
        after
            .verify_settlement(&before, different, &committed)
            .is_err()
    );
}

fn synthetic_award(network: NetworkId) -> ReplayGameSessionV1 {
    let mut row = forced_source(network, &[0, 1]);
    let (proof, outcome) = execution_proofs::derive_stock_settlement_v1(&row).unwrap();
    assert!(outcome.winner_slots.is_empty());
    let digest = game_message_hash_v1(&network, "execution-statement", &proof.statement);
    row.revision += 2;
    row.phase = GamePhaseV1::Settled;
    row.terminal_at_height = Some(2);
    row.verification_id = Some(game_message_hash_v1(
        &network,
        "execution-proof-verification",
        &(row.profile_id, digest),
    ));
    row.result = Some(outcome);
    for slot in 0..2 {
        row.payout_claims.push(GamePayoutClaimV1 {
            slot,
            amount: row.stake.clone(),
            remaining: u32::from(slot + 2).into(),
        });
    }
    row.liability = 5_u32.into();
    execution_proofs::validate_retained_stock_history_v1(&row).unwrap();
    row
}

fn payment(row: &ReplayGameSessionV1, slot: u8, amount: u32) -> ClaimGamePayoutV1 {
    ClaimGamePayoutV1::new(
        row.session_id,
        slot,
        row.participants[usize::from(slot)].account.clone(),
        amount.into(),
    )
}

#[test]
fn stock_claim_requires_an_authenticated_successful_owner_payment() {
    use iroha_data_model::{ValidationFail, transaction::error::TransactionRejectionReason};

    let mut chain = NativeFinalityFixture::start_pq("stock-claim");
    let prior = synthetic_award(chain.network_id());
    let source = baseline(&prior);
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_with_world_root(block, source.root);
    let validators = proof
        .committee
        .iter()
        .enumerate()
        .map(|(i, v)| (v.public_key.clone(), key(i as u8).public_key().clone()))
        .collect();
    let trust = StockTrustV1::from_pinned_roster(
        prior.network_id,
        "stock-claim".into(),
        source.schema_hash,
        2..=3,
        validators,
    )
    .unwrap();
    let pending = trust
        .prepare(
            &pq_verifier(&chain, &[&proof]),
            &proof,
            &source,
            prior.session_id,
            &prior,
        )
        .unwrap();
    let votes = witnesses(&pending);
    let before = pending.verify(&votes).unwrap();
    assert_eq!(before.claim_source().unwrap(), prior.encode());

    // An unrelated relayer pays both original owners in the same block.
    // A third transaction is committed but rejected and must not count.
    let mut paid = prior.clone();
    paid.revision += 2;
    paid.liability = 2_u32.into();
    paid.payout_claims[0].remaining = Quantity::zero();
    paid.payout_claims[1].remaining = 2_u32.into();
    let world = baseline(&paid);
    let header = chain.next_header();
    let sign = |signer: KeyPair, instructions: Vec<ClaimGamePayoutV1>| {
        let mut tx = TransactionBuilder::new(
            prior.network_id,
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(std::time::Duration::from_millis(
            header.creation_time_ms - 1,
        ));
        tx.with_instructions(instructions)
            .sign(signer.private_key())
    };
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(sign(key(90), vec![payment(&prior, 0, 2)]));
    builder.push_transaction(sign(key(91), vec![payment(&prior, 1, 1)]));
    builder.push_transaction(sign(key(92), vec![payment(&prior, 0, 2)]));
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(
        &mut block,
        vec![
            Ok(Vec::new()),
            Ok(Vec::new()),
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted("synthetic refused claim".into()),
            )),
        ],
    );
    let finality = chain.certify_with_world_root(block, world.root);
    let pending = trust
        .prepare(
            &pq_verifier(&chain, &[&proof, &finality]),
            &finality,
            &world,
            paid.session_id,
            &paid,
        )
        .unwrap();
    let votes = witnesses(&pending);
    let after = pending.verify(&votes).unwrap();
    let committed = committed_at(&after, 0);
    let expected = *committed.entrypoint_hash();
    after.verify_claim(&before, expected, &committed).unwrap();
    assert!(
        after
            .verify_settlement(&before, expected, &committed)
            .is_err()
    );
    assert!(after.verify_claim(&after, expected, &committed).is_err());
    assert!(before.verify_claim(&after, expected, &committed).is_err());
    let partial = committed_at(&after, 1);
    assert!(
        after
            .verify_claim(&before, *partial.entrypoint_hash(), &partial)
            .is_err()
    );
    let refused = committed_at(&after, 2);
    assert!(
        after
            .verify_claim(&before, *refused.entrypoint_hash(), &refused)
            .is_err()
    );
    assert!(
        after
            .verify_claim(&before, *refused.entrypoint_hash(), &committed)
            .is_err()
    );
    let mut altered = committed;
    altered.output = partial.output;
    assert!(after.verify_claim(&before, expected, &altered).is_err());
}

#[test]
fn stock_payout_checks_original_receipt_full_balance_and_all_rows() {
    let chain = NativeFinalityFixture::start_pq("stock-payout");
    let old = synthetic_award(chain.network_id());
    let claim = payment(&old, 0, 2);
    let mut paid = old.clone();
    paid.revision += 1;
    paid.payout_claims[0].remaining = Quantity::zero();
    paid.liability = 3_u32.into();
    verify_claim_transition(&old, &paid, &claim).unwrap();

    for change in [
        |s: &mut ReplayGameSessionV1| s.revision -= 1,
        |s: &mut ReplayGameSessionV1| s.revision += 1,
        |s: &mut ReplayGameSessionV1| s.phase = GamePhaseV1::Cancelled,
        |s: &mut ReplayGameSessionV1| s.verification_id = None,
        |s: &mut ReplayGameSessionV1| s.verification_id = Some(Hash::new(b"other receipt")),
        |s: &mut ReplayGameSessionV1| s.result.as_mut().unwrap().result.push(7),
        |s: &mut ReplayGameSessionV1| s.terminal_at_height = Some(3),
        |s: &mut ReplayGameSessionV1| s.payout_scale = 1,
        |s: &mut ReplayGameSessionV1| s.roster_hash = Hash::new(b"other roster"),
        |s: &mut ReplayGameSessionV1| s.participants.swap(0, 1),
        |s: &mut ReplayGameSessionV1| s.payout_claims.swap(0, 1),
        |s: &mut ReplayGameSessionV1| s.payout_claims.clear(),
        |s: &mut ReplayGameSessionV1| s.payout_claims[0].remaining = 1_u32.into(),
        |s: &mut ReplayGameSessionV1| s.payout_claims[1].amount = 4_u32.into(),
        |s: &mut ReplayGameSessionV1| s.liability = 4_u32.into(),
    ] {
        let mut altered = paid.clone();
        change(&mut altered);
        assert!(verify_claim_transition(&old, &altered, &claim).is_err());
    }
    for change in [
        |c: &mut ClaimGamePayoutV1| c.session_id = Hash::new(b"other session"),
        |c: &mut ClaimGamePayoutV1| c.slot = 1,
        |c: &mut ClaimGamePayoutV1| c.slot = 8,
        |c: &mut ClaimGamePayoutV1| c.destination = AccountId::new(key(90).public_key().clone()),
        |c: &mut ClaimGamePayoutV1| c.amount = Quantity::zero(),
        |c: &mut ClaimGamePayoutV1| c.amount = 1_u32.into(),
        |c: &mut ClaimGamePayoutV1| c.amount = 3_u32.into(),
    ] {
        let mut altered = claim.clone();
        change(&mut altered);
        assert!(verify_claim_transition(&old, &paid, &altered).is_err());
    }
    let mut wrong_total = old.clone();
    wrong_total.liability = 6_u32.into();
    assert!(verify_claim_transition(&wrong_total, &paid, &claim).is_err());
    let mut forged = old.clone();
    forged.payout_claims[0].amount = 4_u32.into();
    let mut forged_paid = paid.clone();
    forged_paid.payout_claims[0].amount = 4_u32.into();
    assert!(verify_claim_transition(&forged, &forged_paid, &claim).is_err());

    // Multiple partial claims on other slots can precede the selected payment.
    let mut concurrent = paid.clone();
    concurrent.revision += 2;
    concurrent.payout_claims[1].remaining = 1_u32.into();
    concurrent.liability = 1_u32.into();
    verify_claim_transition(&old, &concurrent, &claim).unwrap();
    concurrent.liability = Quantity::zero();
    concurrent.payout_claims[1].remaining = Quantity::zero();
    verify_claim_transition(&old, &concurrent, &claim).unwrap();
}

pub(super) fn started(network: NetworkId) -> ReplayGameSessionV1 {
    let mut row = forced_source(network, &[1]);
    row.phase = GamePhaseV1::Playing;
    row.next_tick = 0;
    row.epoch = 0;
    row.revision = 4;
    row.forced_batches.clear();
    row.transcript_anchors.clear();
    row.participants[1].dnf_at_tick = None;
    row.simulation_state = execution_proofs::initial_stock_state_v1(&row.manifest, 2).unwrap();
    row.dispute_root = replay_game_dispute_root_v1(&row);
    validate_stock_lobby_v1(&row).unwrap();
    row
}

#[test]
fn stock_entry_verifies_public_terms_and_disjoint_spending_and_play_keys() {
    let chain = NativeFinalityFixture::start_pq("stock-entry");
    let mut row = started(chain.network_id());
    assert!(stock_certificate_outcome_v1(&row).unwrap().is_none());
    row.phase = GamePhaseV1::Lobby;
    row.revision = 3;
    row.roster_hash = Hash::new([]);
    row.checkpoint = None;
    row.input_commitments.clear();
    row.input_reveals.clear();
    row.dispute_root = replay_game_dispute_root_v1(&row);
    // A lobby has no race state yet.
    assert!(validate_stock_lobby_v1(&row).is_err());
    row.simulation_state.clear();
    row.dispute_root = replay_game_dispute_root_v1(&row);
    validate_stock_lobby_v1(&row).unwrap();
    let mut bad = row.clone();
    bad.participants[0].input_key = key(33).public_key().clone();
    bad.dispute_root = replay_game_dispute_root_v1(&bad);
    assert!(validate_stock_lobby_v1(&bad).is_err());
    let mut bad = row.clone();
    bad.participants[0].application_data = vec![6];
    bad.dispute_root = replay_game_dispute_root_v1(&bad);
    assert!(validate_stock_lobby_v1(&bad).is_err());
    row.liability = Quantity::zero();
    row.dispute_root = replay_game_dispute_root_v1(&row);
    assert!(validate_stock_lobby_v1(&row).is_err());
}
