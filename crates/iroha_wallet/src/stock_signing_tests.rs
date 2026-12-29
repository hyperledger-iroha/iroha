//! Native Stock replays and local signing against synthetic, independently
//! certified World rows. These tests never submit a transaction.
use super::*;
use crate::stock::tests::{
    TestRow, advance, committed_at, forced_source, key, partially_paid, pq_verifier, snapshot,
};
use crate::{
    WalletNetwork,
    stock::{
        StockEvidenceV1, StockFinalityPolicyV1, StockHistoryPageV1, StockHistoryV1,
        StockObservationV1, StockPositionV1, StockSuccessorV1, StockTrustV1, tests::finality_keys,
    },
};
use iroha_core_privacy::execution_proofs;
use iroha_data_model::{
    block::{BlockSignatures, builder::BlockBuilder},
    isi::game::{SettleGameSessionV1, SettleStockSessionV1},
    sumeragi_finality::{
        SumeragiFinalityProof, pq::SumeragiPqVerifierV1, test_fixtures::NativeFinalityFixture,
    },
    transaction::Executable,
};
use iroha_model_base::chain::ChainId;
use iroha_version::codec::EncodeVersioned;
use norito::codec::Encode;
use std::cell::Cell;

const CHAIN: &str = "stock-finality";

struct CertifiedRow {
    row: ReplayGameSessionV1,
    world: TestRow,
    proof: SumeragiFinalityProof,
    verifier: SumeragiPqVerifierV1,
    trust: StockTrustV1,
    responses: [Vec<u8>; 3],
}

impl CertifiedRow {
    fn certify(
        chain: &mut NativeFinalityFixture,
        row: ReplayGameSessionV1,
        previous: Option<&Self>,
    ) -> Self {
        Self::try_certify(chain, row, previous).unwrap()
    }

    fn try_certify(
        chain: &mut NativeFinalityFixture,
        row: ReplayGameSessionV1,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let world = snapshot(&row);
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_with_world_root(block, world.root);
        let mut verifier =
            previous.map_or_else(|| pq_verifier(chain, &[]), |prior| prior.verifier.clone());
        advance(&mut verifier, &proof);
        let validators = proof
            .committee
            .iter()
            .enumerate()
            .map(|(i, member)| {
                (
                    member.public_key.clone(),
                    key(u8::try_from(i).unwrap()).public_key().clone(),
                )
            })
            .collect();
        let trust = StockTrustV1::from_pinned_roster(
            row.network_id,
            CHAIN.into(),
            world.schema_hash,
            2..=4,
            validators,
        )
        .unwrap();
        Self::try_from_cut(row, world, proof, verifier, trust)
    }

    fn from_cut(
        row: ReplayGameSessionV1,
        world: TestRow,
        proof: SumeragiFinalityProof,
        verifier: SumeragiPqVerifierV1,
        trust: StockTrustV1,
    ) -> Self {
        Self::try_from_cut(row, world, proof, verifier, trust).unwrap()
    }

    fn try_from_cut(
        row: ReplayGameSessionV1,
        world: TestRow,
        proof: SumeragiFinalityProof,
        verifier: SumeragiPqVerifierV1,
        trust: StockTrustV1,
    ) -> Result<Self> {
        let pending = trust.prepare(&verifier, &proof, &world, row.session_id, &row)?;
        let responses = [2, 0, 1].map(|slot| pending.publish_witness(slot, &key(slot)).unwrap());
        Ok(Self {
            row,
            world,
            proof,
            verifier,
            trust,
            responses,
        })
    }

    // Continue the same signed genesis and pinned epoch. Only the World
    // transition / execution success is synthetic in this wallet fixture.
    fn commit(
        &self,
        chain: &mut NativeFinalityFixture,
        row: ReplayGameSessionV1,
        tx: SignedTransaction,
    ) -> Self {
        let world = snapshot(&row);
        let mut header = chain.next_header();
        header.creation_time_ms = header
            .creation_time_ms
            .max(tx.creation_time().as_millis() as u64 + 1);
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(tx);
        let mut block = builder.build(BlockSignatures::default());
        NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
        let proof = chain.certify_with_world_root(block, world.root);
        let trust = StockTrustV1::from_pinned_roster(
            self.trust.network,
            self.trust.chain.clone(),
            self.trust.schema,
            self.trust.heights.clone(),
            self.trust.validators.clone(),
        )
        .unwrap();
        let mut verifier = self.verifier.clone();
        advance(&mut verifier, &proof);
        Self::from_cut(row, world, proof, verifier, trust)
    }

    fn read(&self) -> Result<VerifiedStockReadV1<'_>> {
        let mut collector = self
            .trust
            .prepare(
                &self.verifier,
                &self.proof,
                &self.world,
                self.row.session_id,
                &self.row,
            )?
            .collect_witnesses();
        for response in &self.responses {
            collector.accept(response)?;
        }
        collector.finish()
    }

    fn order(&self, wallet: &WalletInfo, action: StockActionV1) -> StockOrderV1 {
        StockOrderV1 {
            wallet: wallet.clone(),
            trust_profile: StockTrustProfileV1::Strict,
            session_id: self.row.session_id,
            revision: self.row.revision,
            xor_asset: self.row.asset_definition.clone(),
            max_fee: 1_u32.into(),
            sponsor: None,
            creation_time_ms: current_ms(),
            ttl_ms: 120_000,
            action,
        }
    }

    fn claim(&self) -> StockActionV1 {
        StockActionV1::Claim {
            slot: 0,
            owner: self.row.participants[0].account.clone(),
            amount: 2_u32.into(),
        }
    }
}

fn initial(
    chain: NativeFinalityFixture,
) -> (
    tempfile::TempDir,
    WalletStore,
    WalletInfo,
    NativeFinalityFixture,
    CertifiedRow,
) {
    let temporary = tempfile::tempdir().unwrap();
    let store = WalletStore::open(&temporary.path().join("wallets"), None).unwrap();
    let mut chain = chain;
    let context = WalletNetwork::new(
        chain.network_id(),
        ChainId::from(CHAIN),
        "http://127.0.0.1:8080/".parse().unwrap(),
        753,
    )
    .unwrap();
    let relayer = store.create_stock("relayer", &context).unwrap();
    let row = forced_source(chain.network_id(), &[1]);
    let before = CertifiedRow::certify(&mut chain, row, None);
    (temporary, store, relayer, chain, before)
}

fn current_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn fixture() -> (
    tempfile::TempDir,
    WalletStore,
    WalletInfo,
    CertifiedRow,
    CertifiedRow,
) {
    let (temporary, store, relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq_at(CHAIN, current_ms()));
    let paid = partially_paid(&before.row);
    let after = CertifiedRow::certify(&mut chain, paid, Some(&before));
    (temporary, store, relayer, before, after)
}

