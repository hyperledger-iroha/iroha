//! Signed economic observations, with exact decimal strings for all amounts.

use super::shared::{decode_hex32, parse_governance_proposal_id_v1};
use crate::{Run, RunContext};
use eyre::Result;
use iroha_data_model::governance::economics::{
    TotalsV1,
    civic::{CohortV1, MaterialKindV1, PetitionStatusV1},
    reads::{FacilityReadV1, OrderReadV1, ParticipationReadV1, PetitionReadV1, ReceiptReadV1},
};
use norito::{json, json::Value};

/// Read-only SORA Parliament economics commands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Read a facility's authority, calendar and cumulative balances.
    Facility(Identifier),
    /// Read an order's service, repayment and recovery status.
    Order(Identifier),
    /// Read an operation outcome and any public petition remedy.
    Receipt(Identifier),
    /// Read current status and public evidence commitments of a filed petition.
    Petition {
        /// Exact facility identifier.
        #[command(flatten)]
        facility: Identifier,
        /// Petition filing digest as 64 lowercase hexadecimal characters.
        #[arg(long,value_parser=parse_governance_proposal_id_v1)]
        case: String,
    },
    /// Read aggregate service results or the reason they are withheld.
    Participation(Identifier),
}

/// Exact business identity.
#[derive(clap::Args, Debug)]
pub struct Identifier {
    /// Facility, order or operation ID as 64 lowercase hexadecimal characters.
    #[arg(long,value_parser=parse_governance_proposal_id_v1)]
    pub id: String,
}

fn totals(t: &TotalsV1) -> Value {
    json!({
        "issued":(t.issued.to_string()),
        "retired":(t.retired.to_string()),
        "unretired":(t.issued.checked_sub(t.retired).map(|n|n.to_string())),
        "reserved_issue":(t.reserved_issue.to_string()),
        "outstanding":(t.outstanding.to_string()),
        "undrawn":(t.undrawn.to_string()),
        "released":(t.released.to_string()),
        "at_risk":(t.at_risk.to_string()),
        "realized":(t.realized.to_string()),
        "recovered":(t.recovered.to_string()),
        "returned":(t.returned.to_string()),
        "fees":(t.fees.to_string()),
        "custody":(t.custody.to_string()),
        "administration":(t.administration.to_string()),
        "junior_undrawn":(t.junior_undrawn.to_string()),
        "junior_released":(t.junior_released.to_string()),
        "junior_lost":(t.junior_lost.to_string()),
        "junior_recovered":(t.junior_recovered.to_string())
    })
}

fn facility(view: FacilityReadV1) -> Value {
    let head = view.head.map(|h| {
        let limits = h.limits;
        let guidance = h.exposure.guidance.map(|g| {
            json!({
                "quarter":(g.quarter.to_string()),
                "version":(g.version.to_string()),
                "expires_at":(g.expires_at.to_string()),
                "disputed":(g.disputed),
                "carry":(g.carry.to_string()),
                "budget":(g.budget.to_string())
            })
        });
        json!({
            "mandate":(hex::encode(h.mandate)),
            "sequence":(h.sequence.to_string()),
            "action":(format!("{:?}",h.action)),
            "starts":(h.starts.to_string()),
            "review":(h.review.to_string()),
            "expires":(h.expires.to_string()),
            "funding":(format!("{:?}",h.funding)),
            "purpose":(format!("{:?}",h.purpose)),
            "asset":(h.currency.asset.to_string()),
            "scale":(h.currency.scale),
            "annex":(hex::encode(h.annex)),
            "limits":{
                "gross_issue":(limits.gross_issue.to_string()),
                "period_issue":(limits.period_issue.to_string()),
                "period":(limits.period.to_string()),
                "lifetime":(limits.lifetime.to_string()),
                "outstanding":(limits.outstanding.to_string()),
                "loss":(limits.loss.to_string()),
                "replenishment":(limits.replenishment.to_string()),
                "cluster":(limits.cluster.to_string()),
                "fee":(limits.fee.to_string()),
                "term_days":(limits.term_days),
                "administration":(limits.administration.to_string())
            },
            "revision":(h.revision.to_string()),
            "administration_ready":(h.exposure.administration_ready),
            "live_orders":(h.exposure.live_orders.to_string()),
            "guidance":(guidance),
            "junior_open":(h.junior_open().ok().map(|n|n.to_string())),
            "unused_authority":(h.unused_authority().ok().map(|amount|amount.to_string())),
            "net_unretired":(h.net_unretired().ok().map(|amount|amount.to_string())),
            "uncompensated_loss":(h.uncompensated_loss().ok().map(|amount|amount.to_string())),
            "totals":(totals(&h.totals))
        })
    });
    json!({
        "network":(view.network),
        "height":(view.height.to_string()),
        "facility":(hex::encode(view.facility)),
        "head":(head)
    })
}

