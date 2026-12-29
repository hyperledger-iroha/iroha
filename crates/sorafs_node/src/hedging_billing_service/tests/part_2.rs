#[test]
fn startup_reconciliation_repairs_publisher_and_acknowledgement_rollback() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, reference, runtime) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let outcome = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("committed close");
    let signed = service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign")
        .expect("signed statement");
    let receipt = service
        .publish_next_statement()
        .expect("publish")
        .expect("publication receipt");
    service
        .acknowledge_statement(
            receipt.statement_id,
            &primary_account_bytes(),
            [0x73; 32],
            receipt.published_at_unix + 1,
            vec![0xAC],
        )
        .expect("authenticated acknowledgement");

    let (rolled_back_bytes, fingerprint) = {
        let guard = service.state.lock().expect("service state");
        let mut rolled_back = guard.checkpoint.clone();
        let record = find_statement_mut(&mut rolled_back, outcome.statement_ids[0])
            .expect("retained statement");
        record.state = StoredStatementDeliveryStateV1::ReadyForSigning;
        record.signing_attempts = 0;
        record.signing_claim_cursor = None;
        record.signed_statement = None;
        record.publication_receipt = None;
        rolled_back.acknowledgements.clear();
        (
            encode_checkpoint(&rolled_back, &service_policy(), &feed_policy)
                .expect("structurally valid rolled-back checkpoint"),
            guard.fingerprint,
        )
    };
    service
        .store
        .commit_bytes(&rolled_back_bytes, fingerprint)
        .expect("replace checkpoint with stale but structurally valid delivery state");
    drop(service);

    let restored = runtime
        .open(root.path(), service_policy(), feed_policy)
        .expect("authoritative startup reconciliation");
    assert_eq!(
        restored
            .statement_delivery_projections()
            .expect("delivery projection")[0]
            .status,
        BillingStatementDeliveryStatusV1::Acknowledged
    );
    assert_eq!(
        restored
            .published_statement(outcome.statement_ids[0])
            .expect("recovered published statement"),
        signed
    );
}

#[derive(Debug)]
struct TestExecutionAdapter {
    key: SigningKey,
    receipts: Mutex<BTreeMap<[u8; 32], HedgeExecutionSubmissionReceiptV1>>,
    submit_calls: AtomicUsize,
}

impl TestExecutionAdapter {
    fn new() -> Self {
        Self {
            key: venue_key(),
            receipts: Mutex::new(BTreeMap::new()),
            submit_calls: AtomicUsize::new(0),
        }
    }

    fn receipt(
        &self,
        intent: &HedgeIntentV1,
        authorization: &HedgeExecutionAuthorizationV1,
    ) -> HedgeExecutionSubmissionReceiptV1 {
        let mut receipt = HedgeExecutionSubmissionReceiptV1 {
            version: HEDGE_EXECUTION_RECEIPT_VERSION_V1,
            authorization_id: authorization.authorization_id,
            intent_id: intent.intent_id,
            venue_id: "venue-1".to_owned(),
            venue_order_id: "venue-order-1".to_owned(),
            submitted_at_unix: authorization.authorized_at_unix + 1,
            receipt_digest: [0; 32],
            signature: [0; 64],
        };
        receipt.receipt_digest =
            execution_receipt_digest(&receipt).expect("execution receipt digest");
        let mut message = Vec::new();
        message.extend_from_slice(HEDGE_EXECUTION_RECEIPT_SIGNATURE_DOMAIN_V1);
        message.extend_from_slice(&receipt.receipt_digest);
        receipt.signature = self.key.sign(&message).to_bytes();
        receipt
    }
}

impl GovernedHedgeExecutionAdapter for TestExecutionAdapter {
    fn identity(
        &self,
    ) -> Result<GovernedHedgeExecutionVenueIdentityV1, HedgingBillingExternalError> {
        Ok(GovernedHedgeExecutionVenueIdentityV1 {
            venue_id: "venue-1".to_owned(),
            public_key: self.key.verifying_key().to_bytes(),
        })
    }

    fn automatic_execution_enabled(&self) -> bool {
        false
    }

