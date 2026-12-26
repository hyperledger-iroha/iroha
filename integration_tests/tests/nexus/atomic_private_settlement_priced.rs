//! Priced payment-versus-payment with a single-provider DLMM, two APZ1 proofs and one APX1.
//! Keys and inventory belong to a disposable fixture. No live funds or production keys are used.

use super::*;
use iroha_core::{
    private_settlement::SoftwarePrivateSettlementAuditorCredentialsV1,
    private_swap::{
        auditor::approve_priced_leg_v1,
        availability::PricedAvailabilityCertificateV1,
        committee::{PricedLocalLegV1, PricedSharedEvidenceV1},
        coordinator::{priced_manifest_v1, priced_swap_statement_v1},
        protocol::{
            Apx1PrivateSwapProofSystemV1, PrivateSwapProofErrorV1, PrivateSwapProofSystemV1,
            aggregate_priced_phase_votes_v1, apx1_config_input_v1,
            verify_priced_commit_certificate_v1, verify_priced_phase_vote_v1,
            verify_priced_prepare_barrier_v1,
        },
        transport::{
            PricedBundleQueryV1, PricedCommitV1, PricedPoolQueryV1, PricedPrepareV1, PricedUploadV1,
        },
    },
    runtime::catalog::private_swap_genesis_parameter_v1,
};
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::{
        AtomicPrivateSettlementPreparedProofV1, AtomicPrivateSettlementProofErrorV1,
        prove_priced_private_settlement_intent_v1_with_rng,
        verify_priced_private_settlement_intent_v1,
    },
    ivm_private_note::PrivateNotePlaintextV1,
    private_swap::{
        PlannedPrivateSwapV1, PrivateSwapBinV1, PrivateSwapBookV1, PrivateSwapDirectionV1,
        PrivateSwapLeafV1, PrivateSwapOrderV1, PrivateSwapPoolHeadInputV1,
        prove_private_swap_stark_v1_with_rng,
    },
};
use iroha_data_model::{
    NetworkId,
    isi::private_swap::{
        RecordPricedSettlementCommitV1, RegisterPricedSettlementPrepareV1,
        RegisterPrivateSwapPoolV1,
    },
    nexus::{
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1, PricedBundleStateV1, PricedPhaseBodyV1,
        PricedPhaseCertificateV1, PricedPhaseVoteV1, PricedPrepareBarrierV1,
        PricedSettlementIntentV1, PrivateSettlementAuditCapsuleV1, PrivateSettlementPhaseV1,
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSwapTermV1, SwapAssetBindingV1,
        SwapBookRootV1, SwapDirectionV1, SwapOrderCommitmentV1, SwapPoolConfigV1, SwapPoolHeadV1,
        SwapRuleV1, priced_authority_catalog_from_leg_authorities_v1, priced_phase_body_v1,
        private_swap_pool_id_v1,
    },
};

#[path = "atomic_private_settlement_priced_batch.rs"]
mod batch;
#[path = "atomic_private_settlement_priced_contention.rs"]
mod contention;
#[path = "atomic_private_settlement_priced_fixtures.rs"]
mod fixtures;

struct Market {
    registration: RegisterPrivateSwapPoolV1,
    book: PrivateSwapBookV1,
    term: PrivateSwapTermV1,
    plan: PlannedPrivateSwapV1,
    payee_secret: [u8; 32],
    payments: [PrivateSettlementLegPrivateData; 2],
}

fn market(
    network: NetworkId,
    legs: &[GovernedLeg],
    expiry: u64,
    direction: SwapDirectionV1,
) -> Result<Market> {
    let binding = |index: usize| SwapAssetBindingV1 {
        route: legs[index].route,
        note_pool_id: legs[index].governance.body.pool_id,
        asset_binding_commitment: legs[index].governance.body.asset_binding_commitment,
    };
    let nonce = rand::random();
    let config = SwapPoolConfigV1 {
        pool_id: private_swap_pool_id_v1(&network, &ALICE_ID, &nonce)?,
        base: binding(0),
        quote: binding(1),
        base_scale: 0,
        quote_scale: 0,
        fee_pips: 1234,
        bin_step: 319,
        first_bin_id: -32,
        depth: 6,
        max_visits: 4,
        rule: SwapRuleV1::LadderV1,
    };
    config.validate()?;
    let (paying, direction_input) = match direction {
        SwapDirectionV1::BaseIn => (0_usize, PrivateSwapDirectionV1::BaseIn),
        SwapDirectionV1::QuoteIn => (1, PrivateSwapDirectionV1::QuoteIn),
    };
    let delivering = 1 - paying;
    let mut leaves = std::array::from_fn(|_| PrivateSwapLeafV1 {
        reserves: PrivateSwapBinV1 {
            reserve_base: 700,
            reserve_quote: 720,
        },
        blind: rand::random(),
    });
    // Deplete the first and third bins and cross an empty bin before a partial fill.
    for (offset, reserve) in [20, 0, 20].into_iter().enumerate() {
        match direction {
            SwapDirectionV1::BaseIn => leaves[32 - offset].reserves.reserve_quote = reserve,
            SwapDirectionV1::QuoteIn => leaves[32 + offset].reserves.reserve_base = reserve,
        }
    }
    let book = PrivateSwapBookV1::from_leaves(leaves)?;
    let registration =
        RegisterPrivateSwapPoolV1::new(nonce, config.clone(), 32, SwapBookRootV1::new(book.root()));
    let payee_secret = rand::random();
    let order = PrivateSwapOrderV1 {
        pool_id: config.pool_id.into_bytes(),
        direction: direction_input,
        amount_in: 500,
        min_out: 400,
        payee_authority: derive_note_authority_v1(&payee_secret)?,
        expiry,
        blind: rand::random(),
    };
    let term = PrivateSwapTermV1 {
        pool_id: config.pool_id,
        config_digest: config.digest(),
        direction,
        paying_ordinal: u8::try_from(paying)?,
        delivering_ordinal: u8::try_from(delivering)?,
        order_cm: SwapOrderCommitmentV1::new(order.commitment()),
        predecessor: registration.initial_head(),
    };
    let mut payments = [0, 1].map(default_private_settlement_leg_data);
    payments[paying].amount = order.amount_in;
    payments[paying].recipient = ALICE_KEYPAIR.clone();
    payments[delivering].payer = ALICE_KEYPAIR.clone();
    payments[delivering].recipient = payments[paying].payer.clone();
    let plan = book.plan(
        apx1_config_input_v1(&config),
        PrivateSwapPoolHeadInputV1 {
            epoch: term.predecessor.epoch,
            active_rank: term.predecessor.active_rank,
            root: book.root(),
        },
        order,
        &mut rand::rng(),
    )?;
    payments[delivering].amount = plan.output();
    ensure!(
        plan.successor().active_rank.abs_diff(32) == 3,
        "expected four visited bins"
    );
    Ok(Market {
        registration,
        book,
        term,
        plan,
        payee_secret,
        payments,
    })
}

