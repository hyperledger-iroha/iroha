//! Signed economic reads and unsigned civic drafts for SORA Parliament.

use super::*;
use iroha_data_model::governance::economics::{
    Id, MAX_OPERATION_BYTES,
    authority::EconomicActionV1,
    civic::{AccreditationV1, CivicActionV1, FilingV1, PetitionCommandV1, PetitionStepV1},
    read_frame,
    reads::{FacilityReadV1, OrderReadV1, ParticipationReadV1, PetitionReadV1, ReceiptReadV1},
};
use iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1;
use iroha_torii_shared::route_catalog::runtime_governance as routes;

impl AccountClient {
    /// Prepare an unsigned civic transaction against an observed facility head.
    /// The exact fee payer is mandatory. A wallet can pass an explicitly reviewed
    /// sponsor revision for a principal who holds no fee asset. No transaction is
    /// signed or submitted and no fee payer substitution is permitted.
    ///
    /// # Errors
    /// Rejects a foreign observation, missing head, malformed command, another
    /// holder's consent, stale accreditation or invalid transaction parameters.
    pub fn prepare_civic_action(
        &self,
        view: &FacilityReadV1,
        operation: Id,
        action: &CivicActionV1,
        fee: FeePaymentIntent,
    ) -> Result<TransactionPayload> {
        eyre::ensure!(view.network == *self.network_id(), "foreign civic network");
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
    /// Core checks committed standing, control groups and the filing interval.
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
        let head = view
            .head
            .as_ref()
            .ok_or_else(|| eyre!("missing economic facility"))?;
        eyre::ensure!(
            !matches!(
                head.action,
                EconomicActionV1::Suspend | EconomicActionV1::Terminate
            ) && (head.starts..=head.review).contains(&height),
            "economic facility closed to new filings"
        );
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

    /// Read one current or retired mandate and its cumulative totals.
    /// The answer is an authenticated query observation, not a certified state proof.
    ///
    /// # Errors
    /// Refuses failed transport, noncanonical records and network or subject mismatches.
    pub fn get_economic_facility(&self, id: Id) -> Result<FacilityReadV1> {
        let view: FacilityReadV1 = self.read_economics(routes::GOV_ECONOMIC_FACILITY.path(), id)?;
        eyre::ensure!(
            view.network == self.network_id && view.facility == id,
            "economic facility response binding mismatch"
        );
        if let Some(head) = &view.head {
            head.validate_exposure()
                .map_err(|e| eyre!("inconsistent economic exposure: {e:?}"))?;
        }
        Ok(view)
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
            view.matches(&self.network_id, facility, case),
            "economic petition response binding mismatch"
        );
        Ok(view)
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
    use iroha_data_model::governance::economics::frame;

    #[test]
    fn sponsored_filing_binds_the_reviewed_authority_fee_and_exact_translated_form() {
        use iroha_data_model::governance::economics::{
            ActionV1, MandateV1, TotalsV1, civic::OfficerV1, digest,
        };
        let sponsor = client_with_base_url(base_url()).account_client().unwrap();
        let principal = client_with_base_url(base_url()).account_client().unwrap();
        let m: MandateV1 = read_frame(include_bytes!(
            "../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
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
        let view = FacilityReadV1::project(
            *principal.network_id(),
            20,
            m.facility,
            Some((
                m,
                EconomicActionV1::Grant,
                TotalsV1::default(),
                7,
                Default::default(),
            )),
        )
        .unwrap();
        let approve = CivicActionV1::Accept(standing.clone());
        let consent = principal
            .prepare_civic_action(&view, [40; 32], &approve, fee.clone())
            .unwrap();
        assert_eq!(consent.fee_payment, fee);
        assert!(
            sponsor
                .prepare_civic_action(&view, [40; 32], &approve, fee.clone())
                .is_err()
        );
        let command = CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::File(Box::new(filing.clone())),
        });
        let expected = view.civic_operation([41; 32], &command).unwrap();
        for signer in [&principal, &sponsor] {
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
                .prepare_economic_filing(&view, [42; 32], &standing, &changed, fee)
                .is_err()
        );
    }

    fn response(bytes: Vec<u8>) -> Response<Vec<u8>> {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(bytes)
            .unwrap()
    }

    #[test]
    fn requests_bind_the_account_network_route_and_key() {
        let client = client_with_base_url(base_url());
        let id = [0xab; 32];
        let head = FacilityReadV1 {
            network: client.network_id,
            height: 9,
            facility: id,
            head: None,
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
        for (expected, body) in [
            ("facilities", frame(&head).unwrap()),
            ("orders", frame(&order).unwrap()),
            ("receipts", frame(&receipt).unwrap()),
        ] {
            let (_, snapshot) = capture_request(response(body), |transport| {
                let c = client.clone().with_test_http_transport(transport);
                match expected {
                    "facilities" => assert_eq!(c.get_economic_facility(id).unwrap(), head),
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
}