    fn submit_authorized(
        &self,
        idempotency_key: [u8; 32],
        intent: &HedgeIntentV1,
        authorization: &HedgeExecutionAuthorizationV1,
    ) -> Result<HedgeExecutionSubmissionReceiptV1, HedgingBillingExternalError> {
        self.submit_calls.fetch_add(1, Ordering::Relaxed);
        if idempotency_key != authorization.authorization_id
            || authorization.intent_id != intent.intent_id
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        let receipt = self.receipt(intent, authorization);
        let mut receipts = self.receipts.lock().expect("execution adapter state");
        if let Some(existing) = receipts.get(&idempotency_key) {
            if existing != &receipt {
                return Err(HedgingBillingExternalError::Rejected);
            }
            return Ok(existing.clone());
        }
        receipts.insert(idempotency_key, receipt.clone());
        Ok(receipt)
    }

    fn lookup_authorization(
        &self,
        authorization_id: [u8; 32],
    ) -> Result<Option<HedgeExecutionSubmissionReceiptV1>, HedgingBillingExternalError> {
        Ok(self
            .receipts
            .lock()
            .expect("execution adapter state")
            .get(&authorization_id)
            .cloned())
    }
}

#[derive(Debug)]
struct AutoExecutionAdapter;

impl GovernedHedgeExecutionAdapter for AutoExecutionAdapter {
    fn identity(
        &self,
    ) -> Result<GovernedHedgeExecutionVenueIdentityV1, HedgingBillingExternalError> {
        Ok(GovernedHedgeExecutionVenueIdentityV1 {
            venue_id: "venue-1".to_owned(),
            public_key: venue_key().verifying_key().to_bytes(),
        })
    }

    fn automatic_execution_enabled(&self) -> bool {
        true
    }

    fn submit_authorized(
        &self,
        _idempotency_key: [u8; 32],
        _intent: &HedgeIntentV1,
        _authorization: &HedgeExecutionAuthorizationV1,
    ) -> Result<HedgeExecutionSubmissionReceiptV1, HedgingBillingExternalError> {
        Err(HedgingBillingExternalError::Rejected)
    }

    fn lookup_authorization(
        &self,
        _authorization_id: [u8; 32],
    ) -> Result<Option<HedgeExecutionSubmissionReceiptV1>, HedgingBillingExternalError> {
        Ok(None)
    }
}

#[test]
fn operator_authorized_execution_is_policy_bound_and_idempotent() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let intent = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("close")
        .hedge_intent
        .expect("executable intent");
    let authorization = execution_authorization(&intent);
    let adapter = TestExecutionAdapter::new();
    let receipt = service
        .submit_authorized_hedge_intent(&execution_policy(), &authorization, &adapter)
        .expect("explicit authorized submission");
    assert_eq!(receipt.intent_id, intent.intent_id);
    assert_eq!(adapter.submit_calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        service
            .submit_authorized_hedge_intent(&execution_policy(), &authorization, &adapter)
            .expect("idempotent authoritative lookup"),
        receipt
    );
    assert_eq!(adapter.submit_calls.load(Ordering::Relaxed), 1);
}

#[test]
fn finalized_events_require_exact_canonical_utf8_i105_account_bytes() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, _reference, _) = ready_service(root.path());

    let mut legacy = event(1, "storage:event:legacy-account", "1");
    legacy.account_id = b"account-1".to_vec();
    assert!(matches!(
        service.ingest_finalized_page(&page(vec![legacy])),
        Err(HedgingBillingServiceError::InvalidFinalizedEvent)
    ));

    let mut invalid_utf8 = event(1, "storage:event:invalid-utf8", "1");
    invalid_utf8.account_id = vec![0xFF, 0xFE];
    assert!(matches!(
        service.ingest_finalized_page(&page(vec![invalid_utf8])),
        Err(HedgingBillingServiceError::InvalidFinalizedEvent)
    ));

    let canonical = event(1, "storage:event:canonical-account", "1");
    service
        .ingest_finalized_page(&page(vec![canonical]))
        .expect("exact canonical I105 account bytes");
}

