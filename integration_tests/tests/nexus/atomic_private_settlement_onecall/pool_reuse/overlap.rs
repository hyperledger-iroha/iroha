//! Observe two live note registrations and the two separate financial transitions.
use super::*;

// The replicated map is captured with the ledger. Committee sidecars retire
// asynchronously. Only the exact previous local reservations may still be
// present while waiting for the first Finalize to reach every sidecar.
fn check_cut(
    cut: &FaultStateSnapshotV1,
    height: u64,
    registrations: u64,
    prepared: u64,
    retiring: Option<&FaultStateSnapshotV1>,
) -> Result<bool> {
    require_reuse_cut(&cut.validators, height)?;
    let first = &cut.validators[0];
    let ledger = fault_ledger_identity(first)?;
    let replicated = registrations * (1 + 8 * u64::try_from(PARTICIPANT_COUNT)?);
    let mut ready = true;
    for (group, peers) in cut.validators.chunks_exact(VALIDATORS_PER_LANE).enumerate() {
        let mut local = None;
        for peer in peers {
            ensure!(
                fault_ledger_identity(peer)? == ledger
                    && peer.replicated_staged_lock_commitment
                        == first.replicated_staged_lock_commitment
                    && fault_count(&peer.counts, "replicated_staged_locks")? == replicated,
                "inconsistent ledger or replicated locks at validator #{}",
                peer.peer_index
            );
            let pending = group != 0
                && retiring.is_some_and(|old| {
                    peer.staged_lock_commitment
                        == old.validators[peer.peer_index].staged_lock_commitment
                });
            let legs = if group == 0 {
                0
            } else if pending {
                2
            } else {
                prepared
            };
            ensure!(
                fault_count(&peer.counts, "staged_nullifiers")? == 2 * legs
                    && fault_count(&peer.counts, "staged_output_commitments")? == 3 * legs
                    && fault_count(&peer.counts, "staged_locks")? == 5 * legs
                    && (peer.staged_lock_commitment == first.staged_lock_commitment) == (legs == 0),
                "wrong committee-local reservations at validator #{}",
                peer.peer_index
            );
            if pending {
                ready = false;
            } else {
                let expected = local.get_or_insert(&peer.staged_lock_commitment);
                ensure!(
                    *expected == &peer.staged_lock_commitment,
                    "divergent committee locks"
                );
            }
        }
    }
    Ok(ready)
}

// Each financial decision appends once in each of the three shared pools.
// Do not require both lock planes to be empty after only the first decision.
fn one_payment(before: &FaultStateSnapshotV1, after: &FaultStateSnapshotV1) -> Result<()> {
    // check_cut compares all ledger identities at each of these heights.
    let before = &before.validators[0];
    let after = &after.validators[0];
    ensure!(
        before.ledger_commitment != after.ledger_commitment,
        "unchanged payment ledger"
    );
    for (field, delta) in [
        ("governance", 0),
        ("pools", 0),
        ("abort_markers", 0),
        ("roots", 3),
        ("nullifiers", 6),
        ("commitments", 9),
        ("encrypted_outputs", 9),
        ("replay_markers", 1),
        ("receipts", 1),
    ] {
        ensure!(
            fault_count(&before.counts, field)?.checked_add(delta)
                == Some(fault_count(&after.counts, field)?),
            "wrong single-payment delta in {field}"
        );
    }
    Ok(())
}

