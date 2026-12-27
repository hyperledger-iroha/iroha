//! Two original proof owners at one certified cut. The first registration
//! finalizes last, so registration order cannot stand in for append order.
use super::*;
use benchmark_one_call::HeldPhase;
use std::sync::mpsc;

fn held(
    events: &mpsc::Receiver<HeldPhase>,
    expected_registration: Option<u64>,
    deadline: Instant,
) -> Result<HeldPhase> {
    let event = events
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| eyre!("paired owner stopped before its durable phase"))?;
    ensure!(
        Instant::now() < deadline && event.registration.map(|r| r.0) == expected_registration,
        "missing, reordered or late paired checkpoint"
    );
    Ok(event)
}

fn release(phase: HeldPhase) -> Result<()> {
    phase
        .resume
        .send(())
        .map_err(|_| eyre!("paired owner already stopped"))
}

// Match by canonical leg, including the actual anchor root. Each signed
// intent must survive from staging through the receipt unchanged.
fn check_pair(
    change: &PrivateSettlementReceiptV1,
    received: &PrivateSettlementReceiptV1,
) -> Result<()> {
    ensure!(
        change.manifest.bundle_id != received.manifest.bundle_id
            && change.manifest.authority_context_height
                == received.manifest.authority_context_height
            && change.legs.len() == PARTICIPANT_COUNT
            && received.legs.len() == PARTICIPANT_COUNT
            && change.finalized_height.checked_add(1) == Some(received.finalized_height),
        "wrong pair or append order"
    );
    check_resources(
        change
            .legs
            .iter()
            .zip(&received.legs)
            .map(|(a, b)| (&a.delta, &b.delta)),
    )
}

fn check_resources<'a>(
    pairs: impl Iterator<Item = (&'a PrivateSettlementDeltaV1, &'a PrivateSettlementDeltaV1)>,
) -> Result<()> {
    let mut pools = BTreeSet::new();
    let mut spends = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    for (a, b) in pairs {
        let pool = (a.route, a.pool_id);
        ensure!(
            pools.insert(pool)
                && pool == (b.route, b.pool_id)
                && a.anchor_epoch == b.anchor_epoch
                && a.anchor_root == b.anchor_root,
            "paired proofs did not share an original pool anchor"
        );
        for delta in [a, b] {
            delta.validate_public_shape()?;
            ensure!(delta.account_batch_digest.is_none());
            for n in &delta.nullifiers {
                ensure!(spends.insert((pool, *n)), "overlapping nullifiers");
            }
            for output in &delta.encrypted_outputs {
                ensure!(
                    outputs.insert((pool, output.commitment))
                        && recipients.insert(output.recipient),
                    "overlapping commitments or recipients"
                );
            }
        }
    }
    ensure!(
        pools.len() == PARTICIPANT_COUNT
            && spends.len() == 12
            && outputs.len() == 18
            && recipients.len() == 18
    );
    Ok(())
}

