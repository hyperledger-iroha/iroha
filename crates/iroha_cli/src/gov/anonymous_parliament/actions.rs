//! Account-signed actions for an anonymous Parliament attempt.

mod create;
pub use create::RuntimeUpgradeCommand;

use crate::gov::shared::parse_governance_proposal_id_v1;
use crate::{Run, RunContext};
use eyre::{Result, eyre};
use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1 as Intent, SubmitAnonymousParliamentTransitionV1,
        },
        types::{BodyElectionAttemptId, BodyInstanceId, GovernanceAttemptId, ParliamentBody},
    },
    isi::{
        InstructionBox,
        governance::{
            ParliamentEndorsePublicFindingV1, ParliamentInvitationDecisionV1,
            ParliamentRecordInvitationResponseV1,
        },
    },
};

/// Wrap a signed transition after checking its body, identifiers and cross-attempt constraints.
pub(super) fn transition(attempt: GovernanceAttemptId, intent: Intent) -> Result<InstructionBox> {
    let request = SubmitAnonymousParliamentTransitionV1 {
        governance_attempt_id: attempt,
        transition: intent,
    };
    request.validate_static().map_err(|reason| eyre!(reason))?;
    Ok(request.into())
}

pub(super) fn parse_result_root(input: &str) -> Result<[u8; 32], String> {
    parse_governance_proposal_id_v1(input)?;
    let mut root = [0; 32];
    hex::decode_to_slice(input, &mut root).map_err(|error| error.to_string())?;
    if root == [0; 32] {
        return Err("the finding root must be nonzero".into());
    }
    Ok(root)
}

fn parse_body(input: &str) -> Result<ParliamentBody, String> {
    norito::json::from_value(norito::json::Value::from(input))
        .map_err(|_| format!("unknown Parliament body '{input}' (for example rules-committee)"))
}

/// Register initial sortition once qualification has completed.
#[derive(clap::Args, Debug)]
pub struct SortitionArgs {
    /// Governance attempt ID (64 lowercase hexadecimal digits).
    #[arg(long)]
    attempt: GovernanceAttemptId,
}

impl Run for SortitionArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        context.finish(vec![transition(
            self.attempt,
            Intent::RegisterInitialSortition,
        )?])
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum InvitationDecision {
    Accept,
    Decline,
}

/// Answer the configured citizen's invitation to the named election.
#[derive(clap::Args, Debug)]
pub struct InvitationArgs {
    /// Governance attempt ID.
    #[arg(long)]
    attempt: GovernanceAttemptId,
    /// Body election attempt ID.
    #[arg(long)]
    election: BodyElectionAttemptId,
    /// Body label, such as rules-committee or policy-jury.
    #[arg(long, value_parser = parse_body)]
    body: ParliamentBody,
    /// Accept a public seat or decline any seat. Register a credential to accept a jury seat.
    #[arg(long, value_enum)]
    decision: InvitationDecision,
}

impl Run for InvitationArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let response = ParliamentRecordInvitationResponseV1 {
            election_attempt_id: self.election,
            body: self.body,
            decision: match self.decision {
                InvitationDecision::Accept => ParliamentInvitationDecisionV1::Accept,
                InvitationDecision::Decline => ParliamentInvitationDecisionV1::Decline,
            },
        };
        context.finish(vec![transition(
            self.attempt,
            Intent::RecordInvitationResponse(response),
        )?])
    }
}

/// Endorse an agreed finding as the configured seated public-body member.
#[derive(clap::Args, Debug)]
pub struct EndorseArgs {
    /// Governance attempt ID.
    #[arg(long)]
    attempt: GovernanceAttemptId,
    /// Sealed public body instance ID.
    #[arg(long)]
    body_instance: BodyInstanceId,
    /// Finding root as 64 lowercase hexadecimal digits.
    #[arg(long, value_parser = parse_result_root)]
    finding_root: [u8; 32],
}

impl Run for EndorseArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let endorsement = ParliamentEndorsePublicFindingV1 {
            body_instance_id: self.body_instance,
            result_root: self.finding_root,
        };
        context.finish(vec![transition(
            self.attempt,
            Intent::EndorsePublicFinding(endorsement),
        )?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator_and_citizen_actions_parse_at_the_app_gov_entrypoint() {
        use clap::Parser as _;
        let id = "ab".repeat(32);
        for args in [
            vec!["runtime-upgrade", "create", "--change-set", "change.norito"],
            vec!["register-initial-sortition", "--attempt", &id],
            vec![
                "record-invitation-response",
                "--attempt",
                &id,
                "--election",
                &id,
                "--body",
                "rules-committee",
                "--decision",
                "accept",
            ],
            vec![
                "endorse-public-finding",
                "--attempt",
                &id,
                "--body-instance",
                &id,
                "--finding-root",
                &id,
            ],
        ] {
            crate::Args::try_parse_from(
                ["iroha", "app", "gov", "anonymous-parliament"]
                    .into_iter()
                    .chain(args),
            )
            .unwrap();
        }
        assert!(
            crate::Args::try_parse_from([
                "iroha",
                "app",
                "gov",
                "anonymous-parliament",
                "runtime-upgrade",
                "create"
            ])
            .is_err()
        );
        assert!(
            crate::Args::try_parse_from([
                "iroha",
                "app",
                "gov",
                "anonymous-parliament",
                "runtime-upgrade",
                "create",
                "--change-set",
                "change.json",
                "--admitted-notice",
                r#"{"blocks":100,"ms":200,"approval_cushion_ms":10}"#
            ])
            .is_err()
        );
    }

    #[test]
    fn signed_actions_enforce_static_rules_before_submission() {
        let id = GovernanceAttemptId::new([1; 32]);
        assert!(transition(id, Intent::RegisterInitialSortition).is_ok());
        assert!(
            transition(
                GovernanceAttemptId::new([0; 32]),
                Intent::RegisterInitialSortition
            )
            .is_err()
        );
        let mut response = ParliamentRecordInvitationResponseV1 {
            election_attempt_id: BodyElectionAttemptId::new([2; 32]),
            body: parse_body("policy-jury").unwrap(),
            decision: ParliamentInvitationDecisionV1::Accept,
        };
        assert!(transition(id, Intent::RecordInvitationResponse(response)).is_err());
        response.body = parse_body("rules-committee").unwrap();
        assert!(transition(id, Intent::RecordInvitationResponse(response)).is_ok());
        assert!(parse_body("fictional-committee").is_err());
        let root = parse_result_root(&"af".repeat(32)).unwrap();
        assert_eq!(root, [0xaf; 32]);
        assert!(
            transition(
                id,
                Intent::EndorsePublicFinding(ParliamentEndorsePublicFindingV1 {
                    body_instance_id: BodyInstanceId::new([3; 32]),
                    result_root: root
                })
            )
            .is_ok()
        );
        for bad in ["00".repeat(32), "ab".repeat(31), "AZ".repeat(32)] {
            assert!(parse_result_root(&bad).is_err());
        }
    }
}