fn order(view: OrderReadV1) -> Value {
    let status = view.status.map(|s| {
        json!({
            "facility":(hex::encode(s.facility)),
            "mandate":(hex::encode(s.mandate)),
            "revision":(s.revision.to_string()),
            "stage":(format!("{:?}",s.stage)),
            "due":(s.due.to_string()),
            "arrears":(s.arrears.to_string()),
            "outstanding":(s.outstanding.to_string()),
            "undrawn":(s.undrawn.to_string()),
            "lost":(s.lost.to_string()),
            "recovered":(s.recovered.to_string()),
            "fees_paid":(s.fees_paid.to_string()),
            "protection":(s.protection.to_string()),
            "junior_open":(s.junior_open.to_string()),
            "junior_undrawn":(s.junior_undrawn.to_string()),
            "junior_lost":(s.junior_lost.to_string()),
            "junior_recovered":(s.junior_recovered.to_string()),
            "unresolved_external_claims":(s.unresolved_external_claims.to_string())
        })
    });
    json!({
        "network":(view.network), "height":(view.height.to_string()),
        "order":(hex::encode(view.order)), "status":(status)
    })
}

fn status(p: PetitionStatusV1) -> Value {
    let deferrals = p
        .deferrals
        .iter()
        .map(|(height, reason)| {
            json!({
                "height":(height.to_string()),
                "reason":(hex::encode(reason))
            })
        })
        .collect::<Vec<_>>();
    json!({
        "case":(hex::encode(p.case)),
        "received":(p.received.to_string()),
        "eligibility":(hex::encode(p.eligibility)),
        "deferrals":(deferrals),
        "phase":(format!("{:?}",p.phase)),
        "support":(p.support),
        "threshold":(p.threshold),
        "decision_by":(p.decision_by.to_string()),
        "appeal_from":(p.appeal_from.to_string()),
        "appeal_until":(p.appeal_until.to_string()),
        "refusal":(p.refusal.map(|code|format!("{code:?}"))),
        "reason":(p.reason.map(hex::encode)),
        "appeal":(p.appeal.map(hex::encode)),
        "withdrawal":(p.withdrawal.map(hex::encode)),
        "order":(p.order.map(hex::encode)),
        "record":(hex::encode(p.record)),
        "unanswered":(p.unanswered)
    })
}

fn petition(view: PetitionReadV1) -> Value {
    let docket=view.docket.map(|record|{
        let materials=record.materials.iter().map(|item|{
            let (kind,related)=match item.kind {
                MaterialKindV1::Response(id)=>("Response".to_owned(),Some(hex::encode(id))),
                MaterialKindV1::Translation(id)=>("Translation".to_owned(),Some(hex::encode(id))),
                other=>(format!("{other:?}"),None),
            };
            json!({"kind":(kind),"content":(hex::encode(item.content)),"related":(related)})
        }).collect::<Vec<_>>();
        json!({"evidence":(hex::encode(record.evidence)),"status":(status(record.status)),"materials":(materials)})
    });
    json!({"network":(view.network),"height":(view.height.to_string()),"facility":(hex::encode(view.facility)),"case":(hex::encode(view.case)),"docket":(docket)})
}

