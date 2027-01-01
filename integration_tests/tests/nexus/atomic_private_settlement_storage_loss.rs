//! A registered payment settles while two validators refuse to start on damaged evidence.
//!
//! One validator loses its acknowledged `Prepared` record and one validator of the other
//! committee holds a record with a changed byte. Neither may start, repair or replace that
//! evidence. The remaining exact quorums finish the payment. Each validator starts again
//! only after its original record returns, and then reaches the same terminal state.

use super::*;
use iroha_core::private_settlement::PrivateSettlementSidecarStoreErrorV1;

const STORE_DIRECTORY: &str = "private-settlement-sidecars-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Damage {
    Missing,
    ChangedByte,
}

/// The original record of one validator, kept outside its store while the store is damaged.
struct DamagedRecord {
    path: PathBuf,
    original: Vec<u8>,
    mode: u32,
}

impl DamagedRecord {
    fn apply(path: PathBuf, damage: Damage) -> Result<Self> {
        let original = fs::read(&path)?;
        ensure!(!original.is_empty(), "empty sidecar record");
        let mode = fs::metadata(&path)?.permissions().mode() & 0o7777;
        match damage {
            Damage::Missing => fs::remove_file(&path)?,
            Damage::ChangedByte => {
                let mut changed = original.clone();
                let middle = changed.len() / 2;
                changed[middle] ^= 1;
                // Write in place: the file keeps its owner and mode.
                fs::write(&path, changed)?;
            }
        }
        Ok(Self {
            path,
            original,
            mode,
        })
    }

    fn restore(self) -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(self.mode)
            .open(&self.path)?;
        file.write_all(&self.original)?;
        file.sync_all()?;
        Ok(())
    }
}

/// Every file below the store with its complete contents.
fn store_files(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            } else {
                files.insert(entry.path(), fs::read(entry.path())?);
            }
        }
    }
    Ok(files)
}

/// The startup output must blame the settlement store's evidence, not another failure.
fn require_corrupt_store_refusal(output: &str) -> Result<()> {
    let reason = PrivateSettlementSidecarStoreErrorV1::Corrupt.to_string();
    ensure!(
        output.contains(&format!(
            "failed to initialize Torii component `private_settlement`: {reason}"
        )),
        "validator did not refuse its damaged settlement evidence: {output}"
    );
    Ok(())
}

/// One stopped validator of a committee, chosen among the original Prepare signers.
struct Victim {
    stopped: FaultStoppedPeerV1,
    roster_position: usize,
    store: PathBuf,
    record: DamagedRecord,
}

fn stop_and_damage(
    case: &LiveCase<'_>,
    barrier: &PrivateSettlementPrepareBarrierV1,
    ordinal: usize,
    damage: Damage,
) -> Result<Victim> {
    let signers = barrier.prepare_certificates[ordinal].signers_bitmap;
    let mut chosen = None;
    for index in TopologyShape::new(2).committee_range(ordinal + 1) {
        let validator = PeerId::from(
            process_peer(case.network, index)
                .bls_public_key()
                .ok_or_else(|| eyre!("missing BLS identity"))?
                .clone(),
        );
        let position =
            committee_roster_position(&case.committees[ordinal].authority.validators, &validator)?;
        if signers & (1 << position) != 0 {
            chosen = Some((index, position));
            break;
        }
    }
    let (index, roster_position) = chosen.ok_or_else(|| eyre!("no Prepare signer"))?;
    let stopped = stop_peer_for_quorum_progress(
        case.network,
        case.runtime,
        index,
        u64::try_from(ordinal + 1)?,
    )?;
    let store = stopped.peer.kura_store_dir().join(STORE_DIRECTORY);
    let digest = barrier.manifest.legs[ordinal].payload_digest;
    let record = DamagedRecord::apply(
        store.join(format!("{}.aps1", hex::encode(digest.as_ref()))),
        damage,
    )
    .wrap_err_with(|| format!("damage the Prepared record of validator {index}"))?;
    Ok(Victim {
        stopped,
        roster_position,
        store,
        record,
    })
}

