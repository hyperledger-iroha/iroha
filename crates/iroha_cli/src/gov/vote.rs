//! Governance voting and query helpers.
use super::shared::{
    parse_governance_proposal_id_v1, parse_governance_selector_v1, print_with_summary,
};
use crate::{Run, RunContext};
use clap::ValueEnum;
use eyre::{Result, eyre};
use iroha::client::Client;
use iroha::data_model::account::AccountId;
use iroha::data_model::isi::{InstructionBox, governance::CastPlainBallot};
use iroha_primitives::numeric::Quantity;
/// Choice cast by a plain ballot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BallotDirection {
    /// Vote for the referendum.
    #[value(name = "Aye")]
    Aye,
    /// Vote against the referendum.
    #[value(name = "Nay")]
    Nay,
    /// Lock the amount without voting for or against.
    #[value(name = "Abstain")]
    Abstain,
}
impl BallotDirection {
    /// The code `CastPlainBallot` carries for this choice.
    const fn code(self) -> u8 {
        match self {
            Self::Aye => 0,
            Self::Nay => 1,
            Self::Abstain => 2,
        }
    }
}
#[derive(clap::Args, Debug)]
pub struct VoteArgs {
    /// Existing referendum to vote on
    #[arg(
        long,
        value_name = "REFERENDUM_ID",
        value_parser = parse_governance_selector_v1
    )]
    pub referendum_id: String,
    /// Voting account (canonical I105); must be the configured account that signs
    #[arg(long)]
    pub owner: String,
    /// Amount to lock behind the ballot
    #[arg(long)]
    pub amount: Quantity,
    /// Lock duration in blocks
    #[arg(long)]
    pub duration_blocks: u64,
    /// Ballot choice
    #[arg(long, value_enum)]
    pub direction: BallotDirection,
}
impl VoteArgs {
    /// Build the ballot that `authority` signs.
    fn ballot(self, authority: &AccountId) -> Result<InstructionBox> {
        let owner = AccountId::parse_encoded(&self.owner)
            .map_err(|err| eyre!("--owner must be a canonical I105 account id: {err}"))?;
        if owner != *authority {
            return Err(eyre!(
                "--owner {owner} is not the configured account {authority}; only the voter can cast its ballot"
            ));
        }
        Ok(CastPlainBallot {
            referendum_id: self.referendum_id,
            owner,
            amount: self.amount,
            duration_blocks: self.duration_blocks,
            direction: self.direction.code(),
        }
        .into())
    }
}
/// Refuse a referendum that the node reports in zero-knowledge mode.
///
/// Core refuses every standalone ZK ballot, and a plain ballot cannot count in such a referendum.
fn refuse_zk_referendum(referendum_id: &str, response: &norito::json::Value) -> Result<()> {
    let mode = response
        .get("referendum")
        .and_then(|referendum| referendum.get("mode"))
        .and_then(norito::json::Value::as_str);
    if mode.is_some_and(|mode| mode.eq_ignore_ascii_case("zk")) {
        return Err(eyre!(
            "referendum `{referendum_id}` uses ZK mode; standalone ZK ballots are not supported"
        ));
    }
    Ok(())
}
impl Run for VoteArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let referendum_id = self.referendum_id.clone();
        let ballot = self.ballot(client.account())?;
        // Printing the instruction signs nothing and needs no node.
        if !context.output_instructions() {
            refuse_zk_referendum(
                &referendum_id,
                &client.get_gov_referendum_json(&referendum_id)?,
            )?;
        }
        context.finish(vec![ballot])
    }
}
#[derive(clap::Args, Debug)]
pub struct ProposalGetArgs {
    #[arg(
        long,
        value_name = "ID_HEX",
        value_parser = parse_governance_proposal_id_v1
    )]
    pub id: String,
}
impl Run for ProposalGetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_proposal_json(&self.id)?;
        let found = value
            .get("found")
            .and_then(norito::json::Value::as_bool)
            .unwrap_or(false);
        let summary = Some(format!("proposal get: id={} found={found}", self.id));
        print_with_summary(context, summary, &value)
    }
}
#[derive(clap::Args, Debug)]
pub struct LocksGetArgs {
    #[arg(long, value_parser = parse_governance_selector_v1)]
    pub referendum_id: String,
}
impl Run for LocksGetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_locks_json(&self.referendum_id)?;
        let found = value
            .get("found")
            .and_then(norito::json::Value::as_bool)
            .unwrap_or(false);
        let voters = value
            .get("locks")
            .and_then(|v| v.get("locks"))
            .and_then(norito::json::Value::as_object)
            .map_or(0, norito::json::Map::len);
        let summary = Some(format!(
            "locks get: referendum={} found={found} voters={voters}",
            self.referendum_id
        ));
        print_with_summary(context, summary, &value)
    }
}
#[derive(clap::Args, Debug)]
pub struct UnlockStatsArgs {}
impl Run for UnlockStatsArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_unlock_stats_json()?;
        let height = value
            .get("height_current")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let expired = value
            .get("expired_locks_now")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let refs = value
            .get("referenda_with_expired")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let last = value
            .get("last_sweep_height")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let summary = Some(format!(
            "unlock stats: height={height} expired={expired} refs={refs} last_sweep={last}"
        ));
        print_with_summary(context, summary, &value)
    }
}
#[derive(clap::Args, Debug)]
pub struct ReferendumGetArgs {
    #[arg(
        long = "referendum-id",
        value_parser = parse_governance_selector_v1
    )]
    pub referendum_id: String,
}
impl Run for ReferendumGetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_referendum_json(&self.referendum_id)?;
        let found = value
            .get("found")
            .and_then(norito::json::Value::as_bool)
            .unwrap_or(false);
        let summary = Some(format!(
            "referendum get: id={} found={found}",
            self.referendum_id
        ));
        print_with_summary(context, summary, &value)
    }
}
#[derive(clap::Args, Debug)]
pub struct TallyGetArgs {
    #[arg(
        long = "referendum-id",
        value_parser = parse_governance_selector_v1
    )]
    pub referendum_id: String,
}
impl Run for TallyGetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_tally_json(&self.referendum_id)?;
        let approve = value
            .get("approve")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let reject = value
            .get("reject")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let abstain = value
            .get("abstain")
            .and_then(norito::json::Value::as_u64)
            .unwrap_or(0);
        let summary = Some(format!(
            "tally get: id={} approve={} reject={} abstain={}",
            self.referendum_id, approve, reject, abstain
        ));
        print_with_summary(context, summary, &value)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    fn vote_args() -> VoteArgs {
        VoteArgs {
            referendum_id: "ref-plain".into(),
            owner: ALICE_ID.to_string(),
            amount: 500_u64.into(),
            duration_blocks: 128,
            direction: BallotDirection::Nay,
        }
    }

    #[test]
    fn vote_builds_exactly_the_requested_ballot() {
        for (direction, code) in [
            (BallotDirection::Aye, 0),
            (BallotDirection::Nay, 1),
            (BallotDirection::Abstain, 2),
        ] {
            let args = VoteArgs {
                direction,
                ..vote_args()
            };
            assert_eq!(
                args.ballot(&ALICE_ID).expect("ballot"),
                InstructionBox::from(CastPlainBallot {
                    referendum_id: "ref-plain".into(),
                    owner: ALICE_ID.clone(),
                    amount: 500_u64.into(),
                    duration_blocks: 128,
                    direction: code,
                })
            );
        }
    }

    #[test]
    fn vote_refuses_an_owner_that_cannot_sign_the_ballot() {
        let error = vote_args()
            .ballot(&BOB_ID)
            .expect_err("another account's ballot must be refused");
        assert!(error.to_string().contains("is not the configured account"));
        for owner in ["", "alice@wonderland", " "] {
            let error = VoteArgs {
                owner: owner.into(),
                ..vote_args()
            }
            .ballot(&ALICE_ID)
            .expect_err("a noncanonical owner must be refused");
            assert!(
                error.to_string().contains("canonical I105 account id"),
                "{owner:?}: {error}"
            );
        }
    }

    #[test]
    fn vote_refuses_only_a_reported_zk_referendum() {
        for mode in ["Zk", "zk"] {
            let error = refuse_zk_referendum(
                "ref-zk",
                &norito::json!({"found": true, "referendum": {"mode": mode}}),
            )
            .expect_err("a ZK referendum must be refused before signing");
            assert!(
                error
                    .to_string()
                    .contains("standalone ZK ballots are not supported")
            );
        }
        // The chain decides about every other referendum, including an unknown one.
        for response in [
            norito::json!({"found": true, "referendum": {"mode": "Plain"}}),
            norito::json!({"found": false, "referendum": null}),
        ] {
            refuse_zk_referendum("ref-plain", &response).expect("left to the chain");
        }
    }
}