struct Evidence {
    shared: PricedSharedEvidenceV1,
    local: [PricedLocalLegV1; 2],
    capsules: [PrivateSettlementAuditCapsuleV1; 2],
    successor: SwapPoolHeadV1,
    pending: PrivateSwapBookV1,
}

fn priced_intent(
    terms: &AtomicPrivateSettlementV1,
    term: PrivateSwapTermV1,
) -> Result<PricedSettlementIntentV1> {
    let ordinary = terms.proof_intent();
    Ok(PricedSettlementIntentV1::new(
        terms.network_id,
        terms.authority_context_height,
        terms.expiry_height,
        terms.sponsor().clone(),
        None,
        ordinary.public_fee_intent,
        terms.reimbursement_terms_commitment,
        terms.reimbursement_leg_ordinal,
        ordinary
            .material
            .legs
            .try_into()
            .map_err(|_| eyre!("expected two priced legs"))?,
        term,
    )?)
}

fn payment_opening(payment: &SealedPayment) -> Result<PrivateNotePlaintextV1> {
    let note = &payment.plaintext.outputs[0].note;
    Ok(PrivateNotePlaintextV1::new(
        note.value,
        note.spending_authority,
        note.rho,
        note.blinding,
        note.memo_digest,
    )?)
}

fn prove_payment(
    intent: &PricedSettlementIntentV1,
    payment: SealedPayment,
) -> Result<AtomicPrivateSettlementPreparedLegV1> {
    let witness = payment.bootstrap.into_prover_witness(payment.plaintext)?;
    let proof = prove_priced_private_settlement_intent_v1_with_rng(
        intent,
        &payment.statement,
        *intent.material.network_id.as_bytes(),
        intent.material.authority_context_height,
        &witness,
        &mut rand::rng(),
    )?;
    Ok(complete_atomic_private_settlement_prepared_leg_v1(
        AtomicPrivateSettlementPreparedProofV1 {
            statement: payment.statement,
            proof,
            audit_capsule: payment.capsule,
        },
    )?)
}

fn prove_exchange(
    terms: &AtomicPrivateSettlementV1,
    intent: &PricedSettlementIntentV1,
    legs: &[GovernedLeg],
    authority: [Hash; 2],
    market: Market,
) -> Result<Evidence> {
    let started = Instant::now();
    let seal = |i: usize| {
        seal_payment(
            i,
            &legs[i],
            terms,
            authority[i],
            &market.payments[i],
            Some((intent, market.payee_secret)),
            &mut rand::rng(),
            &mut rand::rng(),
        )
    };
    let payments = [seal(0)?, seal(1)?];
    let head = market.plan.successor();
    let successor = SwapPoolHeadV1 {
        epoch: head.epoch,
        active_rank: head.active_rank,
        root: SwapBookRootV1::new(head.root),
    };
    let leg_statements = payments.each_ref().map(|p| p.statement.clone());
    let swap_statement = priced_swap_statement_v1(intent, &leg_statements, successor)?;
    let resolved = Apx1PrivateSwapProofSystemV1
        .resolve_statement(&swap_statement, &market.registration.config)?;
    let paying = payment_opening(&payments[usize::from(intent.swap.paying_ordinal)])?;
    let delivering = payment_opening(&payments[usize::from(intent.swap.delivering_ordinal)])?;
    let (witness, pending) = market.plan.bind_payments(&resolved, paying, delivering)?;
    ensure!(
        pending.root() == head.root
            && market.book.root() == intent.swap.predecessor.root.into_bytes()
    );
    let ready = started.elapsed();
    // The proof systems share public commitments, so all three jobs can start once the
    // ciphertexts and memo digests are fixed. Each worker owns independent fresh randomness.
    let [left, right] = payments;
    let (a, b, apx_proof) = std::thread::scope(|scope| -> Result<_> {
        let a = std::thread::Builder::new()
            .stack_size(TEST_STACK_BYTES)
            .spawn_scoped(scope, || prove_payment(intent, left))?;
        let b = std::thread::Builder::new()
            .stack_size(TEST_STACK_BYTES)
            .spawn_scoped(scope, || prove_payment(intent, right))?;
        let price = prove_private_swap_stark_v1_with_rng(&resolved, &witness, &mut rand::rng())?;
        Ok((
            a.join()
                .map_err(|_| eyre!("first payment prover panicked"))??,
            b.join()
                .map_err(|_| eyre!("second payment prover panicked"))??,
            price,
        ))
    })?;
    eprintln!(
        "BCK26_DLMM_PROOFS_V1 seal_us={} total_us={} apz0_bytes={} apz1_bytes={} apx_bytes={}",
        ready.as_micros(),
        started.elapsed().as_micros(),
        a.proof.len(),
        b.proof.len(),
        apx_proof.len()
    );
    let [a, b] = [a, b].map(|p| {
        (
            PricedLocalLegV1 {
                statement: p.statement,
                apz_proof: p.proof,
                delta: p.delta,
            },
            p.audit_capsule,
        )
    });
    Ok(Evidence {
        shared: PricedSharedEvidenceV1 {
            leg_statements,
            swap_statement,
            apx_proof,
        },
        local: [a.0, b.0],
        capsules: [a.1, b.1],
        successor,
        pending,
    })
}

#[test]
fn priced_order_role_binding_and_successor_epoch() -> Result<()> {
    for direction in [SwapDirectionV1::BaseIn, SwapDirectionV1::QuoteIn] {
        let routes = measurement_routes_v1(2)?;
        let legs = governed_legs(&routes, 10, 100)?;
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"priced roles",
        )));
        let market = market(network, &legs, 100, direction)?;
        let terms = proof_manifest(network, 10, 100, &legs)?;
        let intent = priced_intent(&terms, market.term.clone())?;
        let mut statements = Vec::new();
        for i in 0..2 {
            statements.push(
                seal_payment(
                    i,
                    &legs[i],
                    &terms,
                    hash(0x55 + i as u8),
                    &market.payments[i],
                    Some((&intent, market.payee_secret)),
                    &mut rand::rng(),
                    &mut rand::rng(),
                )?
                .statement,
            );
        }
        let mut statements: [_; 2] = statements
            .try_into()
            .map_err(|_| eyre!("wrong leg count"))?;
        let head = market.plan.successor();
        let successor = SwapPoolHeadV1 {
            epoch: head.epoch,
            active_rank: head.active_rank,
            root: SwapBookRootV1::new(head.root),
        };
        let statement = priced_swap_statement_v1(&intent, &statements, successor)?;
        ensure!(
            statement.paying.commitment
                == statements[usize::from(intent.swap.paying_ordinal)].output_commitments[0]
        );
        ensure!(
            statement.delivering.commitment
                == statements[usize::from(intent.swap.delivering_ordinal)].output_commitments[0]
        );
        ensure!(priced_swap_statement_v1(&intent, &statements, intent.swap.predecessor).is_err());
        statements.swap(0, 1);
        ensure!(priced_swap_statement_v1(&intent, &statements, successor).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "real APZ1 and APX1 proving with negative controls"]
