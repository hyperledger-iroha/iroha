//! Signed economic observations and local review of unsigned applications.

mod application;
mod attempt;
mod materials;

use super::shared::{decode_hex32, parse_governance_proposal_id_v1};
use crate::{Run, RunContext};
use eyre::Result;
use iroha::client::Client;
use iroha_data_model::governance::economics::{
    TotalsV1,
    civic::{CohortV1, MaterialKindV1, PetitionStatusV1},
    reads::{
        FacilityReadV1, InvitationAssignmentV1, MandateReadV1, OrderReadV1, OwnParticipationReadV1,
        ParticipationReadV1, PetitionReadV1, ReceiptReadV1,
    },
};
use norito::{json, json::Value};

/// Read-only observations and unsigned SORA Parliament economic drafts.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Review an order in English or Japanese and optionally prepare its unsigned operation.
    Application(Box<application::Application>),
    /// Prepare an unsigned plant certificate as the original inspector or appeal reviewer.
    PrepareCommissioning(Box<application::Commissioning>),
    /// Review an economic motion or prepare an unsigned, sequence-bound ballot attempt.
    Attempt(Box<attempt::Attempt>),
    /// Review the office that a motion gives this account or prepare its unsigned acceptance.
    AcceptOffice(Box<attempt::AcceptOffice>),
    /// Read public facility balances and the signing account's private claimable amount.
    Facility(Identifier),
    /// Prepare an unsigned claim on the signing account's reserved income.
    PrepareClaim {
        /// Facility holding the reserved income.
        #[command(flatten)]
        facility: Identifier,
        /// Exact reviewed current mandate digest as 64 lowercase hexadecimal characters.
        #[arg(long, value_parser = parse_governance_proposal_id_v1)]
        mandate: String,
        /// Fresh operation ID as 64 lowercase hexadecimal characters.
        #[arg(long, value_parser = parse_governance_proposal_id_v1)]
        operation: String,
        /// Positive amount in minor units, up to the viewer's reserved balance.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        amount: u64,
    },
    /// Report sealed intakes, orders and recoveries by original mandate.
    Mandate(Identifier),
    /// Verify every origination ledger against one same-height facility observation.
    Reconcile {
        /// Facility whose balances should be checked.
        #[command(flatten)]
        facility: Identifier,
        /// Maximum number of signed mandate reads in addition to the head.
        #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u64).range(1..))]
        max_mandates: u64,
    },
    /// Read an order's service, repayment and recovery status.
    Order(Identifier),
    /// Read an operation outcome and any public petition remedy.
    Receipt(Identifier),
    /// Read the earliest remaining appeal block, status and public evidence commitments.
    Petition {
        /// Exact facility identifier.
        #[command(flatten)]
        facility: Identifier,
        /// Petition filing digest as 64 lowercase hexadecimal characters.
        #[arg(long,value_parser=parse_governance_proposal_id_v1)]
        case: String,
    },
    /// Verify a reviewed hearing's public files against a fresh, signed docket read.
    VerifyMaterials(Box<materials::VerifyMaterials>),
    /// Read aggregate service results or the reason they are withheld.
    Participation(Identifier),
    /// Read the signing account's own service invitation and experimental backing.
    OwnParticipation(Identifier),
}

/// Exact business identity.
#[derive(clap::Args, Debug)]
pub struct Identifier {
    /// Facility, mandate, order or operation ID as 64 lowercase hexadecimal characters.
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
        "reserved_payouts":(t.reserved_payouts.to_string()),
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
            let reserves = g.reserves.map(|row| {
                let a = row.assessment;
                json!({
                    "regime":(format!("{:?}", a.regime)),
                    "credit_bp":(a.credit_bp.to_string()),
                    "equity":(a.equity.to_string()),
                    "liquid":(a.liquid.to_string()),
                    "protection":(row.protection.to_string()),
                    "queued":(row.queued.to_string()),
                    "projected_exits":(a.projected_exits.to_string()),
                    "import_gap":(row.import_gap.to_string()),
                    "headroom":(a.headroom.to_string()),
                    "distributable":(a.distributable.to_string())
                })
            });
            json!({
                "reserves":(reserves),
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
                "term_blocks":(limits.term_blocks.to_string()),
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
        "claimable":(view.claimable.to_string()),
        "head":(head)
    })
}

