//! Public economic motions use the dedicated economic envelope, including for retries.

use std::path::PathBuf;

use eyre::{Result, ensure};
use iroha::client::AccountClient;
use iroha_data_model::governance::{
    economics::{
        Id, MandateV1, OperationV1, authority::EconomicProposalV1, read_frame,
        reads::FacilityReadV1,
    },
    types::{ProposalContentId, ProposalKind},
};
use norito::{json, json::Value};

use super::{application::load, parse_governance_proposal_id_v1};

/// A reviewed motion may be proposed for a vote. This command cannot enact it.
#[derive(clap::Args, Debug)]
pub struct Attempt {
    /// Complete EconomicProposalV1 Norito frame, including public findings and stage.
    #[arg(long, value_name = "FILE")]
    proposal: PathBuf,
    /// Original MandateV1 for the current head. Omit only for an initial grant.
    #[arg(long, value_name = "FILE")]
    predecessor: Option<PathBuf>,
    /// Ballot attempt number, starting at zero. Independent of mandate succession.
    #[arg(long)]
    sequence: u32,
    /// Exact reviewed proposal content ID. Omit for a preview without operation bytes.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    reviewed: Option<String>,
}

impl Attempt {
    pub(super) fn review(
        &self,
        account: &AccountClient,
        lookup: impl FnOnce(Id) -> Result<FacilityReadV1>,
    ) -> Result<Value> {
        let proposal: EconomicProposalV1 = load(&self.proposal, "Invalid economic proposal")?;
        let prior: Option<MandateV1> = self
            .predecessor
            .as_deref()
            .map(|path| load(path, "Invalid predecessor mandate"))
            .transpose()?;
        let m = proposal.checked_mandate()?;
        let content = ProposalContentId::derive_checked_v1(&ProposalKind::EconomicMandate(
            Box::new(proposal.clone()),
        ))?;
        let id = hex::encode(content.as_bytes());
        if let Some(reviewed) = &self.reviewed {
            ensure!(reviewed == &id, "The reviewed proposal has changed");
        }
        let view = lookup(m.facility)?;
        let draft = account.prepare_economic_attempt(
            &view,
            prior.as_ref(),
            &proposal,
            content,
            self.sequence,
        )?;
        let op: OperationV1 = read_frame(&draft.payload)
            .map_err(|e| eyre::eyre!("Invalid attempt envelope ({e:?})"))?;
        let payload = self.reviewed.as_ref().map(|_| hex::encode(draft.payload));
        Ok(json!({
            "network":(view.network), "height":(view.height.to_string()),
            "facility":(hex::encode(op.facility)), "mandate":(hex::encode(op.mandate)),
            "predecessor":(m.predecessor.map(hex::encode)),
            "mandate_sequence":(m.sequence.to_string()),
            "action":(format!("{:?}", proposal.motion.action)), "stage":(proposal.stage),
            "funding":(format!("{:?}", m.funding)),
            "asset":(m.currency.asset.to_string()), "scale":(m.currency.scale),
            "starts":(m.starts.to_string()), "review":(m.review.to_string()),
            "expires":(m.expires.to_string()), "gross_issue":(m.limits.gross_issue.to_string()),
            "outstanding_limit":(m.limits.outstanding.to_string()),
            "loss_limit":(m.limits.loss.to_string()),
            "proposal_content_id":(id), "attempt_sequence":(self.sequence),
            "attempt_id":(hex::encode(op.operation)), "operation_hex":(payload)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gov::economics::Command;
    use clap::Parser as _;
    use iroha::client::Client;
    use iroha_data_model::governance::economics::{
        ActionV1, TotalsV1,
        authority::{EconomicActionV1, EconomicFindingsV1, EconomicMotionV1, EconomicStageV1},
        frame,
        reads::ExposureV1,
    };

    #[derive(clap::Parser)]
    struct Fixture {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn attempt_review_separates_the_motion_from_its_retry_and_never_submits() -> Result<()> {
        let account = Client::builder(crate::fallback_config())
            .build()?
            .account_client()?;
        let mut prior: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        prior.root = *account.network_id().as_bytes();
        let view = FacilityReadV1::project(
            *account.network_id(),
            12,
            prior.facility,
            Some((
                prior.clone(),
                EconomicActionV1::Grant,
                TotalsV1::default(),
                7,
                ExposureV1::default(),
            )),
        )
        .unwrap();
        let mut m = prior.clone();
        m.sequence = 2;
        m.predecessor = Some(prior.id().unwrap());
        let proposer = account.authority().clone();
        let mut p = EconomicProposalV1 {
            stage: EconomicStageV1::Ordinary,
            motion: EconomicMotionV1 {
                action: EconomicActionV1::Suspend,
                facility: prior.facility,
                root: prior.root,
                recusals: EconomicProposalV1::required_recusals(&proposer, &m, Some(&prior))
                    .unwrap(),
                proposer,
                mandate: frame(&m).unwrap(),
                findings: EconomicFindingsV1 {
                    rules: [1; 32],
                    agenda: [2; 32],
                    interests: [3; 32],
                    review: [4; 32],
                    coordination: [5; 32],
                    coverage_and_loss: [6; 32],
                    custody_and_markets: [7; 32],
                    conflicts_and_appeals: [8; 32],
                },
                constitution: None,
                required_upgrade: None,
            },
        };
        let dir = tempfile::tempdir()?;
        let terms = dir.path().join("prior.nrt");
        let proposal = dir.path().join("proposal.nrt");
        std::fs::write(&terms, frame(&prior).unwrap())?;
        std::fs::write(&proposal, frame(&p).unwrap())?;
        let show = |sequence: &str, extra: &[&str]| -> Result<Value> {
            let args = [
                "economics",
                "attempt",
                "--proposal",
                proposal.to_str().unwrap(),
                "--predecessor",
                terms.to_str().unwrap(),
                "--sequence",
                sequence,
            ];
            let Command::Attempt(cmd) =
                Fixture::try_parse_from(args.into_iter().chain(extra.iter().copied()))?.command
            else {
                panic!("attempt subcommand")
            };
            cmd.review(&account, |id| {
                assert_eq!(id, prior.facility);
                Ok(view.clone())
            })
        };
        let preview = show("0", &[])?;
        assert!(preview["operation_hex"].is_null());
        let id = preview["proposal_content_id"].as_str().unwrap();
        let retry = show("1", &["--reviewed", id])?;
        assert_eq!(retry["proposal_content_id"], preview["proposal_content_id"]);
        assert_ne!(retry["attempt_id"], preview["attempt_id"]);
        let bytes = hex::decode(retry["operation_hex"].as_str().unwrap())?;
        let op: OperationV1 = read_frame(&bytes).unwrap();
        assert_eq!(op.prior, 1);
        assert_eq!(
            retry["attempt_id"].as_str(),
            Some(hex::encode(op.operation).as_str())
        );
        assert_eq!(
            op.action,
            ActionV1::CreateEconomicAttempt {
                proposal: frame(&p).unwrap(),
                attempt_sequence: 1,
            }
        );
        p.motion.findings.rules = [42; 32];
        std::fs::write(&proposal, frame(&p).unwrap())?;
        assert!(show("1", &["--reviewed", id]).is_err());
        std::fs::write(&proposal, [0; 42])?;
        assert!(show("0", &[]).is_err());
        Ok(())
    }
}