fn priced_three_starks() -> Result<()> {
    let routes = measurement_routes_v1(2)?;
    let legs = governed_legs(&routes, 10, 100)?;
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"priced component",
    )));
    let market = market(network, &legs, 100, SwapDirectionV1::QuoteIn)?;
    let config = market.registration.config.clone();
    let terms = proof_manifest(network, 10, 100, &legs)?;
    let intent = priced_intent(&terms, market.term.clone())?;
    let start = Instant::now();
    let evidence = prove_exchange(&terms, &intent, &legs, [hash(0x55), hash(0x56)], market)?;
    let proved = start.elapsed();
    let shared = &evidence.shared;
    let system = Apx1PrivateSwapProofSystemV1;
    let resolved = system.resolve_statement(&shared.swap_statement, &config)?;
    system.verify(&resolved, &shared.apx_proof)?;
    for local in &evidence.local {
        verify_priced_private_settlement_intent_v1(
            &intent,
            &local.statement,
            *network.as_bytes(),
            10,
            &local.apz_proof,
        )?;
        local.delta.validate_against(&local.statement)?;
    }
    let verified = start.elapsed();
    for (index, local) in evidence.local.iter().enumerate() {
        let other = &evidence.local[1 - index];
        ensure!(matches!(
            verify_priced_private_settlement_intent_v1(
                &intent,
                &local.statement,
                *network.as_bytes(),
                10,
                &other.apz_proof
            ),
            Err(AtomicPrivateSettlementProofErrorV1::InvalidProof)
        ));
    }
    let mut wrong = shared.swap_statement.clone();
    wrong.paying = wrong.delivering;
    ensure!(
        system.verify(
            &system.resolve_statement(&wrong, &config)?,
            &shared.apx_proof
        ) == Err(PrivateSwapProofErrorV1::Proof)
    );
    let mut wrong_root = shared.swap_statement.clone();
    wrong_root.new_root = SwapBookRootV1::new([0x19; 32]);
    ensure!(
        system.verify(
            &system.resolve_statement(&wrong_root, &config)?,
            &shared.apx_proof
        ) == Err(PrivateSwapProofErrorV1::Proof)
    );
    let mut altered = shared.apx_proof.clone();
    altered[100] ^= 1;
    ensure!(system.verify(&resolved, &altered) == Err(PrivateSwapProofErrorV1::Proof));
    eprintln!(
        "BCK26_DLMM_COMPONENT_V1 direction=quote_in visits=4 proved_us={} verified_us={} negative_controls=5",
        proved.as_micros(),
        verified.as_micros()
    );
    Ok(())
}

fn submit(sponsor: &Client, instruction: InstructionBox) -> Result<SignedTransaction> {
    let account = sponsor.account_client();
    let draft = iroha::client::AccountTransactionDraft::new(
        [instruction],
        bounded_nexus_fee(),
        Metadata::default(),
    );
    let tx = account.sign_transaction(account.prepare_transaction(draft)?)?;
    sponsor.submit_transaction_and_wait(&tx)?;
    Ok(tx)
}

/// How a sponsor gathers one committee phase.
#[derive(Clone, Copy, Debug)]
enum Collect<'a> {
    /// Join all four members, so an unhealthy validator cannot hide behind a quorum.
    All,
    /// Continue at the first three members whose answers verify over one body: their own
    /// roster identity, the requested body and their signature in the committee's suite.
    /// The counter receives the requests repeated to a member that was
    /// overloaded or, for Commit, had not yet committed the registration.
    Quorum(&'a std::sync::atomic::AtomicU32),
}

/// How long a quorum collection keeps asking one member that ran nothing.
const QUORUM_PATIENCE: Duration = Duration::from_secs(10);

/// One POST per member. `All` returns the four responses in roster order. `Quorum`
/// returns the first three in roster order and leaves the fourth request running.
/// `verify` checks one reply against its roster index and this request's own terms
/// (`verify_member` or `verify_priced_phase_vote_v1`) and returns the body it certifies.
/// A reply counts only when it verifies, and only with replies over an equal body. `All`
/// refuses any other reply. Only three distinct signatures enter a certificate either way.
fn members<R, B: PartialEq>(
    sponsor: &Client,
    committee: &CommitteeEndpoints,
    request: &R,
    collect: Collect<'_>,
    verify: impl Fn(usize, &R::Response) -> Option<B>,
) -> Result<Vec<R::Response>>
where
    R: iroha_torii_shared::private_swap::PrivateSwapRequestV1 + Sync + 'static,
    R::Response: Send + 'static,
{
    use iroha_torii_shared::private_swap::PrivateSwapRouteV1;

    let client = sponsor.client();
    match collect {
        Collect::All => {
            let replies = client.private_swap_committee_v1(&committee.endpoints, request)?;
            let bodies = replies
                .iter()
                .enumerate()
                .map(|(index, reply)| verify(index, reply))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| eyre!("a committee member's reply did not verify"))?;
            ensure!(
                bodies.windows(2).all(|pair| pair[0] == pair[1]),
                "committee members certified different bodies"
            );
            Ok(replies)
        }
        Collect::Quorum(asked_again) => {
            let patience = iroha::client::PrivateSwapQuorumPatienceV1 {
                window: QUORUM_PATIENCE,
                await_committed_state: matches!(R::ROUTE, PrivateSwapRouteV1::Commit),
            };
            let quorum = client.private_swap_committee_quorum_v1(
                &committee.endpoints,
                request,
                patience,
                verify,
            )?;
            asked_again.fetch_add(quorum.asked_again, std::sync::atomic::Ordering::Relaxed);
            Ok(quorum
                .accepted
                .into_iter()
                .map(|(_, reply)| reply)
                .collect())
        }
    }
}

/// Require distinct roster members in roster order, as a certificate lists them.
fn in_roster_order<'a>(
    committee: &CommitteeEndpoints,
    signers: impl Iterator<Item = &'a PeerId>,
) -> bool {
    let roster = &committee.authority.validators;
    let positions = signers
        .map(|signer| roster.iter().position(|member| member == signer))
        .collect::<Option<Vec<_>>>();
    positions.is_some_and(|positions| positions.windows(2).all(|pair| pair[0] < pair[1]))
}