/// Start the validator on its damaged store. It must exit by itself and change nothing.
fn require_refused_start(case: &LiveCase<'_>, victim: &Victim, damage: Damage) -> Result<()> {
    let held = store_files(&victim.store)?;
    let peer = &victim.stopped.peer;
    let layers = case
        .network
        .config_layers_for_peer(peer)
        .collect::<Vec<_>>();
    let started = case.runtime.block_on(async {
        tokio::time::timeout(FINALITY_TIMEOUT, peer.start_checked(layers.iter(), None)).await
    });
    // Join the log writers before reading them, whatever the outcome was.
    case.runtime.block_on(peer.shutdown_if_started());
    ensure!(
        started
            .wrap_err("damaged validator neither started nor exited")?
            .is_err(),
        "validator started with {damage:?} settlement evidence"
    );
    let mut output = String::new();
    for path in [peer.latest_stderr_log_path(), peer.latest_stdout_log_path()]
        .into_iter()
        .flatten()
    {
        output.push_str(&String::from_utf8_lossy(&fs::read(path)?));
    }
    require_corrupt_store_refusal(&output)?;
    ensure!(
        case.runtime.block_on(peer.process_id()).is_none() && store_files(&victim.store)? == held,
        "refused start changed the {damage:?} evidence"
    );
    Ok(())
}

/// The sponsor's own global validator reports finality while two validators are down.
fn wait_for_live_receipt(
    case: &LiveCase<'_>,
    bundle_id: Hash,
) -> Result<PrivateSettlementReceiptV1> {
    let started = Instant::now();
    loop {
        let last = match case
            .sponsor
            .client()
            .private_settlement_bundle_receipt_v1(bundle_id)
        {
            Ok(PrivateSettlementBundleReceiptResponseV1::Finalized(receipt)) => return Ok(receipt),
            Ok(other) => format!("{other:?}"),
            Err(error) => format!("{error:?}"),
        };
        ensure!(
            started.elapsed() <= FINALITY_TIMEOUT,
            "payment did not finalize with two damaged validators: {last}"
        );
        thread::sleep(POLL_INTERVAL);
    }
}

fn settle_with_damaged_evidence(
    case: &LiveCase<'_>,
    routes: &[PrivateSettlementRouteV1],
) -> Result<()> {
    let mut chain = QualificationChain::new(case.network)?;
    let (_, bundles, frontiers) = prepare_funded_bundles(case, &mut chain, routes, 0..=0, None)?;
    let [bundle] = bundles.as_slice() else {
        return Err(eyre!("expected one funded payment"));
    };
    let matrix = fault_endpoint_matrix(case.committees);
    let client = case.sponsor.client();
    let before = wait_for_converged_fault_state_snapshot(case.network, "storage-loss-before")?;
    let opening = sponsor_nexus_fee_balance(case.sponsor)?;
    let barrier = client.prepare_private_settlement_bundle_v1(
        &matrix,
        &bundle.manifest,
        &bundle.authorities,
        &bundle.deltas,
    )?;
    verify_prepare_barrier_in_harness(&bundle.manifest, &bundle.authorities, &barrier)?;
    let allowance = u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)?;
    let registration =
        client.build_private_settlement_prepare_registration_request_v1(&barrier, allowance)?;
    let registration_id = *registration.transaction.hash().as_ref();
    client.submit_private_settlement_bundle_v1(&registration)?;
    let registered = wait_for_identical_settlement_finality(case.network, registration_id)?;
    let height = registered.block_header.height().get();
    check_registered_cut(case, &mut chain, &barrier, &frontiers, height, None)?;

    let damages = [Damage::Missing, Damage::ChangedByte];
    let victims = damages
        .into_iter()
        .enumerate()
        .map(|(ordinal, damage)| stop_and_damage(case, &barrier, ordinal, damage))
        .collect::<Result<Vec<_>>>()?;
    for (victim, damage) in victims.iter().zip(damages) {
        require_refused_start(case, victim, damage)?;
    }

    let commits = client.commit_private_settlement_bundle_v1(&matrix, &barrier)?;
    ensure!(commits.len() == victims.len(), "missing Commit certificate");
    for (certificate, victim) in commits.iter().zip(&victims) {
        ensure_commit_signers_exclude(certificate.signers_bitmap, victim.roster_position)?;
    }
    let finalize =
        client.build_private_settlement_finalization_request_v1(&barrier, &commits, allowance)?;
    let finalize_id = *finalize.transaction.hash().as_ref();
    client.submit_private_settlement_bundle_v1(&finalize)?;
    let settled = wait_for_live_receipt(case, bundle.manifest.bundle_id)?;
    for victim in &victims {
        ensure!(
            case.runtime
                .block_on(victim.stopped.peer.process_id())
                .is_none(),
            "a damaged validator took part in finality"
        );
    }

    let indices = victims
        .iter()
        .map(|victim| victim.stopped.peer_index)
        .collect::<Vec<_>>();
    for victim in victims {
        victim.record.restore()?;
        restart_quorum_progress_peer(case.network, case.runtime, victim.stopped)
            .wrap_err("validator refused its original restored evidence")?;
    }
    let receipt = wait_for_identical_receipt(case.network, bundle.manifest.bundle_id)?;
    let terminal = wait_for_identical_settlement_finality(case.network, finalize_id)?;
    let finalized = terminal.block_header.height().get();
    ensure!(
        receipt == settled
            && receipt.validate_shape().is_ok()
            && receipt.finalized_height == finalized
            && receipt.manifest == barrier.manifest
            && receipt.legs.iter().map(|l| &l.delta).eq(&barrier.deltas)
            && receipt.legs.iter().map(|l| &l.commit).eq(&commits),
        "restored validators disagree with the certified payment"
    );
    check_registered_cut(
        case,
        &mut chain,
        &barrier,
        &frontiers,
        finalized,
        Some(&receipt),
    )?;
    let paid = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fees(&opening, &paid, 2, "storage loss")?;
    // Committee reconciliation runs after finality, so its local plane empties later.
    let started = Instant::now();
    loop {
        let after = wait_for_converged_fault_state_snapshot(case.network, "storage-loss-after")?;
        match process_cuts::require_empty_planes(&before, &after, finalized) {
            Ok(()) => break,
            Err(error) if started.elapsed() > FINALITY_TIMEOUT => return Err(error),
            Err(_) => thread::sleep(POLL_INTERVAL),
        }
    }
    println!(
        "storage-loss processes={} refused={indices:?} damages={damages:?} registered={height} finalized={finalized} receipts=1",
        case.network.all_peers().count()
    );
    Ok(())
}

