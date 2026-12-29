use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

use ed25519_dalek::{Signer as _, SigningKey};
use iroha_crypto::{Algorithm, KeyPair, numeric::Quantity};
use sorafs_manifest::hedging::{
    HEDGING_PRICE_FEED_VERSION_V1, HedgingFeedStatusV1, HedgingPriceFeedV1,
    signed::{
        HEDGING_FEED_BINDING_VERSION_V1, HEDGING_FEED_TRUST_POLICY_VERSION_V1,
        HEDGING_TRUSTED_SIGNER_VERSION_V1, HedgingFeedBindingV1, HedgingTrustedSignerV1,
        SIGNED_HEDGING_PRICE_FEED_VERSION_V1, SignedHedgingPriceFeedV1,
        derive_governed_reference_price_decision_v1,
    },
};

use super::*;

const EPOCH: u64 = 1_900_000_000;
const PERIOD_SECS: u64 = 3_600;
const PERIOD_END: u64 = EPOCH + PERIOD_SECS;
const FINALIZED_HASH: [u8; 32] = [0xA1; 32];
const TEST_PROVIDER_QUALIFICATION: HedgingBillingRuntimeProviderQualificationV1 =
    HedgingBillingRuntimeProviderQualificationV1::new(1, [0xA2; 32]);

fn xor(value: &str) -> XorQuantity {
    value.parse().expect("canonical XOR quantity")
}

fn usd(value: &str) -> Quantity {
    value.parse().expect("canonical USD quantity")
}

fn account_bytes(seed: u8) -> Vec<u8> {
    AccountId::new(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("deterministic account key")
            .public_key()
            .clone(),
    )
    .canonical_i105()
    .expect("canonical I105 account")
    .into_bytes()
}

fn primary_account_bytes() -> Vec<u8> {
    account_bytes(0x91)
}

fn feed_key() -> SigningKey {
    SigningKey::from_bytes(&[0x11; 32])
}

fn statement_key() -> SigningKey {
    SigningKey::from_bytes(&[0x22; 32])
}

fn publisher_key() -> SigningKey {
    SigningKey::from_bytes(&[0x23; 32])
}

fn transition_key() -> SigningKey {
    SigningKey::from_bytes(&[0x27; 32])
}

fn rotated_statement_key() -> SigningKey {
    SigningKey::from_bytes(&[0x28; 32])
}

fn rotated_transition_key() -> SigningKey {
    SigningKey::from_bytes(&[0x29; 32])
}

fn rotated_policies() -> (HedgingBillingServicePolicyV1, HedgingFeedTrustPolicyV1) {
    let previous = service_policy();
    let mut next_feed = feed_policy();
    next_feed.policy_id = [0x32; 32];
    let mut next = previous.clone();
    next.revision = previous.revision + 1;
    next.predecessor_policy_digest =
        Some(previous.digest().expect("previous service policy digest"));
    next.feed_trust_policy_digest = next_feed
        .canonical_digest()
        .expect("next feed policy digest");
    next.statement_signer.signer_id = "billing-hsm-2".to_owned();
    next.statement_signer.public_key = rotated_statement_key().verifying_key().to_bytes();
    next.transition_authority.authority_id = "billing-transition-hsm-2".to_owned();
    next.transition_authority.public_key = rotated_transition_key().verifying_key().to_bytes();
    (next, next_feed)
}

fn operator_key() -> SigningKey {
    SigningKey::from_bytes(&[0x25; 32])
}

fn venue_key() -> SigningKey {
    SigningKey::from_bytes(&[0x26; 32])
}

fn execution_policy() -> GovernedHedgeExecutionPolicyV1 {
    GovernedHedgeExecutionPolicyV1 {
        version: HEDGE_EXECUTION_POLICY_VERSION_V1,
        policy_id: [0x81; 32],
        venue_id: "venue-1".to_owned(),
        venue_public_key: venue_key().verifying_key().to_bytes(),
        operator_signer_id: "hedge-operator-1".to_owned(),
        operator_public_key: operator_key().verifying_key().to_bytes(),
        valid_from_unix: EPOCH,
        valid_until_unix: PERIOD_END + 1_000,
        max_submission_xor: xor("100"),
        max_slippage_bps: 100,
    }
}

fn execution_authorization(intent: &HedgeIntentV1) -> HedgeExecutionAuthorizationV1 {
    let policy = execution_policy();
    let mut authorization = HedgeExecutionAuthorizationV1 {
        version: HEDGE_EXECUTION_AUTHORIZATION_VERSION_V1,
        authorization_id: [0; 32],
        execution_policy_digest: policy.canonical_digest().expect("execution policy digest"),
        intent_id: intent.intent_id,
        service_policy_digest: intent.service_policy_digest,
        period_close_digest: intent.period_close_digest,
        venue_id: policy.venue_id,
        operator_signer_id: policy.operator_signer_id,
        xor_amount: intent.xor_amount.clone(),
        max_slippage_bps: intent.max_slippage_bps,
        authorized_at_unix: PERIOD_END + 2,
        expires_at_unix: intent.expires_at_unix,
        authorization_sequence: 1,
        signature: [0; 64],
    };
    authorization.authorization_id =
        execution_authorization_digest(&authorization).expect("authorization digest");
    let mut message = Vec::new();
    message.extend_from_slice(HEDGE_EXECUTION_AUTHORIZATION_SIGNATURE_DOMAIN_V1);
    message.extend_from_slice(&authorization.authorization_id);
    authorization.signature = operator_key().sign(&message).to_bytes();
    authorization
}

fn feed_policy() -> HedgingFeedTrustPolicyV1 {
    HedgingFeedTrustPolicyV1 {
        version: HEDGING_FEED_TRUST_POLICY_VERSION_V1,
        policy_id: [0x31; 32],
        valid_from_unix: EPOCH - 100,
        valid_until_unix: PERIOD_END + 10_000,
        max_sample_age_secs: 300,
        max_future_skew_secs: 30,
        signers: vec![HedgingTrustedSignerV1 {
            version: HEDGING_TRUSTED_SIGNER_VERSION_V1,
            signer_id: "collector-1".to_owned(),
            public_key: feed_key().verifying_key().to_bytes(),
            authorized_feeds: vec![HedgingFeedBindingV1 {
                version: HEDGING_FEED_BINDING_VERSION_V1,
                feed_id: "primary".to_owned(),
                source: "primary-source".to_owned(),
            }],
        }],
        revoked_signer_ids: Vec::new(),
    }
}

fn governed_reference(
    policy: &HedgingFeedTrustPolicyV1,
) -> GovernedHedgingReferencePriceDecisionV1 {
    governed_reference_at(policy, PERIOD_END)
}

fn governed_reference_at(
    policy: &HedgingFeedTrustPolicyV1,
    period_end_unix: u64,
) -> GovernedHedgingReferencePriceDecisionV1 {
    let mut signed = SignedHedgingPriceFeedV1 {
        version: SIGNED_HEDGING_PRICE_FEED_VERSION_V1,
        policy_digest: policy.canonical_digest().expect("feed policy digest"),
        feed: HedgingPriceFeedV1 {
            version: HEDGING_PRICE_FEED_VERSION_V1,
            feed_id: "primary".to_owned(),
            source: "primary-source".to_owned(),
            observed_at_unix: period_end_unix - 10,
            xor_usd_price: usd("2"),
            weight_bps: 10_000,
            evidence_digest: [0x41; 32],
            status: HedgingFeedStatusV1::Ok,
        },
        signer_id: "collector-1".to_owned(),
        signature: [0; 64],
    };
    signed.signature = feed_key()
        .sign(&signed.signing_digest().expect("feed signing digest"))
        .to_bytes();
    derive_governed_reference_price_decision_v1(
        policy,
        vec![signed],
        period_end_unix,
        period_end_unix,
        300,
        500,
    )
    .expect("governed reference decision")
}

fn service_policy() -> HedgingBillingServicePolicyV1 {
    HedgingBillingServicePolicyV1 {
        version: HEDGING_BILLING_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        chain_id: ChainId::from("hedging-billing-test-chain"),
        billing_policy_digest: [0x51; 32],
        feed_trust_policy_digest: feed_policy()
            .canonical_digest()
            .expect("feed policy digest"),
        billing_epoch_unix: EPOCH,
        billing_period_secs: PERIOD_SECS,
        payment_due_after_secs: 600,
        max_feed_age_secs: 300,
        max_divergence_bps: 500,
        statement_signer: BillingStatementSignerPolicyV1 {
            version: BILLING_STATEMENT_SIGNER_POLICY_VERSION_V1,
            signer_id: "billing-hsm-1".to_owned(),
            public_key: statement_key().verifying_key().to_bytes(),
            valid_from_block_height: 1,
            revoked_at_block_height: None,
        },
        statement_publisher: BillingStatementPublisherPolicyV1 {
            version: BILLING_STATEMENT_PUBLISHER_POLICY_VERSION_V1,
            publisher_id: "billing-publisher-1".to_owned(),
            route_id: "regional-gateway-1".to_owned(),
            public_key: publisher_key().verifying_key().to_bytes(),
        },
        transition_authority: HedgingBillingTransitionAuthorityV1 {
            version: HEDGING_BILLING_TRANSITION_AUTHORITY_VERSION_V1,
            authority_id: "billing-transition-hsm-1".to_owned(),
            public_key: transition_key().verifying_key().to_bytes(),
        },
        epoch_witness_store_handle: "billing-epoch-witness-test".to_owned(),
        hedge_intent_threshold_xor: xor("5"),
        max_hedge_intent_xor: xor("100"),
        hedge_intent_ttl_secs: 900,
        hedge_max_slippage_bps: 100,
        max_events_per_page: 64,
        max_retained_source_pages: 1_024,
        max_retained_period_closes: 256,
        max_accounts: 64,
        max_open_accruals: 256,
        max_replay_receipts: 1_024,
        max_statements: 256,
        max_acknowledgements: 256,
        max_hedge_intents: 64,
        max_signing_attempts: 3,
        checkpoint_max_bytes: 16 * 1024 * 1024,
    }
}