fn phase(
    committee: &CommitteeEndpoints,
    expected: PricedPhaseBodyV1,
    votes: &[PricedPhaseVoteV1],
) -> Result<PricedPhaseCertificateV1> {
    let aggregate = |subset: &[PricedPhaseVoteV1]| {
        aggregate_priced_phase_votes_v1(expected, &committee.authority, subset)
    };
    if votes.len() == 3 {
        ensure!(
            in_roster_order(committee, votes.iter().map(|vote| &vote.signer)),
            "phase quorum did not originate at three roster members"
        );
        return Ok(aggregate(votes)?);
    }
    ensure!(
        votes.len() == 4
            && votes
                .iter()
                .map(|vote| &vote.signer)
                .eq(&committee.authority.validators),
        "phase vote did not originate at the requested validator"
    );
    let cert = aggregate(&votes[..3])?;
    aggregate(&votes[1..])?;
    ensure!(aggregate(votes).is_err(), "accepted a signer superset");
    Ok(cert)
}

/// Join both independent committees before using either result.
fn both_legs<T: Send>(job: impl Fn(usize) -> Result<T> + Sync) -> Result<[T; 2]> {
    let mut rows = collect_bounded_observations(vec![0, 1], TEST_STACK_BYTES, job).into_iter();
    Ok([
        rows.next().expect("first leg")?,
        rows.next().expect("second leg")?,
    ])
}

#[test]
fn priced_parallel_phase_joins_both_legs_and_preserves_order() -> Result<()> {
    let result = both_legs(|i| Ok(1 - i))?;
    ensure!(result == [1, 0]);
    let attempted = std::sync::atomic::AtomicUsize::new(0);
    let failed = both_legs(|i| {
        attempted.fetch_or(1 << i, std::sync::atomic::Ordering::Relaxed);
        ensure!(i != 0, "refused");
        Ok(i)
    });
    ensure!(failed.is_err() && attempted.into_inner() == 3);
    Ok(())
}

/// Priced receipts and replay protection live in the priced bundle map. The ordinary
/// payment maps must change by precisely two fixed-shape note legs at the final Commit.
fn check_note_transition(
    before: &FaultStateObservationV1,
    after: &FaultStateObservationV1,
    completed: u64,
) -> Result<()> {
    if completed == 0 {
        ensure!(
            fault_ledger_identity(before)? == fault_ledger_identity(after)?,
            "priced settlement changed payment state before both Commits"
        );
        return Ok(());
    }
    ensure!(
        before.ledger_commitment != after.ledger_commitment,
        "missing payment state change"
    );
    for (field, delta) in [
        ("governance", 0),
        ("pools", 0),
        ("roots", 2),
        ("nullifiers", 4),
        ("commitments", 6),
        ("encrypted_outputs", 6),
        ("receipts", 0),
        ("replay_markers", 0),
        ("abort_markers", 0),
    ] {
        let expected = fault_count(&before.counts, field)?
            .checked_add(
                completed
                    .checked_mul(delta)
                    .ok_or_else(|| eyre!("delta overflow for {field}"))?,
            )
            .ok_or_else(|| eyre!("count overflow for {field}"))?;
        ensure!(
            fault_count(&after.counts, field)? == expected,
            "incorrect payment map {field}"
        );
    }
    Ok(())
}

#[test]
fn priced_payment_maps_reject_early_partial_or_duplicate_application() -> Result<()> {
    let before = fault_observation_fixture(0, 'a', 0);
    let mut after = fault_observation_fixture(0, 'b', 2);
    check_note_transition(&before, &before, 0)?;
    ensure!(check_note_transition(&before, &after, 1).is_err());
    set_smoke_registration_count(&mut after, "replay_markers", 0);
    set_smoke_registration_count(&mut after, "receipts", 0);
    check_note_transition(&before, &after, 1)?;
    ensure!(check_note_transition(&before, &after, 0).is_err());
    for (field, count) in [
        ("commitments", 3),
        ("nullifiers", 8),
        ("encrypted_outputs", 0),
        ("roots", 1),
    ] {
        let mut wrong = after.clone();
        set_smoke_registration_count(&mut wrong, field, count);
        ensure!(check_note_transition(&before, &wrong, 1).is_err());
    }
    Ok(())
}

fn prepare(
    sponsor: &Client,
    committees: &[CommitteeEndpoints],
    legs: &[GovernedLeg],
    payments: &[PrivateSettlementLegPrivateData; 2],
    intent: &PricedSettlementIntentV1,
    config: &SwapPoolConfigV1,
    evidence: &Evidence,
) -> Result<PricedPrepareBarrierV1> {
    let requests = prepare_requests(
        sponsor,
        committees,
        legs,
        payments,
        intent,
        config,
        evidence,
        Collect::All,
    )?;
    certify_requests(
        sponsor,
        committees,
        &requests,
        &evidence.local,
        Collect::All,
    )
}

