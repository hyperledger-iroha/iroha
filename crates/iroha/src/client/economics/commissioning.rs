//! Unsigned plant commissioning against the original order and current servicing revision.

use super::*;
use iroha_data_model::governance::economics::{
    ActionV1, ClaimV1, FinalityV1, OperationV1, StageV1,
    reads::{ExternalDispositionV1, OrderStatusV1},
};

// The public read cannot count the order's domestic draws. Given the
// original schedule, bound how many releases the observed revision can
// support. Projection has already bounded every settlement count by 16.
fn release_limit(status: &OrderStatusV1, draws: u64) -> u64 {
    // Twelve operations through Start, one Reconcile for each finding
    // and a preceding Pending for every compensated settlement.
    let mut fixed = 12
        + status.covered_settlements
        + status.expired_settlements
        + 2 * status.compensated_settlements;
    for bill in status.external.iter().flatten() {
        fixed += u64::from(bill.local_consent)
            + u64::from(bill.common_consent)
            + u64::from(bill.foreign_consent == Some(true));
        if bill.finality == Some(FinalityV1::Covered) {
            // At least one backing action and Finalize. With historical
            // coverage, Cancel is separate from expiry of the unpaid draw.
            fixed += 2 + u64::from(bill.disposition == ExternalDispositionV1::Cancelled);
        }
    }
    // Each paid draw needs Inspect and Release. A single Expire can clear
    // every unpaid draw. If all releases fit, any smaller set fits too.
    let available = status.revision.saturating_sub(fixed);
    if available >= 2 * draws {
        draws
    } else {
        available.saturating_sub(1) / 2
    }
}

// The projection omits individual domestic dispositions. Search at most
// sixteen draws, each either paid in full or void. Unused coverage may
// belong to a cancelled draw. Only a past-deadline draw can be Expired.
fn domestic_releases_fit(
    draws: &[&ClaimV1],
    height: u64,
    amount: u64,
    releases_left: u64,
    expired: u64,
) -> bool {
    let Some((draw, rest)) = draws.split_first() else {
        return amount == 0 && expired == 0;
    };
    if releases_left > 0
        && draw.earliest <= height
        && draw.amount <= amount
        && domestic_releases_fit(
            rest,
            height,
            amount - draw.amount,
            releases_left - 1,
            expired,
        )
    {
        return true;
    }
    // Reserve the first eligible unpaid rows for any required expiries.
    let expired = expired.saturating_sub(u64::from(height > draw.deadline));
    domestic_releases_fit(rest, height, amount, releases_left, expired)
}

// Called after projection, which bounds the counters and accounts for each
// visible bill's finality. Before commissioning and through the due height
// no repayment can have reduced the principal of a released draw.
fn schedule_supports_position(
    order: &CommitmentV1,
    status: &OrderStatusV1,
    height: u64,
    review_at: u64,
) -> bool {
    let count = order.schedule.len();
    if count > status.external.len() || status.external[count..].iter().any(Option::is_some) {
        return false;
    }
    let mut principal = 0_u64;
    let mut remaining = status.outstanding;
    let mut releases_left = release_limit(status, count as u64);
    let mut covered = status.covered_settlements;
    let mut expired = status.expired_settlements;
    let mut compensated = status.compensated_settlements;
    let mut domestic = Vec::with_capacity(count);
    for (draw, bill) in order.schedule.iter().zip(&status.external) {
        let Some(total) = principal.checked_add(draw.amount) else {
            return false;
        };
        principal = total;
        if draw.amount == 0 || draw.earliest > draw.deadline {
            return false;
        }
        if draw.earliest <= order.quote_until || draw.deadline > order.title_until {
            return false;
        }
        match (&draw.settlement, bill) {
            (None, None) => domestic.push(draw),
            (Some(terms), Some(bill)) => {
                if terms.validate().is_err()
                    || terms.review_at != review_at
                    || terms.mandate != order.mandate
                    || terms.order != order.order
                {
                    return false;
                }
                if (terms.claim, terms.deadline) != (draw.id, draw.deadline) {
                    return false;
                }
                if (
                    bill.deadline,
                    bill.residual_risk,
                    bill.foreign_consent.is_some(),
                ) != (draw.deadline, terms.residual_risk, terms.foreign.is_some())
                {
                    return false;
                }
                match bill.finality {
                    Some(FinalityV1::Covered) => covered -= 1,
                    Some(FinalityV1::Expired) => expired -= 1,
                    Some(FinalityV1::Compensated) => compensated -= 1,
                    Some(FinalityV1::Pending) => return false,
                    None => {}
                }
                if bill.disposition == ExternalDispositionV1::Released {
                    if draw.earliest > height || draw.amount > remaining || releases_left == 0 {
                        return false;
                    }
                    remaining -= draw.amount;
                    releases_left -= 1;
                }
            }
            _ => return false,
        }
    }
    principal == order.principal
        && covered + expired + compensated <= domestic.len() as u64
        // The same assignment must fit the principal, the remaining
        // covered findings and the remaining revision budget.
        && domestic_releases_fit(&domestic, height, remaining, covered.min(releases_left), expired)
}