fn cohort(group: CohortV1) -> Value {
    json!({
        "invited":(group.invited),"available":(group.available),"declined":(group.declined),
        "attended":(group.attended),"departed":(group.departed),"completed":(group.completed),
        "unanswered":(group.unanswered),"paid":(group.paid.to_string())
    })
}

fn participation(view: ParticipationReadV1) -> Value {
    let report = view.report.map(|r| {
        json!({
            "prepaid":(cohort(r.prepaid)), "ordinary":(cohort(r.ordinary)),
            "before_seal":(r.before_seal),"after_seal":(r.after_seal),
            "alternate_paid":(r.alternate_paid.to_string())
        })
    });
    json!({"network":(view.network),"height":(view.height.to_string()),"facility":(hex::encode(view.facility)),
        "report":(report),"refusal":(view.refusal.map(|code|format!("{code:?}")))})
}

fn receipt(view: ReceiptReadV1) -> Value {
    let outcome = view.receipt.map(|r| {
        let petition = r.petition.map(status);
        json!({
            "request":(r.request.map(hex::encode)),
            "facility":(hex::encode(r.facility)),
            "mandate":(hex::encode(r.mandate)),
            "business":(hex::encode(r.business)),
            "height":(r.height.to_string()),
            "revision":(r.revision.to_string()),
            "stage":(format!("{:?}",r.stage)),
            "totals":(r.totals.as_ref().map(totals)),
            "petition":(petition)
        })
    });
    json!({
        "network":(view.network),
        "height":(view.height.to_string()),
        "operation":(hex::encode(view.operation)),
        "receipt":(outcome)
    })
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = context.client_from_config()?;
        let observation = match self {
            Self::Petition { facility, case } => petition(
                client.get_economic_petition(decode_hex32(&facility.id)?, decode_hex32(&case)?)?,
            ),
            Self::Participation(args) => {
                participation(client.get_economic_participation(decode_hex32(&args.id)?)?)
            }
            Self::Facility(args) => {
                facility(client.get_economic_facility(decode_hex32(&args.id)?)?)
            }
            Self::Order(args) => order(client.get_economic_order(decode_hex32(&args.id)?)?),
            Self::Receipt(args) => receipt(client.get_economic_receipt(decode_hex32(&args.id)?)?),
        };
        context.print_data(&observation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{NetworkId, block::BlockHeader};

    #[derive(clap::Parser)]
    struct Fixture {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn economic_cli_separates_committed_guidance_and_open_junior_funds() {
        use iroha_data_model::governance::economics::{
            FundingV1, MandateV1, StageV1,
            authority::EconomicActionV1,
            read_frame,
            reads::{ExposureV1, GuidanceV1, OrderStatusV1},
        };
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([17; 32]),
        ));
        let mandate: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let id = mandate.facility;
        let mut view = FacilityReadV1::project(
            network,
            120,
            id,
            Some((
                mandate,
                EconomicActionV1::Grant,
                TotalsV1::default(),
                3,
                ExposureV1::default(),
            )),
        )
        .unwrap();
        let before = facility(view.clone());
        assert!(before["head"]["guidance"].is_null());
        assert_eq!(
            before["head"]["administration_ready"].as_bool(),
            Some(false)
        );
        // Synthetic view with protective cash, funded junior capital and a
        // disputed guidance close. Publication cannot fold these into one value.
        let h = view.head.as_mut().unwrap();
        h.funding = FundingV1::Productive;
        h.limits.gross_issue = 600;
        h.totals = TotalsV1 {
            issued: 500,
            reserved_issue: 30,
            outstanding: 520,
            undrawn: 40,
            released: 520,
            junior_released: 20,
            junior_undrawn: 10,
            ..Default::default()
        };
        h.exposure = ExposureV1 {
            administration_ready: true,
            live_orders: 1,
            guidance: Some(GuidanceV1 {
                quarter: 1,
                version: 3,
                expires_at: 200,
                disputed: true,
                carry: 65,
                budget: 0,
            }),
        };
        let position = OrderStatusV1 {
            facility: id,
            mandate: h.mandate,
            order: [44; 32],
            revision: 3,
            stage: StageV1::Working,
            due: 150,
            arrears: 0,
            outstanding: 520,
            undrawn: 40,
            lost: 0,
            recovered: 0,
            fees_paid: 0,
            protection: 50,
            junior_open: 20,
            junior_undrawn: 10,
            junior_lost: 0,
            junior_recovered: 0,
            unresolved_external_claims: 1,
        };
        let after = facility(view);
        let head = &after["head"];
        assert_eq!(head["administration_ready"].as_bool(), Some(true));
        assert_eq!(head["live_orders"].as_str(), Some("1"));
        assert_eq!(head["unused_authority"].as_str(), Some("70"));
        assert_eq!(head["junior_open"].as_str(), Some("20"));
        assert_eq!(head["guidance"]["carry"].as_str(), Some("65"));
        assert_eq!(head["guidance"]["budget"].as_str(), Some("0"));
        let output =
            order(OrderReadV1::project(network, 120, position.order, Some(position)).unwrap());
        assert_eq!(output["status"]["protection"].as_str(), Some("50"));
        assert_eq!(output["status"]["junior_open"].as_str(), Some("20"));
        assert_eq!(
            output["status"]["unresolved_external_claims"].as_str(),
            Some("1")
        );
    }

    #[test]
    fn economic_cli_accepts_only_exact_reads_and_preserves_minor_units() {
        for verb in ["facility", "order", "receipt", "participation"] {
            for (id, valid) in [
                ("0f".repeat(32), true),
                ("0f".repeat(31), false),
                ("FA".repeat(32), false),
            ] {
                assert_eq!(
                    Fixture::try_parse_from(["economics", verb, "--id", &id]).is_ok(),
                    valid
                );
            }
        }
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([19; 32]),
        ));
        assert!(
            facility(FacilityReadV1 {
                network,
                height: 1,
                facility: [9; 32],
                head: None
            })["head"]
                .is_null()
        );
        assert!(
            receipt(ReceiptReadV1 {
                network,
                height: 1,
                operation: [8; 32],
                receipt: None
            })["receipt"]
                .is_null()
        );
        assert!(
            order(OrderReadV1 {
                network,
                height: 1,
                order: [7; 32],
                status: None
            })["status"]
                .is_null()
        );
        let id = "ab".repeat(32);
        assert!(
            Fixture::try_parse_from(["economics", "petition", "--id", &id, "--case", &id]).is_ok()
        );
        assert!(Fixture::try_parse_from(["economics", "petition", "--id", &id]).is_err());
        let docket = petition(PetitionReadV1 {
            network,
            height: 1,
            facility: [5; 32],
            case: [6; 32],
            docket: None,
        });
        assert!(docket["docket"].is_null());
        let result = ParticipationReadV1::project(
            network,
            1,
            [5; 32],
            Err(iroha_data_model::governance::economics::RefusalV1::Capacity),
        )
        .unwrap();
        let output = participation(result);
        assert_eq!(output["refusal"].as_str(), Some("Capacity"));
        assert!(output["report"].is_null());
        let data = totals(&TotalsV1 {
            issued: u64::MAX,
            retired: 4,
            junior_undrawn: 15,
            junior_released: 21,
            junior_lost: 10,
            junior_recovered: 2,
            ..Default::default()
        });
        assert_eq!(data["unretired"].as_str(), Some("18446744073709551611"));
        for (name, amount) in [
            ("junior_undrawn", "15"),
            ("junior_released", "21"),
            ("junior_lost", "10"),
            ("junior_recovered", "2"),
        ] {
            assert_eq!(data[name].as_str(), Some(amount));
        }
    }
}