/// Collect the two independent custody certificates and auditor approvals
/// before either committee is asked to reserve nullifiers and output commitments.
#[allow(clippy::too_many_arguments)]
fn prepare_requests(
    sponsor: &Client,
    committees: &[CommitteeEndpoints],
    legs: &[GovernedLeg],
    payments: &[PrivateSettlementLegPrivateData; 2],
    intent: &PricedSettlementIntentV1,
    config: &SwapPoolConfigV1,
    evidence: &Evidence,
    collect: Collect<'_>,
) -> Result<[PricedPrepareV1; 2]> {
    ensure!(committees.len() == 2 && legs.len() == 2);
    let authorities = priced_authority_catalog_from_leg_authorities_v1(
        &[legs[0].route, legs[1].route],
        &[
            committees[0].authority.clone(),
            committees[1].authority.clone(),
        ],
    )?;
    let upload = |i: usize| -> Result<PricedAvailabilityCertificateV1> {
        let committee = &committees[i];
        let request = PricedUploadV1 {
            intent: intent.clone(),
            authorities: authorities.clone(),
            shared: evidence.shared.clone(),
            local: evidence.local[i].clone(),
            capsule: evidence.capsules[i].clone(),
            policy: legs[i].policy.clone(),
        };
        let terms = request.as_request().share_terms()?;
        ensure!(*terms.authority() == committee.authority);
        let shares = members(sponsor, committee, &request, collect, |index, share| {
            share
                .verify_member(&terms, index)
                .is_ok()
                .then_some(share.body)
        })?;
        let aggregate =
            |subset: &[_]| PricedAvailabilityCertificateV1::aggregate(&committee.authority, subset);
        if shares.len() == 3 {
            ensure!(
                in_roster_order(committee, shares.iter().map(|share| &share.signer)),
                "custody quorum did not originate at three roster members"
            );
            return Ok(aggregate(&shares)?);
        }
        ensure!(
            shares
                .iter()
                .map(|share| &share.signer)
                .eq(&committee.authority.validators),
            "custody share did not originate at the requested validator"
        );
        let cert = aggregate(&shares[..3])?;
        aggregate(&shares[1..])?;
        ensure!(aggregate(&shares).is_err());
        Ok(cert)
    };
    let availability = both_legs(upload)?;
    let digests = [
        evidence.local[0].delta.digest()?,
        evidence.local[1].delta.digest()?,
    ];
    let manifest = priced_manifest_v1(
        intent,
        config,
        &authorities,
        &evidence.shared,
        digests,
        &availability,
    )?;
    let attest = |i: usize| -> Result<_> {
        let committee = &committees[i];
        let leg = &legs[i];
        let payment = &payments[i];
        leg.governance.validate()?;
        let signed = &leg.governance.body;
        let governance = PrivateSettlementPoolGovernanceProjectionV1 {
            version: signed.version,
            route: signed.route,
            pool_id: signed.pool_id,
            asset_binding_commitment: signed.asset_binding_commitment,
            audit_policy_digest: signed.audit_policy_digest,
            audit_key_epoch: signed.audit_key_epoch,
            lifecycle: signed.lifecycle,
            governance_digest: leg.governance.governance_digest,
            prior_revisions: Vec::new(),
        };
        governance.validate_public_lineage()?;
        let provider = SoftwarePrivateSettlementAuditorCredentialsV1::new(
            leg.auditor_encryption.secret(),
            &leg.auditor_signing,
        );
        let approval = approve_priced_leg_v1(
            &manifest,
            &evidence.local[i],
            &evidence.capsules[i],
            &leg.policy,
            &governance,
            &committee.authority,
            &leg.policy.body.auditors[0].auditor_id,
            &provider,
            |text| {
                text.payer == AccountId::new(payment.payer.public_key().clone())
                    && text.recipient == AccountId::new(payment.recipient.public_key().clone())
                    && text.amount == payment.amount
                    && text.memo == payment.memo
                    && text.asset_definition_id == leg.governance.body.asset_definition_id
            },
            intent.material.authority_context_height,
        )?;
        Ok(PricedPrepareV1 {
            manifest: manifest.clone(),
            authorities: authorities.clone(),
            leg_ordinal: u8::try_from(i)?,
            approvals: vec![approval],
            availability: availability[i].clone(),
        })
    };
    both_legs(attest)
}

/// Keep both requests tied to the same manifest and committee catalog. The
/// independently verified aggregate is required even for a successful POST.
fn certify_requests(
    sponsor: &Client,
    committees: &[CommitteeEndpoints],
    requests: &[PricedPrepareV1; 2],
    local: &[PricedLocalLegV1; 2],
    collect: Collect<'_>,
) -> Result<PricedPrepareBarrierV1> {
    let [a, b] = requests;
    ensure!(
        committees.len() == 2
            && a.leg_ordinal == 0
            && b.leg_ordinal == 1
            && a.manifest == b.manifest
            && a.authorities == b.authorities
            && a.availability.body.shared_evidence_digest == a.manifest.shared_evidence_digest
            && b.availability.body.shared_evidence_digest == a.manifest.shared_evidence_digest,
        "inconsistent Prepare request pair"
    );
    let prepares = both_legs(|i| {
        let committee = &committees[i];
        let expected = priced_phase_body_v1(
            &a.manifest,
            &a.authorities,
            i,
            PrivateSettlementPhaseV1::Prepare,
            None,
        )?;
        phase(
            committee,
            expected,
            &members(sponsor, committee, &requests[i], collect, |index, vote| {
                verify_priced_phase_vote_v1(vote, &committee.authority, index, &expected)
                    .is_ok()
                    .then_some(vote.body)
            })?,
        )
    })?;
    let deltas = local.each_ref().map(|leg| leg.delta.clone());
    let barrier =
        PricedPrepareBarrierV1::new(a.manifest.clone(), a.authorities.clone(), deltas, prepares)?;
    verify_priced_prepare_barrier_v1(&barrier)?;
    Ok(barrier)
}

fn agree(
    network: &Network,
    sponsor: &Client,
    registration: &RegisterPrivateSwapPoolV1,
    expected_head: SwapPoolHeadV1,
    barrier: Option<(&PricedPrepareBarrierV1, usize)>,
) -> Result<(FaultStateObservationV1, Option<PricedBundleStateV1>)> {
    let pending = usize::from(barrier.is_some_and(|(_, count)| count < 2));
    let ledger = converged_ledger(network, sponsor, pending)?;
    let common = observe_book(
        network,
        sponsor,
        registration,
        expected_head,
        barrier,
        ledger.height,
        true,
    )?;
    Ok((ledger, common))
}

/// Require one replicated payment ledger and exactly the locks of all pending swaps.
fn converged_ledger(
    network: &Network,
    sponsor: &Client,
    pending: usize,
) -> Result<FaultStateObservationV1> {
    let locks = u64::try_from(PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)?
        .checked_mul(u64::try_from(pending)?)
        .ok_or_else(|| eyre!("lock count overflow"))?;
    let start = Instant::now();
    let ledger = loop {
        let height = sponsor
            .client()
            .get_privacy_capabilities()?
            .committed_height;
        let snapshot = capture_fault_state_snapshot(network, "priced-commit")?;
        ensure!(snapshot.validators.len() == network.all_peers().count());
        if snapshot.validators.iter().all(|row| row.height == height) {
            // The replicated maps must agree. A committee's local custody records
            // are specific to its own leg and can retire asynchronously.
            let first = snapshot
                .validators
                .first()
                .ok_or_else(|| eyre!("empty validator set"))?;
            let identity = fault_ledger_identity(first)?;
            for row in &snapshot.validators {
                ensure!(
                    fault_ledger_identity(row)? == identity
                        && row.replicated_staged_lock_commitment
                            == first.replicated_staged_lock_commitment
                        && fault_count(&row.counts, "replicated_staged_locks")? == locks,
                    "incorrect payment ledger or registration locks at peer {}",
                    row.peer_index
                );
            }
            break first.clone();
        }
        ensure!(
            start.elapsed() < FINALITY_TIMEOUT,
            "priced validator heights failed to converge"
        );
        std::thread::sleep(POLL_INTERVAL);
    };
    Ok(ledger)
}