impl AccountClient {
    /// Prepare an unsigned plant commissioning instruction.
    ///
    /// Fetch the application receipt first, then the order. The request digest
    /// binds the privately reviewed order, including the original inspector.
    /// The inspector can omit `mandate`. The appeal reviewer must supply the
    /// original mandate and can act only after the review height. For either
    /// signer the next block must be on time and the reviewed revision current.
    /// The pre-due principal must be achievable with whole scheduled releases
    /// consistent with the observed revision, external dispositions and finality counts.
    /// Core checks the actual inclusion height, operation uniqueness and private
    /// evidence history. This method neither signs nor submits the draft.
    ///
    /// # Errors
    /// Refuses an absent or inconsistent observation, a mismatched application
    /// or mandate, an unauthorized or early signer, a stale revision, an expired
    /// construction term or a reused identity.
    #[expect(
        clippy::too_many_arguments,
        reason = "keep the two original records, two signed observations and three operation inputs explicit"
    )]
    pub fn prepare_economic_commissioning(
        &self,
        order: &CommitmentV1,
        mandate: Option<&MandateV1>,
        application: &ReceiptReadV1,
        view: &OrderReadV1,
        prior: u64,
        evidence: Id,
        operation: Id,
    ) -> Result<ExecuteEconomicOperationV1> {
        eyre::ensure!(
            order.order != [0; 32]
                && order.mandate != [0; 32]
                && order.title != [0; 32]
                && order.due != u64::MAX
                && order.schedule.len() <= 16
                && order.has_commissioning_window()
                && order.own == 0
                && order.deposits.is_empty()
                && order.junior() == Ok(0),
            "invalid paid-cost order"
        );
        eyre::ensure!(
            evidence != [0; 32] && evidence != order.title,
            "invalid commissioning evidence"
        );
        eyre::ensure!(
            operation != [0; 32] && operation != application.operation,
            "invalid commissioning operation identity"
        );
        let receipt = application
            .receipt
            .as_ref()
            .ok_or_else(|| eyre!("missing economic application receipt"))?;
        eyre::ensure!(
            application.network == *self.network_id()
                && application.operation != [0; 32]
                && receipt.height != 0
                && receipt.height <= application.height
                && application.height <= view.height
                && receipt.height < order.quote_until
                && receipt.stage == StageV1::Quoting
                && receipt.revision == 1
                && receipt.facility != [0; 32]
                && receipt.facility != order.order
                && receipt.business == order.order
                && receipt.mandate == order.mandate
                && receipt.totals.is_some()
                && receipt.petition.is_none(),
            "inconsistent economic application receipt"
        );
        let original = OperationV1 {
            facility: receipt.facility,
            mandate: order.mandate,
            business: order.order,
            operation: application.operation,
            prior: 0,
            action: ActionV1::Apply(order.clone()),
        };
        let request =
            digest(&original).map_err(|e| eyre!("invalid economic application: {e:?}"))?;
        eyre::ensure!(
            receipt.request == Some(request),
            "reviewed order differs from the original application"
        );

        let status = view.status.ok_or_else(|| eyre!("missing economic order"))?;
        eyre::ensure!(
            OrderReadV1::project(*self.network_id(), view.height, order.order, view.status)
                == Ok(*view)
                && status.facility == receipt.facility
                && status.mandate == order.mandate
                && status.due == order.due
                && status.stage == StageV1::Commissioning
                && status.revision == prior
                && prior > receipt.revision
                && prior < u64::MAX
                && status.outstanding <= order.principal
                && status.protection <= order.principal,
            "stale or inconsistent plant commissioning position"
        );
        // The original application binds the governing mandate by its digest.
        // A successor cannot appoint a reviewer for an existing order.
        if let Some(original) = mandate {
            eyre::ensure!(
                &original.root == self.network_id().as_bytes()
                    && original.facility == receipt.facility,
                "foreign commissioning mandate"
            );
            // This validates the mandate, matches its ID to order.mandate,
            // and binds every external reviewer and review height.
            order
                .validate(original)
                .map_err(|e| eyre!("invalid original commissioning mandate or order: {e:?}"))?;
        }
        let review_at = order
            .review_at()
            .map_err(|e| eyre!("invalid commissioning calendar: {e:?}"))?;
        let next = view
            .height
            .checked_add(1)
            .ok_or_else(|| eyre!("invalid commissioning height"))?;
        eyre::ensure!(
            order.quote_until < view.height && next <= order.due,
            "order outside the plant commissioning window"
        );
        if self.authority() != &order.inspector {
            let original =
                mandate.ok_or_else(|| eyre!("appeal reviewer requires the original mandate"))?;
            eyre::ensure!(
                self.authority() == &original.appeal,
                "commissioning requires the original inspector or appeal reviewer"
            );
            eyre::ensure!(
                next > review_at,
                "appeal reviewer may commission only after height {review_at}"
            );
        }
        eyre::ensure!(
            schedule_supports_position(order, &status, view.height, review_at),
            "commissioning position inconsistent with scheduled releases"
        );
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: receipt.facility,
            mandate: order.mandate,
            business: order.order,
            operation,
            prior,
            action: ActionV1::Commission(evidence),
        })
        .map_err(|e| eyre!("invalid economic operation: {e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::civic_facility, *};
    use crate::client::evidence_http_tests::{base_url, client_with_base_url};
    use iroha_data_model::governance::economics::{
        FacilityReceiptV1, TotalsV1, frame,
        guidance::{SettlementKindV1, SettlementRiskV1, SettlementTermsV1},
        order_id,
        reads::ExternalClaimV1,
    };

    const PRIOR: u64 = 15;
    const PROOF: Id = [51; 32];
    const OPERATION: Id = [52; 32];

    fn plant() -> (AccountClient, CommitmentV1, ReceiptReadV1, OrderReadV1) {
        plant_with(|_, _| {})
    }

    fn plant_with(
        configure: impl FnOnce(&mut CommitmentV1, &mut MandateV1),
    ) -> (AccountClient, CommitmentV1, ReceiptReadV1, OrderReadV1) {
        let inspector = client_with_base_url(base_url()).account_client().unwrap();
        let network = *inspector.network_id();
        let mut m = civic_facility(&network);
        m.rules.priority = [44; 32];
        let actor = || client_with_base_url(base_url()).account;
        let producer = actor();
        let mut providers = vec![actor(), actor()];
        providers.sort();
        let mut order = CommitmentV1 {
            mandate: m.id().unwrap(),
            order: order_id(m.facility, digest(&producer).unwrap(), [31; 16]),
            title: [32; 32],
            cluster: [33; 32],
            producer,
            buyer: actor(),
            supplier: actor(),
            inspector: inspector.authority().clone(),
            groups: [[33; 32], [34; 32], [35; 32], [36; 32]],
            currency: m.currency.clone(),
            purpose: m.purpose,
            terms: [37; 32],
            rights: [38; 32],
            comparison: [39; 32],
            quote_until: 15,
            title_until: 80,
            days: 105,
            due: 150,
            own: 0,
            deposits: Vec::new(),
            dealer: 0,
            principal: 800,
            service_provider: providers[0].clone(),
            providers,
            schedule: vec![ClaimV1 {
                id: [40; 32],
                condition: [41; 32],
                amount: 800,
                junior: 0,
                earliest: 20,
                deadline: 30,
                settlement: None,
            }],
        };
        configure(&mut order, &mut m);
        order.mandate = m.id().unwrap();
        order.validate(&m).unwrap();
        let apply = OperationV1 {
            facility: m.facility,
            mandate: order.mandate,
            business: order.order,
            operation: [42; 32],
            prior: 0,
            action: ActionV1::Apply(order.clone()),
        };
        let receipt = FacilityReceiptV1 {
            request: digest(&apply).unwrap(),
            facility: m.facility,
            mandate: order.mandate,
            business: order.order,
            operation: apply.operation,
            height: 12,
            revision: 1,
            stage: StageV1::Quoting,
            totals: TotalsV1 {
                custody: m.limits.administration,
                administration: m.limits.administration,
                ..Default::default()
            },
            civic: None,
        };
        let application =
            ReceiptReadV1::project(network, 40, apply.operation, Some(receipt)).unwrap();
        let status = OrderStatusV1 {
            facility: m.facility,
            mandate: order.mandate,
            order: order.order,
            revision: PRIOR,
            stage: StageV1::Commissioning,
            due: order.due,
            arrears: 0,
            outstanding: order.principal,
            undrawn: 0,
            lost: 0,
            recovered: 0,
            fees_paid: 0,
            fee_waived: 0,
            protection: 200,
            junior_open: 0,
            junior_undrawn: 0,
            junior_lost: 0,
            junior_recovered: 0,
            unresolved_external_claims: 0,
            pending_settlements: 0,
            covered_settlements: 1,
            expired_settlements: 0,
            compensated_settlements: 0,
            contested_claims: 0,
            external: [None; 16],
        };
        let view = OrderReadV1::project(network, order.due - 1, order.order, Some(status)).unwrap();
        (inspector, order, application, view)
    }

    #[test]
    fn commissioning_draft_binds_the_inspector_and_allows_the_last_on_time_block() {
        let (inspector, order, application, view) = plant();
        let prepare = |account: &AccountClient, prior, proof, operation| {
            account.prepare_economic_commissioning(
                &order,
                None,
                &application,
                &view,
                prior,
                proof,
                operation,
            )
        };
        let draft = prepare(&inspector, PRIOR, PROOF, OPERATION).unwrap();
        let direct = OperationV1 {
            facility: view.status.unwrap().facility,
            mandate: order.mandate,
            business: order.order,
            operation: OPERATION,
            prior: PRIOR,
            action: ActionV1::Commission(PROOF),
        };
        assert_eq!(draft.payload, frame(&direct).unwrap());
        assert_eq!(draft.operation().unwrap(), direct);
        let other = client_with_base_url(base_url()).account_client().unwrap();
        assert!(prepare(&other, PRIOR, PROOF, OPERATION).is_err());
        for (prior, proof, operation) in [
            (PRIOR - 1, PROOF, OPERATION),
            (PRIOR + 1, PROOF, OPERATION),
            (PRIOR, [0; 32], OPERATION),
            (PRIOR, order.title, OPERATION),
            (PRIOR, PROOF, [0; 32]),
            (PRIOR, PROOF, application.operation),
        ] {
            assert!(prepare(&inspector, prior, proof, operation).is_err());
        }
    }

    #[test]
    fn commissioning_binds_the_original_reviewer_and_next_inclusion_height() {
        let reviewer = client_with_base_url(base_url()).account_client().unwrap();
        let manager = client_with_base_url(base_url()).account_client().unwrap();
        let successor_reviewer = client_with_base_url(base_url()).account_client().unwrap();
        let mut original = civic_facility(reviewer.network_id());
        original.rules.priority = [44; 32];
        original.appeal = reviewer.authority().clone();
        original.manager = manager.authority().clone();
        let mut successor = original.clone();
        successor.sequence += 1;
        successor.predecessor = Some(original.id().unwrap());
        successor.appeal = successor_reviewer.authority().clone();
        successor.validate().unwrap();

        // The last deadline is 30. Round an odd gap up and keep one
        // reviewer block even in the tightest two-height calendar.
        for (due, review_at) in [(150, 90), (151, 91), (32, 31)] {
            let (inspector, order, mut application, view) = plant_with(|order, mandate| {
                *mandate = original.clone();
                order.due = due;
            });
            application.height = 18;
            assert_eq!(order.review_at(), Ok(review_at));
            let prepare = |actor: &AccountClient, mandate: Option<&MandateV1>, height| {
                let observed = OrderReadV1 { height, ..view };
                actor.prepare_economic_commissioning(
                    &order,
                    mandate,
                    &application,
                    &observed,
                    PRIOR,
                    PROOF,
                    OPERATION,
                )
            };
            let terms = Some(&original);
            let inspector_draft = prepare(&inspector, None, review_at - 1).unwrap();
            assert!(prepare(&reviewer, terms, review_at - 1).is_err());
            assert!(prepare(&reviewer, None, review_at).is_err());
            assert!(prepare(&manager, terms, review_at).is_err());
            assert!(prepare(&successor_reviewer, terms, review_at).is_err());
            assert!(prepare(&successor_reviewer, Some(&successor), review_at).is_err());
            assert!(prepare(&inspector, Some(&successor), review_at).is_err());
            for height in [review_at, due - 1] {
                for actor in [&reviewer, &inspector] {
                    let draft = prepare(actor, terms, height).unwrap();
                    assert_eq!(draft.payload, inspector_draft.payload);
                }
            }
            assert!(prepare(&reviewer, terms, due).is_err());
            assert!(prepare(&inspector, None, due).is_err());
        }
    }

    #[test]
    fn commissioning_requires_whole_draws_within_the_original_schedule() {
        let (inspector, order, application, view) = plant_with(|order, _| {
            let draw = order.schedule[0];
            order.schedule = vec![
                ClaimV1 {
                    amount: 200,
                    ..draw
                },
                ClaimV1 {
                    id: [60; 32],
                    amount: 250,
                    ..draw
                },
                ClaimV1 {
                    id: [61; 32],
                    amount: 350,
                    ..draw
                },
            ];
        });
        let prepare = |height, outstanding, covered, expired| {
            let mut application = application.clone();
            application.height = 18;
            let mut observed = view;
            observed.height = height;
            let status = observed.status.as_mut().unwrap();
            status.revision = 20;
            status.outstanding = outstanding;
            status.covered_settlements = covered;
            status.expired_settlements = expired;
            inspector.prepare_economic_commissioning(
                &order,
                None,
                &application,
                &observed,
                20,
                PROOF,
                OPERATION,
            )
        };
        // Two whole draws. The last draw can expire without a finding,
        // with an expiry finding, or after coverage was recorded.
        assert!(prepare(149, 450, 2, 0).is_ok());
        assert!(prepare(149, 450, 2, 1).is_ok());
        assert!(prepare(149, 450, 3, 0).is_ok());
        assert!(prepare(149, 450, 3, 1).is_err());
        assert!(prepare(149, 450, 1, 0).is_err());
        assert!(prepare(149, 449, 2, 0).is_err());
        assert!(prepare(19, 450, 2, 0).is_err());
        assert!(prepare(30, 450, 2, 1).is_err());
    }

    #[test]
    fn commissioning_fits_the_same_draws_to_principal_and_revision() {
        let (inspector, order, application, view) = plant_with(|order, _| {
            let draw = order.schedule[0];
            order.schedule = vec![
                ClaimV1 {
                    amount: 150,
                    ..draw
                },
                ClaimV1 {
                    id: [60; 32],
                    amount: 250,
                    ..draw
                },
                ClaimV1 {
                    id: [61; 32],
                    amount: 400,
                    ..draw
                },
            ];
        });
        let prepare = |revision, outstanding, covered, expired| {
            let mut observed = view;
            let status = observed.status.as_mut().unwrap();
            status.revision = revision;
            status.outstanding = outstanding;
            status.covered_settlements = covered;
            status.expired_settlements = expired;
            inspector.prepare_economic_commissioning(
                &order,
                None,
                &application,
                &observed,
                revision,
                PROOF,
                OPERATION,
            )
        };
        // One release and a single Expire for both remaining draws, even
        // when neither draw carries a recorded finality.
        assert!(prepare(15, 150, 1, 0).is_err());
        assert!(prepare(16, 150, 1, 0).is_ok());
        assert!(prepare(18, 150, 1, 2).is_ok());
        // At 17 only the 400 draw fits. Paying 150 and 250 would cost
        // two more operations. A historical finding can remain unpaid.
        assert!(prepare(16, 400, 2, 0).is_err());
        assert!(prepare(17, 400, 2, 0).is_ok());
        assert!(prepare(18, 550, 2, 0).is_err());
        assert!(prepare(19, 550, 2, 0).is_ok());
        // No Expire is required for a fully released order.
        assert!(prepare(20, 800, 3, 0).is_err());
        assert!(prepare(21, 800, 3, 0).is_ok());
    }

    fn plant_with_import() -> (AccountClient, CommitmentV1, ReceiptReadV1, OrderReadV1) {
        let (inspector, order, application, mut view) = plant_with(|order, mandate| {
            let draw = order.schedule[0];
            let terms = SettlementTermsV1 {
                mandate: order.mandate,
                order: order.order,
                claim: draw.id,
                deadline: draw.deadline,
                currency: [60; 32],
                custodian: digest(&mandate.custodian).unwrap(),
                inspector: digest(&order.inspector).unwrap(),
                local: digest(&order.buyer).unwrap(),
                common: digest(&mandate.auditor).unwrap(),
                reviewer: digest(&mandate.appeal).unwrap(),
                review_at: order.review_at().unwrap(),
                foreign: Some(digest(&order.supplier).unwrap()),
                residual_risk: SettlementRiskV1::Foreign,
                kind: SettlementKindV1::Import {
                    invoice: 500,
                    substitution: 0,
                    local_due: 0,
                    local_currency: [61; 32],
                },
            };
            order.schedule = vec![
                ClaimV1 {
                    amount: 500,
                    settlement: Some(terms),
                    ..draw
                },
                ClaimV1 {
                    id: [62; 32],
                    amount: 300,
                    ..draw
                },
            ];
        });
        let bill = ExternalClaimV1 {
            deadline: order.schedule[0].deadline,
            residual_risk: SettlementRiskV1::Foreign,
            local_consent: true,
            foreign_consent: Some(true),
            common_consent: true,
            backed: true,
            finality: Some(FinalityV1::Covered),
            contested: false,
            disposition: ExternalDispositionV1::Released,
        };
        let status = view.status.as_mut().unwrap();
        status.revision = 23;
        status.covered_settlements = 2;
        status.external[0] = Some(bill);
        (inspector, order, application, view)
    }

    #[test]
    fn commissioning_checks_title_coverage_and_the_exact_claim() {
        let (_, mut order, _, view) = plant_with_import();
        let status = view.status.as_ref().unwrap();
        let review_at = order.review_at().unwrap();
        let fits = |order: &CommitmentV1| {
            schedule_supports_position(order, status, view.height, review_at)
        };
        order.title_until = order
            .schedule
            .iter()
            .map(|draw| draw.deadline)
            .max()
            .unwrap();
        assert!(fits(&order));
        order.title_until -= 1;
        assert!(!fits(&order));
        order.title_until += 1;
        order.schedule[1].earliest = order.quote_until;
        assert!(!fits(&order));
        order.schedule[1].earliest += 1;
        assert!(fits(&order));
        let other = order.schedule[1].id;
        let terms = order.schedule[0].settlement.as_mut().unwrap();
        terms.claim = other;
        assert!(terms.validate().is_ok());
        assert!(!fits(&order));
    }

    #[test]
    fn commissioning_binds_each_external_disposition_to_its_draw() {
        let (inspector, order, application, view) = plant_with_import();
        let bill = view.status.unwrap().external[0].unwrap();
        let prepare_at = |revision, index: usize, bill, amount| {
            let mut observed = view;
            let status = observed.status.as_mut().unwrap();
            status.revision = revision;
            status.outstanding = amount;
            status.external[0] = None;
            status.external[index] = bill;
            inspector.prepare_economic_commissioning(
                &order,
                None,
                &application,
                &observed,
                revision,
                PROOF,
                OPERATION,
            )
        };
        // The visible import cannot account for the whole 800. Both
        // releases need an inspection and a separate release operation.
        assert!(prepare_at(21, 0, Some(bill), 800).is_err());
        assert!(prepare_at(22, 0, Some(bill), 800).is_err());
        let prepare = |index, bill, amount| prepare_at(23, index, bill, amount);
        assert!(prepare(0, Some(bill), 800).is_ok());
        assert!(prepare(0, Some(bill), 300).is_err());
        assert!(prepare(0, None, 800).is_err());
        assert!(prepare(1, Some(bill), 800).is_err());
        assert!(prepare(2, Some(bill), 800).is_err());
        let changed = ExternalClaimV1 {
            deadline: bill.deadline + 1,
            ..bill
        };
        assert!(prepare(0, Some(changed), 800).is_err());
        let cancelled = ExternalClaimV1 {
            disposition: ExternalDispositionV1::Cancelled,
            backed: false,
            ..bill
        };
        assert!(prepare(0, Some(cancelled), 300).is_ok());
        assert!(prepare(0, Some(cancelled), 800).is_err());
    }

    #[test]
    fn commissioning_distinguishes_empty_and_consent_only_imports_at_expiry() {
        let (inspector, order, mut application, view) = plant_with_import();
        application.height = 18;
        let consent = ExternalClaimV1 {
            disposition: ExternalDispositionV1::Cancelled,
            backed: false,
            finality: None,
            ..view.status.unwrap().external[0].unwrap()
        };
        let prepare = |height, revision, bill| {
            let mut observed = view;
            observed.height = height;
            let status = observed.status.as_mut().unwrap();
            status.revision = revision;
            status.covered_settlements = 1;
            status.outstanding = 300;
            status.external[0] = Some(bill);
            inspector.prepare_economic_commissioning(
                &order,
                None,
                &application,
                &observed,
                revision,
                PROOF,
                OPERATION,
            )
        };
        assert!(prepare(30, 23, consent).is_err());
        // Three consents and a single Expire. No separate Cancel or pledge.
        assert!(prepare(31, 19, consent).is_ok());
        let empty = ExternalClaimV1 {
            local_consent: false,
            common_consent: false,
            foreign_consent: Some(false),
            ..consent
        };
        assert!(prepare(30, 16, empty).is_ok());
    }

    #[test]
    fn commissioning_refuses_substitution_and_stale_or_inconsistent_reads() {
        let (inspector, order, application, view) = plant();
        let prepare = |o: &CommitmentV1, a: &ReceiptReadV1, v: &OrderReadV1| {
            inspector.prepare_economic_commissioning(o, None, a, v, PRIOR, PROOF, OPERATION)
        };
        let foreign = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"foreign")),
        );
        let mut changed = order.clone();
        changed.schedule[0].condition = [99; 32];
        assert!(prepare(&changed, &application, &view).is_err());
        let mut upfront = order.clone();
        upfront.own = 1;
        let mut altered = application.clone();
        let receipt = altered.receipt.as_mut().unwrap();
        receipt.request = Some(
            digest(&OperationV1 {
                facility: receipt.facility,
                mandate: upfront.mandate,
                business: upfront.order,
                operation: altered.operation,
                prior: 0,
                action: ActionV1::Apply(upfront.clone()),
            })
            .unwrap(),
        );
        assert!(prepare(&upfront, &altered, &view).is_err());
        for mutation in 0..13 {
            let mut a = application.clone();
            let receipt = a.receipt.as_mut().unwrap();
            match mutation {
                0 => a.network = foreign,
                1 => a.operation = [99; 32],
                2 => a.height = view.height + 1,
                3 => a.height = receipt.height - 1,
                4 => receipt.stage = StageV1::Current,
                5 => receipt.revision += 1,
                6 => receipt.business = [99; 32],
                7 => receipt.mandate = [99; 32],
                8 => receipt.facility = [99; 32],
                9 => receipt.request = None,
                10 => receipt.totals = None,
                11 => receipt.height = order.quote_until,
                _ => a.receipt = None,
            }
            assert!(prepare(&order, &a, &view).is_err(), "receipt {mutation}");
        }
        for mutation in 0..16 {
            let mut v = view;
            let status = v.status.as_mut().unwrap();
            match mutation {
                0 => v.network = foreign,
                1 => v.height = order.due,
                2 => v.order = [99; 32],
                3 => status.order = [99; 32],
                4 => status.mandate = [99; 32],
                5 => status.facility = [99; 32],
                6 => status.due += 1,
                7 => status.stage = StageV1::Current,
                8 => status.outstanding = 0,
                9 => status.outstanding += 1,
                10 => status.undrawn = 1,
                11 => status.arrears = 1,
                12 => status.protection = 0,
                13 => status.covered_settlements = 0,
                14 => status.outstanding -= 1,
                _ => v.status = None,
            }
            assert!(
                prepare(&order, &application, &v).is_err(),
                "order {mutation}"
            );
        }
    }
}