fn cursor(height: u64, hash: [u8; 32], finalized_at_unix: u64) -> HedgingBillingFinalizedCursorV1 {
    HedgingBillingFinalizedCursorV1 {
        height,
        block_hash: hash,
        finalized_at_unix,
    }
}

fn event(sequence: u64, source_id: &str, amount: &str) -> HedgingBillingFinalizedEventV1 {
    HedgingBillingFinalizedEventV1 {
        version: HEDGING_BILLING_FINALIZED_EVENT_VERSION_V1,
        sequence,
        block_height: 10,
        block_hash: FINALIZED_HASH,
        event_index: u32::try_from(sequence).expect("small sequence"),
        source: BillingAccrualSourceV1::Storage,
        account_id: primary_account_bytes(),
        source_id: source_id.to_owned(),
        direction: BillingLineDirectionV1::Debit,
        kind: BillingLineItemKindV1::Storage,
        xor_amount: xor(amount),
        quantity_units: 1,
        occurred_at_unix: EPOCH + 100,
    }
}

fn page(events: Vec<HedgingBillingFinalizedEventV1>) -> HedgingBillingFinalizedEventPageV1 {
    let start_sequence = events.first().map_or(1, |event| event.sequence);
    let next_sequence = start_sequence + u64::try_from(events.len()).expect("small page");
    let cursor_height = 9_u64.saturating_add(next_sequence);
    let cursor_hash = if cursor_height == 10 {
        FINALIZED_HASH
    } else {
        [u8::try_from(cursor_height).expect("small cursor height"); 32]
    };
    HedgingBillingFinalizedEventPageV1 {
        version: HEDGING_BILLING_FINALIZED_PAGE_VERSION_V1,
        chain_id: ChainId::from("hedging-billing-test-chain"),
        start_sequence,
        next_sequence,
        journal_commitment: HedgingBillingJournalCommitmentV1 {
            version: HEDGING_BILLING_JOURNAL_COMMITMENT_VERSION_V1,
            finalized_cursor: cursor(
                cursor_height,
                cursor_hash,
                PERIOD_END.saturating_add(cursor_height.saturating_sub(10)),
            ),
            journal_next_sequence: next_sequence,
            journal_root: [u8::try_from(next_sequence).expect("small journal tail"); 32],
        },
        append_proof: vec![0xA5],
        inclusion_proof: vec![0xB6],
        events,
    }
}

fn period_close(
    reference: &GovernedHedgingReferencePriceDecisionV1,
    commitment: HedgingBillingJournalCommitmentV1,
) -> HedgingBillingFinalizedPeriodCloseV1 {
    let policy = service_policy();
    period_close_at(&policy, reference, commitment, PERIOD_END)
}

fn period_close_at(
    policy: &HedgingBillingServicePolicyV1,
    reference: &GovernedHedgingReferencePriceDecisionV1,
    commitment: HedgingBillingJournalCommitmentV1,
    period_end_unix: u64,
) -> HedgingBillingFinalizedPeriodCloseV1 {
    HedgingBillingFinalizedPeriodCloseV1 {
        version: HEDGING_BILLING_PERIOD_CLOSE_VERSION_V1,
        chain_id: policy.chain_id.clone(),
        period_end_unix,
        journal_commitment: commitment,
        billing_policy_digest: policy.billing_policy_digest,
        service_policy_digest: policy.digest().expect("service policy digest"),
        feed_trust_policy_digest: policy.feed_trust_policy_digest,
        feed_admitted_at_unix: commitment.finalized_cursor.finalized_at_unix,
        governed_reference_price: reference.clone(),
        authentication_proof: vec![0xC7],
    }
}

#[derive(Debug, Default)]
struct TestJournalVerifier {
    page_calls: AtomicUsize,
    close_calls: AtomicUsize,
    transition_calls: AtomicUsize,
    reject_pages: AtomicBool,
    witness_records: Mutex<BTreeMap<u64, HedgingBillingEpochWitnessRecordV1>>,
    witness_ambiguous_after_write: AtomicBool,
    witness_fork_on_epoch_lookup: AtomicBool,
}

impl HedgingBillingRuntimeProviderV1 for TestJournalVerifier {
    fn handle(&self) -> &str {
        "billing-epoch-witness-test"
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(TEST_PROVIDER_QUALIFICATION)
    }
}