/// A batch may span blocks. Each receipt must be anchored at its own certified
/// carrier height even when a later book finished in the current block.
fn observe_book(
    network: &Network,
    sponsor: &Client,
    registration: &RegisterPrivateSwapPoolV1,
    expected_head: SwapPoolHeadV1,
    barrier: Option<(&PricedPrepareBarrierV1, usize)>,
    height: u64,
    at_tip: bool,
) -> Result<Option<PricedBundleStateV1>> {
    let peers = network.all_peers().cloned().enumerate().collect();
    let network_id = network.network_id();
    let observations = collect_bounded_observations(
        peers,
        TEST_STACK_BYTES,
        |(index, peer): (usize, NetworkPeer)| -> Result<_> {
            let endpoint = Url::parse(&peer.torii_url())?;
            let pool = sponsor
                .client()
                .private_swap_request_v1(
                    &endpoint,
                    &PricedPoolQueryV1 {
                        pool_id: registration.config.pool_id,
                    },
                )
                .wrap_err_with(|| format!("read pool from peer {index}"))?;
            pool.pool.validate(&network_id)?;
            ensure!(
                pool.height == height
                    && pool.pool.owner == *ALICE_ID
                    && pool.pool.config == registration.config
                    && pool.pool.initial_head == registration.initial_head()
                    && pool.pool.creation_nonce == registration.creation_nonce
                    && pool.pool.head == expected_head,
                "different committed book at peer {index}"
            );
            if let Some((expected, recorded)) = barrier {
                let view = sponsor.client().private_swap_request_v1(
                    &endpoint,
                    &PricedBundleQueryV1 {
                        bundle_id: expected.manifest.intent.bundle_id,
                    },
                )?;
                ensure!(view.height == height && view.bundle.barrier() == expected);
                match &view.bundle {
                    PricedBundleStateV1::Registered(row) => {
                        row.validate_shape()?;
                        ensure!(
                            recorded < 2
                                && row.recorded[0].is_some() == (recorded == 1)
                                && row.recorded[1].is_none(),
                            "unexpected partial settlement"
                        );
                    }
                    PricedBundleStateV1::Completed(receipt) => {
                        receipt.validate_shape()?;
                        ensure!(
                            recorded == 2
                                && receipt.successor == expected_head
                                && receipt.finalized_at.height <= height
                                && (!at_tip || receipt.finalized_at.height == height)
                        );
                        for (i, commit) in receipt.commits.iter().enumerate() {
                            ensure!(
                                usize::from(verify_priced_commit_certificate_v1(
                                    expected,
                                    &commit.certificate
                                )?) == i
                            );
                        }
                    }
                    PricedBundleStateV1::Released(_) => return Err(eyre!("unexpected release")),
                }
                return Ok(Some(view.bundle));
            }
            Ok(None)
        },
    );
    let mut observations = observations.into_iter();
    let common = observations
        .next()
        .ok_or_else(|| eyre!("missing pool observations"))??;
    for (index, other) in observations.enumerate() {
        ensure!(
            common == other?,
            "inconsistent receipt at peer {}",
            index + 1
        );
    }
    Ok(common)
}

fn commit_votes(
    sponsor: &Client,
    committees: &[CommitteeEndpoints],
    barrier: &PricedPrepareBarrierV1,
    collect: Collect<'_>,
) -> Result<[PricedPhaseCertificateV1; 2]> {
    let commit = |i: usize| -> Result<_> {
        let committee = &committees[i];
        let request = PricedCommitV1 {
            bundle_id: barrier.manifest.intent.bundle_id,
            leg_ordinal: u8::try_from(i)?,
        };
        let expected = barrier.expected_phase_body(i, PrivateSettlementPhaseV1::Commit)?;
        let certificate = phase(
            committee,
            expected,
            &members(sponsor, committee, &request, collect, |index, vote| {
                verify_priced_phase_vote_v1(vote, &committee.authority, index, &expected)
                    .is_ok()
                    .then_some(vote.body)
            })?,
        )?;
        ensure!(usize::from(verify_priced_commit_certificate_v1(barrier, &certificate)?) == i);
        Ok(certificate)
    };
    both_legs(commit)
}