#[test]
fn stock_join_binds_each_signed_term_to_the_admitted_lobby() {
    use crate::stock::tests::synthetic_record;
    use iroha_data_model::{
        game::{
            GameParticipantV1, GamePayoutPolicyV1, GamePhaseV1, game_message_hash_v1,
            replay_game_dispute_root_v1,
        },
        isi::game::JoinGameSessionV1,
    };
    use iroha_model_base::domain::DomainId;

    let mut chain = NativeFinalityFixture::start_pq(CHAIN);
    let mut lobby = synthetic_record(chain.network_id());
    lobby.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    lobby.manifest_hash =
        game_message_hash_v1(&lobby.network_id, "session-manifest", &lobby.manifest);
    lobby.phase = GamePhaseV1::Lobby;
    lobby.stake = 3_u32.into();
    lobby.roster_hash = Hash::new([]);
    lobby.revision = 1;
    lobby.epoch = 0;
    lobby.next_tick = 0;
    lobby.dispute_root = replay_game_dispute_root_v1(&lobby);
    let source = CertifiedRow::certify(&mut chain, lobby, None);
    let lobby = &source.row;
    let before = source.read().unwrap();

    let signer = key(32);
    let account = AccountId::new(signer.public_key().clone());
    let join = JoinGameSessionV1 {
        session_id: lobby.session_id,
        input_key: key(16).public_key().clone(),
        application_data: vec![0],
        resources: vec![],
        invitation: None,
        expected_manifest_hash: lobby.manifest_hash,
        expected_asset_definition: lobby.asset_definition.clone(),
        expected_stake: lobby.stake.clone(),
    };
    let mut admitted = lobby.clone();
    admitted.participants.push(GameParticipantV1 {
        account: account.clone(),
        input_key: join.input_key.clone(),
        application_data: join.application_data.clone(),
        dnf_at_tick: None,
    });
    admitted.liability = lobby.stake.clone();
    admitted.revision += 1;
    admitted.dispute_root = replay_game_dispute_root_v1(&admitted);

    // Certify each alternative on a fresh copy of the same prefix. Even a
    // successful receipt cannot authorize different terms for this row.
    let check = |instruction: JoinGameSessionV1| {
        let mut tx = TransactionBuilder::new(
            lobby.network_id,
            account.clone(),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(Duration::from_millis(
            chain.next_header().creation_time_ms - 1,
        ));
        let signed = tx
            .with_instructions([instruction])
            .sign(signer.private_key());
        let result = source.commit(&mut chain.clone(), admitted.clone(), signed);
        let after = result.read().unwrap();
        let committed = committed_at(&after, 0);
        after.verify_entry(&before, *committed.entrypoint_hash(), &committed)
    };
    check(join.clone()).unwrap();
    let mut wrong_manifest = join.clone();
    wrong_manifest.expected_manifest_hash = Hash::new(b"another manifest");
    let mut wrong_asset = join.clone();
    wrong_asset.expected_asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("other", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let mut wrong_stake = join;
    wrong_stake.expected_stake = 4_u32.into();
    for changed in [wrong_manifest, wrong_asset, wrong_stake] {
        assert_eq!(
            check(changed).unwrap_err().to_string(),
            "unexpected Stock admission"
        );
    }
}

#[test]
fn stock_receipt_requires_the_distinct_signed_replay_instruction() {
    use iroha_crypto::Signature;
    use iroha_data_model::{
        game::{
            GamePhaseV1, GameSlotSignatureV1, SignedGameCheckpointV1, SignedStockCheckpointV1,
            replay_game_dispute_root_v1, stock::stock_checkpoint_message_v1,
        },
        isi::{
            InstructionBox,
            game::{CommitGameCheckpointV1, CommitStockCheckpointV1},
        },
    };
    let mut chain = NativeFinalityFixture::start_pq(CHAIN);
    let started = crate::stock::tests::started(chain.network_id());
    let source = CertifiedRow::certify(&mut chain, started, None);
    let before = source.read().unwrap();
    let row = &source.row;
    let joint = |ticks: u32| {
        let replay = [1, 0].repeat(ticks as usize);
        let mut signed = SignedStockCheckpointV1 {
            checkpoint: execution_proofs::derive_stock_checkpoint_v1(row, &replay).unwrap(),
            signatures: vec![],
            replay,
        };
        let message = stock_checkpoint_message_v1(row, &signed);
        signed.signatures = (0..2_u8)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(key(16 + slot).private_key(), &message),
            })
            .collect();
        signed
    };
    // Published controls leave a race in play. Its record must stay readable, or no
    // wallet could approve the next step.
    let mut published = row.clone();
    published.revision += 1;
    published.next_tick = 60;
    published.checkpoint = Some(joint(60));
    published.simulation_state =
        execution_proofs::accept_stock_checkpoint_v1(row, published.checkpoint.as_ref().unwrap())
            .unwrap();
    published.dispute_root = replay_game_dispute_root_v1(&published);
    let read = CertifiedRow::certify(&mut chain.clone(), published.clone(), Some(&source));
    assert!(read.read().unwrap().settlement.is_none());
    published.checkpoint.as_mut().unwrap().signatures.pop();
    published.dispute_root = replay_game_dispute_root_v1(&published);
    // A witness refuses to attest the same record without every driver's signature.
    assert!(CertifiedRow::try_certify(&mut chain.clone(), published, Some(&source)).is_err());

    let signed = joint(row.manifest.max_ticks);
    let mut terminal = row.clone();
    terminal.phase = GamePhaseV1::AwaitingProof;
    terminal.revision += 1;
    terminal.next_tick = signed.checkpoint.tick;
    terminal.checkpoint = Some(signed.clone());
    terminal.simulation_state = execution_proofs::accept_stock_checkpoint_v1(row, &signed).unwrap();
    terminal.dispute_root = replay_game_dispute_root_v1(&terminal);
    let outcome = crate::stock::stock_certificate_outcome_v1(&terminal).unwrap();
    assert_eq!(outcome.unwrap().winner_slots, [0]);

    let check = |instruction: InstructionBox| {
        let signer = key(32);
        let mut tx = TransactionBuilder::new(
            row.network_id,
            row.participants[0].account.clone(),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(Duration::from_millis(
            chain.next_header().creation_time_ms - 1,
        ));
        let tx = tx
            .with_instructions([instruction])
            .sign(signer.private_key());
        let result = source.commit(&mut chain.clone(), terminal.clone(), tx);
        let after = result.read().unwrap();
        let committed = committed_at(&after, 0);
        let hash = *committed.entrypoint_hash();
        if after.verify_recovery(&before, hash, &committed)? {
            return Ok(());
        }
        after.verify_entry(&before, hash, &committed)
    };
    let ordinary = SignedGameCheckpointV1 {
        checkpoint: signed.checkpoint,
        signatures: signed.signatures.clone(),
    };
    check(CommitStockCheckpointV1::new(row.session_id, signed, None).into()).unwrap();
    let error =
        check(CommitGameCheckpointV1::new(row.session_id, ordinary, None).into()).unwrap_err();
    assert_eq!(error.to_string(), "unexpected Stock instruction");
}

#[test]
fn stock_signs_only_the_replayed_settlement_and_remaining_owner_claim() {
    let (_temporary, store, relayer, before, after) = fixture();
    for (view, action, height) in [
        (&before, StockActionV1::Settle, 2),
        (&after, after.claim(), 3),
    ] {
        let order = view.order(&relayer, action);
        let (builder, _, _) = builder_for(&order, &view.read().unwrap()).unwrap();
        let requested = builder.encode_payload();
        let reads = Cell::new(0);
        let confirmed = Cell::new(false);
        let signed = store
            .approve_stock(
                &order,
                &requested,
                || {
                    assert_eq!(confirmed.get(), reads.get() > 0);
                    reads.set(reads.get() + 1);
                    view.read()
                },
                |review| {
                    assert_eq!(reads.get(), 1);
                    assert_eq!(review.height, height);
                    assert_eq!(review.order.trust_profile, StockTrustProfileV1::Strict);
                    assert_eq!(review.order.action, order.action);
                    assert_eq!(review.payload_hash, builder.payload_hash());
                    assert_eq!(review.session, &view.row);
                    assert_eq!(review.outcome.winner_slots, [0]);
                    assert_eq!(review.awards, &[Quantity::from(6_u32), Quantity::zero()]);
                    confirmed.set(true);
                    Ok(Some(review.payload_hash))
                },
            )
            .unwrap();
        assert!(confirmed.get());
        assert_eq!(reads.get(), 3);
        signed.verify_signature().unwrap();
        assert_eq!(signed.payload().encode(), requested);
        assert_eq!(
            signed.authority().single_key_algorithm(),
            Ok(Algorithm::MlDsa)
        );
        assert!(
            view.row
                .participants
                .iter()
                .all(|p| p.account != *signed.authority())
        );
        let Executable::Instructions(instructions) = signed.instructions() else {
            panic!("expected a direct Stock instruction")
        };
        assert_eq!(instructions.len(), 1);
        let instruction = instructions[0].as_any();
        match order.action {
            StockActionV1::Settle => {
                let settle = instruction.downcast_ref::<SettleStockSessionV1>().unwrap();
                execution_proofs::verify_stock_settlement_v1(
                    &view.row,
                    &settle.proof,
                    &settle.outcome,
                )
                .unwrap();
            }
            StockActionV1::Claim {
                owner,
                amount,
                slot,
            } => {
                let claim = instruction.downcast_ref::<ClaimGamePayoutV1>().unwrap();
                assert_eq!(claim.destination, owner);
                assert_eq!(claim.amount, amount);
                assert_eq!(claim.slot, slot);
                assert_eq!(claim.session_id, view.row.session_id);
            }
        }
    }
}

#[test]
fn stock_never_prompts_for_different_bytes_terms_or_operation() {
    let (_temporary, store, relayer, before, after) = fixture();
    let order = before.order(&relayer, StockActionV1::Settle);
    let read = before.read().unwrap();
    let builder = builder_for(&order, &read).unwrap().0;
    let payload = builder.encode_payload();
    let settle = read.settlement.as_ref().unwrap();
    let wrong_instruction = builder
        .with_instructions([SettleGameSessionV1::new(
            settle.session_id,
            settle.proof.clone(),
            settle.outcome.clone(),
        )])
        .encode_payload();
    let mut wrong_asset = order.clone();
    wrong_asset.xor_asset = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("session", "universal").unwrap(),
        "other".parse().unwrap(),
    );
    assert!(wrong_asset.require_scope(&read).is_err());
    let mut appended = payload.clone();
    appended.push(0);
    let mut altered = payload.clone();
    altered[0] ^= 1;
    let reject = |order: &StockOrderV1, bytes: &[u8], view: &CertifiedRow| {
        let result = store.approve_stock(
            order,
            bytes,
            || view.read(),
            |_| panic!("invalid payload reached confirmation"),
        );
        assert!(result.is_err());
    };
    reject(&order, &appended, &before);
    reject(&order, &altered, &before);
    reject(&order, &wrong_instruction, &before);
    reject(&wrong_asset, &payload, &before);
    let mut changed = order.clone();
    changed.max_fee = 2_u32.into();
    reject(&changed, &payload, &before);
    reject(&before.order(&relayer, before.claim()), &payload, &before);
    reject(
        &after.order(&relayer, StockActionV1::Settle),
        &payload,
        &after,
    );
    for (slot, owner, amount) in [(0, 0, 1_u32), (0, 0, 6), (0, 1, 2), (1, 1, 2)] {
        let action = StockActionV1::Claim {
            slot,
            owner: after.row.participants[owner].account.clone(),
            amount: amount.into(),
        };
        let claim = after.order(&relayer, action);
        assert!(builder_for(&claim, &after.read().unwrap()).is_err());
    }
}

