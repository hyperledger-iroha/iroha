//! Observations of the production decision and quorum for the Lean refinement.
//! The ordered input tags below name the Rust variants independently of their ABI.
use governance::{anonymous_ballot::outcome::*, types::*};

#[unsafe(no_mangle)]
pub fn ballot(body: u8, risk: u8, seats: u16, aye: u32, nay: u32, abstain: u32) -> u8 {
    let body = match body {
        0 => ParliamentBody::RulesCommittee,
        1 => ParliamentBody::AgendaCouncil,
        2 => ParliamentBody::InterestPanel,
        3 => ParliamentBody::ReviewPanel,
        4 => ParliamentBody::CoordinationCouncil,
        5 => ParliamentBody::MpcCommittee,
        6 => ParliamentBody::FmaCommittee,
        7 => ParliamentBody::OversightCommittee,
        8 => ParliamentBody::PolicyJury,
        _ => ParliamentBody::ConfirmationJury,
    };
    let risk = match risk {
        0 => RiskTierV1::Routine,
        1 => RiskTierV1::Standard,
        2 => RiskTierV1::Constitutional,
        _ => RiskTierV1::Emergency,
    };
    match ParliamentDecisionRuleV1::V1.decide(body, risk, seats, aye, nay, abstain) {
        Err(BallotTallyErrorV1::NotBindingBody { .. }) => 0,
        Err(BallotTallyErrorV1::SeatsOutOfRange { .. }) => 1,
        Err(BallotTallyErrorV1::CorpusExceedsSeats { .. }) => 2,
        Err(BallotTallyErrorV1::Overflow) => 3,
        Err(BallotTallyErrorV1::CountMismatch { .. }) => 4,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::Approved,
            narrow: false,
        }) => 5,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::Approved,
            narrow: true,
        }) => 6,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::Rejected,
            narrow: false,
        }) => 7,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::NoQuorum,
            narrow: false,
        }) => 8,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::Rejected,
            narrow: true,
        }) => 9,
        Ok(BallotDecisionV1 {
            outcome: BallotOutcomeV1::NoQuorum,
            narrow: true,
        }) => 10,
    }
}

#[unsafe(no_mangle)]
pub fn ballot_quorum(seats: u32) -> u32 {
    parliament_quorum_seats_v1(seats)
}