fn run_priced(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
    direction: SwapDirectionV1,
    restart: bool,
) -> Result<()> {
    ensure!(network.all_peers().count() == shape.process_count());
    prepare_participant_assets(network, shape)?;
    let sponsor = network.client();
    let routes = routes_from_network(network, shape)?;
    let committees = committees_from_network(network, shape, &routes)?;
    let activation = require_genesis_private_note_profile(&sponsor)?;
    let expiry = activation
        .checked_add(1000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let legs = governed_legs(&routes, activation, expiry)?;
    let market = market(network.network_id(), &legs, expiry, direction)?;
    let registration = market.registration.clone();
    let payments = market.payments.clone();
    activate_governed_private_pools(&sponsor, network.network_id(), &legs, &payments, expiry)?;
    let pool_tx = submit(&sponsor, registration.clone().into()).wrap_err("register DLMM pool")?;
    let old = registration.initial_head();
    let (before, _) = agree(network, &sponsor, &registration, old, None)?;
    let height = sponsor
        .client()
        .get_privacy_capabilities()?
        .committed_height;
    let terms = proof_manifest(network.network_id(), height, expiry, &legs)?;
    let intent = priced_intent(&terms, market.term.clone())?;
    intent.validate_against_config(&registration.config)?;
    let authority = [
        committees[0].authority.digest()?,
        committees[1].authority.digest()?,
    ];
    let opening = sponsor_nexus_fee_balance(&sponsor)?;
    let start = Instant::now();
    let evidence = prove_exchange(&terms, &intent, &legs, authority, market)?;
    let proved = start.elapsed();
    let barrier = prepare(
        &sponsor,
        &committees,
        &legs,
        &payments,
        &intent,
        &registration.config,
        &evidence,
    )
    .wrap_err("certify DLMM availability, audits and Prepare votes")?;
    let prepared = start.elapsed();
    let prepare_tx = submit(
        &sponsor,
        RegisterPricedSettlementPrepareV1::new(barrier.clone()).into(),
    )
    .wrap_err("register both priced prepares")?;
    let check_registered = || -> Result<_> {
        let (ledger, row) = agree(network, &sponsor, &registration, old, Some((&barrier, 0)))?;
        check_note_transition(&before, &ledger, 0)?;
        Ok(row)
    };
    let prepared_row = check_registered()?;
    let registered = start.elapsed();
    if restart {
        // Requiring a fresh Commit from this participant exercises durable staged evidence.
        let index = shape.committee_range(1).start;
        let stopped = stop_peer_for_quorum_progress(network, runtime, index, 1)?;
        restart_quorum_progress_peer(network, runtime, stopped)?;
        ensure!(
            check_registered()? == prepared_row,
            "registration changed across restart"
        );
    }
    let commits = commit_votes(&sponsor, &committees, &barrier, Collect::All)?;
    let voted = start.elapsed();
    let mut final_row = None;
    let mut carriers = vec![pool_tx, prepare_tx];
    for (i, certificate) in commits.iter().enumerate() {
        carriers.push(
            submit(
                &sponsor,
                RecordPricedSettlementCommitV1::new(certificate.clone()).into(),
            )
            .wrap_err_with(|| format!("record priced commit {i}"))?,
        );
        let (ledger, row) = agree(
            network,
            &sponsor,
            &registration,
            if i == 0 { old } else { evidence.successor },
            Some((&barrier, i + 1)),
        )?;
        check_note_transition(&before, &ledger, u64::from(i == 1))?;
        final_row = Some((ledger, row));
    }
    let Some((terminal, Some(PricedBundleStateV1::Completed(receipt)))) = final_row else {
        return Err(eyre!("no final receipt"));
    };
    for (expected, actual) in commits.iter().zip(&receipt.commits) {
        ensure!(expected == &actual.certificate);
    }
    let observed = start.elapsed();
    let at = receipt.finalized_at.height;
    // Bind the observation to all four signed transactions on each authenticated history,
    // including both stages where the predecessor must still be current.
    let expected_heights = [
        height,
        receipt.registered_at.height,
        receipt.commits[0].recorded_at.height,
        at,
    ];
    ensure!(expected_heights.windows(2).all(|pair| pair[0] < pair[1]));
    let authenticate = |observation| -> Result<_> {
        let (checked, _) = collect_signed_rs16_finality_using(
            network,
            runtime,
            at,
            observation,
            None,
            |_, _, _, client| {
                let history = authenticated_native_history(network, client)?;
                for (tx, expected) in carriers.iter().zip(expected_heights) {
                    let block = canonical_carrier_in_history(&history, tx.hash_as_entrypoint())?
                        .ok_or_else(|| eyre!("priced carrier absent from certified history"))?;
                    ensure!(
                        block.header().height().get() == expected
                            && block
                                .external_transactions()
                                .any(|candidate| candidate == tx),
                        "certified carrier differs at height {expected}"
                    );
                }
                history
                    .into_iter()
                    .find(|block| block.committed().height() == at)
                    .ok_or_else(|| eyre!("missing final certified block"))
            },
        )?;
        Ok(checked)
    };
    let finality = authenticate(FinalityObservationV1::LiveTransport(None))?;
    ensure!(finality.observations == u64::try_from(shape.process_count())?);
    ensure!(evidence.pending.root() == receipt.successor.root.into_bytes());
    ensure_exact_private_settlement_carrier_fees(
        &opening,
        &sponsor_nexus_fee_balance(&sponsor)?,
        3,
        "priced",
    )?;
    let verified = start.elapsed();
    if restart {
        let stopped = stop_peer_for_quorum_progress(network, runtime, 0, 2)?;
        restart_quorum_progress_peer(network, runtime, stopped)?;
        let (replayed, restored) = agree(
            network,
            &sponsor,
            &registration,
            evidence.successor,
            Some((&barrier, 2)),
        )?;
        ensure!(fault_ledger_identity(&replayed)? == fault_ledger_identity(&terminal)?);
        ensure!(restored == Some(PricedBundleStateV1::Completed(receipt.clone())));
        let checked = authenticate(FinalityObservationV1::Restored(&finality.anchor))?;
        ensure!(checked == finality);
    }
    eprintln!(
        "BCK26_DLMM_NETWORK_V1 direction={direction:?} restart={restart} peers={} visits=4 carriers=4 roots=2 nullifiers=4 outputs=6 proved_us={} prepared_us={} registered_us={} voted_us={} observed_us={} verified_us={} height={at} block={} receipt={}",
        finality.observations,
        proved.as_micros(),
        prepared.as_micros(),
        registered.as_micros(),
        voted.as_micros(),
        observed.as_micros(),
        verified.as_micros(),
        finality.anchor.block_hash,
        receipt.digest()?
    );
    Ok(())
}

fn priced_localnet(
    suite: PrivateSettlementCommitteeSuiteV1,
    direction: SwapDirectionV1,
    restart: bool,
) -> Result<()> {
    std::thread::Builder::new()
        .name("priced-localnet".to_owned())
        .stack_size(TEST_STACK_BYTES)
        .spawn(move || priced_processes(suite, direction, restart))?
        .join()
        .map_err(|_| eyre!("priced localnet worker panicked"))?
}

fn priced_processes(
    suite: PrivateSettlementCommitteeSuiteV1,
    direction: SwapDirectionV1,
    restart: bool,
) -> Result<()> {
    priced_network_in(
        suite,
        format!("bck26-priced-{suite:?}-{direction:?}-{restart}"),
        REAL_PROCESS_VALIDATOR_WORKER_THREADS,
        |network, runtime, shape| {
            ensure_validator_suite(network, suite)?;
            run_priced(network, runtime, shape, direction, restart)
        },
    )
}

/// Developer override for a cadence sweep of the priced benchmarks.
const PRICED_BLOCK_CADENCE_ENV: &str = "BCK26_BLOCK_CADENCE_MS";

fn parse_block_cadence(value: Option<&str>) -> Result<Duration> {
    let Some(value) = value else {
        return Ok(REAL_PROCESS_BENCHMARK_BLOCK_CADENCE);
    };
    let millis = value
        .parse::<u64>()
        .ok()
        .filter(|millis| (50..=10_000).contains(millis))
        .ok_or_else(|| eyre!("{PRICED_BLOCK_CADENCE_ENV} must be 50..=10000 milliseconds"))?;
    Ok(Duration::from_millis(millis))
}

/// The committed block cadence of a priced run. The default is the protocol
/// default. The override selects another genesis parameter for all twelve
/// processes of one fresh network; it is not a node setting.
fn priced_block_cadence() -> Result<Duration> {
    parse_block_cadence(std::env::var(PRICED_BLOCK_CADENCE_ENV).ok().as_deref())
}

#[test]
fn priced_block_cadence_defaults_to_the_protocol_cadence_and_bounds_the_override() -> Result<()> {
    ensure!(parse_block_cadence(None)? == REAL_PROCESS_BENCHMARK_BLOCK_CADENCE);
    ensure!(parse_block_cadence(Some("250"))? == Duration::from_millis(250));
    for refused in ["", "0", "49", "10001", "1s", "-1"] {
        ensure!(parse_block_cadence(Some(refused)).is_err());
    }
    Ok(())
}

/// Developer selection of the transaction gossip profile of the priced benchmarks.
const PRICED_TX_GOSSIP_ENV: &str = "BCK26_TX_GOSSIP_MS";

/// Node-local transaction gossip of one priced run: the period in
/// milliseconds and the number of periods before a transaction is sent again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TxGossip {
    period_ms: u64,
    resend_ticks: u32,
}

