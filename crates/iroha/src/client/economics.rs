//! Signed economic reads and unsigned application and civic drafts for SORA Parliament.

mod attempt;
mod commissioning;
mod materials;
mod reconciliation;

use super::*;
use iroha_data_model::governance::economics::{
    CommitmentV1, Id, MAX_OPERATION_BYTES, MandateV1, RefusalV1,
    authority::EconomicActionV1,
    civic::{
        AccreditationV1, CivicActionV1, FilingV1, MAX_CIVIC_ACCOUNTS, MaterialKindV1 as Kind,
        PetitionCommandV1, PetitionPhaseV1 as Phase, PetitionStatusV1, PetitionStepV1,
    },
    digest, read_frame,
    reads::{
        DocketV1, FacilityReadV1, MandateReadV1, OrderReadV1, OwnParticipationReadV1,
        ParticipationReadV1, PetitionReadV1, ReceiptReadV1,
    },
};
use iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1;
use iroha_torii_shared::route_catalog::runtime_governance as routes;

impl AccountClient {
    /// Build an unsigned application from the producer's exact reviewed order.
    /// `reviewed` is the canonical digest of the complete `CommitmentV1`. A
    /// language or display change must not modify even one milestone or right.
    /// The caller still chooses a fee payer before preparing a transaction.
    /// Core checks priority, title availability and actual inclusion height.
    ///
    /// # Errors
    /// Rejects a changed order, foreign signer, inconsistent facility observation,
    /// closed admission, expired quotation, invalid terms or malformed operation.
    pub fn prepare_economic_application(
        &self,
        view: &FacilityReadV1,
        mandate: &MandateV1,
        order: &CommitmentV1,
        reviewed: Id,
        operation: Id,
    ) -> Result<ExecuteEconomicOperationV1> {
        use iroha_data_model::governance::economics::{ActionV1, FundingV1, OperationV1};

        eyre::ensure!(
            view.network == *self.network_id()
                && &view.account == self.authority()
                && &mandate.root == self.network_id().as_bytes()
                && view.facility == mandate.facility,
            "foreign economic facility"
        );
        eyre::ensure!(
            &order.producer == self.authority(),
            "application requires the producer"
        );
        eyre::ensure!(
            operation != [0; 32] && order.order != view.facility,
            "invalid application identity"
        );
        eyre::ensure!(
            digest(order) == Ok(reviewed),
            "reviewed economic order has changed"
        );
        order
            .validate(mandate)
            .map_err(|e| eyre!("invalid economic order: {e:?}"))?;
        let head = view
            .head
            .as_ref()
            .ok_or_else(|| eyre!("missing economic facility"))?;
        let projected = FacilityReadV1::project(
            view.network,
            view.height,
            view.facility,
            view.account.clone(),
            Some((
                mandate.clone(),
                head.action,
                head.totals,
                head.revision,
                head.exposure,
            )),
        )
        .map_err(|e| eyre!("invalid economic head: {e:?}"))?;
        eyre::ensure!(
            projected.head == view.head,
            "stale or inconsistent economic head"
        );
        let next = view
            .height
            .checked_add(1)
            .ok_or_else(|| eyre!("invalid intake height"))?;
        eyre::ensure!(
            matches!(head.funding, FundingV1::Subscribed | FundingV1::Productive)
                && head.exposure.administration_ready
                && !matches!(
                    head.action,
                    EconomicActionV1::Suspend | EconomicActionV1::Terminate
                )
                && (head.starts..=head.review).contains(&next)
                && next < order.quote_until,
            "economic order closed to applications"
        );
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: view.facility,
            mandate: head.mandate,
            business: order.order,
            operation,
            prior: 0,
            action: ActionV1::Apply(order.clone()),
        })
        .map_err(|e| eyre!("invalid economic operation: {e:?}"))
    }

    /// Prepare an unsigned claim for the account's earned income using a
    /// signed facility observation and the exact reviewed mandate digest.
    /// The claim may be partial. The operation contains no beneficiary field.
    /// Core uses the transaction signer and checks the current debt, revision
    /// and receiving limits before paying. A draft grants no payment authority.
    ///
    /// # Errors
    /// Rejects a foreign network or claimant, missing or stale mandate, invalid amounts,
    /// inconsistent facility balances and malformed instructions.
    pub fn prepare_economic_claim(
        &self,
        view: &FacilityReadV1,
        reviewed: Id,
        operation: Id,
        amount: u64,
    ) -> Result<ExecuteEconomicOperationV1> {
        eyre::ensure!(
            view.network == *self.network_id() && &view.account == self.authority(),
            "foreign economic facility or claimant"
        );
        let request = view
            .claim_operation(reviewed, operation, amount)
            .map_err(|e| eyre!("invalid economic claim: {e:?}"))?;
        ExecuteEconomicOperationV1::new(&request)
            .map_err(|e| eyre!("invalid economic instruction: {e:?}"))
    }

    /// Prepare an unsigned civic transaction against an observed facility head.
    /// The exact fee payer is mandatory. A wallet can pass an explicitly reviewed
    /// sponsor revision for a principal who holds no fee asset. No transaction is
    /// signed or submitted and no fee payer substitution is permitted.
    ///
    /// # Errors
    /// Rejects a foreign observation, missing head, consent or filing during
    /// closed intake, another holder's consent, stale accreditation, malformed
    /// commands and invalid transaction parameters.
    pub fn prepare_civic_action(
        &self,
        view: &FacilityReadV1,
        operation: Id,
        action: &CivicActionV1,
        fee: FeePaymentIntent,
    ) -> Result<TransactionPayload> {
        eyre::ensure!(
            view.network == *self.network_id() && &view.account == self.authority(),
            "foreign civic network or viewer"
        );
        // Intake requires acceptance of the current terms. A retained reserve
        // can still service an earlier appeal while renewal is pending.
        if matches!(
            action,
            CivicActionV1::Accept(_)
                | CivicActionV1::Petition(PetitionCommandV1 {
                    step: PetitionStepV1::File(_),
                    ..
                })
        ) {
            let height = view
                .height
                .checked_add(1)
                .ok_or_else(|| eyre!("invalid intake height"))?;
            let head = view
                .head
                .as_ref()
                .ok_or_else(|| eyre!("missing economic facility"))?;
            eyre::ensure!(
                head.exposure.administration_ready
                    && !matches!(
                        head.action,
                        EconomicActionV1::Suspend | EconomicActionV1::Terminate
                    )
                    && (head.starts..=head.review).contains(&height),
                "economic facility closed to new civic intake"
            );
        }
        if let CivicActionV1::Accept(row) = action {
            eyre::ensure!(
                self.authority() == &row.holder.account,
                "foreign civic consent"
            );
            eyre::ensure!(view.height < row.valid_through, "expired civic consent");
        }
        let request = view
            .civic_operation(operation, action)
            .map_err(|reason| eyre!("invalid civic request: {reason:?}"))?;
        let instruction = ExecuteEconomicOperationV1::new(&request)
            .map_err(|reason| eyre!("invalid civic instruction: {reason:?}"))?;
        Ok(self.prepare_transaction(AccountTransactionDraft::new(
            [InstructionBox::from(instruction)],
            fee,
            Metadata::default(),
        ))?)
    }

    /// Check an affected principal's exact reviewed filing and prepare its
    /// unsigned payload. The delegate is authorized only for this filing. The
    /// same case ID identifies either route and the resulting public docket.
    /// The public head omits the civic policy. Core checks that a policy is
    /// installed, its filing deadline, standing, control groups and filing interval.
    /// The payer and its limits remain bound through fee quotation and signing.
    ///
    /// # Errors
    /// Refuses an unavailable mandate, mismatched delegation, expired standing,
    /// invalid request or failure to construct the unsigned transaction.
    pub fn prepare_economic_filing(
        &self,
        view: &FacilityReadV1,
        operation: Id,
        standing: &AccreditationV1,
        filing: &FilingV1,
        fee: FeePaymentIntent,
    ) -> Result<(Id, TransactionPayload)> {
        let height = view
            .height
            .checked_add(1)
            .ok_or_else(|| eyre!("invalid filing height"))?;
        let case = filing
            .case_for(self.authority(), standing, height)
            .map_err(|reason| eyre!("invalid civic standing: {reason:?}"))?;
        let action = CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::File(Box::new(filing.clone())),
        });
        Ok((
            case,
            self.prepare_civic_action(view, operation, &action, fee)?,
        ))
    }

    /// Prepare an unsigned challenge to a refusal or missed decision deadline.
    /// Supply the original filing privately. Only the case and reason digests
    /// enter the petition step. Filing delegation conveys no right of appeal.
    /// Core checks the actual inclusion height and the current facility revision.
    ///
    /// # Errors
    /// Refuses inconsistent snapshots, a changed filing, an unauthorized signer,
    /// an empty reason, a window excluding the next block or an invalid draft.
    pub fn prepare_economic_appeal(
        &self,
        view: &FacilityReadV1,
        petition: &PetitionReadV1,
        operation: Id,
        filing: &FilingV1,
        reason: Id,
        fee: FeePaymentIntent,
    ) -> Result<TransactionPayload> {
        let case = digest(filing).map_err(|e| eyre!("invalid economic filing: {e:?}"))?;
        eyre::ensure!(
            petition.matches(self.network_id(), view.facility, case)
                && petition.height == view.height
                && petition
                    .docket
                    .as_ref()
                    .is_some_and(|d| d.evidence == filing.evidence),
            "economic appeal observations disagree with filing"
        );
        eyre::ensure!(
            self.authority() == &filing.principal || self.authority() == &filing.speaker,
            "economic appeal requires the principal or speaker"
        );
        eyre::ensure!(reason != [0; 32], "missing economic appeal reason");
        eyre::ensure!(
            Client::economic_appeal_height(petition)?
                .is_some_and(|height| Some(height) == view.height.checked_add(1)),
            "economic appeal unavailable in the next block"
        );
        let action = CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::Appeal(reason),
        });
        self.prepare_civic_action(view, operation, &action, fee)
    }
}