#[test]
fn stock_sponsor_is_an_exact_local_choice_for_settlement_and_claim() {
    use iroha_data_model::nexus::{FeeSponsorProgramId, FeeSponsorProgramRevisionKey};

    let (_temporary, store, relayer, before, after) = fixture();
    let program = |revision| {
        FeeSponsorProgramRevisionKey::new(
            FeeSponsorProgramId::new(
                before.row.participants[1].account.clone(),
                "sora_cars".parse().unwrap(),
            ),
            revision,
        )
    };
    for (cut, action) in [(&before, StockActionV1::Settle), (&after, after.claim())] {
        let own = cut.order(&relayer, action);
        let mut sponsored = own.clone();
        sponsored.sponsor = Some(program(3));
        let payload = |order: &StockOrderV1| {
            builder_for(order, &cut.read().unwrap())
                .unwrap()
                .0
                .encode_payload()
        };
        let approve = |order: &StockOrderV1, requested: &[u8]| {
            store.approve_stock(
                order,
                requested,
                || cut.read(),
                |review| {
                    assert_eq!(review.order.sponsor, order.sponsor);
                    Ok(Some(review.payload_hash))
                },
            )
        };

        // The wallet still pays by default.
        let signed = approve(&own, &payload(&own)).unwrap();
        assert!(signed.fee_payment_intent().sponsor_program().is_none());
        let signed = approve(&sponsored, &payload(&sponsored)).unwrap();
        let intent = signed.fee_payment_intent();
        assert_eq!(intent.sponsor_program(), Some((&program(3).program_id, 3)));
        assert_eq!(intent.charge_limits().len(), 1);
        assert_eq!(intent.charge_limits()[0].max_amount, own.max_fee);

        // A request cannot change the payer, the program or its revision.
        let mut other = sponsored.clone();
        other.sponsor = Some(program(4));
        for (order, requested) in [(&own, &sponsored), (&sponsored, &own), (&sponsored, &other)] {
            let error = approve(order, &payload(requested)).err().unwrap();
            assert!(error.to_string().contains("payload differs"));
        }
        other.sponsor = Some(program(0));
        assert!(builder_for(&other, &cut.read().unwrap()).is_err());
    }
}

#[test]
fn stock_order_requires_the_selected_trust_profile_on_every_read() {
    let (_temporary, store, relayer, before, _) = fixture();
    let mut order = before.order(&relayer, StockActionV1::Settle);
    let payload = builder_for(&order, &before.read().unwrap())
        .unwrap()
        .0
        .encode_payload();

    for mismatch in 1..=3 {
        let mut reads = 0;
        let error = store
            .approve_stock(
                &order,
                &payload,
                || {
                    reads += 1;
                    let mut read = before.read()?;
                    if reads == mismatch {
                        // Isolate the policy check from the network and payload checks.
                        read.trust_profile = StockTrustProfileV1::TairaTestnet;
                    }
                    Ok(read)
                },
                |review| {
                    assert_ne!(mismatch, 1, "unselected profile reached confirmation");
                    Ok(Some(review.payload_hash))
                },
            )
            .err()
            .expect("unselected trust profile");
        assert!(error.to_string().contains("trust profile"));
        assert_eq!(reads, mismatch);
    }

    order.trust_profile = StockTrustProfileV1::TairaTestnet;
    let mut read = before.read().unwrap();
    assert!(
        order
            .require_scope(&read)
            .unwrap_err()
            .to_string()
            .contains("trust profile")
    );
    read.trust_profile = StockTrustProfileV1::TairaTestnet;
    assert!(
        order
            .require_scope(&read)
            .unwrap_err()
            .to_string()
            .contains("Taira network prefix")
    );
    order.wallet.network.chain_discriminant = 369;
    assert!(
        order
            .require_scope(&read)
            .unwrap_err()
            .to_string()
            .contains("canonical XOR")
    );
}

