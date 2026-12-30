//! Host-facing wallet regressions using only the public enrollment and opening fixtures.

use std::{collections::BTreeMap, sync::mpsc};

use super::*;

const OPEN: &[u8] =
    include_bytes!("../../../../../fixtures/governance/anonymous_ballot_http_v1/board.nrt");
const BODY: &[u8] =
    include_bytes!("../../../../../fixtures/governance/anonymous_ballot_http_v1/body.nrt");
const ENVELOPE: &[u8] =
    include_bytes!("../../../../../fixtures/governance/anonymous_ballot_http_v1/ballot.nrt");

fn inputs() -> BTreeMap<String, String> {
    norito::json::from_str(include_str!(
        "../../../../../fixtures/governance/anonymous_ballot_http_v1/wallet.json"
    ))
    .unwrap()
}

fn opened() -> ParliamentBallotBoardRecordV1 {
    norito::decode_canonical(OPEN).unwrap()
}

#[test]
fn public_enrollment_matches_the_existing_board_and_derives_its_assignment() {
    let args = inputs();
    let body = opened().context.body_context;
    assert_eq!(norito::encode_canonical(&body).unwrap(), BODY);
    assert_eq!(args["network"], body.network_id.to_string());
    let account = crate::test_support::account();
    assert_eq!(args["account"], account.to_string());
    let expected = AssignmentId::derive_checked_v1(body.election_attempt_id, &account).unwrap();
    assert_eq!(args["assignment"], expected.to_hex());
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unused");
    let wrong = "12".repeat(32);
    assert_ne!(wrong, args["assignment"]);
    let job = start_registration_v1(
        path.to_str().unwrap(),
        &args["network"],
        &args["account"],
        BODY,
        &wrong,
    )
    .unwrap();
    assert!(matches!(job.finish(), Err(Error::Enrollment)));
    assert!(!path.exists());
    let owner = PrivateDirectory::open_or_create(&path).unwrap();
    assert!(matches!(
        prepare_enrollment_v1(&owner, body, &account, &AssignmentId::new([7; 32])),
        Err(Error::Enrollment)
    ));
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
}

#[test]
fn enrollment_reopens_with_the_exact_frame_and_never_releases_another_result() {
    let args = inputs();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("seat");
    let start = || {
        start_registration_v1(
            path.to_str().unwrap(),
            &args["network"],
            &args["account"],
            BODY,
            &args["assignment"],
        )
        .unwrap()
    };
    let first = start();
    let json = first.finish().unwrap();
    assert!(!first.cancel());
    assert!(matches!(first.finish(), Err(Error::Finished)));
    let frame = registration_frame_v1(&json).unwrap();
    let owner = PrivateDirectory::open(&path).unwrap();
    assert!(
        owner
            .read(REGISTRATION, REGISTRATION_MAX)
            .unwrap()
            .as_slice()
            == frame
    );
    assert!(start().finish().unwrap() == json);
    let mut trailing = json;
    trailing.push(b' ');
    assert!(registration_frame_v1(&trailing).is_err());
    assert!(registration_frame_v1(&[0xff]).is_err());
    assert!(registration_frame_v1(&vec![b' '; 1_048_577]).is_err());
    owner
        .write_atomic(REGISTRATION, b"invalid", PublishMode::Replace)
        .unwrap();
    assert!(matches!(start().finish(), Err(Error::Storage)));
    std::fs::remove_file(path.join(CREDENTIAL)).unwrap();
    assert!(matches!(start().finish(), Err(Error::Storage)));
    assert!(!path.join(CREDENTIAL).exists());
}

