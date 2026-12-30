//! Correlate proved positions with the two completed original ballots.
//!
//! The historical owner used tag 2 for a different type from the present
//! network bootstrap. This private binding only serializes the expected
//! predecessor header. There is deliberately no conversion to a live purpose.

use iroha_data_model::{
    runtime::taira_keyed_state::TairaKeyedStateCertificateV1, sumeragi_finality::KeyedStateRowsV1,
};
use norito::codec::{decode_adaptive, encode_adaptive};
use sha2::{Digest, Sha256};

use super::{Error, Result, hash};

const PROFILE: &str = "ec5b1740b172dcbc58029e47fc15c127840230bc6c606496254c3eb43646da3f";
const ACTIVATION: &str = "8a586796b843895ea8f843f620a54543888e2f64e30481a0fbb1b5968f592a9d";
const OWNER: &str = "1bd60c510ecfc029ad5b6d8dcbbc737323af5911f9c294923fb1ab925776a2a2";
const SCHEDULE: &str = "fa0e234b53a051b3c61577d40239886fddeb06657f55e04564ac1968a9988885";

#[derive(norito::Encode)]
struct Binding {
    profile: [u8; 32],
    activation_plan: [u8; 32],
    owner_authorization: [u8; 32],
}

#[derive(norito::Encode)]
enum HistoricalPurpose {
    #[codec(index = 2)]
    TairaTestnet(Binding),
}

pub(super) fn purpose(schedule: &[u8]) -> Result<Vec<u8>> {
    if schedule.len() != 47_928 || hash(schedule) != SCHEDULE {
        return Err(Error::Schedule);
    }
    let cert: TairaKeyedStateCertificateV1 =
        decode_adaptive(schedule).map_err(|_| Error::Schedule)?;
    if encode_adaptive(&cert) != schedule || cert.plan.change_set.effective_height != 17_201 {
        return Err(Error::Schedule);
    }
    cert.verify().map_err(|_| Error::Schedule)?;
    let plan = cert.plan.id().map_err(|_| Error::Schedule)?;
    if hex::encode(plan) != ACTIVATION || hex::encode(cert.plan.authorization_digest) != OWNER {
        return Err(Error::Schedule);
    }
    let mut profile = [0; 32];
    hex::decode_to_slice(PROFILE, &mut profile).map_err(|_| Error::Schedule)?;
    Ok(encode_adaptive(&HistoricalPurpose::TairaTestnet(Binding {
        profile,
        activation_plan: plan,
        owner_authorization: cert.plan.authorization_digest,
    })))
}

struct Enactment {
    attempt: usize,
    board: usize,
    due: usize,
    registrations: [usize; 5],
    proposal_sha: &'static str,
    attempt_sha: &'static str,
    board_sha: &'static str,
    registrations_sha: &'static str,
}

// Indices into the *independently authenticated, ordered* selector set.
// They follow content IDs and registration sources, not table insertion order.
// See scripts/taira_parliament_archive for the complete native derivation.
const FIRST: Enactment = Enactment {
    attempt: 1,
    board: 2,
    due: 5,
    registrations: [6, 7, 9, 12, 14],
    proposal_sha: "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
    attempt_sha: "984bd1014e15c085e8191ff743e0882aee21657ff476289a9871693d58e149dc",
    board_sha: "b8bb2a2ee55898bc8b9194c40f44569f0aaf17fcd337ba74933a80bf6954262e",
    registrations_sha: "cbad2295c1688dcda978f31bad703ce4c8e4cdc76ac44387703a8cb510260245",
};
const SECOND: Enactment = Enactment {
    attempt: 0,
    board: 3,
    due: 4,
    registrations: [8, 10, 11, 13, 15],
    proposal_sha: "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
    attempt_sha: "997dad09ce971d730c1a250d4b1471f50565a0ad9e38129b64520120b1bc83e9",
    board_sha: "29cc993a001d9773e5c207988705036ef9e8e8479266ca8e0273e091a2b3b392",
    registrations_sha: "4570b9f5a9005bd0cb9791cf326d4ddda660108ab5e075face8e2331bba26ec0",
};

fn first_field(raw: &[u8]) -> Result<&[u8]> {
    use norito::core::{default_encode_flags, inspect_raw_len_from_slice_with_flags};
    let (n, start) = inspect_raw_len_from_slice_with_flags(raw, default_encode_flags())
        .map_err(|_| Error::Purpose)?;
    raw.get(start..)
        .and_then(|b| b.get(..n))
        .ok_or(Error::Purpose)
}

impl Enactment {
    fn check(&self, rows: &KeyedStateRowsV1, proposal: &[u8], binding: &[u8]) -> Result<()> {
        if hash(proposal) != self.proposal_sha {
            return Err(Error::Proposal);
        }
        let value = |i: usize| {
            rows.rows
                .get(i)
                .and_then(|r| r.value.as_deref())
                .ok_or(Error::Record)
        };
        let attempt = value(self.attempt)?;
        let board = value(self.board)?;
        if first_field(attempt)? != binding || first_field(board)? != binding {
            return Err(Error::Purpose);
        }
        if hash(attempt) != self.attempt_sha || hash(board) != self.board_sha {
            return Err(Error::Record);
        }
        let due = rows.rows.get(self.due).ok_or(Error::Record)?;
        if due.value.is_some() || due.position.key != rows.rows[self.attempt].position.key {
            return Err(Error::Due);
        }
        let mut registrations = Vec::with_capacity(5);
        for i in self.registrations {
            registrations.push(Sha256::digest(value(i)?));
        }
        registrations.sort_unstable();
        let mut digest = Sha256::new();
        for registration in registrations {
            digest.update(registration);
        }
        if hex::encode(digest.finalize()) != self.registrations_sha {
            return Err(Error::Registration);
        }
        Ok(())
    }
}

pub(super) fn check(
    rows: &KeyedStateRowsV1,
    schedule: &[u8],
    first: &[u8],
    second: &[u8],
) -> Result<()> {
    let binding = purpose(schedule)?;
    FIRST.check(rows, first, &binding)?;
    SECOND.check(rows, second, &binding)
}