// Publication order is public. Authors and investigation attachments are
// private, so the client cannot independently reconstruct the signed root.
fn check_materials(docket: &DocketV1) -> Result<()> {
    let s = &docket.status;
    eyre::ensure!(
        s.record != [0; 32]
            && if docket.materials.is_empty() {
                s.record == s.case
            } else {
                s.hearing_by.is_some()
            },
        "inconsistent economic hearing record"
    );
    let mut published = BTreeMap::new();
    let mut open = BTreeSet::new();
    for item in &docket.materials {
        match item.kind {
            Kind::Question => {
                open.insert(item.content);
            }
            Kind::Response(id) => {
                eyre::ensure!(
                    published.get(&id) == Some(&Kind::Question),
                    "unknown economic question"
                );
                open.remove(&id);
            }
            Kind::Translation(id) => {
                eyre::ensure!(
                    published.contains_key(&id),
                    "unknown economic translation source"
                );
            }
            _ => {}
        }
        eyre::ensure!(
            item.content != [0; 32] && published.insert(item.content, item.kind).is_none(),
            "missing or duplicate economic material"
        );
    }
    eyre::ensure!(
        open.len() == usize::from(s.unanswered),
        "economic question count mismatch"
    );
    let missing = materials::missing_kinds(docket);
    eyre::ensure!(
        published.len() + missing <= iroha_data_model::governance::economics::civic::MAX_MATERIALS
            && (docket.attested_root.is_none() || missing == 0),
        "inconsistent economic hearing material requirements"
    );
    Ok(())
}

fn check_appeal_clock(s: &PetitionStatusV1, height: u64) -> Result<()> {
    eyre::ensure!(
        s.received > 0
            && s.received <= height
            && s.decision_by > s.received
            && s.appeal_until >= s.appeal_from
            && s.review_by > s.appeal_until
            && s.deferrals.len() <= 8,
        "invalid economic petition dates"
    );
    // Every deferral adds exactly one original decision period.
    let span = s.decision_by - s.received;
    let periods = 1 + u64::try_from(s.deferrals.len())?;
    eyre::ensure!(
        span.is_multiple_of(periods),
        "unequal economic decision periods"
    );
    let mut earliest = s.received;
    let mut deadline = s.received;
    for &(at, reason) in &s.deferrals {
        deadline += span / periods;
        eyre::ensure!(
            (earliest..=deadline.min(height)).contains(&at) && reason != [0; 32],
            "invalid economic deferral"
        );
        earliest = at;
    }
    let valid_start = if let Some(reason) = s.reason {
        reason != [0; 32]
            && matches!(
                s.refusal,
                Some(RefusalV1::Conflict | RefusalV1::Capacity | RefusalV1::Unauthorized)
            )
            && (earliest..=s.decision_by.min(height)).contains(&s.appeal_from)
    } else {
        // A challenge to silence can later encounter insufficient panel capacity.
        s.decision_by.checked_add(1) == Some(s.appeal_from)
            && (s.refusal.is_none()
                || (s.appeal.is_some() && s.refusal == Some(RefusalV1::Capacity)))
    };
    let scheduled = s.hearing_by.is_some();
    eyre::ensure!(
        valid_start
            && s.eligibility != [0; 32]
            && s.threshold > 0
            && usize::from(s.threshold) <= MAX_CIVIC_ACCOUNTS
            && s.support > 0
            && usize::from(s.support) <= MAX_CIVIC_ACCOUNTS
            && (matches!(s.phase, Phase::Withdrawn | Phase::Lapsed)
                || (s.support < s.threshold) == (s.phase == Phase::Collecting))
            && (s.phase == Phase::Withdrawn) == s.withdrawal.is_some()
            && s.withdrawal != Some([0; 32])
            && (s.phase != Phase::Refused || s.reason.is_some())
            && (s.phase != Phase::Appealed || s.appeal.is_some())
            && (s.phase == Phase::Lapsed
                || scheduled == matches!(s.phase, Phase::Hearing | Phase::Closed))
            && (s.order.is_none() || scheduled)
            && (s.support >= s.threshold
                || (!scheduled && s.reason.is_none() && s.appeal.is_none()))
            && (!matches!(s.phase, Phase::DecisionDue | Phase::Collecting) || s.reason.is_none())
            && s.appeal.is_none_or(|appeal| appeal != [0; 32]
                && height >= s.appeal_from
                && s.order.is_some() == scheduled
                && matches!(
                    s.phase,
                    Phase::Appealed
                        | Phase::Withdrawn
                        | Phase::Hearing
                        | Phase::Closed
                        | Phase::Lapsed
                )),
        "inconsistent economic remedy"
    );
    if let Some(by) = s.hearing_by {
        // Both clocks use the same frozen completion period. Reconstruct the
        // hearing's actual start even when reading a later closure or lapse.
        let at = by
            .checked_sub(s.review_by - s.appeal_until)
            .ok_or_else(|| eyre!("invalid economic hearing deadline"))?;
        let authorized = if s.appeal.is_some() {
            at >= s.appeal_from
        } else if s.order.is_some() {
            s.refusal.is_none() && (s.appeal_from..=s.appeal_until).contains(&at)
        } else {
            s.refusal.is_none() && at <= s.decision_by
        };
        eyre::ensure!(
            authorized && (earliest..=height.min(s.review_by)).contains(&at),
            "economic hearing outside decision or review window"
        );
    }
    if s.phase == Phase::Lapsed {
        eyre::ensure!(
            height > s.last_action_height(),
            "premature economic petition lapse"
        );
    }
    if let Some(order) = s.order {
        eyre::ensure!(
            s.hearing_order() == Ok(order),
            "economic remedy order mismatch"
        );
    }
    Ok(())
}