#[test]
fn cancellation_during_finish_suppresses_publication_without_blocking_the_caller() {
    let (ready, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let job = LocalWalletJobV1::start(move |stop| {
        ready.send(()).unwrap();
        wait.recv().unwrap();
        assert!(stop.load(Ordering::Relaxed));
        Err(Error::Input)
    })
    .unwrap();
    std::thread::scope(|scope| {
        let finish = scope.spawn(|| job.finish());
        started.recv().unwrap();
        while job.job.lock().unwrap().is_some() {
            std::thread::yield_now();
        }
        assert!(job.cancel());
        assert!(job.cancel());
        assert!(matches!(job.finish(), Err(Error::Finished)));
        release.send(()).unwrap();
        assert!(matches!(finish.join().unwrap(), Err(Error::Cancelled)));
    });
    assert!(!job.cancel());
}

#[test]
fn input_bounds_and_authenticated_clock_cannot_be_bypassed_by_a_stale_read() {
    let args = inputs();
    let network = &args["network"];
    let t = tempfile::tempdir().unwrap();
    let path = t.path().to_str().unwrap();
    let text = disclosure_v1(network, OPEN, OPEN).unwrap();
    let mut record = opened();
    let board = checked_open_board_v1(&record, record.clone(), now_ms().unwrap()).unwrap();
    for statement in BallotDisclosureV1::for_context_v1(board.context()).render() {
        assert!(text.contains(&statement));
    }
    assert!(text.contains(&board.scope().to_string()));
    assert!(text.contains(&record.context.proposal_digest.to_string()));
    assert!(disclosure_v1("unknown", OPEN, OPEN).is_err());
    assert!(
        disclosure_v1(
            network,
            OPEN,
            &vec![0; BALLOT_BOARD_RECORD_MAX_BYTES_V1 + 1]
        )
        .is_err()
    );
    assert!(
        start_registration_v1(".", network, &args["account"], BODY, &args["assignment"]).is_err()
    );
    assert!(
        start_registration_v1(path, network, &args["account"], &[], &args["assignment"]).is_err()
    );
    assert!(start_ballot_v1(path, network, OPEN, OPEN, "YES", &text).is_err());
    let wrong = start_ballot_v1(path, network, OPEN, OPEN, "nay", "ack").unwrap();
    assert!(matches!(wrong.finish(), Err(Error::Disclosure)));
    record.opening = None;
    let before = norito::encode_canonical(&record).unwrap();
    assert!(disclosure_v1(network, OPEN, &before).is_err());
    let premature = start_ballot_v1(path, network, &before, &before, "aye", &text).unwrap();
    assert!(matches!(premature.finish(), Err(Error::Window)));
    let mut clocked = board;
    let opening = *clocked.opening().unwrap();
    clocked
        .establish_casting_clock(opening.height + 1, opening.timestamp_ms + 1)
        .unwrap();
    let later = clocked.record();
    assert!(matches!(
        checked_open_board_v1(&later, opened(), opening.timestamp_ms + 2),
        Err(Error::Board)
    ));
    assert!(matches!(
        checked_open_board_v1(&later, later.clone(), clocked.closing_ms().unwrap()),
        Err(Error::Window)
    ));
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
}

#[test]
fn a_confirmed_vote_survives_restart_and_cannot_change_or_lose_its_intent() {
    // Public deterministic fixture witness from Core's Torii opening vector.
    // No live credential or wallet data is used.
    let args = inputs();
    let body = opened().context.body_context;
    let account = crate::test_support::account();
    let id = AssignmentId::derive_v1(body.election_attempt_id, &account);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("seat");
    let owner = PrivateDirectory::open_or_create(&path).unwrap();
    let binding = norito::encode_canonical(&(body, account, id)).unwrap();
    create_once(&owner, ENROLLMENT, &binding).unwrap();
    create_once(&owner, CREDENTIAL, &[0x40; CREDENTIAL_SECRET_BYTES]).unwrap();
    let board = BallotBoardV1::restore(opened()).unwrap();
    let ack = BallotDisclosureV1::for_context_v1(board.context())
        .acknowledge(&DisclosureStatementV1::ALL)
        .unwrap();
    let handle = persist_choice_v1(&owner, board.context(), BallotChoiceV1::Aye, &ack).unwrap();
    let verified = checked_relay_v1(
        ENVELOPE.to_vec(),
        board.context(),
        &handle,
        BallotChoiceV1::Aye,
    )
    .unwrap();
    confirm_submission_v1(&owner, &verified).unwrap();
    drop(owner);
    let text = disclosure_v1(&args["network"], OPEN, OPEN).unwrap();
    let vote = |choice| {
        start_ballot_v1(
            path.to_str().unwrap(),
            &args["network"],
            OPEN,
            OPEN,
            choice,
            &text,
        )
        .unwrap()
        .finish()
    };
    assert!(matches!(vote("nay"), Err(Error::Choice)));
    assert!(vote("aye").unwrap() == ENVELOPE);
    std::fs::remove_file(path.join(INTENT)).unwrap();
    assert!(matches!(vote("abstain"), Err(Error::Choice)));
    assert!(!path.join(INTENT).exists());
    let expired = Pending::Ballot(PrivateDirectory::open(&path).unwrap(), verified, Some(0));
    assert!(matches!(expired.publish(), Err(Error::Window)));
}

#[test]
fn the_host_cannot_receive_a_ballot_that_expired_during_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("seat");
    let pending = || {
        Pending::Ballot(
            PrivateDirectory::open_or_create(&path).unwrap(),
            BallotSubmissionV1::relay_v1(ENVELOPE.to_vec()).unwrap(),
            Some(100),
        )
    };
    assert!(matches!(
        pending().publish_with_clock(|| Ok(100)),
        Err(Error::Window)
    ));
    assert!(!path.join(READY).exists());

    // The first reading permits publication. The read after sync must suppress
    // the return value on either expiry or clock failure, including saved relays.
    for late in [Ok(100), Ok(101), Err(Error::Window)] {
        let mut readings = [Ok(99), late].into_iter();
        assert!(matches!(
            pending().publish_with_clock(|| readings.next().unwrap()),
            Err(Error::Window)
        ));
        assert_eq!(readings.len(), 0);
        assert!(std::fs::read(path.join(READY)).unwrap() == ENVELOPE);
    }
    assert!(pending().publish_with_clock(|| Ok(99)).unwrap() == ENVELOPE);
}

#[test]
fn a_cancelled_enrollment_does_not_publish_its_registration() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cancelled");
    let args = inputs();
    let job = start_registration_v1(
        path.to_str().unwrap(),
        &args["network"],
        &args["account"],
        BODY,
        &args["assignment"],
    )
    .unwrap();
    assert!(job.cancel());
    assert!(matches!(job.finish(), Err(Error::Cancelled)));
    assert!(!path.join(REGISTRATION).exists());
}
