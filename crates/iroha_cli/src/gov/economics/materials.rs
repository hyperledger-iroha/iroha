//! Verify locally archived public hearing documents without printing their bytes.

use std::path::PathBuf;

use super::*;

/// Bind a local archive check to the exact previously reviewed hearing.
#[derive(clap::Args, Debug)]
pub struct VerifyMaterials {
    /// Facility holding the hearing.
    #[command(flatten)]
    facility: Identifier,
    /// Petition filing digest in lowercase hexadecimal.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    case: String,
    /// Independently reviewed docket.status.record in lowercase hexadecimal.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    record: String,
    /// Reviewed docket.materials_digest in lowercase hexadecimal.
    #[arg(long, value_parser = parse_governance_proposal_id_v1)]
    reviewed: String,
    /// Local directory of public files named by lowercase hexadecimal content ID.
    #[arg(long, value_name = "DIR")]
    archive: PathBuf,
}

impl VerifyMaterials {
    pub(super) fn verify(&self, client: &Client) -> Result<Value> {
        let view = client.verify_economic_materials(
            decode_hex32(&self.facility.id)?,
            decode_hex32(&self.case)?,
            decode_hex32(&self.record)?,
            decode_hex32(&self.reviewed)?,
            &self.archive,
        )?;
        report(&view)
    }
}

fn report(view: &PetitionReadV1) -> Result<Value> {
    let docket = view
        .docket
        .as_ref()
        .ok_or_else(|| eyre::eyre!("missing economic petition"))?;
    let reviewed = Client::economic_materials_digest(view)?;
    Ok(json!({
        "network":(view.network), "height":(view.height.to_string()),
        "facility":(hex::encode(view.facility)), "case":(hex::encode(view.case)),
        "record":(hex::encode(docket.status.record)), "materials_digest":(hex::encode(reviewed)),
        "verified_documents":(docket.materials.len()), "unanswered":(docket.status.unanswered),
        "attested_root":(docket.attested_root.map(hex::encode))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use iroha_data_model::governance::economics::{
        civic::{PetitionPhaseV1, PublicationV1},
        reads::DocketV1,
    };

    #[derive(clap::Parser)]
    struct Fixture {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn economic_cli_material_checks_require_both_pins_and_a_local_archive() -> Result<()> {
        let id = "ab".repeat(32);
        let case = "cd".repeat(32);
        let record = "ef".repeat(32);
        let reviewed = "12".repeat(32);
        let args = [
            "economics",
            "verify-materials",
            "--id",
            &id,
            "--case",
            &case,
            "--record",
            &record,
            "--reviewed",
            &reviewed,
            "--archive",
            "archive",
        ];
        let Command::VerifyMaterials(command) = Fixture::try_parse_from(args)?.command else {
            panic!("expected verify-materials")
        };
        assert_eq!(command.facility.id, id);
        assert_eq!(command.case, case);
        assert_eq!(command.record, record);
        assert_eq!(command.reviewed, reviewed);
        assert_eq!(command.archive, PathBuf::from("archive"));
        for i in [2, 4, 6, 8, 10] {
            let mut incomplete = args.to_vec();
            incomplete.drain(i..i + 2);
            assert!(Fixture::try_parse_from(incomplete).is_err());
        }
        let mut invalid = args;
        let upper = record.to_uppercase();
        invalid[7] = &upper;
        assert!(Fixture::try_parse_from(invalid).is_err());
        Ok(())
    }

    #[test]
    fn economic_cli_material_report_distinguishes_local_checks_from_attestation() -> Result<()> {
        let network = crate::fallback_config().network_id;
        let case = [11; 32];
        let root = [12; 32];
        let status = PetitionStatusV1 {
            case,
            received: 10,
            eligibility: [17; 32],
            threshold: 1,
            support: 1,
            phase: PetitionPhaseV1::Hearing,
            decision_by: 15,
            appeal_from: 16,
            appeal_until: 20,
            review_by: 52,
            hearing_by: Some(46),
            deferrals: Vec::new(),
            refusal: None,
            reason: None,
            appeal: None,
            withdrawal: None,
            order: None,
            record: root,
            unanswered: 1,
        };
        let materials = [
            MaterialKindV1::Proposal,
            MaterialKindV1::Competing,
            MaterialKindV1::Translation([1; 32]),
            MaterialKindV1::NoAction,
            MaterialKindV1::Investigation,
            MaterialKindV1::Question,
        ]
        .into_iter()
        .zip(1..)
        .map(|(kind, n)| PublicationV1 {
            kind,
            content: [n; 32],
        })
        .collect();
        let mut view = PetitionReadV1 {
            network,
            height: 21,
            facility: [10; 32],
            case,
            docket: Some(DocketV1::project(status, [18; 32], materials, None)),
        };
        let preview = petition(view.clone())?;
        let result = report(&view)?;
        assert_eq!(
            result["materials_digest"],
            preview["docket"]["materials_digest"]
        );
        assert_eq!(result["record"], preview["docket"]["status"]["record"]);
        assert_eq!(result["verified_documents"].as_u64(), Some(6));
        assert_eq!(result["unanswered"].as_u64(), Some(1));
        assert!(result["attested_root"].is_null());
        for key in ["archive", "materials", "evidence", "eligibility"] {
            assert!(result.get(key).is_none());
        }
        view.docket.as_mut().unwrap().attested_root = Some(root);
        let attested = report(&view)?;
        assert_eq!(attested["materials_digest"], result["materials_digest"]);
        assert_eq!(attested["record"], attested["attested_root"]);
        Ok(())
    }
}