/// Without a value every process keeps the node default of one second. The
/// period paces resends. A peer forwards a newly admitted transaction after at
/// most 5 ms, so one submitted to a peer that is not proposing waits for a tick
/// only when it has to be sent again. A value selects the generated localnet's
/// profile: that period and a resend and target reshuffle horizon of 100 ms.
fn parse_tx_gossip(value: Option<&str>) -> Result<Option<TxGossip>> {
    use iroha_config::parameters::defaults::network::LOCALNET_TRANSACTION_GOSSIP_HORIZON_MS as HORIZON;

    let Some(value) = value else {
        return Ok(None);
    };
    let period_ms = value
        .parse::<u64>()
        .ok()
        .filter(|millis| (1..=1000).contains(millis))
        .ok_or_else(|| eyre!("{PRICED_TX_GOSSIP_ENV} must be 1..=1000 milliseconds"))?;
    Ok(Some(TxGossip {
        period_ms,
        resend_ticks: u32::try_from(HORIZON.div_ceil(period_ms))?,
    }))
}

fn priced_tx_gossip() -> Result<Option<TxGossip>> {
    parse_tx_gossip(std::env::var(PRICED_TX_GOSSIP_ENV).ok().as_deref())
}

/// The transaction gossip period in effect, for the result rows.
fn priced_tx_gossip_ms() -> Result<u128> {
    Ok(priced_tx_gossip()?.map_or_else(
        || iroha_config::parameters::defaults::network::TRANSACTION_GOSSIP_PERIOD.as_millis(),
        |gossip| u128::from(gossip.period_ms),
    ))
}

#[test]
fn priced_tx_gossip_keeps_the_node_default_unless_a_bounded_period_is_selected() -> Result<()> {
    ensure!(parse_tx_gossip(None)?.is_none());
    let profile = |period_ms, resend_ticks| {
        Some(TxGossip {
            period_ms,
            resend_ticks,
        })
    };
    ensure!(parse_tx_gossip(Some("100"))? == profile(100, 1));
    ensure!(parse_tx_gossip(Some("30"))? == profile(30, 4));
    ensure!(parse_tx_gossip(Some("1000"))? == profile(1000, 1));
    for refused in ["", "0", "1001", "100ms", "-1"] {
        ensure!(parse_tx_gossip(Some(refused)).is_err());
    }
    Ok(())
}

fn priced_network(
    seed: String,
    validator_rayon_threads: u64,
    run: impl FnOnce(&Network, &tokio::runtime::Runtime, TopologyShape) -> Result<()>,
) -> Result<()> {
    priced_network_in(
        PrivateSettlementCommitteeSuiteV1::BlsNormal,
        seed,
        validator_rayon_threads,
        run,
    )
}

/// As [`priced_network`], with every validator of the network in one consensus suite.
fn priced_network_in(
    suite: PrivateSettlementCommitteeSuiteV1,
    seed: String,
    validator_rayon_threads: u64,
    run: impl FnOnce(&Network, &tokio::runtime::Runtime, TopologyShape) -> Result<()>,
) -> Result<()> {
    use iroha_config::parameters::defaults::network::LOCALNET_TRANSACTION_GOSSIP_HORIZON_MS as HORIZON;

    let shape = TopologyShape::new(2);
    shape.validate()?;
    let workers = i64::try_from(validator_rayon_threads)?;
    ensure!(workers > 0);
    let gossip = priced_tx_gossip()?;
    let recipe = SetParameter::new(Parameter::Custom(private_swap_genesis_parameter_v1()?));
    let builder =
        localnet_builder_with_genesis(shape, priced_block_cadence()?, vec![vec![recipe.into()]])
            .with_base_seed(seed)
            .with_config_layer(move |layer| {
                layer.write(["concurrency", "rayon_global_threads"], workers);
                if let Some(gossip) = gossip {
                    let horizon = i64::try_from(HORIZON).expect("100 ms");
                    for (key, value) in [
                        (
                            "transaction_gossip_period_ms",
                            i64::try_from(gossip.period_ms).expect("at most one second"),
                        ),
                        (
                            "transaction_gossip_resend_ticks",
                            i64::from(gossip.resend_ticks),
                        ),
                        ("transaction_gossip_public_target_reshuffle_ms", horizon),
                        ("transaction_gossip_restricted_target_reshuffle_ms", horizon),
                    ] {
                        layer.write(["network", key], value);
                    }
                }
            })
            .with_private_settlement_route_control();
    let builder = match suite {
        PrivateSettlementCommitteeSuiteV1::BlsNormal => builder,
        PrivateSettlementCommitteeSuiteV1::MlDsa65 => builder.with_ml_dsa_validators(),
    };
    let context = "priced_private_swap";
    let startup = Instant::now();
    let started = sandbox::start_network_blocking_or_skip(builder, context)?;
    let (network, runtime) = sandbox::enforce_network_start_requirement(started, context)?
        .ok_or_else(|| eyre!("network was skipped"))?;
    let result = verify_controller_readiness(
        &network,
        &runtime,
        startup.checked_add(network.peer_startup_timeout()),
    )
    .and_then(|()| run(&network, &runtime, shape));
    runtime.block_on(network.shutdown());
    for peer in network.all_peers() {
        ensure!(
            runtime.block_on(peer.process_id()).is_none(),
            "validator still running"
        );
    }
    result
}

#[test]
#[ignore = "twelve fresh processes and three real STARKs"]
fn priced_dlmm_base_in() -> Result<()> {
    priced_localnet(
        PrivateSettlementCommitteeSuiteV1::BlsNormal,
        SwapDirectionV1::BaseIn,
        false,
    )
}

#[test]
#[ignore = "twelve fresh ML-DSA-65 validators and three real STARKs"]
fn priced_dlmm_base_in_on_ml_dsa_validators() -> Result<()> {
    priced_localnet(
        PrivateSettlementCommitteeSuiteV1::MlDsa65,
        SwapDirectionV1::BaseIn,
        false,
    )
}

#[test]
#[ignore = "reverse order, participant restart before Commit and global replay after finality"]
fn priced_dlmm_quote_in_restart() -> Result<()> {
    priced_localnet(
        PrivateSettlementCommitteeSuiteV1::BlsNormal,
        SwapDirectionV1::QuoteIn,
        true,
    )
}
