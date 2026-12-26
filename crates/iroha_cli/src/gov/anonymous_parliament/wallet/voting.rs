//! Match the wallet's private nullifier against the whole corpus before invoking the voter.

use std::{
    fs::{File, TryLockError},
    io::{Seek as _, Write as _},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use super::{WalletTools, publish_exact};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::client::Client;
use iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1 as Attempt;
use iroha_data_model::{
    NetworkId,
    governance::{
        anonymous_ballot::{
            ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1, BallotChoiceV1, BallotScopeV1, Digest512,
            NullifierV1, ParliamentBallotBoardRecordV1, RegisterParliamentCredentialV1,
            framing::{enc, frame_digest},
        },
        types::{BodyInstanceId, GovernanceAttemptId, ParliamentBody, ParliamentSeatAssignmentV1},
    },
};
use iroha_fs::{FileSnapshot, PrivateDirectory, PublishMode};

// Construction domain in the V1 proof profile (§6.1). The descriptor digest stored
// in the sealed roster is a different value. Covered against the genuine fixture below.
const P16: &[u8] = b"PARL-SHAKE-V1\0\0\0";

fn scope(
    network: &NetworkId,
    proposal: &Digest512,
    attempt: &GovernanceAttemptId,
    body: &BodyInstanceId,
) -> Result<BallotScopeV1> {
    let digest = frame_digest(
        b"PARL/SCOPE/v1",
        &[
            P16,
            &enc(network)?,
            proposal.as_bytes(),
            &enc(attempt)?,
            &enc(body)?,
        ],
    )?;
    Ok(BallotScopeV1::new(*digest.as_bytes()))
}

fn nullifier(secret: &[u8], scope: &BallotScopeV1) -> Result<NullifierV1> {
    ensure!(secret.len() == 48, "corrupt wallet credential");
    let mut value = [0; 128];
    iroha_crypto::xof::shake256_into(&[b"PNF1", P16, secret, scope.as_bytes()], &mut value);
    Ok(NullifierV1::new(value))
}

fn check_seal(
    client_network: &NetworkId,
    state: &Attempt,
    role: ParliamentBody,
    record: &ParliamentBallotBoardRecordV1,
) -> Result<()> {
    let body = state
        .body(role)
        .ok_or_else(|| eyre!("jury has not sealed"))?;
    let binding = body
        .roster_binding()
        .ok_or_else(|| eyre!("jury has no credential roster"))?;
    let sealed = body.sealed_body();
    let context = &record.context;
    record.validate()?;
    ensure!(
        &context.body_context.network_id == client_network
            && context.body_context.governance_attempt_id == state.attempt().id
            && context.body_context.body_role == role
            && context.body_context.election_attempt_id == sealed.election_attempt_id
            && context.proposal_digest == *state.proposal_digest()
            && context.policy
                == state
                    .policy()
                    .ballot_policy(state.attempt().risk_tier, role)?
            && context.seats == binding.seats
            && context.list_digest == binding.list_digest
            && context.profile_id == binding.profile_id
            && record.body_instance_id == sealed.body_instance_id
            && record.roster_root == sealed.roster_root
            && record.sealed_timestamp_ms == body.sealed_at().timestamp_ms
            && record.proposal_content_id == state.attempt().proposal_content_id
            && &record.purpose == state.purpose(),
        "board differs from the committed attempt's seal"
    );
    Ok(())
}

/// Read one whole board by its scope and bind its seal to the separately fetched attempt.
pub(in super::super) fn board(
    client: &Client,
    state: &Attempt,
    role: ParliamentBody,
) -> Result<ParliamentBallotBoardRecordV1> {
    let body = state
        .sealed_body(role)
        .ok_or_else(|| eyre!("jury has not sealed"))?;
    let scope = scope(
        client.network_id(),
        state.proposal_digest(),
        &state.attempt().id,
        &body.body_instance_id,
    )?;
    let bytes = client.anonymous_ballot_board(&scope)?;
    let record = norito::decode_canonical(&bytes)?;
    check_seal(client.network_id(), state, role, &record)?;
    Ok(record)
}

const HANDLED: &[u8] = b"Peer returned 202. Confirm inclusion from the whole public board.\n";

fn already_handled(directory: &PrivateDirectory, lock: &File, acknowledged: &[u8]) -> Result<bool> {
    directory.require_same_lock("cast.lock", lock)?;
    if let Some(receipt) = directory.read_optional("handled.nrt", acknowledged.len())? {
        ensure!(
            receipt.as_slice() == acknowledged,
            "acknowledgment belongs to another ballot"
        );
        return Ok(true);
    }
    // The example prints exactly this line to stdout after its HTTP 202. Its stdout
    // inherits the private lock so even an orphaned prover excludes another driver
    // and can record its acknowledgment after the parent has disappeared.
    // A separate private reader would deny the existing writable lock on
    // Windows. Read from the locked object and retain the same custody checks.
    let before = FileSnapshot::of(lock, true)?;
    let mut bytes = zeroize::Zeroizing::new([0_u8; 1024]);
    let length = usize::try_from(lock.metadata()?.len())?;
    ensure!(
        length <= bytes.len(),
        "ballot acknowledgment exceeds its bound"
    );
    iroha_fs::read_exact_at(lock, &mut bytes[..length], 0)?;
    ensure!(
        FileSnapshot::of(lock, true)? == before,
        "ballot acknowledgment changed while reading"
    );
    directory.require_same_lock("cast.lock", lock)?;
    if &bytes[..length] == HANDLED {
        publish_exact(directory, "handled.nrt", acknowledged)?;
        return Ok(true);
    }
    Ok(false)
}

/// Reserve one relay turn under the seat lock. Slot zero is the original peer.
/// Keep the start of the original proof job separate from the bounded retry cadence.
fn reserve_dispatch(
    directory: &PrivateDirectory,
    now: u64,
    window_ms: u64,
    extra_peers: usize,
    handled: bool,
) -> Result<Option<usize>> {
    let peers = u64::try_from(extra_peers)?
        .checked_add(1)
        .ok_or_else(|| eyre!("too many ballot peers"))?;
    let next = match directory.read_optional("relay.nrt", 256)? {
        None => {
            ensure!(!handled, "acknowledged ballot is missing its relay record");
            directory.write_atomic("cast-start-ms", &now.to_le_bytes(), PublishMode::Replace)?;
            0
        }
        Some(bytes) => {
            let (last, previous): (u64, u64) = norito::decode_canonical(&bytes)?;
            // A short window still needs time for a retry. The ordinary delay is one minute.
            if now.saturating_sub(last) < (window_ms / 4).clamp(1_000, 60_000) {
                return Ok(None);
            }
            (previous % peers + 1) % peers
        }
    };
    directory.write_atomic(
        "relay.nrt",
        &norito::encode_canonical(&(now, next))?,
        PublishMode::Replace,
    )?;
    directory.sync()?;
    Ok(Some(usize::try_from(next)?))
}

/// Only the same-release wallet's temporary failure code permits a retry. A failed
/// peer read can close stdin before the parent finishes writing the choice.
fn record_dispatch(
    directory: &PrivateDirectory,
    acknowledged: &[u8],
    code: Option<i32>,
) -> Result<bool> {
    match code {
        Some(0) => {
            publish_exact(directory, "handled.nrt", acknowledged)?;
            Ok(true)
        }
        Some(75) => Ok(false),
        _ => Err(eyre!("ballot wallet failed with exit code {code:?}")),
    }
}

/// Originate at most one logical ballot. An empty 202 covers both pending and committed
/// nullifiers. Relay the retained envelope until the public corpus includes it or time runs out.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn cast(
    client: &Client,
    state: &Attempt,
    role: ParliamentBody,
    seat: &ParliamentSeatAssignmentV1,
    dir: &Path,
    choice: BallotChoiceV1,
    config_path: &Path,
    tools: &WalletTools,
) -> Result<bool> {
    let directory = PrivateDirectory::open(dir)?;
    let mut lock = directory.open_lock("cast.lock")?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(TryLockError::WouldBlock) => return Ok(false),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    let body = state
        .body(role)
        .ok_or_else(|| eyre!("jury has not sealed"))?;
    ensure!(
        body.seats().contains(seat) && client.account() == &seat.member,
        "voter does not own a sealed seat"
    );
    let mut record = board(client, state, role)?;
    let expected_enrollment = norito::encode_canonical(&(
        record.context.body_context,
        seat.member.clone(),
        seat.assignment_id,
    ))?;
    ensure!(
        directory
            .read("enrollment.nrt", expected_enrollment.len())?
            .as_slice()
            == expected_enrollment,
        "wallet enrollment differs from voter and assignment"
    );
    let scope = scope(
        client.network_id(),
        state.proposal_digest(),
        &state.attempt().id,
        &record.body_instance_id,
    )?;
    let local: RegisterParliamentCredentialV1 = norito::decode_canonical(&directory.read(
        "registration.nrt",
        RegisterParliamentCredentialV1::MAX_FRAME_BYTES,
    )?)?;
    ensure!(
        local.governance_attempt_id == state.attempt().id
            && local.election_attempt_id == record.context.body_context.election_attempt_id
            && record
                .context
                .commitments
                .binary_search(&local.registration.commitment)
                .is_ok(),
        "registered wallet commitment is absent from the sealed jury"
    );
    let id = nullifier(&directory.read("credential", 48)?, &scope)?;
    if let Some(entry) = record.entries.iter().find(|entry| entry.nullifier == id) {
        ensure!(
            entry.vote == choice,
            "committed ballot conflicts with the requested choice"
        );
        return Ok(false);
    }
    let now: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    if record.opening.is_none()
        || record.closure.is_some()
        || record.casting_clock.is_some_and(|clock| {
            now >= clock
                .timestamp_ms
                .saturating_add(record.context.policy.binding.casting_window_ms)
        })
    {
        return Ok(false);
    }
    // Persist exactly the static seal fields used by the wallet's checked_open_board.
    record.opening_at_ms = None;
    record.opening = None;
    record.casting_clock = None;
    record.entries.clear();
    publish_exact(
        &directory,
        "sealed-board.nrt",
        &norito::encode_canonical(&record)?,
    )?;
    publish_exact(
        &directory,
        "driver-choice.nrt",
        &norito::encode_canonical(&(scope, choice))?,
    )?;
    let acknowledged = norito::encode_canonical(&(scope, id, choice))?;
    let handled = already_handled(&directory, &lock, &acknowledged)?;
    if handled {
        ensure!(
            directory
                .read_optional("ready-ballot.nrt", ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?
                .is_some(),
            "acknowledged ballot is missing its prepared envelope"
        );
    }
    let Some(peer) = reserve_dispatch(
        &directory,
        now,
        record.context.policy.binding.casting_window_ms,
        tools.ballot_peers.len(),
        handled,
    )?
    else {
        return Ok(false);
    };
    lock.set_len(0)?;
    // Windows offset reads advance the shared cursor inherited by the wallet.
    lock.rewind()?;
    let mut wallet = Command::new(&tools.ballot_wallet_bin);
    wallet.arg(config_path).arg(dir).arg("--resume");
    if peer != 0 {
        let url = &tools.ballot_peers[peer - 1];
        Client::validate_anonymous_ballot_endpoint(url)?;
        wallet.arg(url.as_str());
    }
    let mut child = wallet
        .stdin(Stdio::piped())
        .stdout(Stdio::from(lock.try_clone()?))
        .stderr(Stdio::inherit())
        .spawn()
        .wrap_err_with(|| {
            format!(
                "running {} (build the iroha parliament_ballot_wallet example)",
                tools.ballot_wallet_bin.display()
            )
        })?;
    let input = match choice {
        BallotChoiceV1::Aye => b"aye\nsubmit\n".as_slice(),
        BallotChoiceV1::Nay => b"nay\nsubmit\n",
        BallotChoiceV1::Abstain => b"abstain\nsubmit\n",
    };
    let wrote = child
        .stdin
        .take()
        .ok_or_else(|| eyre!("wallet stdin unavailable"))?
        .write_all(input);
    let status = child.wait()?;
    if !record_dispatch(&directory, &acknowledged, status.code())? {
        return Ok(false);
    }
    wrote?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1;
    const VECTORS: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/governance/anonymous_ballot_http_v1"
    );

    #[test]
    fn a_busy_or_foreign_seat_never_starts_a_relay() -> Result<()> {
        let state: Attempt =
            norito::decode_canonical(&std::fs::read(Path::new(VECTORS).join("attempt.nrt"))?)?;
        let role = ParliamentBody::PolicyJury;
        let seats = state.body(role).unwrap().seats();
        let client = Client::builder(crate::fallback_config()).build()?;
        let seat = seats
            .iter()
            .find(|s| &s.member != client.account())
            .unwrap();
        let tools = WalletTools {
            credential_draft_bin: "unused".into(),
            ballot_wallet_bin: "unused".into(),
            ballot_peers: vec![],
        };
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("owner");
        let directory = PrivateDirectory::open_or_create(&path)?;
        let relay = || {
            cast(
                &client,
                &state,
                role,
                seat,
                &path,
                BallotChoiceV1::Aye,
                Path::new("unused"),
                &tools,
            )
        };
        let lock = directory.open_lock("cast.lock")?;
        lock.try_lock()?;
        assert!(!relay()?);
        drop(lock);
        assert!(relay().unwrap_err().to_string().contains("does not own"));
        assert!(directory.read_optional("relay.nrt", 256)?.is_none());
        Ok(())
    }

    #[test]
    fn temporary_peer_failure_advances_rotation_without_forging_a_receipt() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PrivateDirectory::open_or_create(temp.path().join("seat"))?;
        let lock = root.open_lock("cast.lock")?;
        lock.try_lock()?;
        assert_eq!(reserve_dispatch(&root, 1_000, 60_000, 1, false)?, Some(0));
        assert!(!record_dispatch(&root, b"statement", Some(75))?);
        for code in [None, Some(1), Some(101)] {
            assert!(record_dispatch(&root, b"statement", code).is_err());
        }
        assert!(!already_handled(&root, &lock, b"statement")?);
        assert_eq!(reserve_dispatch(&root, 16_000, 60_000, 1, false)?, Some(1));
        assert!(record_dispatch(&root, b"statement", Some(0))?);
        assert!(already_handled(&root, &lock, b"statement")?);
        assert!(!record_dispatch(&root, b"statement", Some(75))?);
        assert!(already_handled(&root, &lock, b"statement")?);
        Ok(())
    }

    #[test]
    fn acknowledged_ballot_survives_restart_without_replacing_the_choice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PrivateDirectory::open_or_create(temp.path().join("owner"))?;
        let mut lock = root.open_lock("cast.lock")?;
        lock.try_lock()?;
        assert!(!already_handled(&root, &lock, b"statement")?);
        // Wallet returned 202 while the parent was down. Recover the receipt even
        // though no parent had a chance to observe its successful process exit.
        lock.write_all(HANDLED)?;
        lock.sync_all()?;
        assert!(already_handled(&root, &lock, b"statement")?);
        lock.set_len(0)?;
        drop(lock);
        let lock = root.open_existing_lock("cast.lock")?;
        lock.try_lock()?;
        assert!(already_handled(&root, &lock, b"statement")?);
        assert!(already_handled(&root, &lock, b"other").is_err());
        Ok(())
    }

    #[test]
    fn acknowledgment_requires_the_exact_bounded_seat_lock() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PrivateDirectory::open_or_create(temp.path().join("owner"))?;
        let mut lock = root.open_lock("cast.lock")?;
        lock.try_lock()?;
        let mut other = root.open_lock("other.lock")?;
        other.try_lock()?;
        other.write_all(HANDLED)?;
        assert!(already_handled(&root, &other, b"statement").is_err());
        lock.write_all(HANDLED)?;
        lock.set_len(1024)?;
        assert!(!already_handled(&root, &lock, b"statement")?);
        lock.set_len(1025)?;
        assert!(already_handled(&root, &lock, b"statement").is_err());
        assert!(root.read_optional("handled.nrt", 1024)?.is_none());
        Ok(())
    }

    #[test]
    fn pending_receipts_allow_bounded_cross_peer_relay_after_restart() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("owner");
        let root = PrivateDirectory::open_or_create(&path)?;
        assert!(reserve_dispatch(&root, 1_000, 60_000, 2, true).is_err());
        assert_eq!(reserve_dispatch(&root, 1_000, 60_000, 2, false)?, Some(0));
        drop(root);
        let root = PrivateDirectory::open(path)?;
        assert_eq!(reserve_dispatch(&root, 999, 60_000, 2, true)?, None);
        assert_eq!(reserve_dispatch(&root, 15_999, 60_000, 2, true)?, None);
        assert_eq!(reserve_dispatch(&root, 16_000, 60_000, 2, true)?, Some(1));
        assert_eq!(reserve_dispatch(&root, 31_000, 60_000, 2, false)?, Some(2));
        assert_eq!(reserve_dispatch(&root, 46_000, 60_000, 2, true)?, Some(0));
        assert_eq!(reserve_dispatch(&root, 105_999, 1_800_000, 0, true)?, None);
        assert_eq!(
            reserve_dispatch(&root, 106_000, 1_800_000, 0, true)?,
            Some(0)
        );
        assert_eq!(
            root.read("cast-start-ms", 8)?.as_slice(),
            &1_000u64.to_le_bytes()
        );
        root.write_atomic("relay.nrt", &[0; 2], PublishMode::Replace)?;
        assert!(reserve_dispatch(&root, 166_000, 60_000, 0, true).is_err());
        Ok(())
    }

    #[test]
    fn committed_seal_scope_and_local_nullifier_match_the_genuine_wallet_ballot() -> Result<()> {
        let read = |name: &str| std::fs::read(Path::new(VECTORS).join(name));
        let state: Attempt = norito::decode_canonical(&read("attempt.nrt")?)?;
        let mut board: ParliamentBallotBoardRecordV1 =
            norito::decode_canonical(&read("board.nrt")?)?;
        let envelope =
            CanonicalAnonymousBallotEnvelopeV1::from_canonical_bytes(read("ballot.nrt")?)?
                .envelope()?;
        let role = board.context.body_context.body_role;
        check_seal(&envelope.network_id, &state, role, &board)?;
        let computed = scope(
            &envelope.network_id,
            state.proposal_digest(),
            &state.attempt().id,
            &board.body_instance_id,
        )?;
        assert_eq!(computed, envelope.ballot.scope);
        assert_eq!(
            nullifier(&[0x40; 48], &computed)?,
            envelope.ballot.nullifier
        );
        assert_ne!(
            nullifier(&[0x41; 48], &computed)?,
            envelope.ballot.nullifier
        );
        assert!(nullifier(&[], &computed).is_err());
        board.roster_root = Digest512::new([0x77; 64]);
        assert!(check_seal(&envelope.network_id, &state, role, &board).is_err());
        Ok(())
    }
}
