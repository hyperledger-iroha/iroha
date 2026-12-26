//! Offline SDK test driver for the three public seats in anonymous_ballot_http_v1.
//!
//! Compile only as a local test with the workspace Norito, data model and typed
//! ballot libraries. `seal REGISTRATION.nrt` writes an opened board to stdout
//! for a fresh wallet registration. `check BOARD.nrt ENVELOPE.nrt` checks a
//! returned public ballot. These synthetic times and memberships confer no
//! finality or eligibility. Never give this driver a wallet directory or secret.

use std::{
    collections::BTreeMap,
    env,
    error::Error,
    fs::File,
    io::{self, Read, Write},
    num::NonZeroU64,
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use iroha_data_model::{
    account::AccountId,
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{
            ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1, AnonymousBallotRejectionV1,
            BALLOT_BOARD_RECORD_MAX_BYTES_V1, ParliamentBallotBoardRecordV1,
            ParliamentBallotPurposeV1, ParliamentCredentialRecordV1,
            RegisterParliamentCredentialV1, checked_anonymous_body_instance_id_v1,
        },
        types::{AssignmentId, ParliamentSeatAssignmentV1},
    },
};
use iroha_parliament_ballot::{
    ballot::{BlockBallotDecisionV1, precheck_admission_v1},
    board::{
        BallotBoardV1, BoardSealFactsV1, BoardsAtAdmissionV1, RegisteredCredentialV1,
        RegistrationLedgerV1, execute_block_ballot_v1,
    },
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const OPENING: &[u8] =
    include_bytes!("../../fixtures/governance/anonymous_ballot_http_v1/board.nrt");
const SEATS: &[u8] =
    include_bytes!("../../fixtures/governance/anonymous_ballot_http_v1/registrations.nrt");
const OWNER: &str = include_str!("../../fixtures/governance/anonymous_ballot_http_v1/wallet.json");
// Public identities corresponding to the three compact registrations of Core's
// torii_opening_fixture_matches_the_candidate_reducer_and_pinned_stamp.
const MEMBERS: [&str; 3] = [
    "ed0120436F8FBDD2A7B898F52EDE4A08EA45A84274E02D1D0A6BDC4C82AC1693D21FB4",
    "ed0120AF38FD0173682B3B0EBB98B5B3CF4258DD718508D4C16FF0150567A606D0087C",
    "ed0120F73F2AF294DE89D5B35E623220B7EC9D36F3A5D0E93A0F646A14AE7E70D75447",
];

fn read_public(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(u64::try_from(maximum)? + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err("oversized frame".into());
    }
    Ok(bytes)
}

fn fixture() -> Result<(
    ParliamentBallotBoardRecordV1,
    Vec<ParliamentSeatAssignmentV1>,
    RegistrationLedgerV1,
)> {
    let base: ParliamentBallotBoardRecordV1 = norito::decode_canonical(OPENING)?;
    if !matches!(base.purpose, ParliamentBallotPurposeV1::CandidateTesting(_))
        || base.context.policy.binding.stamp_difficulty_bits != 28
    {
        return Err("expected candidate fixture".into());
    }
    let body = base.context.body_context;
    let rows: Vec<(AssignmentId, ParliamentCredentialRecordV1)> = norito::decode_canonical(SEATS)?;
    let ledger = RegistrationLedgerV1::restore(
        body,
        rows.into_iter().map(|(id, row)| {
            (
                id,
                RegisteredCredentialV1 {
                    commitment: row.commitment,
                    authorization: row.authorization,
                },
            )
        }),
    )?;
    let mut seats = Vec::new();
    for public in MEMBERS {
        let member = AccountId::new(public.parse()?);
        let assignment_id = AssignmentId::derive_checked_v1(body.election_attempt_id, &member)?;
        seats.push(ParliamentSeatAssignmentV1 {
            assignment_id,
            member,
        });
    }
    let old = ledger.seal(&seats.iter().map(|s| s.assignment_id).collect::<Vec<_>>())?;
    if ledger.len() != seats.len()
        || old.roster_root(&seats)? != base.roster_root
        || old.registration_mapping_digest() != &base.registration_mapping_digest
    {
        return Err("public roster changed".into());
    }
    Ok((base, seats, ledger))
}

fn seal(registration: &[u8], now: u64) -> Result<Vec<u8>> {
    let request: RegisterParliamentCredentialV1 = norito::decode_canonical(registration)?;
    let (base, mut seats, old) = fixture()?;
    let body = base.context.body_context;
    let input: BTreeMap<String, String> = norito::json::from_str(OWNER)?;
    let member = AccountId::parse_encoded(&input["account"])?;
    let assignment_id = AssignmentId::derive_checked_v1(body.election_attempt_id, &member)?;
    if input["network"] != body.network_id.to_string()
        || input["assignment"] != assignment_id.to_hex()
        || request.governance_attempt_id != body.governance_attempt_id
        || request.election_attempt_id != body.election_attempt_id
    {
        return Err("foreign enrollment".into());
    }
    // Only the other two compact registrations are retained. The SDK must supply
    // the entire proof for the replacement seat, including its authority binding.
    let removed = seats.pop().ok_or("missing seat")?;
    let mut ledger = RegistrationLedgerV1::restore(
        body,
        old.records()
            .filter(|(id, _)| **id != removed.assignment_id)
            .map(|(id, row)| (*id, *row)),
    )?;
    ledger.register(&member, assignment_id, &request.registration)?;
    seats.push(ParliamentSeatAssignmentV1 {
        assignment_id,
        member,
    });
    let roster = ledger.seal(&seats.iter().map(|s| s.assignment_id).collect::<Vec<_>>())?;
    let roster_root = roster.roster_root(&seats)?;
    let opening = now.checked_sub(1).ok_or("invalid clock")?;
    let sealed_timestamp_ms = opening
        .checked_sub(base.context.policy.binding.vote_notice_ms)
        .ok_or("invalid notice")?;
    let mut board = BallotBoardV1::sealed(
        &roster,
        BoardSealFactsV1 {
            purpose: base.purpose,
            proposal_digest: base.context.proposal_digest,
            proposal_content_id: base.proposal_content_id,
            body_instance_id: checked_anonymous_body_instance_id_v1(
                body.election_attempt_id,
                &roster_root,
            )?,
            roster_root,
            sealed_timestamp_ms,
            policy: base.context.policy,
        },
    )?;
    board.schedule_opening(opening)?;
    board.open(GovernanceAnchorV1 {
        height: 10,
        position: 0,
        timestamp_ms: opening,
    })?;
    board.establish_casting_clock(11, now)?;
    Ok(norito::encode_canonical(&board.record())?)
}

fn check(frame: &[u8], envelope: &[u8]) -> Result<()> {
    let record: ParliamentBallotBoardRecordV1 = norito::decode_canonical(frame)?;
    let (base, _, _) = fixture()?;
    if record.purpose != base.purpose
        || record.context.body_context != base.context.body_context
        || record.context.policy != base.context.policy
        || !record.entries.is_empty()
    {
        return Err("wrong test board".into());
    }
    let clock = record.casting_clock.ok_or("missing clock")?;
    let board = BallotBoardV1::restore(record)?;
    let network = *board.context().network_id();
    let scope = *board.scope();
    let mut boards = BTreeMap::from([(scope, board)]);
    let view = BoardsAtAdmissionV1::new(network, clock.timestamp_ms, &boards, |_, _| false);
    precheck_admission_v1(envelope, &view)?.verify_proof()?;
    let h = NonZeroU64::new(clock.height).ok_or("invalid height")?;
    let first = execute_block_ballot_v1(network, &mut boards, envelope, h, clock.timestamp_ms, 0)?;
    let second = execute_block_ballot_v1(network, &mut boards, envelope, h, clock.timestamp_ms, 1)?;
    if !matches!(first, BlockBallotDecisionV1::Accepted(_))
        || !matches!(
            second,
            BlockBallotDecisionV1::Rejected(AnonymousBallotRejectionV1::DuplicateNullifier)
        )
        || boards[&scope].entries().len() != 1
    {
        return Err("unexpected execution".into());
    }
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd, path] if cmd == "seal" => {
            let registration = read_public(
                Path::new(path),
                RegisterParliamentCredentialV1::MAX_FRAME_BYTES,
            )?;
            let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
            io::stdout().lock().write_all(&seal(&registration, now)?)?;
        }
        [cmd, path, input] if cmd == "check" => {
            check(
                &read_public(Path::new(path), BALLOT_BOARD_RECORD_MAX_BYTES_V1)?,
                &read_public(Path::new(input), ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?,
            )?;
            println!("stamp_bits=28 proof=valid accepted=1 duplicate=1");
        }
        _ => return Err("expected seal REGISTRATION.nrt or check BOARD.nrt ENVELOPE.nrt".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("SDK test board refused the request");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_board_authenticates_its_three_seats_and_ballot() -> Result<()> {
        let (base, seats, _) = fixture()?;
        assert_eq!(seats.len(), 3);
        let opened = base.opening.ok_or("expected opened fixture")?;
        let mut board = BallotBoardV1::restore(base)?;
        board.establish_casting_clock(opened.height + 1, opened.timestamp_ms + 1)?;
        let frame = norito::encode_canonical(&board.record())?;
        let ballot =
            include_bytes!("../../fixtures/governance/anonymous_ballot_http_v1/ballot.nrt");
        check(&frame, ballot)?;
        assert!(check(OPENING, ballot).is_err());
        assert!(check(&frame, &ballot[..ballot.len() - 1]).is_err());
        assert!(seal(ballot, opened.timestamp_ms).is_err());
        Ok(())
    }
}