impl HedgingBillingJournalVerifier for TestJournalVerifier {
    fn identity(
        &self,
    ) -> Result<HedgingBillingRuntimeAdapterIdentityV1, HedgingBillingExternalError> {
        Ok(HedgingBillingRuntimeAdapterIdentityV1 {
            handle: "billing-journal-verifier-test".to_owned(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn verify_page(
        &self,
        chain_id: &ChainId,
        _previous: Option<HedgingBillingJournalCommitmentV1>,
        page: &HedgingBillingFinalizedEventPageV1,
    ) -> Result<(), HedgingBillingExternalError> {
        self.page_calls.fetch_add(1, Ordering::Relaxed);
        if self.reject_pages.load(Ordering::Relaxed)
            || chain_id != &ChainId::from("hedging-billing-test-chain")
            || page.append_proof != [0xA5]
            || page.inclusion_proof != [0xB6]
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        Ok(())
    }

    fn verify_period_close(
        &self,
        chain_id: &ChainId,
        close: &HedgingBillingFinalizedPeriodCloseV1,
    ) -> Result<(), HedgingBillingExternalError> {
        self.close_calls.fetch_add(1, Ordering::Relaxed);
        if chain_id != &ChainId::from("hedging-billing-test-chain")
            || close.authentication_proof != [0xC7]
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        Ok(())
    }

    fn verify_epoch_transition(
        &self,
        chain_id: &ChainId,
        transition: &HedgingBillingEpochTransitionV1,
    ) -> Result<(), HedgingBillingExternalError> {
        self.transition_calls.fetch_add(1, Ordering::Relaxed);
        if chain_id != &ChainId::from("hedging-billing-test-chain")
            || transition.consensus_authentication_proof != [0xD8]
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        Ok(())
    }
}

impl HedgingBillingEpochWitnessStore for TestJournalVerifier {
    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn load_latest(
        &self,
    ) -> Result<Option<HedgingBillingEpochWitnessRecordV1>, HedgingBillingExternalError> {
        Ok(self
            .witness_records
            .lock()
            .expect("epoch witness state")
            .last_key_value()
            .map(|(_, record)| record.clone()))
    }

    fn load_epoch(
        &self,
        epoch_sequence: u64,
    ) -> Result<Option<HedgingBillingEpochWitnessRecordV1>, HedgingBillingExternalError> {
        let mut record = self
            .witness_records
            .lock()
            .expect("epoch witness state")
            .get(&epoch_sequence)
            .cloned();
        if self.witness_fork_on_epoch_lookup.load(Ordering::Relaxed)
            && let Some(record) = &mut record
        {
            record.revision[0] ^= 0x80;
        }
        Ok(record)
    }

    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &HedgingBillingEpochWitnessRecordV1,
    ) -> Result<(), HedgingBillingExternalError> {
        let mut records = self.witness_records.lock().expect("epoch witness state");
        let current = records.last_key_value().map(|(_, record)| record);
        if current.map(|record| record.revision) != expected_revision
            || current.map_or(1, |record| record.epoch_sequence.saturating_add(1))
                != next.epoch_sequence
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        if let Some(existing) = records.get(&next.epoch_sequence)
            && existing != next
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        records.insert(next.epoch_sequence, next.clone());
        if self
            .witness_ambiguous_after_write
            .swap(false, Ordering::Relaxed)
        {
            return Err(HedgingBillingExternalError::Ambiguous);
        }
        Ok(())
    }
}

#[derive(Debug)]
struct TestSigner {
    key: SigningKey,
    signer_id: String,
    corrupt: AtomicBool,
    sign_calls: AtomicUsize,
}

impl TestSigner {
    fn valid() -> Self {
        Self::new(statement_key(), "billing-hsm-1", false, 0)
    }

    fn transition() -> Self {
        Self::new(transition_key(), "billing-transition-hsm-1", false, 0)
    }

    fn new(key: SigningKey, signer_id: &str, corrupt: bool, sign_calls: usize) -> Self {
        Self {
            key,
            signer_id: signer_id.to_owned(),
            corrupt: AtomicBool::new(corrupt),
            sign_calls: AtomicUsize::new(sign_calls),
        }
    }
}

impl HedgingBillingRuntimeProviderV1 for TestSigner {
    fn handle(&self) -> &str {
        "billing-statement-hsm-test"
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(TEST_PROVIDER_QUALIFICATION)
    }
}

impl BillingStatementRuntimeSigner for TestSigner {
    fn identity(&self) -> Result<BillingStatementSignerIdentityV1, HedgingBillingExternalError> {
        Ok(BillingStatementSignerIdentityV1 {
            provider_handle: "billing-statement-hsm-test".to_owned(),
            signer_id: self.signer_id.clone(),
            public_key: self.key.verifying_key().to_bytes(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn sign_digest(&self, digest: [u8; 32]) -> Result<[u8; 64], HedgingBillingExternalError> {
        self.sign_calls.fetch_add(1, Ordering::Relaxed);
        let mut signature = self.key.sign(&digest).to_bytes();
        if self.corrupt.load(Ordering::Relaxed) {
            signature[0] ^= 0x80;
        }
        Ok(signature)
    }
}

#[derive(Debug)]
struct TestPublisher {
    key: SigningKey,
    publications: Mutex<BTreeMap<[u8; 32], BillingStatementAuthoritativePublicationV1>>,
    ambiguous_once: AtomicBool,
    publish_calls: AtomicUsize,
}

impl TestPublisher {
    fn new(ambiguous_once: bool) -> Self {
        Self {
            key: publisher_key(),
            publications: Mutex::new(BTreeMap::new()),
            ambiguous_once: AtomicBool::new(ambiguous_once),
            publish_calls: AtomicUsize::new(0),
        }
    }

    fn receipt(
        &self,
        statement: &SignedGovernedBillingStatementV1,
    ) -> BillingStatementPublicationReceiptV1 {
        let bytes = norito::to_bytes(statement).expect("signed statement bytes");
        let mut receipt = BillingStatementPublicationReceiptV1 {
            version: BILLING_STATEMENT_PUBLICATION_RECEIPT_VERSION_V1,
            statement_id: statement.governed_statement.statement.statement_id,
            signed_statement_digest: *blake3::hash(&bytes).as_bytes(),
            route_id: "regional-gateway-1".to_owned(),
            publisher_id: "billing-publisher-1".to_owned(),
            published_at_unix: statement.signed_at_unix + 1,
            receipt_digest: [0; 32],
            signature: [0; 64],
        };
        receipt.receipt_digest =
            publication_receipt_digest(&receipt).expect("publication receipt digest");
        let mut message = Vec::new();
        message.extend_from_slice(PUBLISHER_RECEIPT_SIGNATURE_DOMAIN_V1);
        message.extend_from_slice(&receipt.receipt_digest);
        receipt.signature = self.key.sign(&message).to_bytes();
        receipt
    }
}

impl HedgingBillingRuntimeProviderV1 for TestPublisher {
    fn handle(&self) -> &str {
        "billing-publisher-test"
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(TEST_PROVIDER_QUALIFICATION)
    }
}

impl BillingStatementPublisher for TestPublisher {
    fn identity(&self) -> Result<BillingStatementPublisherIdentityV1, HedgingBillingExternalError> {
        Ok(BillingStatementPublisherIdentityV1 {
            provider_handle: "billing-publisher-test".to_owned(),
            publisher_id: "billing-publisher-1".to_owned(),
            route_id: "regional-gateway-1".to_owned(),
            public_key: self.key.verifying_key().to_bytes(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn publish(
        &self,
        idempotency_key: [u8; 32],
        signed_statement_digest: [u8; 32],
        statement: &SignedGovernedBillingStatementV1,
    ) -> Result<BillingStatementPublicationReceiptV1, HedgingBillingExternalError> {
        self.publish_calls.fetch_add(1, Ordering::Relaxed);
        let receipt = self.receipt(statement);
        if idempotency_key != receipt.statement_id
            || signed_statement_digest != receipt.signed_statement_digest
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        let publication = BillingStatementAuthoritativePublicationV1 {
            signed_statement: statement.clone(),
            receipt: receipt.clone(),
        };
        let mut publications = self.publications.lock().expect("publisher state");
        if let Some(existing) = publications.get(&receipt.statement_id) {
            if existing != &publication {
                return Err(HedgingBillingExternalError::Rejected);
            }
        } else {
            publications.insert(receipt.statement_id, publication);
        }
        if self.ambiguous_once.swap(false, Ordering::Relaxed) {
            return Err(HedgingBillingExternalError::Ambiguous);
        }
        Ok(receipt)
    }

    fn lookup(
        &self,
        statement_id: [u8; 32],
    ) -> Result<Option<BillingStatementAuthoritativePublicationV1>, HedgingBillingExternalError>
    {
        Ok(self
            .publications
            .lock()
            .expect("publisher state")
            .get(&statement_id)
            .cloned())
    }
}

#[derive(Debug, Default)]
struct TestAcknowledgementAuthority {
    records: Mutex<BTreeMap<[u8; 32], BillingStatementAcknowledgementV1>>,
}

impl HedgingBillingRuntimeProviderV1 for TestAcknowledgementAuthority {
    fn handle(&self) -> &str {
        "billing-acknowledgement-authority-test"
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(TEST_PROVIDER_QUALIFICATION)
    }
}

impl BillingStatementAcknowledgementAuthority for TestAcknowledgementAuthority {
    fn identity(
        &self,
    ) -> Result<BillingStatementAcknowledgementAuthorityIdentityV1, HedgingBillingExternalError>
    {
        Ok(BillingStatementAcknowledgementAuthorityIdentityV1 {
            provider_handle: "billing-acknowledgement-authority-test".to_owned(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn verify(
        &self,
        statement: &SignedGovernedBillingStatementV1,
        acknowledgement: &BillingStatementAcknowledgementV1,
    ) -> Result<(), HedgingBillingExternalError> {
        if acknowledgement.statement_id != statement.governed_statement.statement.statement_id
            || acknowledgement.authentication_proof != [0xAC]
        {
            return Err(HedgingBillingExternalError::Rejected);
        }
        Ok(())
    }

    fn record(
        &self,
        statement: &SignedGovernedBillingStatementV1,
        acknowledgement: &BillingStatementAcknowledgementV1,
    ) -> Result<BillingStatementAcknowledgementV1, HedgingBillingExternalError> {
        self.verify(statement, acknowledgement)?;
        let mut records = self.records.lock().expect("ack authority state");
        if let Some(existing) = records.get(&acknowledgement.statement_id) {
            if existing != acknowledgement {
                return Err(HedgingBillingExternalError::Rejected);
            }
            return Ok(existing.clone());
        }
        records.insert(acknowledgement.statement_id, acknowledgement.clone());
        Ok(acknowledgement.clone())
    }

    fn lookup(
        &self,
        statement_id: [u8; 32],
    ) -> Result<Option<BillingStatementAcknowledgementV1>, HedgingBillingExternalError> {
        Ok(self
            .records
            .lock()
            .expect("ack authority state")
            .get(&statement_id)
            .cloned())
    }
}

#[derive(Clone)]
struct TestRuntime {
    verifier: Arc<TestJournalVerifier>,
    publisher: Arc<TestPublisher>,
    acknowledgement_authority: Arc<TestAcknowledgementAuthority>,
}

impl TestRuntime {
    fn new(publisher_ambiguous_once: bool) -> Self {
        Self {
            verifier: Arc::new(TestJournalVerifier::default()),
            publisher: Arc::new(TestPublisher::new(publisher_ambiguous_once)),
            acknowledgement_authority: Arc::new(TestAcknowledgementAuthority::default()),
        }
    }

    fn open(
        self,
        root: &Path,
        policy: HedgingBillingServicePolicyV1,
        feed_policy: HedgingFeedTrustPolicyV1,
    ) -> Result<HedgingBillingService, HedgingBillingServiceError> {
        HedgingBillingService::new(
            root,
            policy,
            feed_policy,
            self.verifier.clone(),
            self.publisher,
            self.acknowledgement_authority,
            self.verifier,
        )
    }
}

#[derive(Debug)]
struct TestFinalizedQuery {
    pages: Mutex<VecDeque<Option<HedgingBillingFinalizedEventPageV1>>>,
    head: HedgingBillingFinalizedCursorV1,
    calls: AtomicUsize,
    requested_max_events: Mutex<Vec<u32>>,
    positions: Mutex<Vec<HedgingBillingQueryPositionV1>>,
}

impl TestFinalizedQuery {
    fn new(pages: Vec<Option<HedgingBillingFinalizedEventPageV1>>) -> Self {
        let head = pages
            .iter()
            .flatten()
            .map(|page| page.journal_commitment.finalized_cursor)
            .max_by_key(|cursor| cursor.height)
            .unwrap_or_else(|| cursor(10, FINALIZED_HASH, EPOCH + 60));
        Self {
            pages: Mutex::new(pages.into()),
            head,
            calls: AtomicUsize::new(0),
            requested_max_events: Mutex::new(Vec::new()),
            positions: Mutex::new(Vec::new()),
        }
    }
}

impl HedgingBillingRuntimeProviderV1 for TestFinalizedQuery {
    fn handle(&self) -> &str {
        "billing-finalized-query-test"
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(TEST_PROVIDER_QUALIFICATION)
    }
}

impl HedgingBillingFinalizedQuery for TestFinalizedQuery {
    fn identity(
        &self,
    ) -> Result<HedgingBillingRuntimeAdapterIdentityV1, HedgingBillingExternalError> {
        Ok(HedgingBillingRuntimeAdapterIdentityV1 {
            handle: "billing-finalized-query-test".to_owned(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn supplies_period_closes(&self) -> bool {
        true
    }

    fn finalized_head(
        &self,
    ) -> Result<HedgingBillingFinalizedCursorV1, HedgingBillingExternalError> {
        Ok(self.head)
    }

    fn query_finalized_page(
        &self,
        position: HedgingBillingQueryPositionV1,
        max_events: u32,
    ) -> Result<Option<HedgingBillingFinalizedEventPageV1>, HedgingBillingExternalError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.requested_max_events
            .lock()
            .expect("requested max-events state")
            .push(max_events);
        self.positions
            .lock()
            .expect("query-position state")
            .push(position);
        Ok(self
            .pages
            .lock()
            .expect("query page state")
            .pop_front()
            .unwrap_or(None))
    }

    fn query_finalized_period_close(
        &self,
        _period_end_unix: u64,
        _position: HedgingBillingQueryPositionV1,
    ) -> Result<Option<HedgingBillingFinalizedPeriodCloseV1>, HedgingBillingExternalError> {
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum DriftingProviderOperation {
    None = 0,
    FinalizedQuery = 1,
    JournalVerification = 2,
    StatementSigning = 3,
    StatementPublication = 4,
    AcknowledgementRecord = 5,
    EpochWitnessCas = 6,
}

#[derive(Debug)]
struct DriftingRuntimeProvider {
    handle: String,
    qualification: Mutex<HedgingBillingRuntimeProviderQualificationV1>,
    drift_on: AtomicU8,
    calls: AtomicUsize,
}

impl DriftingRuntimeProvider {
    fn new(handle: &str, drift_on: DriftingProviderOperation) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: Mutex::new(TEST_PROVIDER_QUALIFICATION),
            drift_on: AtomicU8::new(drift_on as u8),
            calls: AtomicUsize::new(0),
        }
    }

    fn set_qualification(&self, qualification: HedgingBillingRuntimeProviderQualificationV1) {
        *self.qualification.lock().expect("qualification state") = qualification;
    }

    fn drift_after(&self, operation: DriftingProviderOperation) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self
            .drift_on
            .compare_exchange(
                operation as u8,
                DriftingProviderOperation::None as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            self.set_qualification(HedgingBillingRuntimeProviderQualificationV1::new(
                2, [0xB2; 32],
            ));
        }
    }
}

impl HedgingBillingRuntimeProviderV1 for DriftingRuntimeProvider {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        HedgingBillingRuntimeProviderQualificationV1,
        HedgingBillingRuntimeProviderReadinessErrorV1,
    > {
        Ok(*self.qualification.lock().expect("qualification state"))
    }
}

impl HedgingBillingFinalizedQuery for DriftingRuntimeProvider {
    fn identity(
        &self,
    ) -> Result<HedgingBillingRuntimeAdapterIdentityV1, HedgingBillingExternalError> {
        Ok(HedgingBillingRuntimeAdapterIdentityV1 {
            handle: self.handle.clone(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn supplies_period_closes(&self) -> bool {
        true
    }

    fn finalized_head(
        &self,
    ) -> Result<HedgingBillingFinalizedCursorV1, HedgingBillingExternalError> {
        self.drift_after(DriftingProviderOperation::FinalizedQuery);
        Ok(cursor(10, FINALIZED_HASH, PERIOD_END))
    }

    fn query_finalized_page(
        &self,
        _position: HedgingBillingQueryPositionV1,
        _max_events: u32,
    ) -> Result<Option<HedgingBillingFinalizedEventPageV1>, HedgingBillingExternalError> {
        Ok(None)
    }

    fn query_finalized_period_close(
        &self,
        _period_end_unix: u64,
        _position: HedgingBillingQueryPositionV1,
    ) -> Result<Option<HedgingBillingFinalizedPeriodCloseV1>, HedgingBillingExternalError> {
        Ok(None)
    }
}

impl HedgingBillingJournalVerifier for DriftingRuntimeProvider {
    fn identity(
        &self,
    ) -> Result<HedgingBillingRuntimeAdapterIdentityV1, HedgingBillingExternalError> {
        Ok(HedgingBillingRuntimeAdapterIdentityV1 {
            handle: self.handle.clone(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn verify_page(
        &self,
        _chain_id: &ChainId,
        _previous: Option<HedgingBillingJournalCommitmentV1>,
        _page: &HedgingBillingFinalizedEventPageV1,
    ) -> Result<(), HedgingBillingExternalError> {
        self.drift_after(DriftingProviderOperation::JournalVerification);
        Ok(())
    }

    fn verify_period_close(
        &self,
        _chain_id: &ChainId,
        _close: &HedgingBillingFinalizedPeriodCloseV1,
    ) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn verify_epoch_transition(
        &self,
        _chain_id: &ChainId,
        _transition: &HedgingBillingEpochTransitionV1,
    ) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }
}

impl BillingStatementRuntimeSigner for DriftingRuntimeProvider {
    fn identity(&self) -> Result<BillingStatementSignerIdentityV1, HedgingBillingExternalError> {
        Ok(BillingStatementSignerIdentityV1 {
            provider_handle: self.handle.clone(),
            signer_id: "billing-hsm-1".to_owned(),
            public_key: statement_key().verifying_key().to_bytes(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn sign_digest(&self, digest: [u8; 32]) -> Result<[u8; 64], HedgingBillingExternalError> {
        let signature = statement_key().sign(&digest).to_bytes();
        self.drift_after(DriftingProviderOperation::StatementSigning);
        Ok(signature)
    }
}

impl BillingStatementPublisher for DriftingRuntimeProvider {
    fn identity(&self) -> Result<BillingStatementPublisherIdentityV1, HedgingBillingExternalError> {
        Ok(BillingStatementPublisherIdentityV1 {
            provider_handle: self.handle.clone(),
            publisher_id: "billing-publisher-1".to_owned(),
            route_id: "regional-gateway-1".to_owned(),
            public_key: publisher_key().verifying_key().to_bytes(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn publish(
        &self,
        _idempotency_key: [u8; 32],
        _signed_statement_digest: [u8; 32],
        _statement: &SignedGovernedBillingStatementV1,
    ) -> Result<BillingStatementPublicationReceiptV1, HedgingBillingExternalError> {
        self.drift_after(DriftingProviderOperation::StatementPublication);
        Err(HedgingBillingExternalError::Rejected)
    }

    fn lookup(
        &self,
        _statement_id: [u8; 32],
    ) -> Result<Option<BillingStatementAuthoritativePublicationV1>, HedgingBillingExternalError>
    {
        Ok(None)
    }
}

impl BillingStatementAcknowledgementAuthority for DriftingRuntimeProvider {
    fn identity(
        &self,
    ) -> Result<BillingStatementAcknowledgementAuthorityIdentityV1, HedgingBillingExternalError>
    {
        Ok(BillingStatementAcknowledgementAuthorityIdentityV1 {
            provider_handle: self.handle.clone(),
        })
    }

    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn verify(
        &self,
        _statement: &SignedGovernedBillingStatementV1,
        _acknowledgement: &BillingStatementAcknowledgementV1,
    ) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn record(
        &self,
        _statement: &SignedGovernedBillingStatementV1,
        acknowledgement: &BillingStatementAcknowledgementV1,
    ) -> Result<BillingStatementAcknowledgementV1, HedgingBillingExternalError> {
        self.drift_after(DriftingProviderOperation::AcknowledgementRecord);
        Ok(acknowledgement.clone())
    }

    fn lookup(
        &self,
        _statement_id: [u8; 32],
    ) -> Result<Option<BillingStatementAcknowledgementV1>, HedgingBillingExternalError> {
        Ok(None)
    }
}

impl HedgingBillingEpochWitnessStore for DriftingRuntimeProvider {
    fn check_readiness(&self) -> Result<(), HedgingBillingExternalError> {
        Ok(())
    }

    fn load_latest(
        &self,
    ) -> Result<Option<HedgingBillingEpochWitnessRecordV1>, HedgingBillingExternalError> {
        Ok(None)
    }

    fn load_epoch(
        &self,
        _epoch_sequence: u64,
    ) -> Result<Option<HedgingBillingEpochWitnessRecordV1>, HedgingBillingExternalError> {
        Ok(None)
    }

    fn compare_and_swap_latest(
        &self,
        _expected_revision: Option<[u8; 32]>,
        _next: &HedgingBillingEpochWitnessRecordV1,
    ) -> Result<(), HedgingBillingExternalError> {
        self.drift_after(DriftingProviderOperation::EpochWitnessCas);
        Ok(())
    }
}

fn qualified_drifting_provider(
    operation: DriftingProviderOperation,
) -> (
    Arc<DriftingRuntimeProvider>,
    QualifiedHedgingBillingRuntimeProviderV1<DriftingRuntimeProvider>,
) {
    let provider = Arc::new(DriftingRuntimeProvider::new(
        "billing.external.primary",
        operation,
    ));
    let qualified = QualifiedHedgingBillingRuntimeProviderV1::try_new(
        "billing.external.primary",
        TEST_PROVIDER_QUALIFICATION,
        Arc::clone(&provider),
    )
    .expect("initial provider qualification");
    (provider, qualified)
}

fn ready_service(
    root: &Path,
) -> (
    HedgingBillingService,
    HedgingFeedTrustPolicyV1,
    GovernedHedgingReferencePriceDecisionV1,
    TestRuntime,
) {
    let feed_policy = feed_policy();
    let reference = governed_reference(&feed_policy);
    let runtime = TestRuntime::new(false);
    let service = runtime
        .clone()
        .open(root, service_policy(), feed_policy.clone())
        .expect("initialize service");
    (service, feed_policy, reference, runtime)
}

fn settle_first_period(
    service: &HedgingBillingService,
    reference: &GovernedHedgingReferencePriceDecisionV1,
) -> HedgingBillingPeriodOutcomeV1 {
    let first = page(vec![event(1, "storage:event:1", "10")]);
    let close = period_close(reference, first.journal_commitment);
    settle_period(service, first, close)
}

fn settle_period(
    service: &HedgingBillingService,
    page: HedgingBillingFinalizedEventPageV1,
    close: HedgingBillingFinalizedPeriodCloseV1,
) -> HedgingBillingPeriodOutcomeV1 {
    service
        .ingest_finalized_page(&page)
        .expect("committed source page");
    let outcome = service
        .finalize_next_period(&close)
        .expect("committed close");
    service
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
            [0x74; 32],
            receipt.published_at_unix + 1,
            vec![0xAC],
        )
        .expect("authoritative acknowledgement");
    outcome
}

fn signed_statement_fixture() -> SignedGovernedBillingStatementV1 {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:qualification:1", "10")]);
    let close = period_close(&reference, first.journal_commitment);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    service
        .finalize_next_period(&close)
        .expect("committed close");
    service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign statement")
        .expect("signed statement")
}

#[test]
fn runtime_provider_handles_use_canonical_production_grammar() {
    for handle in [
        "hsm://sorafs/billing/statement-primary",
        "sealed://sorafs/billing/epoch-primary",
    ] {
        assert_eq!(
            validate_hedging_billing_runtime_provider_handle(handle, true),
            Ok(())
        );
    }
    for handle in [
        "hsm://sorafs/billing/operator@statement",
        "hsm://sorafs/billing/statement?token",
        "hsm://sorafs/billing/statement#fragment",
        "hsm://sorafs/billing/%73tatement",
        "hsm://sorafs/billing/statement\\primary",
    ] {
        assert_eq!(
            validate_hedging_billing_runtime_provider_handle(handle, true),
            Err(HedgingBillingRuntimeProviderQualificationErrorV1::InvalidConfiguredHandle)
        );
        assert_eq!(
            validate_hedging_billing_runtime_provider_handle(handle, false),
            Err(HedgingBillingRuntimeProviderQualificationErrorV1::InvalidProviderHandle)
        );
    }
    assert_eq!(
        validate_hedging_billing_runtime_provider_handle("hsm://sorafs/billing/dummy", true,),
        Err(HedgingBillingRuntimeProviderQualificationErrorV1::TestMarkedConfiguredHandle)
    );
    assert_eq!(
        validate_hedging_billing_runtime_provider_handle("hsm://sorafs/billing/dummy", false,),
        Err(HedgingBillingRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle)
    );
}

#[test]
fn provider_qualification_rejects_unsafe_substituted_and_stale_bindings() {
    let unsafe_provider =
        DriftingRuntimeProvider::new("billing.test.primary", DriftingProviderOperation::None);
    assert_eq!(
        qualify_hedging_billing_runtime_provider_v1(
            "billing.external.primary",
            TEST_PROVIDER_QUALIFICATION,
            &unsafe_provider,
        ),
        Err(HedgingBillingRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle)
    );

    let provider =
        DriftingRuntimeProvider::new("billing.external.primary", DriftingProviderOperation::None);
    assert_eq!(
        qualify_hedging_billing_runtime_provider_v1(
            "billing.external.secondary",
            TEST_PROVIDER_QUALIFICATION,
            &provider,
        ),
        Err(HedgingBillingRuntimeProviderQualificationErrorV1::SubstitutedProvider)
    );
    provider.set_qualification(HedgingBillingRuntimeProviderQualificationV1::new(
        2, [0xC2; 32],
    ));
    assert_eq!(
        qualify_hedging_billing_runtime_provider_v1(
            "billing.external.primary",
            TEST_PROVIDER_QUALIFICATION,
            &provider,
        ),
        Err(HedgingBillingRuntimeProviderQualificationErrorV1::QualificationMismatch)
    );
}

#[test]
fn provider_drift_before_an_operation_suppresses_the_call() {
    let (provider, qualified) = qualified_drifting_provider(DriftingProviderOperation::None);
    provider.set_qualification(HedgingBillingRuntimeProviderQualificationV1::new(
        2, [0xD2; 32],
    ));

    assert_eq!(
        HedgingBillingFinalizedQuery::finalized_head(&qualified),
        Err(HedgingBillingExternalError::Unavailable)
    );
    assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
}

#[test]
fn read_and_signing_drift_discards_provider_results() {
    let (query, qualified_query) =
        qualified_drifting_provider(DriftingProviderOperation::FinalizedQuery);
    assert_eq!(
        HedgingBillingFinalizedQuery::finalized_head(&qualified_query),
        Err(HedgingBillingExternalError::Unavailable)
    );
    assert_eq!(query.calls.load(Ordering::Relaxed), 1);

    let (verifier, qualified_verifier) =
        qualified_drifting_provider(DriftingProviderOperation::JournalVerification);
    assert_eq!(
        HedgingBillingJournalVerifier::verify_page(
            &qualified_verifier,
            &ChainId::from("hedging-billing-test-chain"),
            None,
            &page(Vec::new()),
        ),
        Err(HedgingBillingExternalError::Unavailable)
    );
    assert_eq!(verifier.calls.load(Ordering::Relaxed), 1);

    let (signer, qualified_signer) =
        qualified_drifting_provider(DriftingProviderOperation::StatementSigning);
    assert_eq!(
        BillingStatementRuntimeSigner::sign_digest(&qualified_signer, [0x7A; 32]),
        Err(HedgingBillingExternalError::Unavailable)
    );
    assert_eq!(signer.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn committing_provider_drift_requires_immutable_reconciliation() {
    let signed = signed_statement_fixture();

    let (publisher, qualified_publisher) =
        qualified_drifting_provider(DriftingProviderOperation::StatementPublication);
    assert_eq!(
        BillingStatementPublisher::publish(
            &qualified_publisher,
            signed.governed_statement.statement.statement_id,
            signed_statement_digest(&signed).expect("signed statement digest"),
            &signed,
        ),
        Err(HedgingBillingExternalError::Ambiguous)
    );
    assert_eq!(publisher.calls.load(Ordering::Relaxed), 1);

    let acknowledgement = BillingStatementAcknowledgementV1 {
        version: BILLING_STATEMENT_ACKNOWLEDGEMENT_VERSION_V1,
        statement_id: signed.governed_statement.statement.statement_id,
        account_digest: [0x81; 32],
        request_binding_digest: [0x82; 32],
        acknowledged_at_unix: signed.signed_at_unix.saturating_add(1),
        authentication_proof: vec![0x83],
        acknowledgement_id: [0x84; 32],
    };
    let (authority, qualified_authority) =
        qualified_drifting_provider(DriftingProviderOperation::AcknowledgementRecord);
    assert_eq!(
        BillingStatementAcknowledgementAuthority::record(
            &qualified_authority,
            &signed,
            &acknowledgement,
        ),
        Err(HedgingBillingExternalError::Ambiguous)
    );
    assert_eq!(authority.calls.load(Ordering::Relaxed), 1);

    let witness = HedgingBillingEpochWitnessRecordV1 {
        version: HEDGING_BILLING_EPOCH_WITNESS_RECORD_VERSION_V1,
        epoch_sequence: 1,
        transition_id: [0x85; 32],
        checkpoint_digest: [0x86; 32],
        checkpoint_bytes: vec![0x87],
        revision: [0x88; 32],
    };
    let (store, qualified_store) =
        qualified_drifting_provider(DriftingProviderOperation::EpochWitnessCas);
    assert_eq!(
        HedgingBillingEpochWitnessStore::compare_and_swap_latest(&qualified_store, None, &witness,),
        Err(HedgingBillingExternalError::Ambiguous)
    );
    assert_eq!(store.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn finalized_query_reconciliation_is_bounded_and_stops_on_empty_progress() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, _reference, _) = ready_service(root.path());
    let first_query = TestFinalizedQuery::new(vec![
        Some(page(vec![event(1, "storage:event:1", "10")])),
        Some(page(vec![event(2, "storage:event:2", "2")])),
    ]);
    let first_head = first_query.finalized_head().expect("first query head");

    assert!(matches!(
        service.reconcile_finalized_query(&first_query, 0, first_head),
        Err(HedgingBillingServiceError::InvalidQueryBound)
    ));
    assert!(matches!(
        service.reconcile_finalized_query(
            &first_query,
            HEDGING_BILLING_MAX_PAGES_PER_SCAN_V1 + 1,
            first_head,
        ),
        Err(HedgingBillingServiceError::InvalidQueryBound)
    ));
    assert_eq!(first_query.calls.load(Ordering::Relaxed), 0);

    let first = service
        .reconcile_finalized_query(&first_query, 1, first_head)
        .expect("bounded first scan");
    assert_eq!(
        first,
        HedgingBillingReconcileOutcomeV1 {
            pages_applied: 1,
            events_applied: 1,
            next_sequence: 2,
            finalized_cursor: Some(
                page(vec![event(1, "storage:event:1", "10")])
                    .journal_commitment
                    .finalized_cursor,
            ),
        }
    );
    assert_eq!(first_query.calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        first_query
            .requested_max_events
            .lock()
            .expect("requested max-events state")
            .as_slice(),
        &[service_policy().max_events_per_page]
    );

    let finality_only_cursor = cursor(12, [0xB2; 32], PERIOD_END + 2);
    let first_commitment = page(vec![event(1, "storage:event:1", "10")]).journal_commitment;
    let finality_only_page = HedgingBillingFinalizedEventPageV1 {
        version: HEDGING_BILLING_FINALIZED_PAGE_VERSION_V1,
        chain_id: ChainId::from("hedging-billing-test-chain"),
        start_sequence: 2,
        next_sequence: 2,
        journal_commitment: HedgingBillingJournalCommitmentV1 {
            version: HEDGING_BILLING_JOURNAL_COMMITMENT_VERSION_V1,
            finalized_cursor: finality_only_cursor,
            journal_next_sequence: 2,
            journal_root: first_commitment.journal_root,
        },
        append_proof: vec![0xA5],
        inclusion_proof: vec![0xB6],
        events: Vec::new(),
    };
    let empty_query = TestFinalizedQuery::new(vec![
        Some(finality_only_page.clone()),
        Some(finality_only_page),
    ]);
    let empty_head = empty_query.finalized_head().expect("empty query head");
    let empty = service
        .reconcile_finalized_query(&empty_query, 10, empty_head)
        .expect("finality-only scan");
    assert_eq!(
        empty,
        HedgingBillingReconcileOutcomeV1 {
            pages_applied: 1,
            events_applied: 0,
            next_sequence: 2,
            finalized_cursor: Some(finality_only_cursor),
        }
    );
    assert_eq!(
        empty_query.calls.load(Ordering::Relaxed),
        1,
        "a finality-only page must terminate the scan"
    );
    assert_eq!(
        empty_query
            .positions
            .lock()
            .expect("query-position state")
            .as_slice(),
        &[HedgingBillingQueryPositionV1 {
            next_sequence: 2,
            journal_commitment: Some(first_commitment),
        }]
    );
    assert_eq!(
        service
            .reconcile_finalized_query(&empty_query, 10, empty_head)
            .expect("exact finality-only replay"),
        HedgingBillingReconcileOutcomeV1 {
            pages_applied: 0,
            events_applied: 0,
            next_sequence: 2,
            finalized_cursor: Some(finality_only_cursor),
        }
    );
    assert_eq!(empty_query.calls.load(Ordering::Relaxed), 2);

    let bounded_root = tempfile::tempdir().expect("bounded state root");
    let (bounded_service, ..) = ready_service(bounded_root.path());
    let beyond_head_query =
        TestFinalizedQuery::new(vec![Some(page(vec![event(1, "storage:beyond-head", "1")]))]);
    let query_head = beyond_head_query
        .finalized_head()
        .expect("beyond-head query cursor");
    let earlier_head = HedgingBillingFinalizedCursorV1 {
        height: query_head.height - 1,
        block_hash: [0x31; 32],
        finalized_at_unix: query_head.finalized_at_unix - 1,
    };
    assert_eq!(
        bounded_service
            .reconcile_finalized_query(&beyond_head_query, 1, earlier_head)
            .expect_err("a page beyond the authenticated scan head must fail before ingest"),
        HedgingBillingServiceError::FinalizedForkOrRollback
    );
    assert_eq!(
        bounded_service
            .query_position()
            .expect("unchanged bounded query position")
            .next_sequence,
        1
    );
}

#[test]
fn committed_accrual_to_acknowledgement_survives_restart() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, reference, runtime) = ready_service(root.path());
    let first_page = page(vec![event(1, "storage:event:1", "10")]);
    assert_eq!(
        service
            .ingest_finalized_page(&first_page)
            .expect("ingest page"),
        HedgingBillingIngestOutcomeV1::Applied {
            event_count: 1,
            next_sequence: 2,
        }
    );
    assert_eq!(
        service
            .ingest_finalized_page(&first_page)
            .expect("exact replay"),
        HedgingBillingIngestOutcomeV1::Replay { next_sequence: 2 }
    );
    let close = period_close(&reference, first_page.journal_commitment);
    let period = service
        .finalize_next_period(&close)
        .expect("finalize period");
    assert_eq!(period.statement_ids.len(), 1);
    assert_eq!(
        service
            .finalize_next_period(&close)
            .expect("idempotent close replay"),
        period
    );
    assert!(
        !period
            .hedge_intent
            .as_ref()
            .expect("hedge intent")
            .automatic_execution
    );
    assert_eq!(
        period
            .hedge_intent
            .as_ref()
            .expect("hedge intent")
            .disposition,
        HedgeIntentDispositionV1::Executable
    );

    let signer = TestSigner::valid();
    let signed = service
        .sign_next_statement(&signer)
        .expect("sign statement")
        .expect("ready statement");
    assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        signed.signed_at_unix,
        close.journal_commitment.finalized_cursor.finalized_at_unix
    );
    signed
        .verify(&service_policy(), &feed_policy, &close)
        .expect("signed statement verifies");

    let receipt = service
        .publish_next_statement()
        .expect("publish statement")
        .expect("publication receipt");
    assert_eq!(receipt.statement_id, period.statement_ids[0]);
    let mut forged_receipt = receipt.clone();
    forged_receipt.signature[0] ^= 0x80;
    assert!(matches!(
        forged_receipt.validate(&signed, &service_policy().statement_publisher),
        Err(HedgingBillingServiceError::InvalidPublicationReceipt)
    ));
    let mut terminal_timestamp_receipt = receipt.clone();
    terminal_timestamp_receipt.published_at_unix = u64::MAX;
    assert!(matches!(
        terminal_timestamp_receipt.validate(&signed, &service_policy().statement_publisher),
        Err(HedgingBillingServiceError::InvalidPublicationReceipt)
    ));
    assert!(matches!(
        service.acknowledge_statement(
            receipt.statement_id,
            &primary_account_bytes(),
            [0x6F; 32],
            u64::MAX,
            vec![0xAC],
        ),
        Err(HedgingBillingServiceError::InvalidAcknowledgement)
    ));
    assert!(matches!(
        service.acknowledge_statement(
            receipt.statement_id,
            &primary_account_bytes(),
            [0x70; 32],
            receipt.published_at_unix + 1,
            vec![0xAD],
        ),
        Err(HedgingBillingServiceError::External(
            HedgingBillingExternalError::Rejected
        ))
    ));
    assert_eq!(
        service
            .statement_delivery_projections()
            .expect("delivery projection after rejected acknowledgement")[0]
            .status,
        BillingStatementDeliveryStatusV1::Published
    );
    let acknowledgement = service
        .acknowledge_statement(
            receipt.statement_id,
            &primary_account_bytes(),
            [0x71; 32],
            receipt.published_at_unix + 1,
            vec![0xAC],
        )
        .expect("acknowledge");
    assert_eq!(acknowledgement.statement_id, receipt.statement_id);
    assert_eq!(
        service
            .acknowledge_statement(
                receipt.statement_id,
                &primary_account_bytes(),
                [0x71; 32],
                receipt.published_at_unix + 30,
                vec![0xAC],
            )
            .expect("idempotent acknowledgement retry"),
        acknowledgement
    );
    drop(service);

    let restored = runtime
        .open(root.path(), service_policy(), feed_policy)
        .expect("restore service");
    assert_eq!(
        restored
            .statement_delivery_projections()
            .expect("delivery projections")[0]
            .status,
        BillingStatementDeliveryStatusV1::Acknowledged
    );
    assert_eq!(
        restored
            .published_statement(receipt.statement_id)
            .expect("published statement"),
        signed
    );
}

#[test]
fn checkpoint_rejects_omitted_intent_and_acknowledgement_substitution() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, reference, _) = ready_service(root.path());
    let first_page = page(vec![event(1, "storage:event:1", "10")]);
    service.ingest_finalized_page(&first_page).expect("ingest");
    let close = period_close(&reference, first_page.journal_commitment);
    let period = service.finalize_next_period(&close).expect("finalize");
    service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign");
    let receipt = service
        .publish_next_statement()
        .expect("publish")
        .expect("publication receipt");
    service
        .acknowledge_statement(
            receipt.statement_id,
            &primary_account_bytes(),
            [0x72; 32],
            receipt.published_at_unix + 1,
            vec![0xAC],
        )
        .expect("acknowledge");

    let checkpoint = service
        .state
        .lock()
        .expect("service state")
        .checkpoint
        .clone();
    assert_eq!(checkpoint.hedge_intents.len(), 1);
    assert_eq!(
        period.hedge_intent,
        checkpoint.hedge_intents.first().cloned()
    );

    let mut omitted_intent = checkpoint.clone();
    omitted_intent.hedge_intents.clear();
    assert!(matches!(
        omitted_intent.validate(&service_policy(), &feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));

    let mut substituted_acknowledgement = checkpoint;
    let acknowledgement = substituted_acknowledgement
        .acknowledgements
        .first_mut()
        .expect("retained acknowledgement");
    acknowledgement.account_digest = [0x99; 32];
    acknowledgement.acknowledgement_id =
        acknowledgement_digest(acknowledgement).expect("acknowledgement digest");
    assert!(matches!(
        substituted_acknowledgement.validate(&service_policy(), &feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));
}

#[test]
fn finalized_forks_gaps_semantic_replay_and_late_events_fail_closed() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let first_page = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first_page)
        .expect("ingest first");

    let mut gap = page(vec![event(3, "storage:event:3", "1")]);
    gap.start_sequence = 3;
    gap.next_sequence = 4;
    assert!(matches!(
        service.ingest_finalized_page(&gap),
        Err(HedgingBillingServiceError::FinalizedSequenceGap)
    ));

    let mut fork = HedgingBillingFinalizedEventPageV1 {
        version: HEDGING_BILLING_FINALIZED_PAGE_VERSION_V1,
        chain_id: service_policy().chain_id,
        start_sequence: 2,
        next_sequence: 2,
        journal_commitment: first_page.journal_commitment,
        append_proof: vec![0xA5],
        inclusion_proof: vec![0xB6],
        events: Vec::new(),
    };
    fork.journal_commitment.finalized_cursor.block_hash = [0xB2; 32];
    assert!(matches!(
        service.ingest_finalized_page(&fork),
        Err(HedgingBillingServiceError::FinalizedForkOrRollback)
    ));

    let mut duplicate_event = event(2, "storage:event:1", "10");
    duplicate_event.account_id = account_bytes(0x92);
    let duplicate = page(vec![duplicate_event]);
    assert!(matches!(
        service.ingest_finalized_page(&duplicate),
        Err(HedgingBillingServiceError::DuplicateBillingSource)
    ));
    service
        .finalize_next_period(&period_close(&reference, first_page.journal_commitment))
        .expect("finalize");
    let mut late = event(2, "storage:event:2", "1");
    late.occurred_at_unix = PERIOD_END - 1;
    assert!(matches!(
        service.ingest_finalized_page(&page(vec![late])),
        Err(HedgingBillingServiceError::LateFinalizedEvent)
    ));
}

#[test]
fn incomplete_consensus_tail_cannot_close_or_sign() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let mut incomplete = page(vec![event(1, "storage:event:1", "10")]);
    incomplete.journal_commitment.journal_next_sequence = 3;
    incomplete.journal_commitment.journal_root = [3; 32];
    service
        .ingest_finalized_page(&incomplete)
        .expect("authenticated prefix page");
    let close = period_close(&reference, incomplete.journal_commitment);
    assert!(matches!(
        service.finalize_next_period(&close),
        Err(HedgingBillingServiceError::InvalidPeriodClose)
    ));
    assert!(
        service
            .statement_delivery_projections()
            .expect("no statements")
            .is_empty()
    );
    assert!(
        service
            .sign_next_statement(&TestSigner::valid())
            .expect("no signable work")
            .is_none()
    );
}

#[test]
fn governed_overflow_projection_never_blocks_billing_close() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:overflow", "101")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let outcome = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("overflow must not block billing closure");
    assert_eq!(outcome.statement_ids.len(), 1);
    let intent = outcome
        .hedge_intent
        .expect("explicit governed overflow projection");
    assert_eq!(
        intent.disposition,
        HedgeIntentDispositionV1::GovernedOverflow
    );
    assert_eq!(intent.xor_amount, xor("101"));
    assert!(!intent.automatic_execution);
    let adapter = TestExecutionAdapter::new();
    assert!(matches!(
        service.submit_authorized_hedge_intent(
            &execution_policy(),
            &execution_authorization(&intent),
            &adapter,
        ),
        Err(HedgingBillingServiceError::InvalidHedgeExecutionAuthorization)
    ));
    assert_eq!(adapter.submit_calls.load(Ordering::Relaxed), 0);
}

#[test]
fn policy_reserves_acknowledgement_capacity_for_every_statement() {
    let mut policy = service_policy();
    policy.max_acknowledgements = policy.max_statements - 1;
    assert!(matches!(
        policy.validate(),
        Err(HedgingBillingServiceError::InvalidPolicy)
    ));
}

#[test]
fn retained_history_bound_requires_an_authenticated_epoch_transition() {
    let root = tempfile::tempdir().expect("state root");
    let feed_policy = feed_policy();
    let mut policy = service_policy();
    policy.max_retained_source_pages = 1;
    let service = TestRuntime::new(false)
        .open(root.path(), policy, feed_policy)
        .expect("initialize bounded service");
    service
        .ingest_finalized_page(&page(vec![event(1, "storage:event:1", "10")]))
        .expect("first retained page");
    assert!(matches!(
        service.ingest_finalized_page(&page(vec![event(2, "storage:event:2", "2")])),
        Err(HedgingBillingServiceError::ResourceExhausted)
    ));
}

#[test]
fn policy_rotation_is_fail_closed_without_a_governed_checkpoint_transition() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, _reference, _) = ready_service(root.path());
    service
        .ingest_finalized_page(&page(vec![event(1, "storage:event:1", "10")]))
        .expect("committed source page");
    let checkpoint = service
        .state
        .lock()
        .expect("service state")
        .checkpoint
        .clone();
    let mut rotated = service_policy();
    let rotated_key = SigningKey::from_bytes(&[0x24; 32]);
    rotated.statement_signer.signer_id = "billing-hsm-2".to_owned();
    rotated.statement_signer.public_key = rotated_key.verifying_key().to_bytes();
    assert!(matches!(
        checkpoint.validate(&rotated, &feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));

    let mut rotated_feed_policy = feed_policy;
    rotated_feed_policy.policy_id = [0x32; 32];
    let mut feed_rotated_service_policy = service_policy();
    feed_rotated_service_policy.feed_trust_policy_digest = rotated_feed_policy
        .canonical_digest()
        .expect("rotated feed policy digest");
    assert!(matches!(
        checkpoint.validate(&feed_rotated_service_policy, &rotated_feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));
}

#[test]
fn non_genesis_policy_cannot_bootstrap_without_a_sealed_predecessor() {
    let root = tempfile::tempdir().expect("state root");
    let (next_policy, next_feed_policy) = rotated_policies();
    assert!(matches!(
        TestRuntime::new(false).open(root.path(), next_policy, next_feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));
}

#[test]
fn authenticated_epoch_transition_compacts_rotates_and_reopens_after_local_rename() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    let outcome = service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("authenticated epoch transition");
    assert_eq!(outcome.epoch_sequence, 1);
    assert_eq!(outcome.transition.compacted_counts.statements, 1);
    assert_eq!(outcome.transition.compacted_counts.acknowledgements, 1);
    assert_eq!(
        runtime
            .verifier
            .load_epoch(1)
            .expect("witness lookup")
            .expect("epoch witness")
            .transition_id,
        outcome.transition.transition_id
    );

    let restored = runtime
        .open(root.path(), next_policy, next_feed_policy)
        .expect("open rotated epoch");
    assert!(
        restored
            .statement_delivery_projections()
            .expect("active delivery state")
            .is_empty()
    );
    assert!(restored.hedge_intents().expect("active intents").is_empty());
    let checkpoint = restored
        .state
        .lock()
        .expect("service state")
        .checkpoint
        .clone();
    assert_eq!(checkpoint.epoch_sequence, 1);
    assert_eq!(checkpoint.compacted_account_bases.len(), 1);
    assert!(checkpoint.source_pages.is_empty());
    assert!(checkpoint.period_closes.is_empty());

    let mut next_event = event(2, "storage:event:2", "2");
    next_event.occurred_at_unix = PERIOD_END + 1;
    next_event.block_height = 12;
    next_event.block_hash = [12; 32];
    restored
        .ingest_finalized_page(&page(vec![next_event]))
        .expect("new epoch reuses released source-page capacity");
}

#[test]
fn epoch_transition_retains_latest_chronological_account_base() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, first_reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &first_reference);

    let second_period_end = PERIOD_END + PERIOD_SECS;
    let mut second_event = event(2, "storage:event:2", "2");
    second_event.occurred_at_unix = PERIOD_END + 100;
    second_event.block_height = 12;
    second_event.block_hash = [12; 32];
    let mut second_page = page(vec![second_event]);
    second_page
        .journal_commitment
        .finalized_cursor
        .finalized_at_unix = second_period_end;
    let second_reference = governed_reference_at(&feed_policy, second_period_end);
    let second_close = period_close_at(
        &service_policy(),
        &second_reference,
        second_page.journal_commitment,
        second_period_end,
    );
    let second_outcome = settle_period(&service, second_page, second_close);

    let (next_policy, next_feed_policy) = rotated_policies();
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("compact two settled periods");
    let restored = runtime
        .open(root.path(), next_policy, next_feed_policy)
        .expect("open compacted epoch");
    let checkpoint = restored
        .state
        .lock()
        .expect("service state")
        .checkpoint
        .clone();
    assert_eq!(checkpoint.compacted_account_bases.len(), 1);
    assert_eq!(
        checkpoint.compacted_account_bases[0]
            .statement
            .period_end_unix,
        second_period_end
    );
    assert_eq!(
        checkpoint.compacted_account_bases[0].statement.statement_id,
        second_outcome.statement_ids[0]
    );
}

#[test]
fn epoch_transition_releases_capacity_at_the_configured_hard_limit() {
    let root = tempfile::tempdir().expect("state root");
    let feed_policy = feed_policy();
    let reference = governed_reference(&feed_policy);
    let mut policy = service_policy();
    policy.max_retained_source_pages = 1;
    let runtime = TestRuntime::new(false);
    let service = runtime
        .clone()
        .open(root.path(), policy.clone(), feed_policy)
        .expect("initialize bounded service");
    let first = page(vec![event(1, "storage:event:1", "10")]);
    let first_close = period_close_at(&policy, &reference, first.journal_commitment, PERIOD_END);
    settle_period(&service, first, first_close);

    let (mut next_policy, next_feed_policy) = rotated_policies();
    next_policy.max_retained_source_pages = 1;
    next_policy.predecessor_policy_digest =
        Some(policy.canonical_digest().expect("bounded policy digest"));
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("authenticated compaction at capacity");
    let restored = runtime
        .open(root.path(), next_policy, next_feed_policy)
        .expect("open bounded successor");
    let mut next_event = event(2, "storage:event:2", "2");
    next_event.occurred_at_unix = PERIOD_END + 1;
    next_event.block_height = 12;
    next_event.block_hash = [12; 32];
    restored
        .ingest_finalized_page(&page(vec![next_event]))
        .expect("released capacity accepts the next authenticated page");
}

#[test]
fn epoch_transition_rejects_unsettled_state_before_witness_write() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source");
    service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("close");
    let (next_policy, next_feed_policy) = rotated_policies();
    assert!(matches!(
        service.transition_epoch(
            next_policy,
            next_feed_policy,
            vec![0xD8],
            &TestSigner::transition(),
        ),
        Err(HedgingBillingServiceError::UnsettledEpochTransition)
    ));
    assert!(
        runtime
            .verifier
            .load_latest()
            .expect("witness lookup")
            .is_none()
    );
}

#[test]
fn epoch_transition_rejects_oversized_proof_before_signing_or_witness_write() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    let signer = TestSigner::transition();
    assert!(matches!(
        service.transition_epoch(
            next_policy,
            next_feed_policy,
            vec![0; HEDGING_BILLING_CONSENSUS_PROOF_MAX_BYTES_V1 + 1],
            &signer,
        ),
        Err(HedgingBillingServiceError::InvalidEpochTransition)
    ));
    assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 0);
    assert_eq!(runtime.verifier.transition_calls.load(Ordering::Relaxed), 0);
    assert!(
        runtime
            .verifier
            .load_latest()
            .expect("witness lookup")
            .is_none()
    );
}

#[test]
fn sealed_epoch_witness_recovers_crash_before_local_checkpoint_rename() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let old_checkpoint_bytes = service
        .store
        .load_bytes()
        .expect("load old checkpoint")
        .0
        .expect("old checkpoint bytes");
    let (next_policy, next_feed_policy) = rotated_policies();
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("seal and install transition");

    let raw_store = AtomicCheckpointStore::new(
        root.path(),
        HEDGING_BILLING_CHECKPOINT_FILE_NAME_V1,
        HEDGING_BILLING_LOCK_FILE_NAME_V1,
        next_policy.checkpoint_max_bytes,
    )
    .expect("open raw checkpoint store");
    let current_fingerprint = raw_store
        .load_bytes()
        .expect("load transitioned checkpoint")
        .1;
    raw_store
        .commit_bytes(&old_checkpoint_bytes, current_fingerprint)
        .expect("simulate crash before local rename");
    drop(raw_store);

    let restored = runtime
        .open(root.path(), next_policy, next_feed_policy)
        .expect("recover exact sealed transition checkpoint");
    assert_eq!(
        restored
            .state
            .lock()
            .expect("service state")
            .checkpoint
            .epoch_sequence,
        1
    );
}

#[test]
fn epoch_witness_tamper_and_rollback_fail_closed() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("transition");
    {
        let mut records = runtime
            .verifier
            .witness_records
            .lock()
            .expect("epoch witness state");
        records.get_mut(&1).expect("epoch witness").checkpoint_bytes[0] ^= 0x80;
    }
    assert!(matches!(
        runtime
            .clone()
            .open(root.path(), next_policy.clone(), next_feed_policy.clone(),),
        Err(HedgingBillingServiceError::InvalidEpochWitness)
    ));
    runtime
        .verifier
        .witness_records
        .lock()
        .expect("epoch witness state")
        .clear();
    assert!(matches!(
        runtime.open(root.path(), next_policy, next_feed_policy),
        Err(HedgingBillingServiceError::EpochWitnessRollback)
    ));
}

#[test]
fn epoch_witness_has_one_bounded_canonical_persistence_format() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy,
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("transition");
    let record = runtime
        .verifier
        .witness_records
        .lock()
        .expect("epoch witness state")
        .get(&1)
        .expect("epoch witness")
        .clone();
    let bytes = record
        .to_canonical_bytes(next_policy.checkpoint_max_bytes)
        .expect("canonical witness bytes");
    assert_eq!(
        HedgingBillingEpochWitnessRecordV1::from_canonical_bytes(
            &bytes,
            next_policy.checkpoint_max_bytes,
        )
        .expect("decode canonical witness"),
        record
    );

    let mut substituted = record;
    substituted.revision[0] ^= 0x80;
    let substituted_bytes = norito::to_bytes(&substituted).expect("substituted bytes");
    assert!(matches!(
        HedgingBillingEpochWitnessRecordV1::from_canonical_bytes(
            &substituted_bytes,
            next_policy.checkpoint_max_bytes,
        ),
        Err(HedgingBillingServiceError::InvalidEpochWitness)
    ));
}

#[test]
fn service_policy_has_one_bounded_canonical_artifact_format() {
    let policy = service_policy();
    let bytes = policy.canonical_bytes().expect("canonical policy bytes");
    assert_eq!(
        HedgingBillingServicePolicyV1::from_canonical_bytes(&bytes)
            .expect("decode canonical policy"),
        policy
    );
    let mut trailing = bytes;
    trailing.push(0);
    assert!(matches!(
        HedgingBillingServicePolicyV1::from_canonical_bytes(&trailing),
        Err(HedgingBillingServiceError::InvalidPolicy)
    ));
}

#[test]
fn epoch_witness_rejects_valid_same_epoch_non_base_checkpoint_substitution() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    let outcome = service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("transition");
    let restored = runtime
        .clone()
        .open(root.path(), next_policy.clone(), next_feed_policy.clone())
        .expect("open successor");
    let mut next_event = event(2, "storage:event:2", "2");
    next_event.occurred_at_unix = PERIOD_END + 1;
    next_event.block_height = 12;
    next_event.block_hash = [12; 32];
    restored
        .ingest_finalized_page(&page(vec![next_event]))
        .expect("authenticated same-epoch progress");
    let progressed_bytes = {
        let guard = restored.state.lock().expect("service state");
        encode_checkpoint(&guard.checkpoint, &next_policy, &next_feed_policy)
            .expect("progressed checkpoint bytes")
    };
    runtime
        .verifier
        .witness_records
        .lock()
        .expect("epoch witness state")
        .insert(
            1,
            HedgingBillingEpochWitnessRecordV1::new(
                1,
                outcome.transition.transition_id,
                progressed_bytes,
            ),
        );
    drop(restored);

    assert!(matches!(
        runtime.open(root.path(), next_policy, next_feed_policy),
        Err(HedgingBillingServiceError::InvalidEpochWitness)
    ));
}

#[test]
fn skipped_epoch_and_immutable_archive_fork_fail_closed() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    settle_first_period(&service, &reference);
    let (next_policy, next_feed_policy) = rotated_policies();
    service
        .transition_epoch(
            next_policy.clone(),
            next_feed_policy.clone(),
            vec![0xD8],
            &TestSigner::transition(),
        )
        .expect("transition");

    {
        let mut records = runtime
            .verifier
            .witness_records
            .lock()
            .expect("epoch witness state");
        let mut skipped = records.get(&1).expect("epoch one witness").clone();
        skipped.epoch_sequence = 2;
        skipped.revision = epoch_witness_record_revision(&skipped);
        records.insert(2, skipped);
    }
    assert!(matches!(
        runtime
            .clone()
            .open(root.path(), next_policy.clone(), next_feed_policy.clone(),),
        Err(HedgingBillingServiceError::InvalidEpochWitness)
    ));

    runtime
        .verifier
        .witness_records
        .lock()
        .expect("epoch witness state")
        .remove(&2);
    runtime
        .verifier
        .witness_fork_on_epoch_lookup
        .store(true, Ordering::Relaxed);
    assert!(matches!(
        runtime.open(root.path(), next_policy, next_feed_policy),
        Err(HedgingBillingServiceError::EpochWitnessFork)
    ));
}

#[test]
fn rejected_journal_proof_does_not_advance_durable_state() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, _reference, runtime) = ready_service(root.path());
    runtime.verifier.reject_pages.store(true, Ordering::Relaxed);
    assert!(matches!(
        service.ingest_finalized_page(&page(vec![event(1, "storage:event:1", "10")])),
        Err(HedgingBillingServiceError::External(
            HedgingBillingExternalError::Rejected
        ))
    ));
    assert_eq!(
        service.query_position().expect("durable position"),
        HedgingBillingQueryPositionV1 {
            next_sequence: 1,
            journal_commitment: None,
        }
    );
}

#[test]
fn cross_page_position_rollback_is_rejected_atomically() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, _reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("first committed page");
    let mut reordered_event = event(2, "storage:event:2", "2");
    reordered_event.block_height = 9;
    reordered_event.block_hash = [9; 32];
    let reordered = page(vec![reordered_event]);
    assert!(matches!(
        service.ingest_finalized_page(&reordered),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));
    assert_eq!(
        service.query_position().expect("unchanged position"),
        HedgingBillingQueryPositionV1 {
            next_sequence: 2,
            journal_commitment: Some(first.journal_commitment),
        }
    );
}

#[test]
fn checkpoint_cannot_inject_a_ready_for_signing_statement() {
    let root = tempfile::tempdir().expect("state root");
    let (service, feed_policy, reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("committed period close");
    let injected = service
        .state
        .lock()
        .expect("service state")
        .checkpoint
        .statements[0]
        .clone();
    assert_eq!(
        injected.state,
        StoredStatementDeliveryStateV1::ReadyForSigning
    );
    let mut poisoned =
        HedgingBillingCheckpointV1::empty(&service_policy()).expect("empty checkpoint");
    poisoned.statements.push(injected);
    assert!(matches!(
        poisoned.validate(&service_policy(), &feed_policy),
        Err(HedgingBillingServiceError::InvalidCheckpoint)
    ));
}

#[test]
fn cross_peer_old_page_replay_is_exact_and_equivocation_safe() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, _reference, _) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    let second = page(vec![event(2, "storage:event:2", "2")]);
    service
        .ingest_finalized_page(&first)
        .expect("ingest first peer page");
    service
        .ingest_finalized_page(&second)
        .expect("ingest second peer page");
    assert_eq!(
        service
            .ingest_finalized_page(&first)
            .expect("old exact cross-peer replay"),
        HedgingBillingIngestOutcomeV1::Replay { next_sequence: 3 }
    );

    let forged = page(vec![event(1, "storage:event:1", "11")]);
    assert!(matches!(
        service.ingest_finalized_page(&forged),
        Err(HedgingBillingServiceError::FinalizedEventEquivocation)
    ));
}

#[test]
fn invalid_hsm_output_is_not_persisted_or_published() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, _) = ready_service(root.path());
    let first_page = page(vec![event(1, "storage:event:1", "10")]);
    service.ingest_finalized_page(&first_page).expect("ingest");
    service
        .finalize_next_period(&period_close(&reference, first_page.journal_commitment))
        .expect("finalize");
    let signer = TestSigner::valid();
    signer.corrupt.store(true, Ordering::Relaxed);
    assert!(matches!(
        service.sign_next_statement(&signer),
        Err(HedgingBillingServiceError::InvalidSignedStatement)
    ));
    assert_eq!(
        service
            .statement_delivery_projections()
            .expect("projection")[0]
            .status,
        BillingStatementDeliveryStatusV1::ReadyForSigning
    );
    assert!(
        service
            .publish_next_statement()
            .expect("no publishable work")
            .is_none()
    );
}

#[test]
fn ambiguous_publication_requires_authoritative_lookup() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    let first_page = page(vec![event(1, "storage:event:1", "10")]);
    service.ingest_finalized_page(&first_page).expect("ingest");
    let outcome = service
        .finalize_next_period(&period_close(&reference, first_page.journal_commitment))
        .expect("finalize");
    service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign");
    runtime
        .publisher
        .ambiguous_once
        .store(true, Ordering::Relaxed);
    assert!(matches!(
        service.publish_next_statement(),
        Err(HedgingBillingServiceError::External(
            HedgingBillingExternalError::Ambiguous
        ))
    ));
    assert_eq!(
        service
            .statement_delivery_projections()
            .expect("projection")[0]
            .status,
        BillingStatementDeliveryStatusV1::PublicationAmbiguous
    );
    let receipt = service
        .reconcile_ambiguous_publication(outcome.statement_ids[0])
        .expect("reconcile")
        .expect("sink receipt");
    assert_eq!(receipt.statement_id, outcome.statement_ids[0]);
}

#[test]
fn publisher_lookup_prevents_duplicate_write_after_local_rollback() {
    let root = tempfile::tempdir().expect("state root");
    let (service, _feed_policy, reference, runtime) = ready_service(root.path());
    let first = page(vec![event(1, "storage:event:1", "10")]);
    service
        .ingest_finalized_page(&first)
        .expect("committed source page");
    let outcome = service
        .finalize_next_period(&period_close(&reference, first.journal_commitment))
        .expect("committed close");
    service
        .sign_next_statement(&TestSigner::valid())
        .expect("sign")
        .expect("signed statement");
    let receipt = service
        .publish_next_statement()
        .expect("publish")
        .expect("publication receipt");
    assert_eq!(runtime.publisher.publish_calls.load(Ordering::Relaxed), 1);

    {
        let mut guard = service.state.lock().expect("service state");
        let record = find_statement_mut(&mut guard.checkpoint, outcome.statement_ids[0])
            .expect("retained statement");
        record.state = StoredStatementDeliveryStateV1::ReadyForPublication;
        record.publication_receipt = None;
    }
    assert_eq!(
        service
            .publish_next_statement()
            .expect("authoritative preflight lookup")
            .expect("reconciled receipt"),
        receipt
    );
    assert_eq!(
        runtime.publisher.publish_calls.load(Ordering::Relaxed),
        1,
        "authoritative lookup must prevent a second external write"
    );
}
