//! Native Stock replays and local signing against synthetic, independently
//! certified World rows. These tests never submit a transaction.
use super::*;
use crate::stock::tests::{
    TestRow, advance, committed_at, forced_source, key, partially_paid, pq_verifier, snapshot,
};
use crate::{
    WalletNetwork,
    stock::{
        StockEvidenceV1, StockFinalityPolicyV1, StockPositionV1, StockSuccessorV1, StockTrustV1,
        tests::finality_keys,
    },
};
use iroha_core_privacy::execution_proofs;
use iroha_data_model::{
    block::{BlockSignatures, builder::BlockBuilder},
    isi::game::SettleGameSessionV1,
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
    row: GameSessionRecordV1,
    world: TestRow,
    proof: SumeragiFinalityProof,
    verifier: SumeragiPqVerifierV1,
    trust: StockTrustV1,
    responses: [Vec<u8>; 3],
}

impl CertifiedRow {
    fn certify(
        chain: &mut NativeFinalityFixture,
        row: GameSessionRecordV1,
        previous: Option<&Self>,
    ) -> Self {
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
        Self::from_cut(row, world, proof, verifier, trust)
    }

    fn from_cut(
        row: GameSessionRecordV1,
        world: TestRow,
        proof: SumeragiFinalityProof,
        verifier: SumeragiPqVerifierV1,
        trust: StockTrustV1,
    ) -> Self {
        let pending = trust
            .prepare(&verifier, &proof, &world, row.session_id, &row)
            .unwrap();
        let responses = [2, 0, 1].map(|slot| pending.publish_witness(slot, &key(slot)).unwrap());
        Self {
            row,
            world,
            proof,
            verifier,
            trust,
            responses,
        }
    }

    // Continue the same signed genesis and pinned epoch. Only the World
    // transition / execution success is synthetic in this wallet fixture.
    fn commit(
        &self,
        chain: &mut NativeFinalityFixture,
        row: GameSessionRecordV1,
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
            session_id: self.row.session_id,
            revision: self.row.revision,
            xor_asset: self.row.asset_definition.clone(),
            max_fee: 1_u32.into(),
            creation_time_ms: u64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis(),
            )
            .unwrap(),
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

fn fixture() -> (
    tempfile::TempDir,
    WalletStore,
    WalletInfo,
    CertifiedRow,
    CertifiedRow,
) {
    let (temporary, store, relayer, mut chain, before) =
        initial(NativeFinalityFixture::start_pq(CHAIN));
    let paid = partially_paid(&before.row);
    let after = CertifiedRow::certify(&mut chain, paid, Some(&before));
    (temporary, store, relayer, before, after)
}

#[test]
fn stock_join_binds_each_signed_term_to_the_admitted_lobby() {
    use crate::stock::tests::synthetic_record;
    use iroha_data_model::{
        game::{
            GameParticipantV1, GamePayoutPolicyV1, GamePhaseV1, game_dispute_root_v1,
            game_message_hash_v1,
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
    lobby.dispute_root = game_dispute_root_v1(&lobby);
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
    admitted.dispute_root = game_dispute_root_v1(&admitted);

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
                let settle = instruction.downcast_ref::<SettleGameSessionV1>().unwrap();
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
    let payload = builder_for(&order, &read).unwrap().0.encode_payload();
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
    // This vector also exercises the desktop wallet's real freshness policy.
    // Author the genesis before signing so the height-two cut uses the same
    // clock as the settlement, claim and receipt.
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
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
        let order = cut.order(&relayer, action);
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
