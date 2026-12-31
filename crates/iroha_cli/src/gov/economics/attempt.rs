//! Public economic motions use the dedicated economic envelope, including for retries.

use std::path::{Path, PathBuf};

use eyre::{Result, ensure};
use iroha::client::AccountClient;
use iroha_data_model::governance::{
    economics::{
        Id, MandateV1, OperationV1,
        authority::{EconomicProposalV1, offices},
        read_frame,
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

/// Everyone a motion names for a new office accepts it before the motion can open. An
/// officer or reviewer has no vote on that motion.
#[derive(clap::Args, Debug)]
pub struct AcceptOffice {
    /// Complete EconomicProposalV1 Norito frame for the first vote on the motion.
    #[arg(long, value_name = "FILE")]
    proposal: PathBuf,
    /// Original MandateV1 for the current head. Omit only for an initial grant.
    #[arg(long, value_name = "FILE")]
    predecessor: Option<PathBuf>,
    /// Exact reviewed motion ID. Omit for a preview without operation bytes.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    reviewed: Option<String>,
}

fn documents(
    proposal: &Path,
    predecessor: Option<&Path>,
) -> Result<(EconomicProposalV1, Option<MandateV1>)> {
    let prior = predecessor
        .map(|path| load(path, "Invalid predecessor mandate"))
        .transpose()?;
    Ok((load(proposal, "Invalid economic proposal")?, prior))
}

impl AcceptOffice {
    pub(super) fn review(
        &self,
        account: &AccountClient,
        lookup: impl FnOnce(Id) -> Result<FacilityReadV1>,
    ) -> Result<Value> {
        let (proposal, prior) = documents(&self.proposal, self.predecessor.as_deref())?;
        let m = proposal.checked_mandate()?;
        let motion = proposal.motion.digest()?;
        let id = hex::encode(motion);
        if let Some(reviewed) = &self.reviewed {
            ensure!(reviewed == &id, "The reviewed motion has changed");
        }
        let view = lookup(m.facility)?;
        let draft = account.prepare_office_acceptance(&view, prior.as_ref(), &proposal, motion)?;
        // A valid mandate gives nobody two offices.
        let office = offices(&m)
            .map_err(|e| eyre::eyre!("Invalid offices ({e:?})"))?
            .into_iter()
            .find(|(_, holder)| holder == account.authority())
            .map(|(office, _)| format!("{office:?}"));
        let op: OperationV1 = read_frame(&draft.payload)
            .map_err(|e| eyre::eyre!("Invalid acceptance envelope ({e:?})"))?;
        let payload = self.reviewed.as_ref().map(|_| hex::encode(draft.payload));
        Ok(json!({
            "network":(view.network), "height":(view.height.to_string()),
            "facility":(hex::encode(m.facility)), "mandate":(hex::encode(op.mandate)),
            "predecessor":(m.predecessor.map(hex::encode)),
            "mandate_sequence":(m.sequence.to_string()),
            "action":(format!("{:?}", proposal.motion.action)),
            "round":(proposal.motion.constitution.as_ref().map(|terms| terms.round)),
            "proposer":(proposal.motion.proposer.to_string()),
            "account":(account.authority().to_string()), "office":(office),
            "excluded_from_vote":true, "acceptance_irrevocable":true,
            "account_kept":"until 90 days after the last opening of this motion",
            "funding":(format!("{:?}", m.funding)),
            "asset":(m.currency.asset.to_string()), "scale":(m.currency.scale),
            "starts":(m.starts.to_string()), "review":(m.review.to_string()),
            "expires":(m.expires.to_string()), "gross_issue":(m.limits.gross_issue.to_string()),
            "outstanding_limit":(m.limits.outstanding.to_string()),
            "loss_limit":(m.limits.loss.to_string()),
            "annex":(hex::encode(m.annex)), "findings":(proposal.motion.findings),
            "required_upgrade":(proposal.motion.required_upgrade.map(|id| hex::encode(id.0))),
            "motion_id":(id), "operation_hex":(payload)
        }))
    }
}

impl Attempt {
    pub(super) fn review(
        &self,
        account: &AccountClient,
        lookup: impl FnOnce(Id) -> Result<FacilityReadV1>,
    ) -> Result<Value> {
        let (proposal, prior) = documents(&self.proposal, self.predecessor.as_deref())?;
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
        let accept: Vec<_> = account
            .economic_office_acceptances(&view, prior.as_ref(), &proposal)?
            .iter()
            .map(ToString::to_string)
            .collect();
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
            "round":(proposal.motion.constitution.as_ref().map(|terms| terms.round)),
            "motion_id":(hex::encode(proposal.motion.digest()?)),
            "offices_to_accept":(accept),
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
        authority::{
            ConstitutionalTermsV1, EconomicActionV1, EconomicFindingsV1, EconomicMotionV1,
            EconomicStageV1,
        },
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
            account.authority().clone(),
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
        assert!(preview["round"].is_null());
        assert_eq!(
            preview["offices_to_accept"],
            json!([]),
            "all are incumbents"
        );
        assert_eq!(
            preview["motion_id"].as_str(),
            Some(hex::encode(p.motion.digest()?).as_str())
        );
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

        // Another person names this account as the auditor of a first grant.
        let mut terms = prior.clone();
        terms.auditor = account.authority().clone();
        p.stage = EconomicStageV1::FirstAssembly;
        p.motion.action = EconomicActionV1::Grant;
        p.motion.proposer = terms.manager.clone();
        p.motion.mandate = frame(&terms).unwrap();
        p.motion.recusals =
            EconomicProposalV1::required_recusals(&terms.manager, &terms, None).unwrap();
        p.motion.constitution = Some(ConstitutionalTermsV1 {
            disposition: [9; 32],
            funded_alternative: [10; 32],
            challenges: [11; 32],
            electorate_review: [12; 32],
            round: 0,
            interval_ms: 100,
            notice_ms: 20,
        });
        std::fs::write(&proposal, frame(&p).unwrap())?;
        let empty = FacilityReadV1::project(
            view.network,
            12,
            prior.facility,
            account.authority().clone(),
            None,
        )
        .unwrap();
        let accept = |extra: &[&str]| -> Result<Value> {
            let args = [
                "economics",
                "accept-office",
                "--proposal",
                proposal.to_str().unwrap(),
            ];
            let Command::AcceptOffice(cmd) =
                Fixture::try_parse_from(args.into_iter().chain(extra.iter().copied()))?.command
            else {
                panic!("accept-office subcommand")
            };
            cmd.review(&account, |_| Ok(empty.clone()))
        };
        let preview = accept(&[])?;
        assert!(preview["operation_hex"].is_null());
        assert_eq!(preview["office"].as_str(), Some("Auditor"));
        assert_eq!(preview["excluded_from_vote"].as_bool(), Some(true));
        assert_eq!(preview["acceptance_irrevocable"].as_bool(), Some(true));
        assert!(
            preview["account_kept"]
                .as_str()
                .is_some_and(|text| text.contains("90 days"))
        );
        assert_eq!(preview["round"].as_u64(), Some(0));
        assert!(preview.get("claimable").is_none(), "private to the account");
        let motion = preview["motion_id"].as_str().unwrap();
        let bytes = hex::decode(
            accept(&["--reviewed", motion])?["operation_hex"]
                .as_str()
                .unwrap(),
        )?;
        let op: OperationV1 = read_frame(&bytes).unwrap();
        assert_eq!(hex::encode(op.operation), motion);
        assert_eq!(
            op.action,
            ActionV1::AcceptOffice {
                motion: frame(&p.motion).unwrap(),
            }
        );
        assert!(accept(&["--reviewed", id]).is_err());
        let old = motion.to_owned();
        p.motion.constitution.as_mut().unwrap().round = 1;
        std::fs::write(&proposal, frame(&p).unwrap())?;
        assert!(accept(&["--reviewed", &old]).is_err());
        assert_ne!(accept(&[])?["motion_id"].as_str(), Some(old.as_str()));
        std::fs::write(&proposal, [0; 42])?;
        assert!(show("0", &[]).is_err());
        Ok(())
    }
}