impl Journey<'_> {
    pub(super) fn pair(
        &mut self,
        change_store: &Store,
        change: Payment,
        recipient_store: &Store,
        received: Payment,
    ) -> Result<Vec<Keys>> {
        let first = self.stage(change_store, change)?;
        let second = self.stage(recipient_store, received)?;
        let height = first.manifest.authority_context_height;
        let anchor = 1 + u64::try_from(self.history.len())?;
        ensure!(
            height == second.manifest.authority_context_height
                && first.manifest.bundle_id != second.manifest.bundle_id
                && change_store.path != recipient_store.path
        );
        let network = self.network;
        let sponsor = self.sponsor;
        let clean = wait_for_converged_fault_state_snapshot(network, "reuse-pair-before")?;
        require_reuse_cut(&clean.validators, height)?;
        let opening = sponsor_nexus_fee_balance(sponsor)?;
        let started = Instant::now();
        let deadline = step_deadline(started, self.deadline.saturating_duration_since(started))?;
        let (change_client, change_case) = self.owner(change_store, &first, deadline)?;
        let (received_client, received_case) = self.owner(recipient_store, &second, deadline)?;
        // The main observer must be able to reopen and scan the first
        // wallet while the other owner still holds its registration.
        let governed = self.governed.clone();
        let committees = self.committees.clone();
        let (a, b, intermediate) = thread::scope(|scope| -> Result<_> {
            let spawn = |case: benchmark_one_call::Case, client: Client, phase: &'static str| {
                let governed = &governed;
                let committees = &committees;
                thread::Builder::new()
                    .stack_size(TEST_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        case.measure_member(network, &client, governed, committees, started)
                            .inspect_err(|err| {
                                // An early refusal closes the phase receiver before
                                // the parent can join. Never emit the error payload.
                                eprintln!(
                                    "APS_N16_FAILURE_V1 phase={phase} category={}",
                                    wallet_error_category(err)
                                );
                            })
                    })
            };
            // Receivers live inside this scope so an error closes every outstanding
            // wait before scoped worker joins. Neither journal can synthesize a vote.
            let left = change_case.hold_for_pair(deadline, &opening)?;
            let right = received_case.hold_for_pair(deadline, &opening)?;
            let change_job = spawn(change_case, change_client, "change_owner")?;
            let received_job = spawn(received_case, received_client, "received_owner")?;
            let prepared = held(&left, None, deadline)?;
            let other_prepared = held(&right, None, deadline)?;
            release(other_prepared)?;
            let survivor = held(&right, Some(height + 1), deadline)?;
            let single = overlap::registered(network, &clean, height + 1, 1, deadline)?;
            let one_fee = sponsor_nexus_fee_balance(sponsor)?;
            ensure_exact_private_settlement_carrier_fee(&opening, &one_fee, "received Register")?;
            release(prepared)?;
            let advance = held(&left, Some(height + 2), deadline)?;
            ensure!(
                advance.registration.map(|r| r.1) != survivor.registration.map(|r| r.1),
                "two registrations must have distinct signed carriers"
            );
            let both = overlap::registered(network, &clean, height + 2, 2, deadline)?;
            let two_fees = sponsor_nexus_fee_balance(sponsor)?;
            ensure_exact_private_settlement_carrier_fee(&one_fee, &two_fees, "change Register")?;
            for staged in [&first, &second] {
                assert_no_partial_visibility(
                    network,
                    staged.manifest.bundle_id,
                    "both registered",
                )?;
            }
            println!(
                "APS_N16_OVERLAP_V1 height={} anchor={anchor} pools=3 validators=16 registrations=2 replicated=50",
                height + 2
            );

            release(advance)?;
            let a = change_job
                .join()
                .map_err(|_| eyre!("change owner panicked"))??;
            ensure!(
                a.fee_before_finalization == two_fees
                    && a.receipt.finalized_height == height + 3
                    && a.receipt.manifest.proof_intent() == first.manifest.proof_intent()
                    && a.proof_bytes == 3 * 2_527_280
            );
            ensure!(wait_for_identical_receipt(network, first.manifest.bundle_id)? == a.receipt);
            let intermediate =
                overlap::first_finalized(network, &both, &single, height + 3, deadline)?;
            let three_fees = sponsor_nexus_fee_balance(sponsor)?;
            ensure_exact_private_settlement_carrier_fee(&two_fees, &three_fees, "change Finalize")?;
            assert_no_partial_visibility(
                network,
                second.manifest.bundle_id,
                "surviving registration",
            )?;
            self.reconcile(change_store, change, &a.receipt, anchor)?;
            println!(
                "APS_N16_SURVIVOR_V1 height={} anchor={anchor} pools=3 validators=16 registrations=1 replicated=25",
                height + 3
            );

            release(survivor)?;
            let b = received_job
                .join()
                .map_err(|_| eyre!("recipient owner panicked"))??;
            ensure!(
                Instant::now() < deadline
                    && b.fee_before_finalization == one_fee
                    && b.receipt.finalized_height == height + 4
                    && b.receipt.manifest.proof_intent() == second.manifest.proof_intent()
                    && b.proof_bytes == 3 * 2_527_280
            );
            ensure!(wait_for_identical_receipt(network, second.manifest.bundle_id)? == b.receipt);
            ensure_exact_private_settlement_carrier_fee(
                &three_fees,
                &sponsor_nexus_fee_balance(sponsor)?,
                "received Finalize",
            )?;
            check_pair(&a.receipt, &b.receipt)?;
            Ok((a, b, intermediate))
        })?;

        // The existing exact-retry check requires full convergence including
        // empty local sidecars. Run it twice, with both original signed carriers.
        for applied in [&a, &b] {
            let after = observe_idempotent_finalized_retry(
                sponsor,
                network,
                &applied.receipt.manifest,
                &applied.submit,
                &applied.receipt,
            )?;
            overlap::complete(&clean, &intermediate, &after, height + 4)?;
        }
        self.reconcile(recipient_store, received, &b.receipt, anchor)?;
        // The SDK timestamps precede the independent replay and reopen checks.
        self.wallet_ms.extend([a.end_to_end, b.end_to_end]);
        for applied in [&a, &b] {
            println!(
                "APS_N16_FINALIZED_V1 height={} validators=16 proof_bytes={} exactly_once=true",
                applied.receipt.finalized_height, applied.proof_bytes
            );
        }
        Ok(second.recipient)
    }
}