#[test]
fn stock_signing_clock_accepts_only_the_inclusive_desktop_window() {
    for (block, allowed) in [
        (39_999, false),
        (40_000, true),
        (105_000, true),
        (105_001, false),
    ] {
        assert_eq!(require_fresh_tip(block, 100_000).is_ok(), allowed);
    }
    assert!(require_fresh_tip(u64::MAX, 0).is_err());
    assert!(require_fresh_tip(0, u128::MAX).is_err());
    assert!(require_fresh_tip(u64::MAX, u128::from(u64::MAX)).is_ok());
}

#[test]
fn stock_historical_tip_remains_readable_but_cannot_authorize_a_new_fee() {
    let (_temporary, store, relayer, _chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    assert_eq!(before.read().unwrap().block.height(), 2);
    let order = before.order(&relayer, StockActionV1::Settle);
    let error = store
        .approve_stock(
            &order,
            &[],
            || before.read(),
            |_| panic!("historical row reached consent"),
        )
        .err()
        .expect("stale approval");
    assert!(error.to_string().contains("stale or future Stock decision"));
}

#[test]
fn stock_last_witness_height_allows_reading_but_never_prompts_for_a_new_payment() {
    let (_temporary, store, relayer, mut before, mut after) = fixture();
    let claim = after.claim();
    for (view, action, height) in [
        (&mut before, StockActionV1::Settle, 2),
        (&mut after, claim, 3),
    ] {
        let order = view.order(&relayer, action);
        let payload = builder_for(&order, &view.read().unwrap())
            .unwrap()
            .0
            .encode_payload();
        view.trust.heights = 2..=height;
        assert_eq!(view.read().unwrap().block.height(), height);
        let error = store
            .approve_stock(
                &order,
                &payload,
                || view.read(),
                |_| panic!("no verifiable receipt"),
            )
            .err()
            .expect("exhausted witness interval");
        assert!(error.to_string().contains("later execution receipt"));
    }
}

#[test]
fn stock_refusal_wrong_digest_and_expiry_never_release_a_signature() {
    let (_temporary, store, relayer, before, _) = fixture();
    let order = before.order(&relayer, StockActionV1::Settle);
    let payload = builder_for(&order, &before.read().unwrap())
        .unwrap()
        .0
        .encode_payload();
    for answer in [None, Some(Hash::new(b"another request"))] {
        let reads = Cell::new(0);
        let result = store.approve_stock(
            &order,
            &payload,
            || {
                reads.set(reads.get() + 1);
                before.read()
            },
            |_| Ok(answer),
        );
        assert!(result.is_err());
        assert_eq!(reads.get(), 1);
    }
    for (creation_time_ms, ttl_ms) in [(0, 1), (order.creation_time_ms, 120_001), (u64::MAX, 1)] {
        let expired = StockOrderV1 {
            creation_time_ms,
            ttl_ms,
            ..order.clone()
        };
        assert!(
            store
                .approve_stock(
                    &expired,
                    &payload,
                    || panic!("expired request read ledger state"),
                    |_| panic!("expired request reached confirmation"),
                )
                .is_err()
        );
    }
}

#[test]
fn stock_refreshes_after_confirmation_and_before_releasing_a_signature() {
    let (_temporary, store, relayer, before, after) = fixture();
    let order = before.order(&relayer, StockActionV1::Settle);
    let payload = builder_for(&order, &before.read().unwrap())
        .unwrap()
        .0
        .encode_payload();
    for change_at in [2, 3] {
        let reads = Cell::new(0);
        let confirmed = Cell::new(false);
        let result = store.approve_stock(
            &order,
            &payload,
            || {
                reads.set(reads.get() + 1);
                if reads.get() == change_at {
                    assert!(confirmed.get());
                    after.read()
                } else {
                    before.read()
                }
            },
            |review| {
                confirmed.set(true);
                Ok(Some(review.payload_hash))
            },
        );
        assert!(result.is_err());
        assert!(confirmed.get());
        assert_eq!(reads.get(), change_at);
    }
}

fn evidence_for(
    chain: &NativeFinalityFixture,
    cuts: &[&CertifiedRow],
) -> (StockFinalityPolicyV1, StockEvidenceV1) {
    let cut = cuts.last().unwrap();
    let pins = StockFinalityPolicyV1 {
        genesis: chain.genesis().encode_wire().unwrap(),
        network: chain.network_id(),
        chain: chain.chain_id().to_owned(),
        initial: chain.genesis_proof().committee.clone(),
        initial_keys: finality_keys(chain),
        schema: cut.trust.schema,
        first: 2,
        last: 4,
        witnesses: cut.trust.validators.clone(),
    };
    let mut verifier = pq_verifier(chain, &[]);
    let successors = cuts
        .iter()
        .map(|cert| StockSuccessorV1 {
            proof: cert.proof.clone(),
            next_keys: None,
            votes: advance(&mut verifier, &cert.proof),
            beacon: None,
        })
        .collect();
    let evidence = StockEvidenceV1 {
        genesis: chain.genesis_proof().clone(),
        successors,
        session: cut.row.clone(),
        membership: cut.world.row.clone(),
        responses: cut.responses.to_vec(),
    };
    (pins, evidence)
}

#[test]
fn stock_rejects_bls_epoch_selection_before_the_first_boundary() {
    let (_temporary, _store, _relayer, chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let (mut pins, _) = evidence_for(&chain, &[&before]);
    let mut mixed = NativeFinalityFixture::start_mldsa_npos(CHAIN);
    assert_eq!(mixed.genesis_proof().committee, pins.initial);
    pins.genesis = mixed.genesis().encode_wire().unwrap();
    pins.network = mixed.network_id();
    let error = StockHistoryV1::new(
        &norito::encode_canonical(&pins).unwrap(),
        pins.network,
        None,
    )
    .err()
    .expect("the signed NPoS mode must exclude this deployment at installation");
    assert!(error.to_string().contains("BLS beacon"));

    // A caller can supply a generic verifier directly to the witness producer.
    // Give it a real authenticated successor under the mixed deployment.
    let row = forced_source(mixed.network_id(), &[1]);
    let world = snapshot(&row);
    let block = mixed.block_with_submitted_work(mixed.next_header());
    let proof = mixed.certify_with_world_root(block, world.root);
    let verifier = pq_verifier(&mixed, &[&proof]);
    let trust = StockTrustV1::from_pinned_roster(
        pins.network,
        pins.chain,
        pins.schema,
        pins.first..=pins.last,
        pins.witnesses,
    )
    .unwrap();
    let error = trust
        .prepare(&verifier, &proof, &world, row.session_id, &row)
        .err()
        .expect("a standalone witness must enforce the same policy");
    assert!(error.to_string().contains("BLS beacon"));
}

#[test]
fn stock_policy_refuses_reused_keys_before_accepting_any_history() {
    let (_temporary, _store, _relayer, chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let (pins, _) = evidence_for(&chain, &[&before]);
    let authority = chain
        .genesis()
        .external_transactions()
        .next()
        .unwrap()
        .bound_authority_witness()
        .unwrap()
        .view()
        .single_public_key()
        .unwrap();
    let install = |policy: &StockFinalityPolicyV1| {
        StockHistoryV1::new(
            &norito::encode_canonical(policy).unwrap(),
            chain.network_id(),
            None,
        )
    };
    assert_eq!(install(&pins).unwrap().height(), 0);
    let mut wrong = pins.clone();
    wrong.initial_keys[1] = authority.clone();
    assert!(install(&wrong).is_err());
    let mut wrong = pins.clone();
    wrong.witnesses[2].1 = authority.clone();
    assert!(install(&wrong).is_err());
    let mut wrong = pins.clone();
    wrong.witnesses[0].0 = authority;
    assert!(install(&wrong).is_err());
    let mut wrong = pins.clone();
    wrong.initial_keys[0] = pins.initial[3].public_key.clone();
    assert!(install(&wrong).is_err());
    let mut wrong = pins.clone();
    wrong.witnesses[2].1 = pins.initial_keys[1].clone();
    assert!(install(&wrong).is_err());
    let mut wrong = pins.clone();
    // Keep each pair internally distinct while reusing an earlier validator.
    wrong.witnesses[0].0 = key(51).public_key().clone();
    wrong.witnesses[1].1 = pins.initial[0].public_key.clone();
    assert!(install(&wrong).is_err());
}

#[test]
fn stock_handoff_roles_allow_different_committees_without_reassigning_pinned_keys() {
    let (_temporary, _store, _relayer, chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let authority = chain
        .genesis()
        .external_transactions()
        .next()
        .unwrap()
        .bound_authority_witness()
        .unwrap()
        .view()
        .single_public_key()
        .unwrap();
    // Exercise the role check on a seven-seat candidate, independent of
    // the native schedule and certificate checks that authenticate a handoff.
    let native: Vec<_> = (10..17).map(|i| key(i).public_key().clone()).collect();
    let execution: Vec<_> = (20..27).map(|i| key(i).public_key().clone()).collect();
    let trust = &before.trust;
    trust
        .check_roles(&authority, native.iter(), &execution)
        .unwrap();
    assert!(!trust.matches_roster(native.iter()));
    assert!(
        trust
            .check_roles(&authority, native.iter(), &execution[..4])
            .is_err()
    );
    assert!(
        trust
            .check_roles(&authority, native[..5].iter(), &execution[..5])
            .is_err()
    );
    let (validator, witness) = &trust.validators[0];
    for forbidden in [&authority, validator, witness, &native[4]] {
        let mut wrong = execution.clone();
        wrong[3] = forbidden.clone();
        assert!(
            trust
                .check_roles(&authority, native.iter(), &wrong)
                .is_err()
        );
    }
    for forbidden in [&authority, witness, &execution[5]] {
        let mut wrong = native.clone();
        wrong[6] = forbidden.clone();
        assert!(
            trust
                .check_roles(&authority, wrong.iter(), &execution)
                .is_err()
        );
    }
}

#[test]
fn stock_history_checks_the_pinned_roster_only_at_eligible_heights_and_rejects_pages_atomically() {
    let (_temporary, _store, _relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let after = CertifiedRow::certify(&mut chain, partially_paid(&before.row), Some(&before));
    let (mut pins, evidence) = evidence_for(&chain, &[&before, &after]);
    pins.first = 3;
    pins.witnesses.swap(0, 1);
    let mut history = StockHistoryV1::new(
        &norito::encode_canonical(&pins).unwrap(),
        chain.network_id(),
        None,
    )
    .unwrap();
    let whole = evidence.history_pages(3).unwrap();
    assert!(history.advance(&whole[0], 3).is_err());
    assert_eq!(history.height(), 0);
    let pages = evidence.history_pages(2).unwrap();
    assert_eq!(history.advance(&pages[0], 2).unwrap(), 2);
    assert!(history.advance(&pages[1], 3).is_err());
    assert_eq!(history.height(), 2);
}

#[test]
fn stock_history_rejects_incomplete_or_divergent_pages_without_mutating_its_prefix() {
    let (_temporary, _store, _relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let after = CertifiedRow::certify(&mut chain, partially_paid(&before.row), Some(&before));
    let (pins, evidence) = evidence_for(&chain, &[&before, &after]);
    let policy = norito::encode_canonical(&pins).unwrap();
    let network = chain.network_id();
    let id = before.row.session_id;
    let prior = StockPositionV1 {
        height: 2,
        digest: *before.verifier.tip_digest().unwrap(),
    };
    let expected = StockPositionV1 {
        height: 3,
        digest: *after.verifier.tip_digest().unwrap(),
    };
    let observation = evidence.observation_bytes().unwrap();
    let pages = evidence.history_pages(1).unwrap();
    assert_eq!(pages.len(), 3);
    assert!(evidence.history_pages(0).is_err());
    assert!(
        evidence
            .history_pages(StockHistoryPageV1::MAX_DECISIONS + 1)
            .is_err()
    );
    let whole = &evidence.history_pages(3).unwrap()[0];
    let split = evidence.history_pages(2).unwrap();
    assert_eq!(split.len(), 2);
    assert_eq!(split[1], pages[2]);
    let mut reader = StockHistoryV1::new(&policy, network, Some(prior)).unwrap();
    assert_eq!(reader.witness_heights(), pins.first..=pins.last);
    assert_eq!(reader.clone().witness_heights(), pins.first..=pins.last);
    assert_eq!(reader.height(), 0);
    assert!(reader.advance(&pages[1], 3).is_err());
    assert!(reader.advance(whole, 2).is_err());
    assert!(reader.advance(whole, pins.last + 1).is_err());
    assert!(reader.advance(&observation, 3).is_err());
    let mut trailing = whole.clone();
    trailing.push(0);
    assert!(reader.advance(&trailing, 3).is_err());
    let empty = StockHistoryPageV1 {
        genesis: None,
        successors: vec![],
    };
    assert!(empty.encode_frame().is_err());
    assert!(
        reader
            .advance(&norito::encode_canonical(&empty).unwrap(), 3)
            .is_err()
    );
    let mut bad = StockHistoryPageV1 {
        genesis: Some(evidence.genesis.clone()),
        successors: evidence.successors.clone(),
    };
    assert_eq!(bad.encode_frame().unwrap(), *whole);
    bad.successors[1].votes.pop();
    assert!(reader.advance(&bad.encode_frame().unwrap(), 3).is_err());
    assert_eq!(reader.height(), 0);
    assert_eq!(reader.advance(&pages[0], 3).unwrap(), 1);
    assert!(reader.authenticate(&observation, id).is_err());
    assert!(reader.advance(&pages[0], 3).is_err());
    assert!(reader.advance(&pages[2], 3).is_err());
    bad.genesis = None;
    assert!(reader.advance(&bad.encode_frame().unwrap(), 3).is_err());
    bad.successors = evidence.successors.clone();
    bad.successors[1].next_keys = Some(pins.initial_keys.clone());
    assert!(reader.advance(&bad.encode_frame().unwrap(), 3).is_err());
    assert_eq!(reader.height(), 1);
    assert_eq!(reader.advance(&pages[1], 2).unwrap(), 2);
    assert!(reader.authenticate(&observation, id).is_err());
    assert!(reader.advance(&pages[1], 3).is_err());
    assert_eq!(reader.advance(&pages[2], 3).unwrap(), 3);
    assert!(
        reader
            .authenticate(&observation, Hash::new(b"other session"))
            .is_err()
    );
    assert!(reader.authenticate(whole, id).is_err());
    let mut altered = StockObservationV1 {
        session: evidence.session.clone(),
        membership: evidence.membership.clone(),
        responses: evidence.responses.clone(),
    };
    assert_eq!(altered.encode_frame().unwrap(), observation);
    altered.responses.swap(2, 1);
    altered.responses[0] = altered.responses[1].clone();
    assert!(
        reader
            .authenticate(&altered.encode_frame().unwrap(), id)
            .is_err()
    );
    altered.responses = evidence.responses.clone();
    altered.session.revision += 1;
    assert!(
        reader
            .authenticate(&altered.encode_frame().unwrap(), id)
            .is_err()
    );
    let outcome = reader.authenticate(&observation, id).unwrap();
    assert_eq!(outcome.tip, expected);
    assert_eq!(outcome.session.encode(), after.row.encode());

    let mut wrong = StockHistoryV1::new(
        &policy,
        network,
        Some(StockPositionV1 {
            digest: [0; 48],
            ..prior
        }),
    )
    .unwrap();
    assert!(wrong.advance(whole, 3).is_err());
    assert_eq!(wrong.height(), 0);
    for height in [0, 1, pins.last + 1] {
        assert!(
            StockHistoryV1::new(&policy, network, Some(StockPositionV1 { height, ..prior }))
                .is_err()
        );
    }
    let mut catching_up = StockHistoryV1::new(&policy, network, Some(expected)).unwrap();
    let (_, old) = evidence_for(&chain, &[&before]);
    catching_up.advance(&split[0], 3).unwrap();
    assert!(
        catching_up
            .authenticate(&old.observation_bytes().unwrap(), id)
            .is_err()
    );
    catching_up.advance(&split[1], 3).unwrap();
    assert_eq!(
        catching_up.authenticate(&observation, id).unwrap().tip,
        expected
    );
}

#[test]
fn stock_opening_requires_a_fresh_block_even_after_review_is_cleared() {
    use iroha_data_model::{
        game::{
            GamePayoutPolicyV1, GamePhaseV1, game_message_hash_v1, replay_game_dispute_root_v1,
        },
        isi::game::OpenGameSessionV1,
    };
    let mut chain = NativeFinalityFixture::start_pq(CHAIN);
    let network = chain.network_id();
    let mut row = crate::stock::tests::synthetic_record(network);
    let id = row.session_id;
    row.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    row.manifest_hash = game_message_hash_v1(&network, "session-manifest", &row.manifest);
    row.stake = 3_u32.into();
    row.phase = GamePhaseV1::Lobby;
    row.revision = 1;
    row.epoch = 0;
    row.next_tick = 0;
    row.deadline_height = 100;
    row.roster_hash = Hash::new([]);
    row.dispute_root = replay_game_dispute_root_v1(&row);
    let author = key(77);
    let mut builder = TransactionBuilder::new(
        network,
        AccountId::new(author.public_key().clone()),
        FeePaymentIntent::authority(vec![], None),
    );
    let header = chain.next_header();
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let tx = builder
        .with_instructions([OpenGameSessionV1::new(
            id,
            row.manifest.clone(),
            row.asset_definition.clone(),
            row.stake.clone(),
            row.deadline_height,
        )])
        .sign(author.private_key());
    let hash = tx.hash_as_entrypoint();
    let mut block = BlockBuilder::new(header);
    block.push_transaction(tx);
    let mut block = block.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
    let world = snapshot(&row);
    let proof = chain.certify_with_world_root(block, world.root);
    let verifier = pq_verifier(&chain, &[&proof]);
    let trust = StockTrustV1::from_pinned_roster(
        network,
        CHAIN.into(),
        world.schema_hash,
        2..=4,
        proof
            .committee
            .iter()
            .enumerate()
            .map(|(i, member)| {
                (
                    member.public_key.clone(),
                    key(u8::try_from(i).unwrap()).public_key().clone(),
                )
            })
            .collect(),
    )
    .unwrap();
    let opened = CertifiedRow::from_cut(row, world, proof, verifier, trust);
    let (pins, evidence) = evidence_for(&chain, &[&opened]);
    let policy = norito::encode_canonical(&pins).unwrap();
    let page = &evidence.history_pages(2).unwrap()[0];
    let observation = evidence.observation_bytes().unwrap();
    let mut history = StockHistoryV1::new(&policy, network, None).unwrap();
    history.advance(page, 2).unwrap();
    let mut reviewed = history.clone();
    reviewed.review(&observation, id).unwrap();
    assert!(reviewed.receipt(&observation, id, hash, true).is_err());
    reviewed.clear_review();
    assert!(reviewed.receipt(&observation, id, hash, true).is_err());
    assert!(history.receipt(&observation, id, hash, false).is_err());
    let receipt = history.receipt(&observation, id, hash, true).unwrap();
    assert_eq!(receipt.session.encode(), opened.row.encode());
    assert!(history.receipt(&observation, id, hash, true).is_err());
    let mut restarted = StockHistoryV1::new(&policy, network, Some(receipt.tip)).unwrap();
    restarted.advance(page, 2).unwrap();
    assert!(restarted.receipt(&observation, id, hash, true).is_err());
}

#[test]
fn stock_external_evidence_requires_exact_position_policy_and_both_quorums() {
    let (_temporary, _store, _relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let after = CertifiedRow::certify(&mut chain, partially_paid(&before.row), Some(&before));
    let (pins, evidence) = evidence_for(&chain, &[&before, &after]);
    let check = |anchors: &StockFinalityPolicyV1, cut: &StockEvidenceV1, position| {
        StockFinalityPolicyV1::read(
            &norito::encode_canonical(anchors).unwrap(),
            &norito::encode_canonical(cut).unwrap(),
            chain.network_id(),
            before.row.session_id,
            position,
        )
    };
    let position = StockPositionV1 {
        height: 2,
        digest: *before.verifier.tip_digest().unwrap(),
    };
    let ok = check(&pins, &evidence, Some(position)).unwrap();
    assert_eq!(ok.tip.height, 3);
    assert_eq!(ok.session.encode(), after.row.encode());
    assert!(
        check(
            &pins,
            &evidence,
            Some(StockPositionV1 {
                height: 4,
                ..position
            })
        )
        .is_err()
    );
    assert!(
        check(
            &pins,
            &evidence,
            Some(StockPositionV1 {
                digest: [0; 48],
                ..position
            })
        )
        .is_err()
    );
    let mut wrong = pins.clone();
    wrong.initial_keys.swap(0, 1);
    assert!(check(&wrong, &evidence, None).is_err());
    let mut wrong = pins.clone();
    wrong.witnesses[0].1 = wrong.initial_keys[0].clone();
    assert!(check(&wrong, &evidence, None).is_err());
    let mut wrong = pins.clone();
    wrong.schema =
        crate::stock::StockStatePolicyV1::World(iroha_crypto::Hash::new(b"wrong profile"));
    assert!(check(&wrong, &evidence, None).is_err());
    let mut altered = evidence.clone();
    altered.successors[0].votes.pop();
    assert!(check(&pins, &altered, None).is_err());
    let mut altered = evidence.clone();
    altered.responses.pop();
    assert!(check(&pins, &altered, None).is_err());
    let mut altered = evidence.clone();
    altered.session.revision += 1;
    assert!(check(&pins, &altered, None).is_err());
    let mut altered = evidence.clone();
    altered.membership = before.world.row.clone();
    assert!(check(&pins, &altered, None).is_err());
}

#[test]
fn stock_wallet_authenticates_its_own_relay_and_full_payout_at_successive_heights() {
    relay_and_payout_vector(1_u32.into());
}

#[test]
fn stock_wallet_authenticates_fee_capped_relay_and_full_payout() {
    relay_and_payout_vector("0.0125".parse().unwrap());
}

fn relay_and_payout_vector(max_fee: Quantity) {
    // This vector also exercises the desktop wallet's real freshness policy.
    // Author the genesis before signing so the height-two cut uses the same
    // clock as the settlement, claim and receipt.
    let now = current_ms();
    let (_temporary, store, relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq_at(CHAIN, now));
    // Export only public test artifacts for the JS wallet parity runner.
    // No local wallet files, paths, keys used for signing or credentials leave custody.
    let public: PublicKey = relayer.public_key.parse().unwrap();
    let export =
        |fixture: &NativeFinalityFixture, cuts: &[&CertifiedRow], tx: &SignedTransaction| {
            let cut = cuts.last().unwrap();
            let (policy, evidence) = evidence_for(fixture, cuts);
            norito::json!({
                "authority": (relayer.account_id.clone()),
                "public_key_hex": (hex::encode(public.to_bytes().1)),
                "network_hex": (hex::encode(cut.row.network_id.encode())),
                "record_hex": (hex::encode(cut.row.encode())),
                "policy_hex": (hex::encode(norito::encode_canonical(&policy).unwrap())),
                "evidence_hex": (hex::encode(norito::encode_canonical(&evidence).unwrap())),
                "session_id": (cut.row.session_id),
                "digest_hex": (hex::encode(cut.verifier.tip_digest().unwrap())),
                "payload_hex": (hex::encode(tx.payload().encode())),
                "signature_hex": (hex::encode(tx.signature().payload().payload())),
                "signed_hex": (hex::encode(tx.encode_versioned())),
                "hash_hex": (hex::encode(tx.hash_as_entrypoint().as_ref()))
            })
        };
    let approve = |cut: &CertifiedRow, action| {
        let mut order = cut.order(&relayer, action);
        order.max_fee = max_fee.clone();
        let (builder, _, _) = builder_for(&order, &cut.read().unwrap()).unwrap();
        store
            .approve_stock(
                &order,
                &builder.encode_payload(),
                || cut.read(),
                |review| Ok(Some(review.payload_hash)),
            )
            .unwrap()
    };
    let relay = approve(&before, StockActionV1::Settle);
    let settlement_vector = export(&chain, &[&before], &relay);
    let approved = relay.hash_as_entrypoint();
    let mut row = partially_paid(&before.row);
    // Simulate the ledger retaining the whole award in custody.
    row.revision = before.row.revision + 1;
    row.liability = 6_u32.into();
    row.payout_claims[0].remaining = 6_u32.into();
    let settled = before.commit(&mut chain, row, relay);
    let result = settled.read().unwrap();
    let receipt = committed_at(&result, 0);
    result
        .verify_settlement(&before.read().unwrap(), approved, &receipt)
        .unwrap();
    assert_eq!(result.claim_source().unwrap(), settled.row.encode());

    let payment = approve(
        &settled,
        StockActionV1::Claim {
            slot: 0,
            owner: settled.row.participants[0].account.clone(),
            amount: 6_u32.into(),
        },
    );
    let claim_hash = payment.hash_as_entrypoint();
    let claim_vector = export(&chain, &[&before, &settled], &payment);
    let mut paid = settled.row.clone();
    paid.revision += 1;
    paid.liability = Quantity::zero();
    paid.payout_claims[0].remaining = Quantity::zero();
    let completed = settled.commit(&mut chain, paid, payment);
    let end = completed.read().unwrap();
    let claim = committed_at(&end, 0);
    end.verify_claim(&result, claim_hash, &claim).unwrap();
    assert!(end.verify_claim(&result, approved, &claim).is_err());
    assert!(end.verify_claim(&result, claim_hash, &receipt).is_err());
    assert!(end.claim_source().is_err());
    assert!(end.settlement_source().is_err());
    let (policy, execution) = evidence_for(&chain, &[&before, &settled, &completed]);
    let policy_bytes = norito::encode_canonical(&policy).unwrap();
    let execution_bytes = norito::encode_canonical(&execution).unwrap();
    let (_, approved_evidence) = evidence_for(&chain, &[&before, &settled]);
    let signed_at = StockPositionV1 {
        height: 3,
        digest: *settled.verifier.tip_digest().unwrap(),
    };
    let confirm = |hash| {
        StockFinalityPolicyV1::verify_receipt(
            &policy_bytes,
            &norito::encode_canonical(&approved_evidence).unwrap(),
            &execution_bytes,
            chain.network_id(),
            settled.row.session_id,
            signed_at,
            hash,
        )
    };
    assert_eq!(confirm(claim_hash).unwrap().tip.height, 4);
    assert!(confirm(approved).is_err());

    let vector = norito::json!({"settlement": settlement_vector, "claim": claim_vector, "execution_hex": (hex::encode(&execution_bytes))});
    println!("STOCK_WALLET={}", norito::json::to_json(&vector).unwrap());
}

#[test]
#[ignore = "diagnostic: signs and verifies over 64 MiB of synthetic ML-DSA block history"]
fn stock_history_accepts_more_than_one_archive_of_consecutive_public_pages() {
    use iroha_data_model::{isi::Log, level::Level};

    let (_temporary, _store, _relayer, mut chain, first) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let (mut pins, seed) = evidence_for(&chain, &[&first]);
    pins.last = 66;
    let policy = norito::encode_canonical(&pins).unwrap();
    let mut history = StockHistoryV1::new(&policy, chain.network_id(), None).unwrap();
    let initial = &seed.history_pages(2).unwrap()[0];
    history.advance(initial, 2).unwrap();
    let mut total = initial.len();
    let author = key(77);
    let mut verifier = first.verifier.clone();
    let mut tip = first.proof;
    // Bound this diagnostic to 64 additional decisions. Each carries at least
    // one MiB of synthetic work. Neither publisher nor reader builds an archive.
    for height in 3..=pins.last {
        let header = chain.next_header();
        let mut builder = TransactionBuilder::new(
            chain.network_id(),
            AccountId::new(author.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
        let work = builder
            .with_instructions([Log::new(Level::INFO, "x".repeat(1024 * 1024))])
            .sign(author.private_key());
        let mut block = BlockBuilder::new(header);
        block.push_transaction(work);
        let mut block = block.build(BlockSignatures::default());
        NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
        tip = chain.certify_with_world_root(block, first.world.root);
        let page = StockHistoryPageV1 {
            genesis: None,
            successors: vec![StockSuccessorV1 {
                proof: tip.clone(),
                next_keys: None,
                votes: advance(&mut verifier, &tip),
                beacon: None,
            }],
        }
        .encode_frame()
        .unwrap();
        total += page.len();
        assert_eq!(history.advance(&page, height).unwrap(), height);
    }
    assert!(total > StockFinalityPolicyV1::MAX_EVIDENCE_BYTES);
    let trust = StockTrustV1::from_pinned_roster(
        pins.network,
        pins.chain,
        pins.schema,
        pins.first..=pins.last,
        pins.witnesses,
    )
    .unwrap();
    let cut = CertifiedRow::from_cut(first.row, first.world, tip, verifier, trust);
    let id = cut.row.session_id;
    let observation = StockObservationV1 {
        session: cut.row,
        membership: cut.world.row,
        responses: cut.responses.to_vec(),
    }
    .encode_frame()
    .unwrap();
    let authenticated = history.authenticate(&observation, id).unwrap();
    assert_eq!(authenticated.tip.height, pins.last);
    assert_eq!(
        authenticated.tip.digest,
        *cut.verifier.tip_digest().unwrap()
    );
}

/// A wallet that starts at genesis reads a chain longer than 65,536 heights.
/// Signing runs beside it. Only two pages wait between the two threads, so the
/// process never holds the complete history.
#[test]
#[ignore = "diagnostic: signs and verifies 65,794 consecutive ML-DSA decisions"]
fn stock_history_follows_more_than_sixty_five_thousand_heights() {
    use std::{sync::mpsc::sync_channel, time::Instant};

    const LAST: u64 = 65_794;
    let (_temporary, _store, _relayer, mut chain, first) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let (mut pins, seed) = evidence_for(&chain, &[&first]);
    pins.last = u64::MAX;
    let policy = norito::encode_canonical(&pins).unwrap();
    let network = chain.network_id();
    let (send, pages) = sync_channel::<(u64, Vec<u8>)>(2);
    send.send((2, seed.history_pages(2).unwrap().remove(0)))
        .unwrap();
    let reader = std::thread::spawn(move || {
        let mut history = StockHistoryV1::new(&policy, network, None).unwrap();
        let (mut spent, mut worst, mut bytes) = (Duration::ZERO, Duration::ZERO, 0);
        for (height, page) in pages {
            bytes += page.len();
            let start = Instant::now();
            assert_eq!(history.advance(&page, height).unwrap(), height);
            worst = worst.max(start.elapsed());
            spent += start.elapsed();
        }
        (history, spent, worst, bytes)
    });
    let mut verifier = first.verifier.clone();
    let mut tip = first.proof;
    let mut successors = Vec::new();
    for height in 3..=LAST {
        let block = chain.block_with_submitted_work(chain.next_header());
        tip = chain.certify_with_world_root(block, first.world.root);
        successors.push(StockSuccessorV1 {
            proof: tip.clone(),
            next_keys: None,
            votes: advance(&mut verifier, &tip),
            beacon: None,
        });
        if successors.len() == StockHistoryPageV1::MAX_DECISIONS || height == LAST {
            let page = StockHistoryPageV1 {
                genesis: None,
                successors: std::mem::take(&mut successors),
            };
            send.send((height, page.encode_frame().unwrap())).unwrap();
        }
    }
    drop(send);
    let (history, spent, worst, bytes) = reader.join().unwrap();
    let trust = StockTrustV1::from_pinned_roster(
        pins.network,
        pins.chain,
        pins.schema,
        pins.first..=pins.last,
        pins.witnesses,
    )
    .unwrap();
    let cut = CertifiedRow::from_cut(first.row, first.world, tip, verifier, trust);
    let observation = StockObservationV1 {
        membership: cut.world.row,
        responses: cut.responses.to_vec(),
        session: cut.row,
    };
    let source = history
        .authenticate(
            &observation.encode_frame().unwrap(),
            observation.session.session_id,
        )
        .unwrap();
    assert_eq!(source.tip.height, LAST);
    println!(
        "STOCK_HISTORY heights={LAST} seats=4 bytes={bytes} verify_ms={} slowest_page_ms={}",
        spent.as_millis(),
        worst.as_millis()
    );
}

#[test]
fn stock_history_receipts_consume_an_exact_review_and_match_the_resulting_claim_balance() {
    let (_temporary, _store, _relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let author = key(77);
    let network = chain.network_id();
    let builder = |height: u64| {
        let mut builder = TransactionBuilder::new(
            network,
            AccountId::new(author.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        builder.set_creation_time(Duration::from_millis(height - 1));
        builder
    };
    let relay = builder(3)
        .with_instructions([before.read().unwrap().settlement.unwrap()])
        .sign(author.private_key());
    let approved = relay.hash_as_entrypoint();
    let mut row = partially_paid(&before.row);
    row.revision = before.row.revision + 1;
    row.liability = 6_u32.into();
    row.payout_claims[0].remaining = 6_u32.into();
    let settled = before.commit(&mut chain, row, relay);
    let payment = builder(4)
        .with_instructions([ClaimGamePayoutV1::new(
            settled.row.session_id,
            0,
            settled.row.participants[0].account.clone(),
            6_u32.into(),
        )])
        .sign(author.private_key());
    let claim_hash = payment.hash_as_entrypoint();
    let mut paid = settled.row.clone();
    paid.revision += 1;
    paid.liability = Quantity::zero();
    paid.payout_claims[0].remaining = Quantity::zero();
    let mut fork_chain = chain.clone();
    let mut outstanding = paid.clone();
    outstanding.liability = 2_u32.into();
    outstanding.payout_claims[0].remaining = 2_u32.into();
    let incomplete = settled.commit(&mut fork_chain, outstanding, payment.clone());
    let completed = settled.commit(&mut chain, paid, payment);
    let signed_at = StockPositionV1 {
        height: 3,
        digest: *settled.verifier.tip_digest().unwrap(),
    };
    let (policy, execution) = evidence_for(&chain, &[&before, &settled, &completed]);
    let policy_bytes = norito::encode_canonical(&policy).unwrap();
    let (_, approved_evidence) = evidence_for(&chain, &[&before, &settled]);

    // Stream identical artifacts from an untrusted publisher. A failed check
    // must not discard the reviewed row or install a different predecessor.
    let id = before.row.session_id;
    let pages = execution.history_pages(1).unwrap();
    let (_, first) = evidence_for(&chain, &[&before]);
    let first = first.observation_bytes().unwrap();
    let second = approved_evidence.observation_bytes().unwrap();
    let last = execution.observation_bytes().unwrap();
    let mut history = StockHistoryV1::new(&policy_bytes, chain.network_id(), None).unwrap();
    history.advance(&pages[0], 2).unwrap();
    history.advance(&pages[1], 2).unwrap();
    history.review(&first, id).unwrap();
    let mut exposed = history.review(&first, id).unwrap();
    exposed.session.revision += 1;
    exposed.tip.height = 4;
    assert!(history.receipt(&first, id, approved, false).is_err());
    assert!(history.advance(&pages[3], 4).is_err());
    history.advance(&pages[2], 3).unwrap();
    let mut cleared = history.clone();
    cleared.clear_review();
    assert!(cleared.receipt(&second, id, approved, false).is_err());
    assert!(history.review(&first, id).is_err());
    assert!(history.receipt(&second, id, claim_hash, false).is_err());
    assert!(history.receipt(&second, id, approved, true).is_err());
    let mut renewed = history.clone();
    assert_eq!(
        history.receipt(&second, id, approved, false).unwrap().tip,
        signed_at
    );
    assert!(history.receipt(&second, id, approved, false).is_err());
    history.advance(&pages[3], 4).unwrap();
    assert!(history.receipt(&last, id, claim_hash, false).is_err());

    // A newer successful review replaces the old settlement review.
    assert_eq!(renewed.review(&second, id).unwrap().tip, signed_at);

    // The same signed claim and a genuine QC do not suffice when the
    // certified ledger row still retains part of the paid award.
    let mut fork = renewed.clone();
    let (_, unpaid) = evidence_for(&fork_chain, &[&before, &settled, &incomplete]);
    let partial_page = &unpaid.history_pages(1).unwrap()[3];
    let partial_observation = unpaid.observation_bytes().unwrap();
    fork.advance(partial_page, 4).unwrap();
    fork.authenticate(&partial_observation, id).unwrap();
    assert!(
        fork.receipt(&partial_observation, id, claim_hash, false)
            .is_err()
    );
    assert!(fork.advance(&pages[3], 4).is_err());

    renewed.advance(&pages[3], 4).unwrap();
    assert!(renewed.receipt(&last, id, approved, false).is_err());
    let paid = renewed.receipt(&last, id, claim_hash, false).unwrap();
    assert_eq!(paid.session.encode(), completed.row.encode());
    assert_eq!(paid.tip.height, 4);
    assert!(renewed.receipt(&last, id, claim_hash, false).is_err());
}