#[test]
#[ignore = "starts twelve validators, proves two funded legs and damages two sidecar stores"]
fn registered_funded_spend_settles_while_damaged_evidence_refuses_startup() -> Result<()> {
    run_pool_case_with(
        |shape| Ok((n3_smoke_builder_with_genesis(shape, Vec::new()), ())),
        "registered_funded_spend_settles_while_damaged_evidence_refuses_startup",
        |case, routes, ()| settle_with_damaged_evidence(case, routes),
    )
}

#[test]
fn damaged_records_return_to_their_exact_original() -> Result<()> {
    let root = tempfile::tempdir()?;
    let nested = root.path().join(".inventory");
    fs::create_dir(&nested)?;
    fs::write(nested.join("0"), b"slot")?;
    let path = root.path().join("record.aps1");
    fs::write(&path, b"original record")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let original = store_files(root.path())?;
    assert_eq!(original.len(), 2);
    for damage in [Damage::Missing, Damage::ChangedByte] {
        let record = DamagedRecord::apply(path.clone(), damage)?;
        let damaged = store_files(root.path())?;
        assert_ne!(damaged, original);
        assert_eq!(path.exists(), damage == Damage::ChangedByte);
        if damage == Damage::ChangedByte {
            let changed = damaged[&path]
                .iter()
                .zip(&original[&path])
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!((damaged[&path].len(), changed), (original[&path].len(), 1));
        }
        record.restore()?;
        assert_eq!(store_files(root.path())?, original);
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o7777, 0o600);
    }
    fs::write(&path, b"")?;
    assert!(DamagedRecord::apply(path, Damage::Missing).is_err());
    Ok(())
}

#[test]
fn only_a_corrupt_settlement_store_counts_as_the_refusal() {
    let refusal = |component: &str, reason: &str| {
        format!("Could not start\n failed to initialize Torii component `{component}`: {reason}\n")
    };
    let corrupt = PrivateSettlementSidecarStoreErrorV1::Corrupt.to_string();
    require_corrupt_store_refusal(&refusal("private_settlement", &corrupt)).unwrap();
    let busy = PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen.to_string();
    for output in [
        String::new(),
        corrupt.clone(),
        refusal("private_settlement", &busy),
        refusal("sorafs", &corrupt),
    ] {
        assert!(require_corrupt_store_refusal(&output).is_err(), "{output}");
    }
}