fn prepare_claim(
    account: &iroha::client::AccountClient,
    view: &FacilityReadV1,
    mandate: [u8; 32],
    operation: [u8; 32],
    amount: u64,
) -> Result<Value> {
    let instruction = account.prepare_economic_claim(view, mandate, operation, amount)?;
    let head = view
        .head
        .as_ref()
        .ok_or_else(|| eyre::eyre!("missing economic facility"))?;
    Ok(json!({
        "network":(view.network),
        "height":(view.height.to_string()),
        "facility":(hex::encode(view.facility)),
        "mandate":(hex::encode(head.mandate)),
        "asset":(head.currency.asset.to_string()),
        "scale":(head.currency.scale),
        "amount":(amount.to_string()),
        "prior":(head.revision.to_string()),
        "operation":(hex::encode(operation)),
        "operation_hex":(hex::encode(instruction.payload))
    }))
}

fn mandate(view: MandateReadV1) -> Value {
    let unfiled = view.unfiled_at_expiry();
    let summary = view.summary.map(|row| {
        let a = row.outcomes;
        let clearing = row.clearing.map(|c| {
            let applications = u128::from(c.zero_fill) + u128::from(c.positive);
            json!({
                "sealed_at":(c.sealed_at.to_string()),
                "expires_at":(c.expires_at.to_string()),
                "applications":(applications.to_string()),
                "zero_fill":(c.zero_fill.to_string()),
                "positive":(c.positive.to_string()),
                "filed":(a.filed.to_string()),
                "unfiled_at_expiry":(unfiled.map(|n| n.to_string()))
            })
        });
        json!({
            "facility":(hex::encode(row.facility)),
            "sequence":(row.sequence.to_string()),
            "predecessor":(row.predecessor.map(hex::encode)),
            "funding":(format!("{:?}", row.funding)),
            "asset":(row.currency.asset.to_string()),
            "scale":(row.currency.scale),
            "totals":(totals(&row.totals)),
            "clearing":(clearing),
            "outcomes":{
                "filed":(a.filed.to_string()),
                "live":(a.live.to_string()),
                "impaired":(a.impaired.to_string()),
                "refused":(a.refused.to_string()),
                "declined":(a.declined.to_string()),
                "withdrawn":(a.withdrawn.to_string()),
                "lapsed":(a.lapsed.to_string()),
                "upfront_only":(a.upfront_only.to_string()),
                "repaid":(a.repaid.to_string()),
                "covered":(a.covered.to_string()),
                "recovered":(a.recovered.to_string())
            }
        })
    });
    json!({
        "network":(view.network),
        "height":(view.height.to_string()),
        "mandate":(hex::encode(view.mandate)),
        "summary":(summary)
    })
}

fn order(view: OrderReadV1) -> Value {
    let status = view.status.map(|s| {
        let external = s
            .external
            .into_iter()
            .enumerate()
            .filter_map(|(i, bill)| {
                let bill = bill?;
                Some(json!({
                    "milestone":((i+1).to_string()),
                    "deadline":(bill.deadline.to_string()),
                    "residual_risk":(format!("{:?}", bill.residual_risk)),
                    "local_consent":(bill.local_consent),
                    "common_consent":(bill.common_consent),
                    "foreign_consent":(bill.foreign_consent),
                    "accepted":(bill.accepted()),
                    "backed":(bill.backed),
                    "finality":(bill.finality.map(|f|format!("{f:?}"))),
                    "contested":(bill.contested),
                    "disposition":(format!("{:?}",bill.disposition))
                }))
            })
            .collect::<Vec<_>>();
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
            "fee_waived":(s.fee_waived.to_string()),
            "protection":(s.protection.to_string()),
            "junior_open":(s.junior_open.to_string()),
            "junior_undrawn":(s.junior_undrawn.to_string()),
            "junior_lost":(s.junior_lost.to_string()),
            "junior_recovered":(s.junior_recovered.to_string()),
            "unresolved_external_claims":(s.unresolved_external_claims.to_string()),
            "pending_settlements":(s.pending_settlements.to_string()),
            "covered_settlements":(s.covered_settlements.to_string()),
            "expired_settlements":(s.expired_settlements.to_string()),
            "compensated_settlements":(s.compensated_settlements.to_string()),
            "contested_claims":(s.contested_claims.to_string()),
            "external":(external)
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
        "review_by":(p.review_by.to_string()),
        "hearing_by":(p.hearing_by.map(|height|height.to_string())),
        "refusal":(p.refusal.map(|code|format!("{code:?}"))),
        "reason":(p.reason.map(hex::encode)),
        "appeal":(p.appeal.map(hex::encode)),
        "withdrawal":(p.withdrawal.map(hex::encode)),
        "order":(p.order.map(hex::encode)),
        "record":(hex::encode(p.record)),
        "unanswered":(p.unanswered)
    })
}