#[test]
fn owner_api_is_anchor_bound_terminal_only_and_oracle_safe() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:owner-api", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let period = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("committed period");
    let statement_id = period.statement_ids[0];
    let owner = primary_account_bytes();
    let other_owner = account_bytes(0x92);
    let intermediate_anchor = service.api_projection_anchor().expect("projection anchor");
    assert_eq!(
        intermediate_anchor.retention_scope,
        HedgingBillingRetentionScopeV1::ActiveEpochOnly
    );

    let intermediate_page = service
        .api_list_statements(&BillingStatementListRequestV1 {
            owner_account_id: owner.clone(),
            after_statement_id: None,
            limit: 100,
            expected_checkpoint_fingerprint: intermediate_anchor.checkpoint_fingerprint,
        })
        .expect("owner terminal projection");
    assert!(
        intermediate_page.items.is_empty(),
        "signing/publication intermediate state must not be exposed"
    );
    let intermediate_get = service
        .api_published_statement(&BillingPublishedStatementRequestV1 {
            owner_account_id: owner.clone(),
            statement_id,
            expected_checkpoint_fingerprint: intermediate_anchor.checkpoint_fingerprint,
        })
        .expect_err("unpublished statement remains unavailable");
    assert_eq!(
        intermediate_get,
        HedgingBillingRuntimeApiErrorV1::StatementUnavailableToOwner
    );

    service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign")
        .expect("signed statement");
    let receipt = service
        .publish_next_statement()
        .expect("publish")
        .expect("publication receipt");
    let published_anchor = service.api_projection_anchor().expect("published anchor");
    let intent_page = service
        .api_hedge_intent_page(&HedgingBillingProjectionPageRequestV1 {
            expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
            after: None,
            limit: 100,
        })
        .expect("generated hedge-intent page");
    assert_eq!(intent_page.items.len(), 1);
    assert!(!intent_page.items[0].automatic_execution);
    assert!(!intent_page.automatic_execution_enabled);
    let after_intent = service
        .api_hedge_intent_page(&HedgingBillingProjectionPageRequestV1 {
            expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
            after: Some(intent_page.items[0].intent_id),
            limit: 100,
        })
        .expect("exclusive hedge-intent cursor");
    assert!(after_intent.items.is_empty());
    let list_request = BillingStatementListRequestV1 {
        owner_account_id: owner.clone(),
        after_statement_id: None,
        limit: 1,
        expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
    };
    let page = service
        .api_list_statements(&list_request)
        .expect("published owner page");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].statement_id, statement_id);
    assert_eq!(
        page.items[0].status,
        BillingStatementOwnerStatusV1::Published
    );
    assert_eq!(
        page.items[0].signed_statement_digest,
        receipt.signed_statement_digest
    );
    assert!(page.next_cursor.is_none());
    let after_page = service
        .api_list_statements(&BillingStatementListRequestV1 {
            after_statement_id: Some(statement_id),
            ..list_request.clone()
        })
        .expect("exclusive statement cursor");
    assert!(after_page.items.is_empty());

    assert_eq!(
        service
            .api_list_statements(&BillingStatementListRequestV1 {
                limit: 0,
                ..list_request.clone()
            })
            .expect_err("zero page bound"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );
    assert_eq!(
        service
            .api_list_statements(&BillingStatementListRequestV1 {
                owner_account_id: b"account-1".to_vec(),
                ..list_request.clone()
            })
            .expect_err("non-I105 owner bytes"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );
    assert_eq!(
        service
            .api_list_statements(&BillingStatementListRequestV1 {
                limit: HEDGING_BILLING_RUNTIME_API_MAX_PAGE_ITEMS_V1 + 1,
                ..list_request.clone()
            })
            .expect_err("oversized page bound"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );
    assert_eq!(
        service
            .api_list_statements(&BillingStatementListRequestV1 {
                expected_checkpoint_fingerprint: intermediate_anchor.checkpoint_fingerprint,
                ..list_request.clone()
            })
            .expect_err("stale checkpoint anchor"),
        HedgingBillingRuntimeApiErrorV1::ProjectionChanged
    );

    let wrong_owner_error = service
        .api_published_statement(&BillingPublishedStatementRequestV1 {
            owner_account_id: other_owner,
            statement_id,
            expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
        })
        .expect_err("wrong owner");
    let unknown_error = service
        .api_published_statement(&BillingPublishedStatementRequestV1 {
            owner_account_id: owner.clone(),
            statement_id: [0xEE; 32],
            expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
        })
        .expect_err("unknown statement");
    assert_eq!(wrong_owner_error, unknown_error);
    assert_eq!(
        unknown_error,
        HedgingBillingRuntimeApiErrorV1::StatementUnavailableToOwner
    );

    let mut acknowledgement_request = BillingStatementAcknowledgementRequestV1 {
        expected_checkpoint_fingerprint: published_anchor.checkpoint_fingerprint,
        statement_id,
        owner_account_id: owner,
        request_nonce: [0x91; 32],
        authentication_proof: vec![0xAC],
    };
    let mut oversized_proof = acknowledgement_request.clone();
    oversized_proof.authentication_proof =
        vec![0xAC; BILLING_ACKNOWLEDGEMENT_PROOF_MAX_BYTES_V1 + 1];
    assert_eq!(
        service
            .api_acknowledge_statement(
                &oversized_proof,
                receipt.published_at_unix.saturating_add(1),
            )
            .expect_err("oversized proof"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );
    let response = service
        .api_acknowledge_statement(&acknowledgement_request, receipt.published_at_unix + 1)
        .expect("durable owner acknowledgement");
    assert_eq!(response.acknowledgement.statement_id, statement_id);
    assert_eq!(
        response.acknowledgement.request_binding_digest,
        billing_statement_acknowledgement_request_digest_v1(
            acknowledgement_request.statement_id,
            &acknowledgement_request.owner_account_id,
            acknowledgement_request.request_nonce,
        )
        .expect("domain-separated request binding")
    );
    assert!(
        !format!("{response:?}").contains("authentication_proof"),
        "acknowledgement responses must never return raw authentication proof"
    );
    let durable_acknowledgement = runtime
        .acknowledgement_authority
        .lookup(statement_id)
        .expect("authoritative acknowledgement lookup")
        .expect("durable acknowledgement");
    let durable_debug = format!("{durable_acknowledgement:?}");
    assert!(durable_debug.contains("[REDACTED]"));
    assert!(
        !durable_debug.contains("[172]"),
        "durable acknowledgement Debug must not expose proof bytes"
    );

    assert_eq!(
        service
            .api_acknowledge_statement(&acknowledgement_request, receipt.published_at_unix + 2,)
            .expect_err("stale acknowledgement replay anchor"),
        HedgingBillingRuntimeApiErrorV1::ProjectionChanged
    );
    acknowledgement_request.expected_checkpoint_fingerprint =
        response.anchor.checkpoint_fingerprint;
    assert_eq!(
        service
            .api_acknowledge_statement(&acknowledgement_request, receipt.published_at_unix + 2,)
            .expect("idempotent acknowledgement replay")
            .acknowledgement,
        response.acknowledgement
    );
    let current_anchor = service.api_projection_anchor().expect("current anchor");
    let mut conflict = acknowledgement_request.clone();
    conflict.expected_checkpoint_fingerprint = current_anchor.checkpoint_fingerprint;
    conflict.request_nonce = [0x92; 32];
    assert_eq!(
        service
            .api_acknowledge_statement(&conflict, receipt.published_at_unix + 3)
            .expect_err("conflicting acknowledgement replay"),
        HedgingBillingRuntimeApiErrorV1::AcknowledgementConflict
    );
    let mut proof_conflict = acknowledgement_request;
    proof_conflict.expected_checkpoint_fingerprint = current_anchor.checkpoint_fingerprint;
    proof_conflict.authentication_proof = vec![0xAD];
    assert_eq!(
        billing_statement_acknowledgement_request_digest_v1(
            proof_conflict.statement_id,
            &proof_conflict.owner_account_id,
            proof_conflict.request_nonce,
        )
        .expect("proof-independent authentication challenge"),
        response.acknowledgement.request_binding_digest
    );
    assert_eq!(
        service
            .api_acknowledge_statement(&proof_conflict, receipt.published_at_unix + 3)
            .expect_err("invalid retry authentication proof"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );
}

#[test]
fn exposure_and_intent_pages_include_below_threshold_periods_without_auto_execution() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let mut second = event(2, "storage:event:below-threshold:2", "1");
    second.account_id = account_bytes(0x92);
    let first = page(vec![
        event(1, "storage:event:below-threshold:1", "1"),
        second,
    ]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let period = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("committed below-threshold period");
    assert!(period.hedge_intent.is_none());
    let anchor = service.api_projection_anchor().expect("projection anchor");
    let request = HedgingBillingProjectionPageRequestV1 {
        expected_checkpoint_fingerprint: anchor.checkpoint_fingerprint,
        after: None,
        limit: 1,
    };
    let exposure = service
        .api_exposure_page(&request)
        .expect("below-threshold exposure page");
    assert_eq!(exposure.items.len(), 1);
    assert_eq!(exposure.items[0].statement_count, 2);
    assert_eq!(exposure.items[0].xor_exposure, xor("2"));
    assert!(!exposure.items[0].hedge_threshold_reached);
    assert!(exposure.items[0].hedge_intent_id.is_none());
    assert!(!exposure.items[0].automatic_execution);
    let after = service
        .api_exposure_page(&HedgingBillingProjectionPageRequestV1 {
            after: Some(exposure.items[0].cursor),
            ..request
        })
        .expect("exclusive exposure cursor");
    assert!(after.items.is_empty());
    assert_eq!(
        service
            .api_exposure_page(&HedgingBillingProjectionPageRequestV1 {
                after: Some([0xCC; 32]),
                ..request
            })
            .expect_err("unknown exposure cursor"),
        HedgingBillingRuntimeApiErrorV1::InvalidRequest
    );

    let intents = service
        .api_hedge_intent_page(&request)
        .expect("empty hedge-intent page");
    assert!(intents.items.is_empty());
    assert!(!intents.automatic_execution_enabled);
    assert!(matches!(
        service.pending_statement_delivery_projections(0),
        Err(HedgingBillingServiceError::InvalidQueryBound)
    ));
    assert!(matches!(
        service
            .pending_statement_delivery_projections(HEDGING_BILLING_MAX_DELIVERY_WORK_ITEMS_V1 + 1),
        Err(HedgingBillingServiceError::InvalidQueryBound)
    ));
    let work = service
        .pending_statement_delivery_projections(1)
        .expect("bounded delivery work scan");
    assert_eq!(work.len(), 1);
    assert_eq!(
        work[0].status,
        BillingStatementDeliveryStatusV1::ReadyForSigning
    );
    let rotated = service
        .pending_statement_delivery_projections_rotated(1, 1)
        .expect("rotated bounded delivery work scan");
    assert_eq!(rotated.len(), 1);
    assert_ne!(
        work[0].statement_id, rotated[0].statement_id,
        "the scan cursor must rotate within a persistent stage backlog"
    );
    let selected_id = rotated[0].statement_id;
    let signed = service
        .sign_statement(selected_id, &TestSigner::valid())
        .expect("sign the exact fair-scan selection");
    assert_eq!(
        signed.governed_statement.statement.statement_id,
        selected_id
    );
    let delivery_states = service
        .statement_delivery_projections()
        .expect("inspect exact delivery states");
    let selected = delivery_states
        .iter()
        .find(|projection| projection.statement_id == selected_id)
        .expect("selected statement projection");
    assert_eq!(
        selected.status,
        BillingStatementDeliveryStatusV1::ReadyForPublication
    );
    let original = delivery_states
        .iter()
        .find(|projection| projection.statement_id == work[0].statement_id)
        .expect("original first statement projection");
    assert_eq!(
        original.status,
        BillingStatementDeliveryStatusV1::ReadyForSigning
    );
    let receipt = service
        .publish_statement(selected_id)
        .expect("publish the exact fair-scan selection");
    assert_eq!(receipt.statement_id, selected_id);
    let after_publication = service
        .statement_delivery_projections()
        .expect("inspect states after targeted publication");
    let original = after_publication
        .iter()
        .find(|projection| projection.statement_id == work[0].statement_id)
        .expect("original first statement after publication");
    assert_eq!(
        original.status,
        BillingStatementDeliveryStatusV1::ReadyForSigning,
        "targeted publication must not disturb an unrelated ready statement"
    );
}

#[test]
fn automatic_hedge_execution_is_unconditionally_rejected() {
    assert!(matches!(
        HedgingBillingService::validate_execution_adapter(
            &execution_policy(),
            &AutoExecutionAdapter,
        ),
        Err(HedgingBillingServiceError::AutomaticHedgeExecutionForbidden)
    ));
}