impl Client {
    fn read_economics<T>(&self, path: &str, id: Id) -> Result<T>
    where
        T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>,
    {
        let path = path.replace("{id}", &hex::encode(id));
        let response = self.send_builder(
            self.account_signed_get_request(join_torii_url(&self.torii_url, &path))?
                .replace_header("Accept", APPLICATION_NORITO)
                .max_response_bytes(MAX_OPERATION_BYTES),
        )?;
        eyre::ensure!(
            response.status() == StatusCode::OK,
            "economic read failed with HTTP {}",
            response.status()
        );
        eyre::ensure!(
            exact_single_response_header(&response, "content-type")? == APPLICATION_NORITO,
            "expected a canonical economic Norito record"
        );
        read_frame(response.body())
            .map_err(|error| eyre!("invalid economic observation: {error:?}"))
    }

    /// Read the facility head, cross-mandate financial totals and the signing
    /// viewer's claimable income. Keep this account-specific observation private.
    /// It authenticates the query and carries no certified state proof.
    ///
    /// # Errors
    /// Refuses failed transport, noncanonical records and network, signer or subject mismatches.
    pub fn get_economic_facility(&self, id: Id) -> Result<FacilityReadV1> {
        let view: FacilityReadV1 = self.read_economics(routes::GOV_ECONOMIC_FACILITY.path(), id)?;
        eyre::ensure!(
            view.network == self.network_id && view.facility == id && view.account == self.account,
            "economic facility response binding mismatch"
        );
        if let Some(head) = &view.head {
            head.validate_exposure()
                .map_err(|e| eyre!("inconsistent economic exposure: {e:?}"))?;
        } else {
            eyre::ensure!(view.claimable == 0, "income on absent economic facility");
        }
        Ok(view)
    }

    /// Read the sealed intake and orders originating under the exact mandate
    /// digest. Later servicing and recoveries stay with the original mandate.
    ///
    /// # Errors
    /// Refuses failed transport, noncanonical records, inconsistent balances
    /// and mismatched networks or mandate digests.
    pub fn get_economic_mandate(&self, id: Id) -> Result<MandateReadV1> {
        let view: MandateReadV1 = self.read_economics(routes::GOV_ECONOMIC_MANDATE.path(), id)?;
        eyre::ensure!(
            view.network == self.network_id && view.mandate == id,
            "economic mandate response binding mismatch"
        );
        MandateReadV1::project(self.network_id, view.height, id, view.summary)
            .map_err(|e| eyre!("inconsistent economic mandate: {e:?}"))
    }

    /// Read the repayment clock and public servicing status of an order.
    ///
    /// # Errors
    /// Refuses noncanonical records, failed transport, subject mismatches and
    /// arrears inconsistent with the committed observation height.
    pub fn get_economic_order(&self, id: Id) -> Result<OrderReadV1> {
        let view: OrderReadV1 = self.read_economics(routes::GOV_ECONOMIC_ORDER.path(), id)?;
        eyre::ensure!(
            OrderReadV1::project(self.network_id, view.height, id, view.status) == Ok(view),
            "economic order response binding mismatch"
        );
        Ok(view)
    }

    /// Read one privacy-filtered operation outcome, preserving typed absence.
    ///
    /// # Errors
    /// Refuses failed transport, noncanonical records, mismatched networks, identifiers
    /// or receipts newer than the declared observation height.
    pub fn get_economic_receipt(&self, id: Id) -> Result<ReceiptReadV1> {
        let view: ReceiptReadV1 = self.read_economics(routes::GOV_ECONOMIC_RECEIPT.path(), id)?;
        eyre::ensure!(
            view.network == self.network_id
                && view.operation == id
                && view.receipt.as_ref().is_none_or(|r| r.height <= view.height
                    && r.request.is_some() == r.totals.is_some()
                    && (r.request.is_some()
                        || (r.business == r.facility
                            && r.stage
                                == iroha_data_model::governance::economics::StageV1::Facility))
                    && (r.petition.is_none() || r.request.is_none())),
            "economic receipt response binding mismatch"
        );
        if let Some(receipt) = &view.receipt
            && let Some(status) = &receipt.petition
        {
            check_appeal_clock(status, receipt.height)?;
        }
        Ok(view)
    }

    /// Read current hearing status and content commitments of one public case.
    ///
    /// # Errors
    /// Refuses failed transport, malformed responses and mismatched identifiers.
    pub fn get_economic_petition(&self, facility: Id, case: Id) -> Result<PetitionReadV1> {
        let path = routes::GOV_ECONOMIC_PETITION
            .path()
            .replace("{case}", &hex::encode(case));
        let view: PetitionReadV1 = self.read_economics(&path, facility)?;
        eyre::ensure!(
            view.network == self.network_id && view.facility == facility && view.case == case,
            "economic petition response binding mismatch"
        );
        Self::economic_appeal_height(&view)?;
        Ok(view)
    }

