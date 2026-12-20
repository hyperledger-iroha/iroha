//! Ordered contention between two valid limit orders on one predecessor.
//! Both orders spend the same funded notes. The client controls delivery order
//! at each member so both requests have a positive control on a real validator.

use super::*;
use iroha::client::PrivateSwapHttpError;
use iroha_data_model::nexus::{
    PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PrivateSettlementPhaseV1, priced_phase_body_v1,
};
use std::collections::BTreeSet;

const QUORUM: usize = PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1 as usize;

/// Replan from the private openings. Use the same trader, quantities and funding
/// while changing the minimum, recipient note key, order blinding and memos.
fn competing_order(first: &Market, expiry: u64) -> Result<Market> {
    let book = PrivateSwapBookV1::from_leaves(*first.book.openings())?;
    let registration = first.registration.clone();
    let mut term = first.term.clone();
    let payee_secret = rand::random();
    let mut payments = first.payments.clone();
    let order = PrivateSwapOrderV1 {
        pool_id: term.pool_id.into_bytes(),
        direction: match term.direction {
            SwapDirectionV1::BaseIn => PrivateSwapDirectionV1::BaseIn,
            SwapDirectionV1::QuoteIn => PrivateSwapDirectionV1::QuoteIn,
        },
        amount_in: payments[usize::from(term.paying_ordinal)].amount,
        min_out: first.plan.output(),
        payee_authority: derive_note_authority_v1(&payee_secret)?,
        expiry,
        blind: rand::random(),
    };
    term.order_cm = SwapOrderCommitmentV1::new(order.commitment());
    for payment in &mut payments {
        payment.memo.extend_from_slice(b"-contender");
    }
    let plan = book.plan(
        apx1_config_input_v1(&registration.config),
        PrivateSwapPoolHeadInputV1 {
            epoch: term.predecessor.epoch,
            active_rank: term.predecessor.active_rank,
            root: term.predecessor.root.into_bytes(),
        },
        order,
        &mut rand::rng(),
    )?;
    ensure!(
        first.term.order_cm != term.order_cm
            && first.plan.output() == plan.output()
            && first.plan.successor().active_rank == plan.successor().active_rank
            && first.plan.successor().root != plan.successor().root,
        "expected two distinct full fills of the same book"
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

/// The SDK reports a redacted HTTP status. Transport failures, overload, an
/// unavailable peer and a returned vote are all failures for this observation.
fn require_refusal<T>(response: Result<T>) -> Result<()> {
    let Err(error) = response else {
        return Err(eyre!("received a vote for a conflicting or stale request"));
    };
    ensure!(
        error
            .downcast_ref::<PrivateSwapHttpError>()
            .is_some_and(|e| e.status == 400 && e.phase_rejected),
        "expected a uniform phase refusal, got {error}"
    );
    Ok(())
}

/// All members receive the same two requests. Three see A first and the fourth
/// sees B first. Check every individual signature, including the minority vote
/// that can never enter a valid certificate. Both orders already have custody.
fn contend(
    sponsor: &Client,
    committee: &CommitteeEndpoints,
    leg: usize,
    requests: [&PricedPrepareV1; 2],
) -> Result<PricedPhaseCertificateV1> {
    ensure!(
        committee.endpoints.len() == QUORUM + 1
            && committee.authority.validators.len() == QUORUM + 1
    );
    let bodies = requests.map(|r| {
        priced_phase_body_v1(
            &r.manifest,
            &r.authorities,
            leg,
            PrivateSettlementPhaseV1::Prepare,
            None,
        )
    });
    let [a, b] = bodies;
    let expected = [a?, b?];
    ensure!(expected[0].bundle_id != expected[1].bundle_id);
    let jobs = committee.endpoints.iter().enumerate().collect();
    let votes = collect_bounded_observations(
        jobs,
        TEST_STACK_BYTES,
        |(index, endpoint): (usize, &Url)| -> Result<_> {
            let first = usize::from(index == QUORUM);
            let vote = sponsor
                .client()
                .private_swap_request_v1(endpoint, requests[first])?;
            vote.validate_shape()?;
            ensure!(
                vote.body == expected[first]
                    && vote.signer == committee.authority.validators[index]
            );
            iroha_crypto::Signature::try_from_bytes(&vote.signature)
                .map_err(|_| eyre!("invalid priced vote signature encoding"))?
                .verify(vote.signer.public_key(), &vote.body.signature_preimage()?)
                .map_err(|_| eyre!("invalid priced vote signature"))?;
            require_refusal(
                sponsor
                    .client()
                    .private_swap_request_v1(endpoint, requests[1 - first]),
            )?;
            Ok(vote)
        },
    )
    .into_iter()
    .collect::<Result<Vec<_>>>()?;
    ensure!(
        aggregate_priced_phase_votes_v1(expected[1], &committee.authority, &votes[QUORUM..])
            .is_err()
    );
    ensure!(
        aggregate_priced_phase_votes_v1(expected[0], &committee.authority, &votes[1..]).is_err()
    );
    Ok(aggregate_priced_phase_votes_v1(
        expected[0],
        &committee.authority,
        &votes[..QUORUM],
    )?)
}

/// A global registration alone cannot stand in for the exact local Prepare
/// record. The member that staged B must refuse to sign Commit for A.
fn commit_winner(
    sponsor: &Client,
    committee: &CommitteeEndpoints,
    leg: usize,
    barrier: &PricedPrepareBarrierV1,
) -> Result<PricedPhaseCertificateV1> {
    let request = PricedCommitV1 {
        bundle_id: barrier.manifest.intent.bundle_id,
        leg_ordinal: u8::try_from(leg)?,
    };
    let mut responses = collect_bounded_observations(
        committee.endpoints.iter().collect(),
        TEST_STACK_BYTES,
        |endpoint: &Url| sponsor.client().private_swap_request_v1(endpoint, &request),
    );
    ensure!(responses.len() == QUORUM + 1);
    require_refusal(
        responses
            .pop()
            .ok_or_else(|| eyre!("missing fourth Commit observation"))?,
    )?;
    let votes = responses.into_iter().collect::<Result<Vec<_>>>()?;
    ensure!(
        votes
            .iter()
            .map(|v| &v.signer)
            .eq(committee.authority.validators.iter().take(QUORUM))
    );
    let certificate = aggregate_priced_phase_votes_v1(
        barrier.expected_phase_body(leg, PrivateSettlementPhaseV1::Commit)?,
        &committee.authority,
        &votes,
    )?;
    ensure!(usize::from(verify_priced_commit_certificate_v1(barrier, &certificate)?) == leg);
    Ok(certificate)
}

fn execute(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    shape: TopologyShape,
) -> Result<()> {
    ensure!(shape.process_count() == 12 && network.all_peers().count() == 12);
    prepare_participant_assets(network, shape)?;
    let sponsor = network.client();
    let id = network.network_id();
    let routes = routes_from_network(network, shape)?;
    let committees = committees_from_network(network, shape, &routes)?;
    ensure!(committees.len() == 2);
    let activation = require_genesis_private_note_profile(&sponsor)?;
    let expiry = activation
        .checked_add(1000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let legs = governed_legs(&routes, activation, expiry)?;
    let first = market(id, &legs, expiry, SwapDirectionV1::BaseIn)?;
    let second = competing_order(&first, expiry)?;
    let registration = first.registration.clone();
    let old = registration.initial_head();
    activate_governed_private_pools(&sponsor, id, &legs, &first.payments, expiry)?;
    let pool_tx = submit(&sponsor, registration.clone().into())?;
    let (before, _) = agree(network, &sponsor, &registration, old, None)?;
    let opening = sponsor_nexus_fee_balance(&sponsor)?;
    let terms = proof_manifest(id, before.height, expiry, &legs)?;
    let authority = [
        committees[0].authority.digest()?,
        committees[1].authority.digest()?,
    ];
    let start = Instant::now();
    let mut orders = collect_bounded_observations(
        vec![first, second],
        TEST_STACK_BYTES,
        |order: Market| -> Result<_> {
            let dispatched = start.elapsed();
            let intent = priced_intent(&terms, order.term.clone())?;
            intent.validate_against_config(&registration.config)?;
            let payments = order.payments.clone();
            let evidence = prove_exchange(&terms, &intent, &legs, authority, order)?;
            let proved = start.elapsed();
            let requests = prepare_requests(
                &sponsor,
                &committees,
                &legs,
                &payments,
                &intent,
                &registration.config,
                &evidence,
                Collect::All,
            )?;
            Ok((requests, evidence, dispatched, proved))
        },
    )
    .into_iter();
    let (a, first, a_start, a_end) = orders
        .next()
        .ok_or_else(|| eyre!("missing first order"))??;
    let (b, second, b_start, b_end) = orders
        .next()
        .ok_or_else(|| eyre!("missing second order"))??;
    ensure!(
        a_start.max(b_start) < a_end.min(b_end),
        "proof intervals did not overlap"
    );
    let (successor, other) = (first.successor, second.successor);
    ensure!(successor != other && successor.epoch == other.epoch);
    let proofs = [&first, &second].map(|evidence| {
        [
            Hash::new(&evidence.local[0].apz_proof),
            Hash::new(&evidence.local[1].apz_proof),
            Hash::new(&evidence.shared.apx_proof),
        ]
    });
    ensure!(proofs.iter().flatten().collect::<BTreeSet<_>>().len() == 6);
    for (pair, evidence) in [(&a, &first), (&b, &second)] {
        ensure!(
            pair[0].manifest == pair[1].manifest
                && pair[0].authorities == pair[1].authorities
                && pair[0].manifest.shared_evidence_digest == evidence.shared.digest()?
                && pair[0].manifest.intent.swap.predecessor == old
        );
    }
    for i in 0..2 {
        let left = &first.local[i].statement;
        let right = &second.local[i].statement;
        ensure!(
            left.pool_id == right.pool_id
                && left.anchor_root == right.anchor_root
                && left.anchor_epoch == right.anchor_epoch
                && left.nullifiers[0] == right.nullifiers[0]
                && left.output_commitments[0] != right.output_commitments[0]
        );
    }
    let prepares = both_legs(|i| contend(&sponsor, &committees[i], i, [&a[i], &b[i]]))?;
    let barrier = PricedPrepareBarrierV1::new(
        a[0].manifest.clone(),
        a[0].authorities.clone(),
        first.local.each_ref().map(|r| r.delta.clone()),
        prepares,
    )?;
    verify_priced_prepare_barrier_v1(&barrier)?;
    let (staged, _) = agree(network, &sponsor, &registration, old, None)?;
    ensure!(staged.height == before.height && opening == sponsor_nexus_fee_balance(&sponsor)?);
    check_note_transition(&before, &staged, 0)?;
    let register = submit(
        &sponsor,
        RegisterPricedSettlementPrepareV1::new(barrier.clone()).into(),
    )?;
    let (registered, _) = agree(network, &sponsor, &registration, old, Some((&barrier, 0)))?;
    check_note_transition(&before, &registered, 0)?;
    let commits = both_legs(|i| commit_winner(&sponsor, &committees[i], i, &barrier))?;
    let record = |i: usize| {
        submit(
            &sponsor,
            RecordPricedSettlementCommitV1::new(commits[i].clone()).into(),
        )
    };
    let one = record(0)?;
    let (locked, _) = agree(network, &sponsor, &registration, old, Some((&barrier, 1)))?;
    check_note_transition(&before, &locked, 0)?;
    let two = record(1)?;
    let (terminal, row) = agree(
        network,
        &sponsor,
        &registration,
        successor,
        Some((&barrier, 2)),
    )?;
    check_note_transition(&before, &terminal, 1)?;
    let Some(PricedBundleStateV1::Completed(receipt)) = row else {
        return Err(eyre!("missing winning receipt"));
    };
    ensure!(
        receipt
            .commits
            .iter()
            .zip(&commits)
            .all(|(v, c)| &v.certificate == c)
            && receipt.note_policy_revisions
                == [
                    legs[0].governance.governance_digest,
                    legs[1].governance.governance_digest
                ]
    );
    // The exact requests which previously returned minority votes are now stale.
    both_legs(|i| {
        for endpoint in &committees[i].endpoints {
            require_refusal(sponsor.client().private_swap_request_v1(endpoint, &b[i]))?;
        }
        Ok(())
    })?;
    let (after, recovered) = agree(
        network,
        &sponsor,
        &registration,
        successor,
        Some((&barrier, 2)),
    )?;
    ensure!(
        after.height == terminal.height
            && recovered.as_ref() == Some(&PricedBundleStateV1::Completed(receipt.clone()))
    );
    check_note_transition(&terminal, &after, 0)?;
    ensure_exact_private_settlement_carrier_fees(
        &opening,
        &sponsor_nexus_fee_balance(&sponsor)?,
        3,
        "shared predecessor",
    )?;
    let at = receipt.finalized_at.height;
    let positions = [
        receipt.registered_at,
        receipt.commits[0].recorded_at,
        receipt.commits[1].recorded_at,
    ];
    ensure!(
        positions[0].height == registered.height
            && positions[1].height == locked.height
            && positions[2] == receipt.finalized_at
    );
    let carriers = [&pool_tx, &register, &one, &two];
    let (finality, _) = collect_signed_rs16_finality_using(
        network,
        runtime,
        at,
        FinalityObservationV1::LiveTransport(None),
        None,
        |_, _, _, client| {
            let history = authenticated_native_history(network, client)?;
            let mut seen = 0;
            for certified in &history {
                let block = certified.committed().block();
                let h = block.header().height().get();
                if h < before.height {
                    continue;
                }
                for (index, entry) in block.network_entrypoints().enumerate() {
                    if let TransactionEntrypoint::External(tx) = entry {
                        ensure!(
                            carriers.get(seen).copied() == Some(tx),
                            "unexpected signed carrier"
                        );
                        if seen == 0 {
                            ensure!(h == before.height);
                        } else {
                            let position = positions[seen - 1];
                            ensure!(
                                position.height == h
                                    && usize::try_from(position.transaction_index) == Ok(index)
                            );
                        }
                        seen += 1;
                    }
                }
            }
            ensure!(seen == carriers.len(), "incomplete history");
            history
                .into_iter()
                .find(|block| block.committed().height() == at)
                .ok_or_else(|| eyre!("missing terminal block"))
        },
    )?;
    ensure!(finality.observations == 12);
    eprintln!(
        "BCK26_DLMM_CONTENTION_V1 orders=2 peers=12 books=1 visits=4 apz=4 apx=2 winner_prepares=6 other_prepares=2 prepare_refusals=8 commit_votes=6 commit_refusals=2 stale_refusals=8 winners=1 carriers=4 fees=3 roots=2 nullifiers=4 outputs=6 winner={} other={} receipt={} height={at} block={} verified_us={} apz0_hash={} apz1_hash={} apx_hash={} other_apz0_hash={} other_apz1_hash={} other_apx_hash={}",
        barrier.manifest.intent.bundle_id.as_hash(),
        b[0].manifest.intent.bundle_id.as_hash(),
        receipt.digest()?,
        finality.anchor.block_hash,
        start.elapsed().as_micros(),
        proofs[0][0],
        proofs[0][1],
        proofs[0][2],
        proofs[1][0],
        proofs[1][1],
        proofs[1][2]
    );
    Ok(())
}

#[test]
fn contenders_bind_independent_orders_to_identical_funding() -> Result<()> {
    let id =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"shared book")));
    let routes = measurement_routes_v1(2)?;
    let legs = governed_legs(&routes, 10, 100)?;
    let terms = proof_manifest(id, 10, 100, &legs)?;
    for direction in [SwapDirectionV1::BaseIn, SwapDirectionV1::QuoteIn] {
        let a = market(id, &legs, 100, direction)?;
        let b = competing_order(&a, 100)?;
        ensure!(a.term.predecessor == b.term.predecessor && a.registration == b.registration);
        ensure!(a.plan.successor().root != b.plan.successor().root);
        let intents = [
            priced_intent(&terms, a.term.clone())?,
            priced_intent(&terms, b.term.clone())?,
        ];
        ensure!(intents[0].bundle_id != intents[1].bundle_id);
        for (i, leg) in legs.iter().enumerate() {
            let seal = |market: &Market, intent: &PricedSettlementIntentV1| {
                seal_payment(
                    i,
                    leg,
                    &terms,
                    hash(0x55 + i as u8),
                    &market.payments[i],
                    Some((intent, market.payee_secret)),
                    &mut rand::rng(),
                    &mut rand::rng(),
                )
            };
            let left = seal(&a, &intents[0])?;
            let right = seal(&b, &intents[1])?;
            ensure!(left.plaintext.inputs[0].commitment == right.plaintext.inputs[0].commitment);
            ensure!(
                left.statement.anchor_root == right.statement.anchor_root
                    && left.statement.anchor_epoch == right.statement.anchor_epoch
                    && left.statement.nullifiers[0] == right.statement.nullifiers[0]
                    && left.statement.output_commitments[0]
                        != right.statement.output_commitments[0]
            );
        }
    }
    Ok(())
}

#[test]
fn contention_does_not_count_transport_failures_as_refusals() -> Result<()> {
    let response = |status, phase_rejected| -> Result<()> {
        Err(PrivateSwapHttpError {
            status,
            phase_rejected,
        }
        .into())
    };
    require_refusal(response(400, true))?;
    ensure!(require_refusal(response(400, false)).is_err());
    ensure!(require_refusal(Ok(())).is_err());
    for status in [401, 403, 409, 429, 500, 503] {
        ensure!(require_refusal(response(status, false)).is_err());
    }
    let same_text = PrivateSwapHttpError {
        status: 400,
        phase_rejected: true,
    }
    .to_string();
    for message in ["timeout", "HTTP 400 Bad Request", same_text.as_str()] {
        ensure!(require_refusal::<()>(Err(eyre!("{message}"))).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "two conflicting swaps, six real STARKs and twelve validators"]
fn priced_dlmm_shared_predecessor() -> Result<()> {
    std::thread::Builder::new()
        .name("priced-contention".into())
        .stack_size(TEST_STACK_BYTES)
        .spawn(|| priced_network("bck26-priced-contention".into(), 1, execute))?
        .join()
        .map_err(|_| eyre!("priced contention worker panicked"))?
}
