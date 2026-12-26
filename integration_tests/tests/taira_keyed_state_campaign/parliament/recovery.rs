//! Exercise two real driver crashes on a fresh fixture and reconcile private acknowledgments with closure.

use super::{Fixture, bootstrap, decision, predecessor};
use eyre::{Result, ensure, eyre};
use integration_tests::process::output_with_timeout;
use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            BallotChoiceV1, BallotScopeV1, NullifierV1, ParliamentBallotBoardRecordV1,
        },
        types::GovernanceAttemptId,
    },
    transaction::{FeePaymentIntent, SignedTransaction},
};
use iroha_fs::ProcessStdio;
use iroha_test_network::ResolvedCommand;
use iroha_version::codec::DecodeVersioned as _;
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Output,
    thread,
    time::{Duration, Instant},
};

/// The private journal has two levels below the attempt (a principal, then possibly a retry).
fn files(dir: &Path, depth: usize, visit: &mut impl FnMut(&Path) -> Result<()>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() && depth > 0 {
            files(&entry.path(), depth - 1, visit)?;
        } else if kind.is_file() {
            visit(&entry.path())?;
        }
    }
    Ok(())
}

/// Stop the specific driver child started here after its real durable journal reaches the checkpoint.
fn interrupt_after<T>(
    launch: &dyn Fn() -> Result<ResolvedCommand>,
    until: Instant,
    private_log: &Path,
    mut checkpoint: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let mut command = launch()?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let log = options.open(private_log)?;
    command
        .stdin(ProcessStdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true);
    let mut driver = command.spawn()?;
    loop {
        ensure!(
            driver.try_wait()?.is_none(),
            "driver exited before the recovery checkpoint; see its private log"
        );
        if let Some(value) = checkpoint()? {
            driver.kill()?;
            driver.wait()?;
            return Ok(value);
        }
        ensure!(
            Instant::now() < until,
            "driver recovery checkpoint timed out; see its private log"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

fn drive(
    fixture: &Fixture,
    launch: &dyn Fn() -> Result<ResolvedCommand>,
    timeout: Duration,
    id: GovernanceAttemptId,
) -> Result<Output> {
    let private = fixture
        .citizens
        .join(".anonymous-parliament")
        .join(hex::encode(fixture.network.network_id().as_bytes()))
        .join(id.to_hex());
    let until = Instant::now() + timeout;
    let client = fixture.network.client();
    // Await committed state for one saved signed action before interrupting, so a slow or dropped
    // dispatch cannot pass this control. The private journal itself is preserved across both starts.
    let (signed_path, bytes) = interrupt_after(
        launch,
        until,
        &fixture.citizens.join("recover-signed.log"),
        || {
            let mut first = None;
            files(&private, 2, &mut |path| {
                if first.is_some() || path.extension().and_then(|e| e.to_str()) != Some("sent") {
                    return Ok(());
                }
                let wire = path.with_extension("nrt");
                let bytes = fs::read(&wire)?;
                let tx = SignedTransaction::decode_all_versioned(&bytes)?;
                tx.verify_signature()?;
                let principal = hex::encode(Sha256::digest(norito::to_bytes(tx.authority())?));
                let signed_intent = FeePaymentIntent::authority(Vec::new(), None);
                ensure!(
                    tx.network_id() == Some(&fixture.network.network_id())
                        && wire.starts_with(private.join(principal))
                        && signed_intent.has_same_payer_and_gas_bound(tx.fee_payment_intent())
                        && fs::read(path)?.as_slice() == tx.hash().as_ref(),
                    "saved signature, payer or dispatch marker differs"
                );
                let state = client
                    .client()
                    .get_transaction_status_response_global(tx.hash())?;
                if state.is_some_and(|s| {
                    s.scope == "global" && s.resolved_from == "state" && s.status.kind == "Applied"
                }) {
                    first = Some((wire, bytes));
                }
                Ok(())
            })?;
            Ok(first)
        },
    )?;
    // Observe an HTTP 202 recorded by the actual wallet before interrupting the driver again.
    // The child prover uses the inherited private seat lock to finish its own acknowledged POST.
    let (handled, ack, started) = interrupt_after(
        launch,
        until,
        &fixture.citizens.join("recover-cast.log"),
        || {
            let mut candidate = None;
            files(&private, 2, &mut |p| {
                if candidate.is_none() && p.file_name().is_some_and(|name| name == "handled.nrt") {
                    let ack = fs::read(p)?;
                    let (scope, _, choice): (BallotScopeV1, NullifierV1, BallotChoiceV1) =
                        norito::decode_canonical(&ack)?;
                    let board: ParliamentBallotBoardRecordV1 =
                        norito::decode_canonical(&client.client().anonymous_ballot_board(&scope)?)?;
                    ensure!(
                        choice == BallotChoiceV1::Aye && board.closure.is_none(),
                        "interruption must occur during casting"
                    );
                    candidate = Some((
                        p.to_owned(),
                        ack,
                        fs::read(p.with_file_name("cast-start-ms"))?,
                    ));
                }
                Ok(())
            })?;
            Ok(candidate)
        },
    )?;
    let remaining = until
        .checked_duration_since(Instant::now())
        .ok_or_else(|| eyre!("driver timeout elapsed"))?;
    let output = output_with_timeout(launch()?, remaining)?;
    ensure!(
        output.status.success(),
        "resumed driver failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    ensure!(
        fs::read(&signed_path)? == bytes
            && fs::read(&handled)? == ack
            && fs::read(handled.with_file_name("cast-start-ms"))? == started,
        "recovery replaced a retained action or resubmitted an acknowledged ballot"
    );
    let tx = SignedTransaction::decode_all_versioned(&bytes)?;
    client.wait_for_transaction_applied(tx.hash(), Default::default())?;
    check_inclusion(fixture, &private)?;
    Ok(output)
}

fn check_inclusion(fixture: &Fixture, dir: &Path) -> Result<()> {
    let mut acks = Vec::new();
    files(dir, 2, &mut |path| {
        if path.file_name().is_some_and(|n| n == "handled.nrt") {
            let (scope, n, choice): (BallotScopeV1, NullifierV1, BallotChoiceV1) =
                norito::decode_canonical(&fs::read(path)?)?;
            let saved: (BallotScopeV1, BallotChoiceV1) =
                norito::decode_canonical(&fs::read(path.with_file_name("driver-choice.nrt"))?)?;
            ensure!(
                saved == (scope, choice),
                "persisted ballot changed across recovery"
            );
            acks.push((scope, n, choice));
        }
        Ok(())
    })?;
    ensure!(
        acks.len() == 9,
        "expected nine acknowledged positive-case ballots, observed {}",
        acks.len()
    );
    let scope = acks[0].0;
    let ids = acks.iter().map(|(_, n, _)| n).collect::<BTreeSet<_>>();
    ensure!(
        ids.len() == acks.len()
            && acks
                .iter()
                .all(|(s, _, c)| *s == scope && *c == BallotChoiceV1::Aye),
        "duplicate nullifier, foreign scope or changed persisted vote"
    );
    for peer in fixture.network.peers() {
        let board: ParliamentBallotBoardRecordV1 =
            norito::decode_canonical(&peer.client().client().anonymous_ballot_board(&scope)?)?;
        let closure = board
            .closure
            .as_ref()
            .ok_or_else(|| eyre!("missing closure"))?;
        let included = board
            .entries
            .iter()
            .filter(|e| ids.contains(&e.nullifier) && e.vote == BallotChoiceV1::Aye)
            .count();
        eprintln!(
            "Parliament recovery: acknowledged {}, included {}, absent {}, closed tally {:?}",
            acks.len(),
            included,
            acks.len().saturating_sub(included),
            (closure.aye, closure.nay, closure.abstain)
        );
        ensure!(
            included == acks.len()
                && board.entries.len() == acks.len()
                && closure.scope == scope
                && closure.accepted_ballots == included as u32,
            "a wallet acknowledgment lacks matching committed inclusion at closure"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires the four real validators, signed predecessor and same-build Parliament wallets"]
fn a_signed_action_and_an_acknowledged_cast_survive_driver_crashes() -> Result<()> {
    let fixture = predecessor()?;
    let change = bootstrap::activate(&fixture)?;
    decision::enact_with(&fixture, &change, |launch, timeout, id| {
        drive(&fixture, launch, timeout, id)
    })?;
    Ok(())
}

#[test]
fn recovery_scans_only_the_owned_principal_and_retry_tree() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let deep = temp.path().join("principal/retry/nested");
    fs::create_dir_all(&deep)?;
    for relative in [
        "principal/first.sent",
        "principal/retry/second.sent",
        "principal/retry/nested/unrelated",
    ] {
        fs::write(temp.path().join(relative), b"fixture")?;
    }
    let mut found = Vec::<PathBuf>::new();
    files(temp.path(), 2, &mut |p| {
        found.push(p.strip_prefix(temp.path())?.into());
        Ok(())
    })?;
    found.sort();
    assert_eq!(
        found,
        [
            PathBuf::from("principal/first.sent"),
            PathBuf::from("principal/retry/second.sent")
        ]
    );
    Ok(())
}