fn observe(
    height: u64,
    deadline: Instant,
    mut read: impl FnMut() -> Result<FaultStateSnapshotV1>,
    check: impl Fn(&FaultStateSnapshotV1) -> Result<bool>,
) -> Result<FaultStateSnapshotV1> {
    let deadline = deadline.min(Instant::now() + FINALITY_TIMEOUT);
    let mut cleaning: Option<FaultStateSnapshotV1> = None;
    loop {
        ensure!(Instant::now() < deadline, "overlap observation expired");
        if let Ok(cut) = read() {
            ensure!(
                cut.validators.len() == TopologyShape::new(PARTICIPANT_COUNT).process_count()
                    && cut.validators.iter().enumerate().all(|(i, row)| {
                        row.peer_index == i && matches!(height.checked_sub(row.height), Some(0 | 1))
                    }),
                "overlap observation skipped the selected cut"
            );
            if let Some(previous) = &cleaning {
                // At this exact height the only permitted change is a sidecar
                // retiring the finalized leg. Never accept 10 → 5 → 10 while
                // another replica is still cleaning up.
                require_reuse_cut(&cut.validators, height)?;
                for (old, new) in previous.validators.iter().zip(&cut.validators) {
                    ensure!(
                        fault_state_identity(old)? == fault_state_identity(new)?
                            || (fault_count(&old.counts, "staged_locks")? == 10
                                && fault_count(&new.counts, "staged_locks")? == 5),
                        "overlap cleanup regressed at validator #{}",
                        old.peer_index
                    );
                }
            }
            if cut.validators.iter().all(|peer| peer.height == height) {
                if check(&cut)? {
                    ensure!(Instant::now() < deadline, "late overlap observation");
                    return Ok(cut);
                }
                cleaning = Some(cut);
            }
        }
        thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

pub(super) fn registered(
    network: &Network,
    baseline: &FaultStateSnapshotV1,
    height: u64,
    registered: usize,
    deadline: Instant,
) -> Result<FaultStateSnapshotV1> {
    observe_registration(baseline, height, registered, deadline, || {
        capture_fault_state_snapshot(network, "overlap-register")
    })
}

fn observe_registration(
    baseline: &FaultStateSnapshotV1,
    height: u64,
    registered: usize,
    deadline: Instant,
    read: impl FnMut() -> Result<FaultStateSnapshotV1>,
) -> Result<FaultStateSnapshotV1> {
    ensure!(matches!(registered, 1 | 2));
    let n = u64::try_from(registered)?;
    let before = height
        .checked_sub(n)
        .ok_or_else(|| eyre!("missing baseline"))?;
    check_cut(baseline, before, 0, 0, None)?;
    observe(height, deadline, read, |cut| {
        check_cut(cut, height, n, 2, None)?;
        ensure_fault_ledger_unchanged_before_finality(baseline, cut)?;
        let empty = &baseline.validators[0];
        let first = &cut.validators[0];
        ensure!(
            first.replicated_staged_lock_commitment != empty.replicated_staged_lock_commitment
                && first.staged_lock_commitment == empty.staged_lock_commitment,
            "incorrect registration lock commitments"
        );
        Ok(true)
    })
}

pub(super) fn first_finalized(
    network: &Network,
    both: &FaultStateSnapshotV1,
    single: &FaultStateSnapshotV1,
    height: u64,
    deadline: Instant,
) -> Result<FaultStateSnapshotV1> {
    observe_survivor(both, single, height, deadline, || {
        capture_fault_state_snapshot(network, "overlap-first")
    })
}

fn observe_survivor(
    both: &FaultStateSnapshotV1,
    single: &FaultStateSnapshotV1,
    height: u64,
    deadline: Instant,
    read: impl FnMut() -> Result<FaultStateSnapshotV1>,
) -> Result<FaultStateSnapshotV1> {
    let initial = height
        .checked_sub(2)
        .ok_or_else(|| eyre!("missing registrations"))?;
    check_cut(single, initial, 1, 2, None)?;
    check_cut(both, initial + 1, 2, 2, None)?;
    ensure_fault_ledger_unchanged_before_finality(single, both)?;
    // The sidecar digest covers the two reservation maps, not Commit votes.
    ensure!(
        single.validators[0].replicated_staged_lock_commitment
            != both.validators[0].replicated_staged_lock_commitment
            && single
                .validators
                .iter()
                .zip(&both.validators)
                .all(|(a, b)| a.staged_lock_commitment == b.staged_lock_commitment),
        "second registration did not preserve both local reservations"
    );
    observe(height, deadline, read, |cut| {
        let ready = check_cut(cut, height, 1, 1, Some(both))?;
        one_payment(both, cut)?;
        // The second registration finalizes first. The survivor includes its
        // original registration height, independent of the observation height.
        ensure!(
            cut.validators[0].replicated_staged_lock_commitment
                == single.validators[0].replicated_staged_lock_commitment
                && cut.validators[0].staged_lock_commitment
                    == single.validators[0].staged_lock_commitment,
            "first Finalize changed the surviving registration"
        );
        Ok(ready)
    })
}

pub(super) fn complete(
    baseline: &FaultStateSnapshotV1,
    intermediate: &FaultStateSnapshotV1,
    after: &FaultStateSnapshotV1,
    height: u64,
) -> Result<()> {
    let start = height
        .checked_sub(4)
        .ok_or_else(|| eyre!("missing overlap history"))?;
    check_cut(baseline, start, 0, 0, None)?;
    check_cut(intermediate, height - 1, 1, 1, None)?;
    check_cut(after, height, 0, 0, None)?;
    one_payment(baseline, intermediate)?;
    one_payment(intermediate, after)?;
    let empty = &baseline.validators[0];
    ensure!(
        [intermediate, after]
            .iter()
            .all(|cut| cut.validators[0].staged_lock_commitment == empty.staged_lock_commitment)
            && intermediate.validators[0].replicated_staged_lock_commitment
                != empty.replicated_staged_lock_commitment
            && after.validators[0].replicated_staged_lock_commitment
                == empty.replicated_staged_lock_commitment,
        "overlap did not restore both empty lock commitments"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(step: u64) -> FaultStateSnapshotV1 {
        let mut cut = smoke_registration_snapshot_fixture().0;
        let paid = step.saturating_sub(2);
        let registered = [0, 1, 2, 1, 0][step as usize];
        for row in &mut cut.validators {
            row.height = 9 + step;
            row.ledger_commitment = format!("ledger-{paid}");
            row.replicated_staged_lock_commitment = format!("registered-{registered}");
            let group = row.peer_index / VALIDATORS_PER_LANE;
            let legs = if group == 0 || step == 0 { 0 } else { 2 - paid };
            if legs != 0 {
                row.staged_lock_commitment = format!("local-{group}-{legs}");
            }
            for (field, count) in [
                ("governance", 3),
                ("roots", 6 + 3 * paid),
                ("nullifiers", 6 + 6 * paid),
                ("commitments", 9 + 9 * paid),
                ("encrypted_outputs", 9 + 9 * paid),
                ("replay_markers", 1 + paid),
                ("receipts", 1 + paid),
                ("replicated_staged_locks", 25 * registered),
                ("staged_nullifiers", 2 * legs),
                ("staged_output_commitments", 3 * legs),
                ("staged_locks", 5 * legs),
            ] {
                set_smoke_registration_count(row, field, count);
            }
        }
        cut
    }

    #[test]
    fn both_registrations_require_all_lock_rows_and_unchanged_finances() -> Result<()> {
        let baseline = snapshot(0);
        let deadline = Instant::now() + FINALITY_TIMEOUT;
        for n in [1, 2] {
            let cut = snapshot(n);
            let check = |candidate: &FaultStateSnapshotV1| {
                observe_registration(&baseline, 9 + n, n as usize, deadline, || {
                    Ok(candidate.clone())
                })
            };
            check(&cut)?;
            for field in [
                "receipts",
                "replicated_staged_locks",
                "staged_nullifiers",
                "staged_output_commitments",
                "staged_locks",
            ] {
                let mut bad = cut.clone();
                set_smoke_registration_count(&mut bad.validators[15], field, 0);
                assert!(check(&bad).is_err());
            }
            let mut changed = cut.clone();
            for row in &mut changed.validators {
                row.ledger_commitment = "premature".into();
            }
            assert!(check(&changed).is_err());
            let mut divergent = cut.clone();
            divergent.validators[7].staged_lock_commitment = "other".into();
            assert!(check(&divergent).is_err());
            let mut skipped = cut;
            skipped.validators[0].height += 1;
            assert!(check(&skipped).is_err());
        }
        assert!(observe_registration(&baseline, 10, 1, Instant::now(), || unreachable!()).is_err());
        Ok(())
    }

    #[test]
    fn first_finalize_preserves_the_original_registration_through_local_cleanup() -> Result<()> {
        let (single, both, survivor) = (snapshot(1), snapshot(2), snapshot(3));
        let deadline = Instant::now() + FINALITY_TIMEOUT;
        let delay = |cut: &mut FaultStateSnapshotV1, index: usize| -> Result<()> {
            let old = &both.validators[index];
            let peer = &mut cut.validators[index];
            peer.staged_lock_commitment
                .clone_from(&old.staged_lock_commitment);
            for field in [
                "staged_nullifiers",
                "staged_output_commitments",
                "staged_locks",
            ] {
                set_smoke_registration_count(peer, field, fault_count(&old.counts, field)?);
            }
            Ok(())
        };
        let mut waiting = survivor.clone();
        delay(&mut waiting, 15)?;
        let mut reads = [waiting.clone(), survivor.clone()].into_iter();
        observe_survivor(&both, &single, 12, deadline, || Ok(reads.next().unwrap()))?;
        assert!(reads.next().is_none());
        let mut regressed = waiting.clone();
        delay(&mut regressed, 7)?;
        let mut reads = [waiting, regressed, survivor.clone()].into_iter();
        assert!(
            observe_survivor(&both, &single, 12, deadline, || Ok(reads.next().unwrap())).is_err()
        );
        assert_eq!(reads.len(), 1);
        let mut substituted = survivor.clone();
        for row in &mut substituted.validators {
            row.replicated_staged_lock_commitment = "replacement".into();
        }
        assert!(
            observe_survivor(&both, &single, 12, deadline, || Ok(substituted.clone())).is_err()
        );
        let mut changed = both;
        for row in &mut changed.validators[4..8] {
            row.staged_lock_commitment = "replaced".into();
        }
        assert!(observe_survivor(&changed, &single, 12, deadline, || unreachable!()).is_err());
        Ok(())
    }

    #[test]
    fn separate_finalizations_reject_partial_double_or_lingering_effects() -> Result<()> {
        let (before, middle, after) = (snapshot(0), snapshot(3), snapshot(4));
        complete(&before, &middle, &after, 13)?;
        for field in [
            "governance",
            "pools",
            "abort_markers",
            "roots",
            "nullifiers",
            "commitments",
            "encrypted_outputs",
            "receipts",
            "replay_markers",
        ] {
            let mut bad = after.clone();
            for row in &mut bad.validators {
                let extra = fault_count(&row.counts, field)? + 1;
                set_smoke_registration_count(row, field, extra);
            }
            assert!(complete(&before, &middle, &bad, 13).is_err());
        }
        let mut early = after.clone();
        for row in &mut early.validators {
            row.height = 12;
        }
        assert!(complete(&before, &early, &after, 13).is_err());
        let mut leaked = after;
        for row in &mut leaked.validators {
            row.replicated_staged_lock_commitment = "unexpected".into();
        }
        assert!(complete(&before, &middle, &leaked, 13).is_err());
        Ok(())
    }
}
