//! Arithmetic, source binding and fail-closed checks for the Arena payloads.
use super::super::tests::{fixture, refresh_fixture_admission};
use super::*;
use iroha_crypto::Hash;
use iroha_data_model::game::{GameCheckpointV1, SignedStockCheckpointV1};
use norito::codec::Encode;

fn quantity(amount: &str) -> Quantity {
    amount.parse().unwrap()
}

fn seat(amount: &str) -> Vec<u8> {
    ArenaParticipantV1 {
        deposit: quantity(amount),
        data: vec![0, 255],
    }
    .encode()
}

fn terms(minimum: &str) -> Vec<u8> {
    ArenaTermsV1 {
        minimum_deposit: quantity(minimum),
        parameters: vec![1],
    }
    .encode()
}

fn allocation(slot: u8, amount: &str) -> GamePayoutAllocationV1 {
    GamePayoutAllocationV1 {
        slot,
        amount: quantity(amount),
    }
}

fn result(awards: &[(u8, &str)]) -> Vec<u8> {
    ArenaResultV1 {
        allocations: awards
            .iter()
            .map(|(slot, amount)| allocation(*slot, amount))
            .collect(),
        result: vec![3],
    }
    .encode()
}

fn admission(first: &str, second: &str) -> GameAdmissionBodyV1 {
    let mut roster = GameAdmissionBodyV1::from_replay_session(&fixture());
    roster.participants[0].application_data = seat(first);
    roster.participants[1].application_data = seat(second);
    roster
}

#[test]
fn exact_wallet_debits_and_frozen_precision_precede_liability_changes() {
    let roster = admission("1.25", "6.25");
    let pool = ArenaPoolV1::from_admission(&terms("1.25"), &roster, 2).unwrap();
    assert_eq!(pool.total(), &quantity("7.5"));
    assert_eq!(
        pool.liability_after_join(&quantity("2.01"), &seat("2.01"))
            .unwrap(),
        quantity("9.51")
    );
    for (expected, actual) in [
        ("1.25", "2"),
        ("2", "1.25"),
        ("1.24", "1.24"),
        ("1.251", "1.251"),
    ] {
        assert!(
            pool.liability_after_join(&quantity(expected), &seat(actual))
                .is_err()
        );
    }
    assert_eq!(pool.total(), &quantity("7.5"));
    assert_eq!(
        pool.refunds(),
        [allocation(0, "1.25"), allocation(1, "6.25")]
    );
    assert!(ArenaPoolV1::from_admission(&terms("1.26"), &roster, 2).is_err());
    assert!(ArenaPoolV1::from_admission(&terms("0.001"), &roster, 2).is_err());
    assert!(ArenaPoolV1::from_admission(&terms("0"), &roster, 29).is_err());
    assert!(ArenaPoolV1::from_admission(&terms("0"), &roster, 1).is_err());
    let mut bad = roster;
    bad.participants[1].application_data.push(0);
    assert!(ArenaPoolV1::from_admission(&terms("0"), &bad, 2).is_err());
}

#[test]
fn exact_allocations_omit_zero_awards_and_conserve_original_pool() {
    let pool = ArenaPoolV1::from_admission(&terms("0"), &admission("0", "7.5"), 2).unwrap();
    assert_eq!(pool.refunds(), [allocation(1, "7.5")]);
    let awards = pool.check_result(&result(&[(0, "7.5")])).unwrap();
    assert_eq!(awards.allocations, [allocation(0, "7.5")]);
    for invalid in [
        result(&[]),
        result(&[(2, "7.5")]),
        result(&[(1, "7.49")]),
        result(&[(1, "7.51")]),
        result(&[(0, "0.001"), (1, "7.499")]),
    ] {
        assert!(pool.check_result(&invalid).is_err());
    }
    let empty = ArenaPoolV1::from_admission(&terms("0"), &admission("0", "0"), 0).unwrap();
    assert!(empty.refunds().is_empty());
    assert!(empty.check_result(&result(&[])).is_ok());
    assert!(empty.check_result(&result(&[(0, "1")])).is_err());
}

#[test]
fn checked_pool_and_claim_recovery_reject_overflow_and_entitlement_changes() {
    let big = format!("1{}", "0".repeat(150));
    let tiny = "0.0000000000000000000000000001";
    assert!(ArenaPoolV1::from_admission(&terms("0"), &admission(&big, tiny), 28).is_err());
    let pool = ArenaPoolV1::from_admission(&terms("0"), &admission("1.25", "6.25"), 2).unwrap();
    assert!(pool.check_result(&result(&[(0, &big), (1, tiny)])).is_err());
    let awards = result(&[(1, "7.5")]);
    let mut claim = GamePayoutClaimV1 {
        slot: 1,
        amount: quantity("7.5"),
        remaining: quantity("2.75"),
    };
    let check = |c: &GamePayoutClaimV1, remaining| {
        pool.check_claims(Some(&awards), std::slice::from_ref(c), &quantity(remaining))
    };
    check(&claim, "2.75").unwrap();
    assert!(check(&claim, "2.74").is_err());
    assert!(
        pool.check_claims(None, &[claim.clone()], &quantity("2.75"))
            .is_err()
    );
    claim.slot = 0;
    assert!(check(&claim, "2.75").is_err());
    claim.slot = 1;
    claim.amount = quantity("7.49");
    assert!(check(&claim, "2.75").is_err());
    claim.amount = quantity("7.5");
    claim.remaining = quantity("7.5");
    check(&claim, "7.5").unwrap();
    claim.remaining = quantity("7.51");
    assert!(check(&claim, "7.51").is_err());
    claim.remaining = quantity("1.001");
    assert!(check(&claim, "1.001").is_err());
    let refunds = pool
        .refunds()
        .into_iter()
        .map(|a| GamePayoutClaimV1 {
            slot: a.slot,
            amount: a.amount.clone(),
            remaining: a.amount,
        })
        .collect::<Vec<_>>();
    pool.check_claims(None, &refunds, pool.total()).unwrap();
}