    /// Validate a current docket and return the earliest remaining block for an
    /// initial appeal if its status stays unchanged. Both endpoints are inclusive.
    /// A missing, expired, challenged or otherwise ineligible case returns `None`.
    /// This checks public consistency only. It certifies neither inclusion nor
    /// the availability of the underlying documents.
    ///
    /// # Errors
    /// Rejects inconsistent dates, case bindings, material links and question counts.
    pub fn economic_appeal_height(view: &PetitionReadV1) -> Result<Option<u64>> {
        eyre::ensure!(
            view.matches(&view.network, view.facility, view.case),
            "inconsistent economic petition"
        );
        let Some(docket) = &view.docket else {
            return Ok(None);
        };
        let s = &docket.status;
        check_appeal_clock(s, view.height)?;
        check_materials(docket)?;
        if !matches!(s.phase, Phase::DecisionDue | Phase::Refused) {
            return Ok(None);
        }
        Ok(view
            .height
            .checked_add(1)
            .map(|next| next.max(s.appeal_from))
            .filter(|first| *first <= s.appeal_until))
    }

    /// Read privacy-filtered service results or the reason they are withheld.
    ///
    /// # Errors
    /// Rejects failed transport, conflicting status, small cohorts and mismatched identifiers.
    pub fn get_economic_participation(&self, facility: Id) -> Result<ParticipationReadV1> {
        let view: ParticipationReadV1 =
            self.read_economics(routes::GOV_ECONOMIC_PARTICIPATION.path(), facility)?;
        let result = match (view.report, view.refusal) {
            (Some(report), None) => Ok(report),
            (None, Some(reason)) => Err(reason),
            _ => return Err(eyre!("inconsistent economic participation status")),
        };
        eyre::ensure!(
            ParticipationReadV1::project(self.network_id, view.height, facility, result)
                == Ok(view),
            "economic participation response binding mismatch"
        );
        Ok(view)
    }

    /// Read the signing account's own experimental backing and service invitation.
    /// The assigned advance does not establish an outstanding payment. An absent
    /// assignment covers unknown facilities, unassigned accounts and expired views.
    ///
    /// # Errors
    /// Rejects failed transport, noncanonical records, a foreign signer or facility,
    /// inconsistent assignments and personal records at or after erasure.
    pub fn get_own_economic_participation(&self, facility: Id) -> Result<OwnParticipationReadV1> {
        let view: OwnParticipationReadV1 =
            self.read_economics(routes::GOV_ECONOMIC_OWN_PARTICIPATION.path(), facility)?;
        let expected = OwnParticipationReadV1::project(
            self.network_id,
            view.height,
            facility,
            self.account.clone(),
            view.assignment,
        )
        .map_err(|e| eyre!("inconsistent economic assignment: {e:?}"))?;
        eyre::ensure!(
            expected == view,
            "private economic participation response mismatch"
        );
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        evidence_http_tests::{
            assert_single_accept_header, base_url, capture_request, client_with_base_url,
        },
        tests::assert_canonical_account_signed_request,
    };
    use iroha_data_model::governance::economics::{civic::PublicationV1, frame};

    pub(super) fn pending_docket(
        network: iroha_data_model::NetworkId,
        facility: Id,
        case: Id,
    ) -> PetitionReadV1 {
        PetitionReadV1 {
            network,
            height: 20,
            facility,
            case,
            docket: Some(DocketV1 {
                evidence: [33; 32],
                materials: Vec::new(),
                attested_root: None,
                status: PetitionStatusV1 {
                    case,
                    received: 10,
                    eligibility: [15; 32],
                    threshold: 2,
                    support: 2,
                    phase: Phase::DecisionDue,
                    decision_by: 20,
                    appeal_from: 21,
                    appeal_until: 26,
                    review_by: 58,
                    hearing_by: None,
                    deferrals: vec![(15, [65; 32])],
                    refusal: None,
                    reason: None,
                    appeal: None,
                    withdrawal: None,
                    order: None,
                    record: case,
                    unanswered: 0,
                },
            }),
        }
    }

    pub(super) fn civic_facility(
        network: &iroha_data_model::NetworkId,
    ) -> iroha_data_model::governance::economics::MandateV1 {
        use iroha_data_model::governance::economics::{
            MandateV1,
            civic::{CivicPolicyV1, OfficerV1},
        };
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        m.root = *network.as_bytes();
        let officer = |id: u8| OfficerV1 {
            account: iroha_data_model::account::AccountId::new(
                iroha_crypto::KeyPair::try_from_seed(
                    vec![id; 32],
                    iroha_crypto::Algorithm::Ed25519,
                )
                .unwrap()
                .public_key()
                .clone(),
            ),
            group: [id; 32],
        };
        let mut reviewers = vec![officer(24), officer(25)];
        reviewers.sort_unstable_by(|a, b| a.account.cmp(&b.account));
        m.civic_policy = Some(
            frame(&CivicPolicyV1 {
                escrow: m.custody(),
                registrar: officer(20),
                auditor: officer(21),
                agenda: officer(22),
                investigation_treasury: officer(23),
                reviewers,
                review_quorum: 2,
                threshold: 2,
                filing_interval: 3,
                filing_end: m.review,
                decision_blocks: 5,
                max_deferrals: 1,
                appeal_blocks: 6,
                completion_blocks: 32,
                investigation_cost: 30,
                procedure: [26; 32],
                experiment: None,
            })
            .unwrap(),
        );
        m
    }