#[test]
fn disjoint_checkpoint_rejects_order_expiry_and_lost_owner() -> Result<()> {
    let deadline = Instant::now() + FINALITY_TIMEOUT;
    let (send, events) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    send.send(HeldPhase {
        registration: Some((5, [1; 32])),
        resume: resume.clone(),
    })
    .unwrap();
    assert!(held(&events, Some(5), Instant::now()).is_err());
    send.send(HeldPhase {
        registration: None,
        resume: resume.clone(),
    })
    .unwrap();
    assert!(held(&events, Some(5), deadline).is_err());
    send.send(HeldPhase {
        registration: Some((6, [2; 32])),
        resume: resume.clone(),
    })
    .unwrap();
    assert!(held(&events, Some(5), deadline).is_err());
    send.send(HeldPhase {
        registration: Some((5, [2; 32])),
        resume: resume.clone(),
    })
    .unwrap();
    release(held(&events, Some(5), deadline)?)?;
    wait.try_recv()?;
    drop(wait);
    assert!(
        release(HeldPhase {
            registration: None,
            resume
        })
        .is_err()
    );
    drop(send);
    assert!(held(&events, None, deadline).is_err());
    Ok(())
}

#[test]
fn disjoint_spends_require_identical_anchors_and_unique_resources() -> Result<()> {
    use iroha_test_samples::private_settlement::finalization_delta_v1;

    // Structural controls only. The network path reads both deltas from the
    // independently verified receipts, with no fixture material in either owner.
    let (manifest, governed) = component_fixture_v1(17)?;
    let other = proof_manifest(
        manifest.network_id,
        manifest.authority_context_height,
        manifest.expiry_height - 1,
        &governed,
    )?;
    ensure!(other.bundle_id != manifest.bundle_id);
    let first: Vec<_> = (0..3)
        .map(|i| finalization_delta_v1(&manifest, i))
        .collect();
    let mut second: Vec<_> = (0..3).map(|i| finalization_delta_v1(&other, i)).collect();
    for (i, delta) in second.iter_mut().enumerate() {
        let seed = 0x91 + (8 * i) as u8;
        delta.nullifiers = vec![
            PrivacyNullifierV1::new(bytes(seed)),
            PrivacyNullifierV1::new(bytes(seed + 1)),
        ];
        for (slot, output) in delta.encrypted_outputs.iter_mut().enumerate() {
            *output = placeholder_encrypted_output(seed + slot as u8);
            delta.output_commitments[slot] = output.commitment;
        }
    }
    let check = |right: &[PrivateSettlementDeltaV1]| check_resources(first.iter().zip(right));
    check(&second)?;
    assert!(check(&second[..2]).is_err());
    let mut bad = second.clone();
    bad[0].anchor_epoch += 1;
    assert!(check(&bad).is_err());
    let mut bad = second.clone();
    bad[1].anchor_root = first[0].anchor_root;
    assert!(check(&bad).is_err());
    let mut bad = second.clone();
    bad[2].nullifiers[0] = first[2].nullifiers[1];
    assert!(check(&bad).is_err());
    let mut bad = second.clone();
    bad[0].encrypted_outputs[1] = first[0].encrypted_outputs[0].clone();
    bad[0].output_commitments[1] = first[0].output_commitments[0];
    assert!(check(&bad).is_err());
    second[2].encrypted_outputs[0].recipient = first[0].encrypted_outputs[1].recipient;
    assert!(check(&second).is_err());
    Ok(())
}

#[test]
fn disjoint_inputs_and_restored_value_follow_the_original_outputs() {
    use Payment::*;
    for i in 0..PARTICIPANT_COUNT {
        let remaining = |p: Payment| p.input_value(i) - p.data(i).amount - reimbursement(i);
        assert_eq!(Advance.source(), Some((0, 1)));
        assert_eq!(Reuse.source(), Some((0, 0)));
        assert_eq!(Reuse.input_value(i), Fund.data(i).amount);
        assert_eq!(AdvanceAgain.input_value(i), remaining(Reuse));
        assert_eq!(Drain.source(), Some((3, 1)));
        assert_eq!(Drain.input_value(i), remaining(AdvanceAgain));
        assert_eq!(Restored.source(), Some((2, 0)));
        assert_eq!(Restored.input_value(i), Reuse.data(i).amount);
        assert!(remaining(Restored) > 0);
        assert_eq!((remaining(Advance), remaining(Drain)), (0, 0));
    }
}