fn settlement_candidate() -> (ReplayGameSessionV1, ExecutionProofEnvelopeV1, GameOutcomeV1) {
    let mut session = fixture();
    session.manifest.application_parameters = terms("1");
    session.manifest.max_participant_data_bytes = 4096;
    session.participants[0].application_data = seat("1.25");
    session.participants[1].application_data = seat("6.25");
    session.liability = quantity("7.5");
    session.payout_scale = 2;
    session.phase = GamePhaseV1::AwaitingProof;
    let transcript_root = Hash::new(b"Arena test transcript");
    session.checkpoint = Some(SignedStockCheckpointV1 {
        replay: Vec::new(),
        checkpoint: GameCheckpointV1 {
            session_id: session.session_id,
            epoch: 0,
            tick: 6,
            transcript_root,
            state_root: Hash::new(b"Arena test state"),
            terminal: true,
        },
        signatures: vec![],
    });
    session.next_tick = 6;
    session.dispute_root = replay_game_dispute_root_v1(&session);
    refresh_fixture_admission(&mut session);
    let outcome = GameOutcomeV1 {
        terminal_tick: 6,
        winner_slots: vec![1],
        result: result(&[(0, "7.5")]),
    };
    let proof = ExecutionProofEnvelopeV1 {
        version: 1,
        profile_id: session.profile_id,
        proof_bytes: vec![],
        statement: ExecutionPublicInputsV1 {
            network_id: session.network_id,
            session_id: session.session_id,
            manifest_hash: session.manifest_hash,
            roster_hash: session.roster_hash,
            transcript_root,
            dispute_root: session.dispute_root,
            outcome_hash: game_message_hash_v1(&session.network_id, "session-outcome", &outcome),
        },
    };
    (session, proof, outcome)
}

#[test]
fn exact_authorization_bytes_bind_the_statement_but_never_grant_a_proof() {
    let (session, proof, outcome) = settlement_candidate();
    let candidate = bound_candidate(&session, &proof, &outcome).unwrap();
    assert_eq!(candidate.allocations, [allocation(0, "7.5")]);
    assert!(VerifiedArenaAwardsV1::verify(&session, &proof, &outcome).is_err());
    assert!(crate::execution_proofs::validate_game_manifest_v1(&session.manifest).is_err());
    let changed = GameOutcomeV1 {
        result: result(&[(1, "7.5")]),
        ..outcome.clone()
    };
    assert!(bound_candidate(&session, &proof, &changed).is_err());
    for mutation in 0..5 {
        let mut changed = session.clone();
        match mutation {
            0 => changed.manifest.application_parameters = terms("0"),
            1 => {
                changed.participants[0].application_data = seat("6.25");
                changed.participants[1].application_data = seat("1.25");
            }
            2 => changed.liability = quantity("7.49"),
            3 => changed.epoch += 1,
            _ => changed.phase = GamePhaseV1::Settled,
        }
        assert!(
            bound_candidate(&changed, &proof, &outcome).is_err(),
            "mutation {mutation}"
        );
    }
}

#[test]
fn recomputed_commitments_cannot_repair_an_impossible_settlement_context() {
    let (session, proof, outcome) = settlement_candidate();
    let check = |mut changed: ReplayGameSessionV1| {
        refresh_fixture_admission(&mut changed);
        let mut rebound = proof.clone();
        rebound.statement.manifest_hash = changed.manifest_hash;
        rebound.statement.roster_hash = changed.roster_hash;
        // The ordinary statement and global admission checks still pass.
        // Each refusal must come from the retained Arena context.
        validate_statement(&changed, &rebound, &outcome).unwrap();
        bound_candidate(&changed, &rebound, &outcome)
    };
    let mut exact = session.clone();
    exact.manifest.max_participant_data_bytes = exact
        .participants
        .iter()
        .map(|p| u16::try_from(p.application_data.len()).unwrap())
        .max()
        .unwrap();
    check(exact.clone()).unwrap();
    exact.manifest.max_participant_data_bytes -= 1;
    assert!(check(exact).is_err());

    for mutation in 0..13 {
        let mut changed = session.clone();
        match mutation {
            0 => changed.version = 2,
            1 => changed.manifest.version = 2,
            2 => changed.manifest.min_participants = 0,
            3 => {
                changed.manifest.min_participants = 1;
                changed.manifest.max_participants = 1;
            }
            4 => {
                changed.manifest.min_participants = 3;
                changed.manifest.max_participants = 3;
            }
            5 => changed.manifest.max_participants = 33,
            6 => changed.manifest.max_participant_data_bytes = 4097,
            7 => changed.participants[0].account = changed.custody.clone(),
            8 => {
                changed.custody = game_custody_account_v1(
                    &changed.network_id,
                    &Hash::new(b"another session"),
                    &changed.asset_definition,
                )
            }
            9 => changed.stake = quantity("0.5"),
            10 => changed.verification_id = Some(Hash::new(b"stale receipt")),
            11 => changed.result = Some(outcome.clone()),
            _ => changed.terminal_at_height = Some(2),
        }
        assert!(check(changed).is_err(), "mutation {mutation}");
    }
}