    #[test]
    fn i10_application_instruction_matches_direct_bytes_and_refuses_changed_rights_or_terms() {
        use iroha_data_model::governance::economics::{
            ActionV1, ClaimV1, OperationV1, TotalsV1, order_id, reads::ExposureV1,
        };
        let account = client_with_base_url(base_url()).account_client().unwrap();
        let m = civic_facility(account.network_id());
        let mut view = FacilityReadV1::project(
            *account.network_id(),
            13,
            m.facility,
            account.authority().clone(),
            Some((
                m.clone(),
                EconomicActionV1::Grant,
                TotalsV1 {
                    administration: m.limits.administration,
                    custody: m.limits.administration,
                    ..Default::default()
                },
                7,
                ExposureV1 {
                    administration_ready: true,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        let actor = || client_with_base_url(base_url()).account;
        let mut providers = vec![actor(), actor()];
        providers.sort();
        let mut c = CommitmentV1 {
            mandate: m.id().unwrap(),
            order: order_id(m.facility, digest(account.authority()).unwrap(), [31; 16]),
            title: [32; 32],
            cluster: [33; 32],
            producer: account.authority().clone(),
            buyer: actor(),
            supplier: actor(),
            inspector: actor(),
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
            own: 200,
            deposits: Vec::new(),
            dealer: 600,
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
        // Viewer-only balances do not alter the projected public head.
        view.claimable = 7;
        let operation = [42; 32];
        let prepare = |view: &FacilityReadV1, c: &CommitmentV1, reviewed| {
            account.prepare_economic_application(view, &m, c, reviewed, operation)
        };
        for days in [90, 91, 105, 180, 181] {
            c.days = days;
            let result = prepare(&view, &c, digest(&c).unwrap());
            if days == 181 {
                assert!(result.is_err());
            } else {
                let direct = OperationV1 {
                    facility: m.facility,
                    mandate: c.mandate,
                    business: c.order,
                    prior: 0,
                    operation,
                    action: ActionV1::Apply(c.clone()),
                };
                assert_eq!(result.unwrap().payload, frame(&direct).unwrap());
            }
        }
        c.days = 105;
        let reviewed = digest(&c).unwrap();
        let mut foreign = view.clone();
        foreign.account = actor();
        assert!(prepare(&foreign, &c, reviewed).is_err());
        let mut changed = c.clone();
        changed.rights = [99; 32];
        assert!(prepare(&view, &changed, reviewed).is_err());
        changed.producer = actor();
        assert!(prepare(&view, &changed, digest(&changed).unwrap()).is_err());
        let mut stale = view.clone();
        stale.head.as_mut().unwrap().limits.term_days = 90;
        assert!(prepare(&stale, &c, reviewed).is_err());
        view.height = 14;
        assert!(prepare(&view, &c, reviewed).is_err());
    }

    #[test]
    fn sponsored_filing_binds_the_reviewed_authority_fee_and_exact_filing() {
        use iroha_data_model::governance::economics::{
            ActionV1, TotalsV1, civic::OfficerV1, reads::ExposureV1,
        };
        let sponsor = client_with_base_url(base_url()).account_client().unwrap();
        let principal = client_with_base_url(base_url()).account_client().unwrap();
        let m = civic_facility(principal.network_id());
        let filing = FilingV1 {
            principal: principal.authority().clone(),
            speaker: principal.authority().clone(),
            borrower: principal.authority().clone(),
            underwriter: m.manager.clone(),
            custodian: m.custodian.clone(),
            attestor: m.auditor.clone(),
            evidence: [33; 32],
        };
        let case = digest(&filing).unwrap();
        let standing = AccreditationV1 {
            holder: OfficerV1 {
                account: filing.principal.clone(),
                group: [13; 32],
            },
            subject: [14; 32],
            evidence: [15; 32],
            service_eligible: false,
            completed_services: 0,
            delegate: Some((sponsor.authority().clone(), case)),
            valid_through: 500,
        };
        let program =
            FeeSponsorProgramId::new(sponsor.authority().clone(), "petitions".parse().unwrap());
        let fee = FeePaymentIntent::sponsor(program, 3, Vec::new(), None);
        let totals = TotalsV1 {
            administration: m.limits.administration,
            custody: m.limits.administration,
            ..TotalsV1::default()
        };
        let observation = |viewer: &AccountClient, administration_ready| {
            FacilityReadV1::project(
                *viewer.network_id(),
                20,
                m.facility,
                viewer.authority().clone(),
                Some((
                    m.clone(),
                    EconomicActionV1::Grant,
                    totals,
                    7,
                    ExposureV1 {
                        administration_ready,
                        ..ExposureV1::default()
                    },
                )),
            )
            .unwrap()
        };
        let view = observation(&principal, true);
        let sponsor_view = observation(&sponsor, true);
        let approve = CivicActionV1::Accept(standing.clone());
        let renewing = observation(&principal, false);
        assert!(
            principal
                .prepare_civic_action(&renewing, [40; 32], &approve, fee.clone())
                .is_err()
        );
        for signer in [&principal, &sponsor] {
            let renewing = observation(signer, false);
            let error = signer
                .prepare_economic_filing(&renewing, [41; 32], &standing, &filing, fee.clone())
                .unwrap_err();
            assert!(error.to_string().contains("closed to new civic intake"));
        }
        let appeal = CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::Appeal([77; 32]),
        });
        let petition = pending_docket(view.network, view.facility, case);
        let challenge = |signer: &AccountClient,
                         docket: &PetitionReadV1,
                         filing: &FilingV1,
                         reason| {
            let renewing = observation(signer, false);
            signer.prepare_economic_appeal(&renewing, docket, [43; 32], filing, reason, fee.clone())
        };
        let draft = challenge(&principal, &petition, &filing, [77; 32]).unwrap();
        assert_eq!(draft.fee_payment, fee);
        let Executable::Instructions(list) = draft.instructions else {
            panic!("native appeal instruction")
        };
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0]
                .as_any()
                .downcast_ref::<ExecuteEconomicOperationV1>()
                .unwrap()
                .operation()
                .unwrap(),
            renewing.civic_operation([43; 32], &appeal).unwrap()
        );
        assert!(challenge(&sponsor, &petition, &filing, [77; 32]).is_err());
        assert!(challenge(&principal, &petition, &filing, [0; 32]).is_err());
        let mut alternate = filing.clone();
        alternate.speaker = sponsor.authority().clone();
        assert!(challenge(&sponsor, &petition, &alternate, [77; 32]).is_err());
        let mut alternate_view =
            pending_docket(view.network, view.facility, digest(&alternate).unwrap());
        assert!(challenge(&sponsor, &alternate_view, &alternate, [77; 32]).is_ok());
        alternate_view.height -= 1;
        assert!(challenge(&principal, &alternate_view, &alternate, [77; 32]).is_err());
        alternate_view.height += 1;
        alternate_view.docket.as_mut().unwrap().evidence = [99; 32];
        assert!(challenge(&principal, &alternate_view, &alternate, [77; 32]).is_err());
        let mut early = petition.clone();
        early.docket.as_mut().unwrap().status.received += 1;
        early.docket.as_mut().unwrap().status.decision_by += 1;
        early.docket.as_mut().unwrap().status.appeal_from += 1;
        early.docket.as_mut().unwrap().status.appeal_until += 1;
        assert!(challenge(&principal, &early, &filing, [77; 32]).is_err());
        let consent = principal
            .prepare_civic_action(&view, [40; 32], &approve, fee.clone())
            .unwrap();
        assert_eq!(consent.fee_payment, fee);
        assert!(
            principal
                .prepare_civic_action(&sponsor_view, [40; 32], &approve, fee.clone())
                .is_err()
        );
        assert!(
            sponsor
                .prepare_civic_action(&sponsor_view, [40; 32], &approve, fee.clone())
                .is_err()
        );
        let command = CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::File(Box::new(filing.clone())),
        });
        let expected = view.civic_operation([41; 32], &command).unwrap();
        for signer in [&principal, &sponsor] {
            let view = observation(signer, true);
            let (id, transaction) = signer
                .prepare_economic_filing(&view, [41; 32], &standing, &filing, fee.clone())
                .unwrap();
            assert_eq!(id, case);
            assert_eq!(transaction.authority(), signer.authority());
            assert_eq!(transaction.fee_payment, fee);
            let Executable::Instructions(list) = transaction.instructions else {
                panic!("native civic instruction")
            };
            assert_eq!(list.len(), 1);
            let request = list[0]
                .as_any()
                .downcast_ref::<ExecuteEconomicOperationV1>()
                .unwrap()
                .operation()
                .unwrap();
            assert_eq!(request, expected);
            assert_eq!(request.prior, 7);
            let ActionV1::Civic(bytes) = request.action else {
                panic!("civic action")
            };
            assert_eq!(CivicActionV1::from_frame(&bytes).unwrap(), command);
        }
        let changed = FilingV1 {
            evidence: [34; 32],
            ..filing
        };
        assert!(
            sponsor
                .prepare_economic_filing(&sponsor_view, [42; 32], &standing, &changed, fee)
                .is_err()
        );
    }

    pub(super) fn response(bytes: Vec<u8>) -> Response<Vec<u8>> {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(bytes)
            .unwrap()
    }

    #[test]
    fn appeal_clock_distinguishes_inclusive_refusal_silence_and_pending_review() {
        let client = client_with_base_url(base_url());
        let mut view = pending_docket(client.network_id, [11; 32], [12; 32]);
        for (at, expected) in [
            (15, Some(21)),
            (20, Some(21)),
            (25, Some(26)),
            (26, None),
            (u64::MAX, None),
        ] {
            view.height = at;
            assert_eq!(Client::economic_appeal_height(&view).unwrap(), expected);
        }
        view.height = 18;
        let s = &mut view.docket.as_mut().unwrap().status;
        s.phase = Phase::Refused;
        s.refusal = Some(RefusalV1::Unauthorized);
        s.reason = Some([7; 32]);
        s.appeal_from = 18;
        s.appeal_until = 23;
        s.review_by = 55;
        assert_eq!(Client::economic_appeal_height(&view).unwrap(), Some(19));
        let s = &mut view.docket.as_mut().unwrap().status;
        s.phase = Phase::Appealed;
        s.appeal = Some([9; 32]);
        assert_eq!(Client::economic_appeal_height(&view).unwrap(), None);
        let s = &mut view.docket.as_mut().unwrap().status;
        s.phase = Phase::Refused;
        assert!(Client::economic_appeal_height(&view).is_err());
    }

    #[test]
    fn panel_orders_bind_the_actual_deadline_and_completion_clock() {
        let client = client_with_base_url(base_url());
        let mut view = pending_docket(client.network_id, [11; 32], [12; 32]);
        let order = digest(&(view.case, 20_u64)).unwrap();
        let old = digest(&(view.case, 15_u64)).unwrap();
        for (observed, ordered, reported, valid) in [
            (20, 20, None, true), // Last agenda block.
            (20, 20, Some(order), false),
            (21, 21, None, false),      // Agenda authority expired.
            (21, 21, Some(old), false), // Superseded deadline.
            (21, 21, Some(order), true),
            (25, 26, Some(order), false), // Future order.
            (26, 26, Some(order), true),
            (27, 27, Some(order), false),
        ] {
            view.height = observed;
            let s = &mut view.docket.as_mut().unwrap().status;
            s.phase = Phase::Hearing;
            s.hearing_by = Some(ordered + 32);
            s.order = reported;
            assert_eq!(Client::economic_appeal_height(&view).is_ok(), valid);
        }

        let s = &mut view.docket.as_mut().unwrap().status;
        s.phase = Phase::Lapsed;
        s.hearing_by = Some(53);
        s.order = Some(order);
        assert!(check_appeal_clock(s, 53).is_err());
        assert!(check_appeal_clock(s, 54).is_ok());
        s.appeal = Some([7; 32]);
        s.order = None;
        s.hearing_by = None;
        assert!(check_appeal_clock(s, 58).is_err());
        assert!(check_appeal_clock(s, 59).is_ok());
        s.phase = Phase::Hearing;
        s.order = Some(digest(&(s.case, [7_u8; 32])).unwrap());
        s.hearing_by = Some(90);
        assert!(check_appeal_clock(s, 58).is_ok());
        s.hearing_by = Some(91);
        assert!(check_appeal_clock(s, 59).is_err());
        s.hearing_by = Some(31);
        assert!(check_appeal_clock(s, 59).is_err());
        s.review_by = s.appeal_until;
        assert!(check_appeal_clock(s, 59).is_err());
    }

    #[test]
    fn petition_and_receipt_readers_require_quorum_before_reporting_an_order() {
        use iroha_data_model::governance::economics::{StageV1, reads::PublicReceiptV1};

        let client = client_with_base_url(base_url());
        let mut view = pending_docket(client.network_id, [11; 32], [12; 32]);
        view.height = 21;
        let appeal = [13; 32];
        let order = digest(&(view.case, appeal)).unwrap();
        for (phase, reported, valid) in [
            (Phase::Appealed, None, true),
            (Phase::Appealed, Some(order), false),
            (Phase::Hearing, None, false),
            (Phase::Hearing, Some([14; 32]), false),
            (Phase::Hearing, Some(order), true),
        ] {
            let status = &mut view.docket.as_mut().unwrap().status;
            status.phase = phase;
            status.hearing_by = (phase == Phase::Hearing).then_some(53);
            status.appeal = Some(appeal);
            status.order = reported;
            let receipt = ReceiptReadV1 {
                network: view.network,
                height: view.height,
                operation: [15; 32],
                receipt: Some(PublicReceiptV1 {
                    request: None,
                    facility: view.facility,
                    mandate: [16; 32],
                    business: view.facility,
                    height: view.height,
                    revision: 4,
                    stage: StageV1::Facility,
                    totals: None,
                    petition: Some(status.clone()),
                }),
            };
            assert_eq!(Client::economic_appeal_height(&view).is_ok(), valid);
            let (result, _) = capture_request(response(frame(&receipt).unwrap()), |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .get_economic_receipt(receipt.operation)
            });
            assert_eq!(result.is_ok(), valid);
        }
    }

    #[test]
    fn petition_reader_checks_dated_extensions_and_material_references() {
        let client = client_with_base_url(base_url());
        let read = |view: &PetitionReadV1| {
            capture_request(response(frame(view).unwrap()), |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .get_economic_petition(view.facility, view.case)
            })
            .0
        };
        let mut view = pending_docket(client.network_id, [11; 32], [12; 32]);
        view.docket.as_mut().unwrap().status.deferrals[0].0 = 16;
        assert!(read(&view).is_err());
        view.docket.as_mut().unwrap().status.deferrals[0].0 = 15;
        view.docket.as_mut().unwrap().status.appeal_from = 20;
        assert!(read(&view).is_err());
        let docket = view.docket.as_mut().unwrap();
        docket.status.appeal_from = 21;
        docket.status.phase = Phase::Hearing;
        docket.status.hearing_by = Some(52);
        docket.status.record = [56; 32];
        docket.status.unanswered = 1;
        let item = |kind, id| PublicationV1 {
            kind,
            content: [id; 32],
        };
        docket.materials = vec![
            item(Kind::Proposal, 1),
            item(Kind::Competing, 2),
            item(Kind::Translation([2; 32]), 3),
            item(Kind::Investigation, 4),
            item(Kind::NoAction, 5),
            item(Kind::Question, 6),
            item(Kind::Question, 7),
            item(Kind::Response([6; 32]), 8),
            item(Kind::Response([6; 32]), 9),
        ];
        assert_eq!(read(&view).unwrap(), view);
        let mut stale = view.clone();
        stale.docket.as_mut().unwrap().attested_root = Some([55; 32]);
        assert!(read(&stale).is_err());
        view.docket.as_mut().unwrap().attested_root = Some([56; 32]);
        assert_eq!(read(&view).unwrap(), view);
        let mut incomplete = view.clone();
        incomplete.docket.as_mut().unwrap().materials.remove(3);
        assert!(read(&incomplete).is_err());
        view.docket.as_mut().unwrap().status.phase = Phase::Closed;
        assert_eq!(read(&view).unwrap(), view);
        let mut missing = view.clone();
        missing.docket.as_mut().unwrap().attested_root = None;
        assert!(read(&missing).is_err());
        for (index, invalid) in [
            (2, item(Kind::Translation([4; 32]), 3)),
            (7, item(Kind::Response([2; 32]), 8)),
            (8, item(Kind::Response([6; 32]), 8)),
            (8, item(Kind::Response([7; 32]), 9)),
            (3, item(Kind::Dissent, 4)),
        ] {
            let mut altered = view.clone();
            altered.docket.as_mut().unwrap().materials[index] = invalid;
            assert!(read(&altered).is_err());
        }
    }

    #[test]
    fn signed_claim_observation_prepares_a_bounded_unsigned_self_payment() {
        use iroha_data_model::governance::economics::{ActionV1, OperationV1, TotalsV1};
        let client = client_with_base_url(base_url());
        let account = client.account_client().unwrap();
        let m = civic_facility(account.network_id());
        let facility = m.facility;
        let reviewed = m.id().unwrap();
        let operation = [42; 32];
        let totals = TotalsV1 {
            custody: 3,
            reserved_payouts: 3,
            ..Default::default()
        };
        let mut view = FacilityReadV1::project(
            *account.network_id(),
            m.expires + 1,
            facility,
            account.authority().clone(),
            Some((
                m,
                EconomicActionV1::Terminate,
                totals,
                15,
                Default::default(),
            )),
        )
        .unwrap();
        // The signed viewer also has private civic income. No identity or
        // personal balance is added to the facility's public totals.
        view.claimable = 8;
        let read = |view: &FacilityReadV1| {
            let (answer, snapshot) = capture_request(response(frame(view).unwrap()), |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .get_economic_facility(facility)
            });
            assert!(snapshot.url.query().is_none());
            assert_canonical_account_signed_request(&client, &snapshot);
            answer
        };
        let observed = read(&view).unwrap();
        assert_eq!(observed, view);
        for amount in [2, 8] {
            let instruction = account
                .prepare_economic_claim(&observed, reviewed, operation, amount)
                .unwrap();
            let expected = OperationV1 {
                facility,
                mandate: reviewed,
                business: facility,
                operation,
                prior: 15,
                action: ActionV1::ClaimReserved(amount),
            };
            assert_eq!(instruction.payload, frame(&expected).unwrap());
            assert_eq!(instruction.operation(), Ok(expected));
        }
        for (pin, amount) in [(reviewed, 0), (reviewed, 9), ([22; 32], 1)] {
            assert!(
                account
                    .prepare_economic_claim(&view, pin, operation, amount)
                    .is_err()
            );
        }
        let mut foreign = view.clone();
        foreign.network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                b"another network",
            )),
        );
        assert!(
            account
                .prepare_economic_claim(&foreign, reviewed, operation, 1)
                .is_err()
        );
        // Reject a substituted viewer even for a well-formed, empty result.
        let mut wrong_account = view.clone();
        wrong_account.account = client_with_base_url(base_url()).account;
        assert!(read(&wrong_account).is_err());
        assert!(
            account
                .prepare_economic_claim(&wrong_account, reviewed, operation, 1)
                .is_err()
        );
        wrong_account.head = None;
        wrong_account.claimable = 0;
        assert!(read(&wrong_account).is_err());
        view.head.as_mut().unwrap().totals.custody -= 1;
        assert!(read(&view).is_err());
        view.head = None;
        assert!(read(&view).is_err());
    }

    #[test]
    fn requests_bind_the_account_network_route_and_key() {
        let client = client_with_base_url(base_url());
        let id = [0xab; 32];
        let head = FacilityReadV1 {
            network: client.network_id,
            height: 9,
            facility: id,
            account: client.account.clone(),
            head: None,
            claimable: 0,
        };
        let receipt = ReceiptReadV1 {
            network: client.network_id,
            height: 9,
            operation: id,
            receipt: None,
        };
        let order = OrderReadV1 {
            network: client.network_id,
            height: 9,
            order: id,
            status: None,
        };
        let mandate = MandateReadV1::project(client.network_id, 9, id, None).unwrap();
        for (expected, body) in [
            ("facilities", frame(&head).unwrap()),
            ("mandates", frame(&mandate).unwrap()),
            ("orders", frame(&order).unwrap()),
            ("receipts", frame(&receipt).unwrap()),
        ] {
            let (_, snapshot) = capture_request(response(body), |transport| {
                let c = client.clone().with_test_http_transport(transport);
                match expected {
                    "facilities" => assert_eq!(c.get_economic_facility(id).unwrap(), head),
                    "mandates" => assert_eq!(c.get_economic_mandate(id).unwrap(), mandate),
                    "orders" => assert_eq!(c.get_economic_order(id).unwrap(), order),
                    _ => assert_eq!(c.get_economic_receipt(id).unwrap(), receipt),
                }
            });
            assert_eq!(snapshot.method, HttpMethod::GET);
            assert_eq!(
                snapshot.url.path(),
                format!("/v1/gov/economics/{expected}/{}", hex::encode(id))
            );
            assert!(snapshot.body.is_empty());
            assert_single_accept_header(&snapshot, APPLICATION_NORITO);
            assert_eq!(snapshot.max_response_bytes, MAX_OPERATION_BYTES);
            assert_canonical_account_signed_request(&client, &snapshot);
        }
        let (result, _) = capture_request(response(frame(&order).unwrap()), |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .get_economic_order([2; 32])
        });
        assert!(result.is_err());
        let mut malformed = frame(&receipt).unwrap();
        malformed.push(0);
        let foreign = client_with_base_url(base_url());
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                b"foreign network",
            )),
        );
        for bytes in [
            malformed,
            frame(&head).unwrap(),
            frame(&ReceiptReadV1 {
                operation: [9; 32],
                ..receipt.clone()
            })
            .unwrap(),
            frame(&ReceiptReadV1 {
                network,
                ..receipt.clone()
            })
            .unwrap(),
        ] {
            let (result, _) = capture_request(response(bytes), |transport| {
                foreign
                    .clone()
                    .with_test_http_transport(transport)
                    .get_economic_receipt(id)
            });
            assert!(result.is_err());
        }
        let (result, _) = capture_request(response(frame(&head).unwrap()), |transport| {
            client
                .with_test_http_transport(transport)
                .get_economic_facility([2; 32])
        });
        assert!(result.is_err());
    }

    #[test]
    fn mandate_read_requires_the_original_source_and_conserved_applications() {
        use iroha_data_model::governance::economics::reads::{
            ClearingOutcomesV1, MandateSummaryV1,
        };
        let client = client_with_base_url(base_url());
        let terms: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let id = terms.id().unwrap();
        let mut summary = MandateSummaryV1::new(&terms).unwrap();
        summary.outcomes.filed = 3;
        summary.outcomes.refused = 1;
        summary.outcomes.live = 2;
        let view = MandateReadV1::project(client.network_id, 50, id, Some(summary)).unwrap();
        let read = |v: &MandateReadV1| {
            capture_request(response(frame(v).unwrap()), |t| {
                client
                    .clone()
                    .with_test_http_transport(t)
                    .get_economic_mandate(id)
            })
            .0
        };
        let head = FacilityReadV1::project(
            client.network_id,
            50,
            terms.facility,
            client.account.clone(),
            Some((
                terms,
                EconomicActionV1::Grant,
                Default::default(),
                9,
                iroha_data_model::governance::economics::reads::ExposureV1 {
                    live_orders: 2,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        let (result, _) = capture_request(response(frame(&view).unwrap()), |t| {
            client
                .clone()
                .with_test_http_transport(t)
                .reconcile_economic_facility(&head, 1)
        });
        result.unwrap();
        assert_eq!(read(&view).unwrap(), view);
        let mut sealed = view.clone();
        sealed.summary.as_mut().unwrap().clearing = Some(ClearingOutcomesV1 {
            sealed_at: 11,
            expires_at: 50,
            zero_fill: 2,
            positive: 4,
        });
        assert_eq!(read(&sealed).unwrap().unfiled_at_expiry(), Some(1));
        sealed.height = 10;
        assert!(read(&sealed).is_err());
        sealed.height = 50;
        let intake = sealed.summary.as_mut().unwrap().clearing.as_mut().unwrap();
        intake.positive = 2;
        assert!(read(&sealed).is_err());
        for i in 0..4 {
            let mut changed = view.clone();
            let row = changed.summary.as_mut().unwrap();
            match i {
                0 => row.mandate = [7; 32],
                1 => changed.mandate = [8; 32],
                2 => row.outcomes.live = 3,
                _ => row.totals.issued = 1,
            }
            assert!(read(&changed).is_err());
        }
    }

    #[test]
    fn public_civic_reads_bind_case_and_honor_suppression() {
        let client = client_with_base_url(base_url());
        let facility = [11; 32];
        let case = [12; 32];
        let petition = PetitionReadV1 {
            network: client.network_id,
            height: 8,
            facility,
            case,
            docket: None,
        };
        let (result, snapshot) = capture_request(response(frame(&petition).unwrap()), |t| {
            client
                .clone()
                .with_test_http_transport(t)
                .get_economic_petition(facility, case)
        });
        assert_eq!(result.unwrap(), petition);
        assert_canonical_account_signed_request(&client, &snapshot);
        assert_eq!(
            snapshot.url.path(),
            format!(
                "/v1/gov/economics/facilities/{}/petitions/{}",
                hex::encode(facility),
                hex::encode(case)
            )
        );
        let (result, _) = capture_request(response(frame(&petition).unwrap()), |t| {
            client
                .clone()
                .with_test_http_transport(t)
                .get_economic_petition(facility, [13; 32])
        });
        assert!(result.is_err());
        let report = ParticipationReadV1::project(
            client.network_id,
            8,
            facility,
            Err(iroha_data_model::governance::economics::RefusalV1::Capacity),
        )
        .unwrap();
        let (result, snapshot) = capture_request(response(frame(&report).unwrap()), |t| {
            client
                .clone()
                .with_test_http_transport(t)
                .get_economic_participation(facility)
        });
        assert_eq!(result.unwrap(), report);
        assert_canonical_account_signed_request(&client, &snapshot);
        assert_eq!(
            snapshot.url.path(),
            format!(
                "/v1/gov/economics/facilities/{}/participation",
                hex::encode(facility)
            )
        );
        let wrong = ParticipationReadV1 {
            report: Some(Default::default()),
            ..report
        };
        let (result, _) = capture_request(response(frame(&wrong).unwrap()), |t| {
            client
                .with_test_http_transport(t)
                .get_economic_participation(facility)
        });
        assert!(result.is_err());
    }

    #[test]
    fn public_economic_participation_checks_alternate_denominators() {
        use iroha_data_model::governance::economics::civic::{CohortV1, ParticipationReportV1};

        let client = client_with_base_url(base_url());
        let facility = [11; 32];
        let group = CohortV1 {
            invited: 2,
            available: 2,
            attended: 1,
            completed: 1,
            paid: 22,
            ..Default::default()
        };
        let mut report = ParticipationReportV1 {
            prepaid: group,
            ordinary: group,
            before_seal: 1,
            after_seal: 1,
            alternates: Some(group),
        };
        let view =
            ParticipationReadV1::project(client.network_id, 40, facility, Ok(report)).unwrap();
        let read = |value: &ParticipationReadV1| {
            capture_request(response(frame(value).unwrap()), |t| {
                client
                    .clone()
                    .with_test_http_transport(t)
                    .get_economic_participation(facility)
            })
            .0
        };
        assert_eq!(read(&view).unwrap(), view);
        report.after_seal = 0;
        assert!(
            read(&ParticipationReadV1 {
                report: Some(report),
                ..view
            })
            .is_err()
        );
        report.alternates = None;
        let hidden = ParticipationReadV1 {
            report: Some(report),
            ..view
        };
        assert_eq!(read(&hidden).unwrap(), hidden);
    }

    #[test]
    fn private_economic_participation_rejects_foreign_and_expired_assignments() {
        use iroha_data_model::governance::economics::reads::{
            InvitationAssignmentV1, OwnParticipationV1,
        };
        let client = client_with_base_url(base_url());
        let facility = [11; 32];
        let view = OwnParticipationReadV1 {
            network: client.network_id,
            height: 15,
            facility,
            account: client.account.clone(),
            assignment: Some(OwnParticipationV1 {
                campaign: [12; 32],
                slot: 12,
                service_end: 19,
                erase_from: 20,
                invitation: Some(InvitationAssignmentV1::Ordinary),
                backing: None,
            }),
        };
        let read = |answer: &OwnParticipationReadV1| {
            capture_request(response(frame(answer).unwrap()), |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .get_own_economic_participation(facility)
            })
        };
        let (result, snapshot) = read(&view);
        assert_eq!(result.unwrap(), view);
        assert_canonical_account_signed_request(&client, &snapshot);
        assert_eq!(
            snapshot.url.path(),
            format!(
                "/v1/gov/economics/facilities/{}/participation/me",
                hex::encode(facility)
            )
        );
        assert!(snapshot.url.query().is_none());
        for invalid in [
            OwnParticipationReadV1 {
                account: client_with_base_url(base_url()).account,
                ..view.clone()
            },
            OwnParticipationReadV1 {
                facility: [42; 32],
                ..view.clone()
            },
            OwnParticipationReadV1 {
                height: 20,
                ..view.clone()
            },
        ] {
            assert!(read(&invalid).0.is_err());
        }
        let erased = OwnParticipationReadV1 {
            height: 20,
            assignment: None,
            ..view
        };
        assert_eq!(read(&erased).0.unwrap(), erased);
    }
}