fn petition(view: PetitionReadV1) -> Result<Value> {
    // Only a current docket can describe a remaining window. A historical
    // operation receipt retains its original clocks without this projection.
    let earliest = Client::economic_appeal_height(&view)?;
    let open = earliest.is_some_and(|height| Some(height) == view.height.checked_add(1));
    let materials_digest = view
        .docket
        .as_ref()
        .filter(|d| !d.materials.is_empty())
        .map(|_| Client::economic_materials_digest(&view).map(hex::encode))
        .transpose()?;
    let docket = view.docket.map(|record| {
        let materials = record
            .materials
            .iter()
            .map(|item| {
                let (kind, related) = match item.kind {
                    MaterialKindV1::Response(id) => ("Response".to_owned(), Some(hex::encode(id))),
                    MaterialKindV1::Translation(id) => {
                        ("Translation".to_owned(), Some(hex::encode(id)))
                    }
                    other => (format!("{other:?}"), None),
                };
                json!({"kind":(kind),"content":(hex::encode(item.content)),"related":(related)})
            })
            .collect::<Vec<_>>();
        json!({
            "evidence":(hex::encode(record.evidence)),
            "attested_root":(record.attested_root.map(hex::encode)),
            "materials_digest":(materials_digest),
            "status":(status(record.status)),
            "earliest_appeal_height":(earliest.map(|height| height.to_string())),
            "appeal_open_next_block":(open),
            "materials":(materials)
        })
    });
    Ok(
        json!({"network":(view.network),"height":(view.height.to_string()),"facility":(hex::encode(view.facility)),"case":(hex::encode(view.case)),"docket":(docket)}),
    )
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
            "alternates":(r.alternates.map(cohort))
        })
    });
    json!({"network":(view.network),"height":(view.height.to_string()),"facility":(hex::encode(view.facility)),
        "report":(report),"refusal":(view.refusal.map(|code|format!("{code:?}")))})
}

fn own_participation(view: OwnParticipationReadV1) -> Value {
    let assignment = view.assignment.map(|row| {
        let invitation = row.invitation.map(|treatment| {
            let (arrangement, advance) = match treatment {
                InvitationAssignmentV1::Advance(n) => ("Advance", Some(n.to_string())),
                InvitationAssignmentV1::Ordinary => ("Ordinary", None),
                InvitationAssignmentV1::Alternate => ("Alternate", None),
            };
            json!({"arrangement":(arrangement), "assigned_advance":(advance)})
        });
        let backing = row.backing.map(|funding| {
            json!({
                "principal":(funding.principal.to_string()),
                "personal":(funding.personal),
                "withdraw_from":(funding.withdraw_from.to_string())
            })
        });
        json!({
            "campaign":(hex::encode(row.campaign)), "slot":(row.slot.to_string()),
            "service_end":(row.service_end.to_string()), "erase_from":(row.erase_from.to_string()),
            "invitation":(invitation), "backing":(backing)
        })
    });
    json!({
        "network":(view.network), "height":(view.height.to_string()),
        "facility":(hex::encode(view.facility)), "account_id":(view.account.to_string()),
        "assignment":(assignment)
    })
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
            Self::Application(args) => args.review(&client.account_client()?, |facility| {
                client.get_economic_facility(facility)
            })?,
            Self::PrepareCommissioning(args) => args.prepare(
                &client.account_client()?,
                |id| client.get_economic_receipt(id),
                |id| client.get_economic_order(id),
            )?,
            Self::Attempt(args) => args.review(&client.account_client()?, |facility| {
                client.get_economic_facility(facility)
            })?,
            Self::AcceptOffice(args) => args.review(&client.account_client()?, |facility| {
                client.get_economic_facility(facility)
            })?,
            Self::Petition { facility, case } => petition(
                client.get_economic_petition(decode_hex32(&facility.id)?, decode_hex32(&case)?)?,
            )?,
            Self::VerifyMaterials(args) => args.verify(&client)?,
            Self::Participation(args) => {
                participation(client.get_economic_participation(decode_hex32(&args.id)?)?)
            }
            Self::OwnParticipation(args) => {
                own_participation(client.get_own_economic_participation(decode_hex32(&args.id)?)?)
            }
            Self::Facility(args) => {
                facility(client.get_economic_facility(decode_hex32(&args.id)?)?)
            }
            Self::PrepareClaim {
                facility,
                mandate,
                operation,
                amount,
            } => {
                let view = client.get_economic_facility(decode_hex32(&facility.id)?)?;
                prepare_claim(
                    &client.account_client()?,
                    &view,
                    decode_hex32(&mandate)?,
                    decode_hex32(&operation)?,
                    amount,
                )?
            }
            Self::Reconcile {
                facility: args,
                max_mandates,
            } => {
                let head = client.get_economic_facility(decode_hex32(&args.id)?)?;
                client.reconcile_economic_facility(&head, max_mandates)?;
                facility(head)
            }
            Self::Mandate(args) => mandate(client.get_economic_mandate(decode_hex32(&args.id)?)?),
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
    fn economic_cli_claim_has_no_payee_and_pins_reviewed_terms() -> Result<()> {
        use iroha_data_model::governance::economics::{
            ActionV1, MandateV1, OperationV1, authority::EconomicActionV1, read_frame,
        };
        let account = Client::builder(crate::fallback_config())
            .build()?
            .account_client()?;
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        m.root = *account.network_id().as_bytes();
        let reviewed = m.id().unwrap();
        let id = m.facility;
        let op = [13; 32];
        let row = (
            m,
            EconomicActionV1::Suspend,
            TotalsV1 {
                custody: 5,
                reserved_payouts: 5,
                ..Default::default()
            },
            81,
            Default::default(),
        );
        let mut view = FacilityReadV1::project(
            *account.network_id(),
            73,
            id,
            account.authority().clone(),
            Some(row),
        )
        .unwrap();
        view.claimable = 11;
        let shown = facility(view.clone());
        assert_eq!(shown["claimable"].as_str(), Some("11"));
        let public = &shown["head"]["totals"];
        assert_eq!(public["reserved_payouts"].as_str(), Some("5"));
        assert!(public.get("claimable").is_none());
        let args = [
            "economics",
            "prepare-claim",
            "--id",
            &hex::encode(id),
            "--mandate",
            &hex::encode(reviewed),
            "--operation",
            &hex::encode(op),
            "--amount",
        ];
        let parse = |tail: &[&str]| Fixture::try_parse_from(args.iter().chain(tail).copied());
        assert!(parse(&["0"]).is_err());
        assert!(parse(&["8", "--recipient", "other"]).is_err());
        let Command::PrepareClaim {
            facility,
            mandate,
            operation,
            amount,
        } = parse(&["8"])?.command
        else {
            panic!("expected a claim")
        };
        assert_eq!(decode_hex32(&facility.id)?, id);
        let output = prepare_claim(
            &account,
            &view,
            decode_hex32(&mandate)?,
            decode_hex32(&operation)?,
            amount,
        )?;
        assert_eq!(output["amount"].as_str(), Some("8"));
        assert_eq!(output["prior"].as_str(), Some("81"));
        assert!(output.get("claimable").is_none());
        assert!(output.get("recipient").is_none());
        let bytes = hex::decode(output["operation_hex"].as_str().unwrap())?;
        let actual: OperationV1 = read_frame(&bytes).unwrap();
        assert_eq!(actual.action, ActionV1::ClaimReserved(8));
        assert_eq!(actual.facility, id);
        assert_eq!(actual.business, id);
        assert_eq!(actual.mandate, reviewed);
        assert_eq!(actual.operation, op);
        assert_eq!(actual.prior, 81);
        assert!(prepare_claim(&account, &view, [19; 32], op, 1).is_err());
        assert!(prepare_claim(&account, &view, reviewed, op, 12).is_err());
        Ok(())
    }

    #[test]
    fn economic_cli_only_projects_remaining_appeals_on_current_dockets() {
        use iroha_data_model::governance::economics::{
            civic::{PetitionPhaseV1, PublicationV1},
            reads::DocketV1,
        };
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([21; 32]),
        ));
        let case = [1; 32];
        let decision = PetitionStatusV1 {
            case,
            received: 10,
            eligibility: [2; 32],
            threshold: 1,
            support: 1,
            phase: PetitionPhaseV1::DecisionDue,
            decision_by: 15,
            appeal_from: 16,
            appeal_until: 20,
            review_by: 52,
            hearing_by: None,
            deferrals: Vec::new(),
            refusal: None,
            reason: None,
            appeal: None,
            withdrawal: None,
            order: None,
            record: case,
            unanswered: 0,
        };
        assert!(
            status(decision.clone())
                .get("earliest_appeal_height")
                .is_none()
        );
        for (height, earliest, open) in [
            (11, Some("16"), false),
            (15, Some("16"), true),
            (19, Some("20"), true),
            (20, None, false),
        ] {
            let output = petition(PetitionReadV1 {
                network,
                height,
                facility: [4; 32],
                case,
                docket: Some(DocketV1 {
                    status: decision.clone(),
                    evidence: [3; 32],
                    materials: Vec::new(),
                    attested_root: None,
                }),
            })
            .unwrap();
            let current = &output["docket"];
            assert!(current["attested_root"].is_null());
            assert_eq!(current["earliest_appeal_height"].as_str(), earliest);
            assert_eq!(current["appeal_open_next_block"].as_bool(), Some(open));
            assert_eq!(current["status"]["appeal_until"].as_str(), Some("20"));
        }
        let root = [9; 32];
        let materials = [
            MaterialKindV1::Proposal,
            MaterialKindV1::Competing,
            MaterialKindV1::NoAction,
            MaterialKindV1::Investigation,
            MaterialKindV1::Translation([10; 32]),
        ]
        .into_iter()
        .zip(10..)
        .map(|(kind, i)| PublicationV1 {
            kind,
            content: [i; 32],
        })
        .collect();
        let output = petition(PetitionReadV1 {
            network,
            height: 24,
            facility: [4; 32],
            case,
            docket: Some(DocketV1::project(
                PetitionStatusV1 {
                    phase: PetitionPhaseV1::Hearing,
                    hearing_by: Some(46),
                    record: root,
                    ..decision
                },
                [3; 32],
                materials,
                Some(root),
            )),
        })
        .unwrap();
        let docket = &output["docket"];
        assert_eq!(docket["status"]["review_by"].as_str(), Some("52"));
        assert_eq!(docket["status"]["hearing_by"].as_str(), Some("46"));
        assert_eq!(docket["attested_root"], docket["status"]["record"]);
        assert_eq!(docket["attested_root"], json!((hex::encode(root))));
    }

    #[test]
    fn economic_cli_distinguishes_a_suppressed_alternate_payment_from_zero() {
        use iroha_data_model::governance::economics::civic::ParticipationReportV1;
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([21; 32]),
        ));
        let mut report = ParticipationReportV1::default();
        report.prepaid.invited = 4;
        report.ordinary.invited = 4;
        report.after_seal = 1;
        let show = |report| {
            participation(ParticipationReadV1::project(network, 50, [8; 32], Ok(report)).unwrap())
        };
        assert!(show(report)["report"]["alternates"].is_null());
        report.before_seal = 1;
        report.alternates = Some(CohortV1 {
            invited: 2,
            available: 1,
            departed: 1,
            unanswered: 1,
            ..Default::default()
        });
        let public = show(report);
        let group = &public["report"]["alternates"];
        assert_eq!(group["invited"].as_u64(), Some(2));
        assert_eq!(group["unanswered"].as_u64(), Some(1));
        assert_eq!(group["paid"].as_str(), Some("0"));
        assert_eq!(public["report"]["ordinary"]["invited"].as_u64(), Some(4));
    }

    #[test]
    fn economic_cli_private_assignment_keeps_treatment_separate_from_backing() {
        use iroha_data_model::governance::economics::{
            MandateV1, read_frame,
            reads::{CampaignBackingV1, OwnParticipationV1},
        };
        let m: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let facility = hex::encode(m.facility);
        let args = ["economics", "own-participation", "--id", &facility];
        assert!(Fixture::try_parse_from(args).is_ok());
        assert!(Fixture::try_parse_from(args.into_iter().chain(["--account", "other"])).is_err());
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([21; 32]),
        ));
        let show = |height| {
            own_participation(
                OwnParticipationReadV1::project(
                    network,
                    height,
                    m.facility,
                    m.manager.clone(),
                    Some(OwnParticipationV1 {
                        campaign: [9; 32],
                        slot: 10,
                        service_end: 24,
                        erase_from: 30,
                        invitation: Some(InvitationAssignmentV1::Advance(35)),
                        backing: Some(CampaignBackingV1 {
                            principal: 1_000,
                            personal: false,
                            withdraw_from: 80,
                        }),
                    }),
                )
                .unwrap(),
            )
        };
        let current = show(20);
        let row = &current["assignment"];
        assert_eq!(row["invitation"]["assigned_advance"].as_str(), Some("35"));
        assert_eq!(row["backing"]["principal"].as_str(), Some("1000"));
        assert_eq!(row["backing"]["personal"].as_bool(), Some(false));
        assert!(show(30)["assignment"].is_null());
    }

    #[test]
    fn economic_cli_distinguishes_nonresponses_and_absent_mandates() {
        use iroha_data_model::governance::economics::{
            MandateV1, read_frame,
            reads::{ClearingOutcomesV1, MandateSummaryV1},
        };
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([17; 32]),
        ));
        let m: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let id = m.id().unwrap();
        let cli = Fixture::try_parse_from(["gov", "mandate", "--id", &hex::encode(id)]).unwrap();
        assert!(matches!(cli.command, Command::Mandate(_)));
        let id_hex = hex::encode(m.facility);
        let cli = Fixture::try_parse_from(["gov", "reconcile", "--id", &id_hex]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Reconcile {
                max_mandates: 64,
                ..
            }
        ));
        assert!(
            Fixture::try_parse_from(["gov", "reconcile", "--id", &id_hex, "--max-mandates", "0"])
                .is_err()
        );
        let mut row = MandateSummaryV1::new(&m).unwrap();
        row.outcomes.filed = 6;
        row.outcomes.refused = 1;
        row.outcomes.lapsed = 2;
        row.outcomes.declined = 3;
        let project = |summary| mandate(MandateReadV1::project(network, 200, id, summary).unwrap());
        assert!(project(None)["summary"].is_null());
        let result = project(Some(row.clone()));
        assert!(result["summary"]["clearing"].is_null());
        assert_eq!(result["summary"]["funding"].as_str(), Some("Subscribed"));
        let counts = &result["summary"]["outcomes"];
        assert_eq!(counts["filed"].as_str(), Some("6"));
        assert_eq!(counts["refused"].as_str(), Some("1"));
        assert_eq!(counts["lapsed"].as_str(), Some("2"));
        assert_eq!(counts["declined"].as_str(), Some("3"));
        assert_eq!(counts["repaid"].as_str(), Some("0"));
        row.clearing = Some(ClearingOutcomesV1 {
            sealed_at: 11,
            expires_at: 200,
            zero_fill: 3,
            positive: 8,
        });
        let open = mandate(MandateReadV1::project(network, 199, id, Some(row.clone())).unwrap());
        assert!(open["summary"]["clearing"]["unfiled_at_expiry"].is_null());
        let closed = project(Some(row));
        let intake = &closed["summary"]["clearing"];
        assert_eq!(intake["sealed_at"].as_str(), Some("11"));
        assert_eq!(intake["expires_at"].as_str(), Some("200"));
        assert_eq!(intake["applications"].as_str(), Some("11"));
        assert_eq!(intake["zero_fill"].as_str(), Some("3"));
        assert_eq!(intake["positive"].as_str(), Some("8"));
        assert_eq!(intake["filed"].as_str(), Some("6"));
        assert_eq!(intake["unfiled_at_expiry"].as_str(), Some("2"));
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
            mandate.manager.clone(),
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
                reserves: None,
                carry: 65,
                budget: 0,
            }),
        };
        use iroha_data_model::governance::economics::{
            FinalityV1,
            guidance::SettlementRiskV1,
            reads::{ExternalClaimV1, ExternalDispositionV1},
        };
        let mut external = [None; 16];
        external[3] = Some(ExternalClaimV1 {
            deadline: 130,
            foreign_consent: Some(true),
            local_consent: true,
            common_consent: true,
            residual_risk: SettlementRiskV1::Foreign,
            backed: false,
            finality: Some(FinalityV1::Pending),
            contested: true,
            disposition: ExternalDispositionV1::Open,
        });
        let position = OrderStatusV1 {
            external,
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
            fee_waived: 0,
            protection: 50,
            junior_open: 20,
            junior_undrawn: 10,
            junior_lost: 0,
            junior_recovered: 0,
            unresolved_external_claims: 1,
            pending_settlements: 2,
            covered_settlements: 3,
            expired_settlements: 4,
            compensated_settlements: 5,
            contested_claims: 6,
        };
        let after = facility(view.clone());
        let head = &after["head"];
        assert_eq!(head["administration_ready"].as_bool(), Some(true));
        assert_eq!(head["live_orders"].as_str(), Some("1"));
        assert_eq!(head["unused_authority"].as_str(), Some("70"));
        assert_eq!(head["junior_open"].as_str(), Some("20"));
        assert_eq!(head["guidance"]["carry"].as_str(), Some("65"));
        assert_eq!(head["guidance"]["budget"].as_str(), Some("0"));
        assert!(head["guidance"]["reserves"].is_null());
        use iroha_data_model::governance::economics::{
            guidance::{CapitalResultV1, RegimeV1},
            reads::ReserveReadV1,
        };
        let g = view
            .head
            .as_mut()
            .unwrap()
            .exposure
            .guidance
            .as_mut()
            .unwrap();
        g.disputed = false;
        g.reserves = Some(ReserveReadV1 {
            queued: 20,
            import_gap: 4,
            protection: 8,
            assessment: CapitalResultV1 {
                regime: RegimeV1::Black,
                equity: -30,
                liquid: 10,
                projected_exits: 31,
                headroom: 0,
                distributable: 0,
                credit_bp: 0,
            },
        });
        let public = facility(view);
        let row = &public["head"]["guidance"]["reserves"];
        assert_eq!(row["regime"].as_str(), Some("Black"));
        assert_eq!(row["equity"].as_str(), Some("-30"));
        assert_eq!(row["queued"].as_str(), Some("20"));
        assert_eq!(row["projected_exits"].as_str(), Some("31"));
        let output =
            order(OrderReadV1::project(network, 120, position.order, Some(position)).unwrap());
        assert_eq!(output["status"]["protection"].as_str(), Some("50"));
        assert_eq!(output["status"]["junior_open"].as_str(), Some("20"));
        assert_eq!(
            output["status"]["unresolved_external_claims"].as_str(),
            Some("1")
        );
        let status = &output["status"];
        assert_eq!(status["pending_settlements"].as_str(), Some("2"));
        assert_eq!(status["covered_settlements"].as_str(), Some("3"));
        assert_eq!(status["expired_settlements"].as_str(), Some("4"));
        assert_eq!(status["compensated_settlements"].as_str(), Some("5"));
        assert_eq!(status["contested_claims"].as_str(), Some("6"));
        let bills = status["external"].as_array().unwrap();
        assert_eq!(bills.len(), 1);
        assert_eq!(bills[0]["milestone"].as_str(), Some("4"));
        assert_eq!(bills[0]["residual_risk"].as_str(), Some("Foreign"));
        assert_eq!(bills[0]["accepted"].as_bool(), Some(true));
        assert_eq!(bills[0]["backed"].as_bool(), Some(false));
        assert_eq!(bills[0]["finality"].as_str(), Some("Pending"));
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
                account: Client::builder(crate::fallback_config())
                    .build()
                    .unwrap()
                    .account_client()
                    .unwrap()
                    .authority()
                    .clone(),
                head: None,
                claimable: 0,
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
        })
        .unwrap();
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
