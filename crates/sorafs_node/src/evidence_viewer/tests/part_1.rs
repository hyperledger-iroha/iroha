use std::{
    collections::VecDeque,
    fs,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

use ed25519_dalek::{Signer as _, SigningKey};
use tempfile::TempDir;

use super::*;
use crate::{
    ModerationQuarantineKeyOperationErrorV1, ModerationQuarantineKeyProviderQualificationV1,
    ModerationQuarantineKeyProviderReadinessErrorV1, ModerationQuarantineKeyWrapper,
    ModerationQuarantineObjectInput, ModerationScreeningInput, ModerationScreeningVerdict,
    config::StorageConfig,
};

const CASE_ID: &str = "case-1";
const ROUND_ID: &str = "round-1";
const JUROR_ACCOUNT: &str = "juror@review.example";
const LEGAL_ACCOUNT: &str = "legal@review.example";
const REVIEW_PURPOSE: &str = "appeal evidence review";
const BASE_UNIX_MS: u64 = 1_800_000_100_000;
const MOCK_PROVIDER_SECRET: &str = "MOCK-PROVIDER-SECRET-MUST-NOT-LEAK";
const EVIDENCE_PAYLOAD: &[u8] = b"EVIDENCE-PAYLOAD-SECRET-MUST-NOT-LEAK";
const TEST_CHECKPOINT_STORE_HANDLE: &str = "sealed:prod-evidence-checkpoints";
const TEST_CHECKPOINT_STORE_QUALIFICATION: EvidenceViewerRuntimeProviderQualificationV1 =
    EvidenceViewerRuntimeProviderQualificationV1::new(1, [0xA5; 32]);
const TEST_COMPACTION_ARCHIVE_HANDLE: &str = "object-lock:prod-evidence-archive";
const TEST_COMPACTION_ARCHIVE_QUALIFICATION: EvidenceViewerRuntimeProviderQualificationV1 =
    EvidenceViewerRuntimeProviderQualificationV1::new(1, [0xA6; 32]);
const TEST_COMPACTION_ARCHIVE_ID: [u8; 32] = [0xA7; 32];
const TEST_COMPACTION_ARCHIVE_SIGNING_SEED: [u8; 32] = [0x52; 32];
const TEST_QUARANTINE_KEY_PROVIDER_HANDLE: &str = "kms://moderation/quarantine/primary";
const TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION: ModerationQuarantineKeyProviderQualificationV1 =
    ModerationQuarantineKeyProviderQualificationV1::new(1, [0x51; 32]);

fn test_quarantine_key_provider_config()
-> iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
    iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
        handle: TEST_QUARANTINE_KEY_PROVIDER_HANDLE.to_owned(),
        revision: TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION.revision(),
        policy_digest: TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION.policy_digest(),
    }
}

fn valid_config(public_key: [u8; 32]) -> EvidenceViewerConfigV1 {
    EvidenceViewerConfigV1 {
        checkpoint_path: PathBuf::from("/var/lib/iroha/sorafs/evidence-viewer.to"),
        checkpoint_max_bytes: 1_048_576,
        session_ttl_ms: EVIDENCE_VIEWER_MAX_SESSION_TTL_MS_V1,
        grant_ttl_ms: 60_000,
        challenge_ttl_ms: 120_000,
        max_range_bytes: 1_048_576,
        max_challenges: 16,
        max_sessions: 16,
        max_receipts: 64,
        max_idempotency_records: 64,
        retention_after_expiry_ms: 86_400_000,
        webauthn_rp_id: "review.example".to_owned(),
        webauthn_allowed_origins: vec!["https://review.example".to_owned()],
        webauthn_handle: "webauthn:prod-evidence-viewer".to_owned(),
        expected_webauthn_qualification: EvidenceViewerRuntimeProviderQualificationV1::new(
            1, [0xA1; 32],
        ),
        grant_handle: "kms:prod-evidence-grants".to_owned(),
        expected_grant_qualification: EvidenceViewerRuntimeProviderQualificationV1::new(
            1, [0xA2; 32],
        ),
        erasure_handle: "kms:prod-evidence-erasure".to_owned(),
        expected_erasure_qualification: EvidenceViewerRuntimeProviderQualificationV1::new(
            1, [0xA4; 32],
        ),
        compaction_archive_handle: TEST_COMPACTION_ARCHIVE_HANDLE.to_owned(),
        expected_compaction_archive_qualification: TEST_COMPACTION_ARCHIVE_QUALIFICATION,
        compaction_archive_id: TEST_COMPACTION_ARCHIVE_ID,
        compaction_archive_public_key: SigningKey::from_bytes(
            &TEST_COMPACTION_ARCHIVE_SIGNING_SEED,
        )
        .verifying_key()
        .to_bytes(),
        compaction_interval_ms: 60_000,
        compaction_max_records: 256,
        receipt_signer_handle: "pkcs11:prod-evidence-receipts".to_owned(),
        expected_receipt_signer_qualification: EvidenceViewerRuntimeProviderQualificationV1::new(
            1, [0xA3; 32],
        ),
        receipt_signer_public_key: public_key,
    }
}

#[derive(Clone)]
struct MockAuthorizationPolicy {
    evidence_digest: [u8; 32],
    policy_digest: [u8; 32],
    finalized_height: u64,
    finalized_block_hash: [u8; 32],
    finalized_at_unix_ms: u64,
    allowed: BTreeSet<(String, EvidenceViewerRoleV1)>,
}

struct MockAuthorizationReader {
    policy: Mutex<MockAuthorizationPolicy>,
}

impl fmt::Debug for MockAuthorizationReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockAuthorizationReader {
    fn new(evidence_digest: [u8; 32]) -> Self {
        Self {
            policy: Mutex::new(MockAuthorizationPolicy {
                evidence_digest,
                policy_digest: [0x91; 32],
                finalized_height: 77,
                finalized_block_hash: [0x92; 32],
                finalized_at_unix_ms: BASE_UNIX_MS - 1_000,
                allowed: BTreeSet::from([
                    (JUROR_ACCOUNT.to_owned(), EvidenceViewerRoleV1::Juror),
                    (LEGAL_ACCOUNT.to_owned(), EvidenceViewerRoleV1::Legal),
                ]),
            }),
        }
    }

    fn set_allowed(&self, account: &str, role: EvidenceViewerRoleV1, allowed: bool) {
        let mut policy = self.policy.lock().expect("authorization policy lock");
        if allowed {
            policy.allowed.insert((account.to_owned(), role));
        } else {
            policy.allowed.remove(&(account.to_owned(), role));
        }
    }

    fn set_policy_digest(&self, policy_digest: [u8; 32]) {
        self.policy
            .lock()
            .expect("authorization policy lock")
            .policy_digest = policy_digest;
    }

    fn set_finalized_anchor(
        &self,
        finalized_height: u64,
        finalized_block_hash: [u8; 32],
        finalized_at_unix_ms: u64,
    ) {
        let mut policy = self.policy.lock().expect("authorization policy lock");
        policy.finalized_height = finalized_height;
        policy.finalized_block_hash = finalized_block_hash;
        policy.finalized_at_unix_ms = finalized_at_unix_ms;
    }
}

impl EvidenceViewerFinalizedAuthorizationReaderV1 for MockAuthorizationReader {
    fn authorize(
        &self,
        case_id: &str,
        round_id: &str,
        viewer_account: &str,
        role: EvidenceViewerRoleV1,
        evidence_bundle_digest: [u8; 32],
    ) -> Result<EvidenceViewerFinalizedAuthorizationV1, EvidenceViewerAuthorizationErrorV1> {
        let policy = self
            .policy
            .lock()
            .map_err(|_| EvidenceViewerAuthorizationErrorV1::Unavailable)?
            .clone();
        if case_id != CASE_ID
            || round_id != ROUND_ID
            || evidence_bundle_digest != policy.evidence_digest
            || !policy.allowed.contains(&(viewer_account.to_owned(), role))
        {
            return Err(EvidenceViewerAuthorizationErrorV1::Denied);
        }
        Ok(EvidenceViewerFinalizedAuthorizationV1 {
            case_id: case_id.to_owned(),
            round_id: round_id.to_owned(),
            viewer_account: viewer_account.to_owned(),
            role,
            evidence_bundle_digest,
            policy_digest: policy.policy_digest,
            finalized_height: policy.finalized_height,
            finalized_block_hash: policy.finalized_block_hash,
            finalized_at_unix_ms: policy.finalized_at_unix_ms,
        })
    }
}

#[derive(Clone)]
struct MockChallenge {
    binding_digest: [u8; 32],
    expires_at_unix_ms: u64,
    consumed: bool,
}

struct MockProviderQualification {
    revision: AtomicU64,
    policy_digest: Mutex<[u8; 32]>,
    failure: Mutex<Option<EvidenceViewerRuntimeProviderReadinessErrorV1>>,
    policy_drift_after_operation: Mutex<Option<[u8; 32]>>,
}

impl MockProviderQualification {
    fn new(policy_byte: u8) -> Self {
        Self {
            revision: AtomicU64::new(1),
            policy_digest: Mutex::new([policy_byte; 32]),
            failure: Mutex::new(None),
            policy_drift_after_operation: Mutex::new(None),
        }
    }

    fn observe(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        if let Some(error) = self
            .failure
            .lock()
            .map_err(|_| EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable)?
            .as_ref()
            .copied()
        {
            return Err(error);
        }
        let policy_digest = *self
            .policy_digest
            .lock()
            .map_err(|_| EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable)?;
        Ok(EvidenceViewerRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::SeqCst),
            policy_digest,
        ))
    }

    fn set_revision(&self, revision: u64) {
        self.revision.store(revision, Ordering::SeqCst);
    }

    fn set_policy_digest(&self, policy_digest: [u8; 32]) {
        *self
            .policy_digest
            .lock()
            .expect("provider qualification policy lock") = policy_digest;
    }

    fn set_failure(&self, failure: Option<EvidenceViewerRuntimeProviderReadinessErrorV1>) {
        *self
            .failure
            .lock()
            .expect("provider qualification failure lock") = failure;
    }

    fn drift_policy_after_next_operation(&self, policy_digest: [u8; 32]) {
        *self
            .policy_drift_after_operation
            .lock()
            .expect("provider qualification drift lock") = Some(policy_digest);
    }

    fn operation_guard(&self) -> MockProviderOperationGuard<'_> {
        MockProviderOperationGuard(self)
    }
}

struct MockProviderOperationGuard<'a>(&'a MockProviderQualification);

impl Drop for MockProviderOperationGuard<'_> {
    fn drop(&mut self) {
        if let Some(policy_digest) = self
            .0
            .policy_drift_after_operation
            .lock()
            .expect("provider qualification drift lock")
            .take()
        {
            self.0.set_policy_digest(policy_digest);
        }
    }
}

struct MockWebAuthn {
    handle: String,
    qualification: MockProviderQualification,
    sequence: AtomicU64,
    challenges: Mutex<BTreeMap<String, MockChallenge>>,
}

impl fmt::Debug for MockWebAuthn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockWebAuthn {
    fn new(handle: &str) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA1),
            sequence: AtomicU64::new(0),
            challenges: Mutex::new(BTreeMap::new()),
        }
    }

    fn issue_call_count(&self) -> u64 {
        self.sequence.load(Ordering::SeqCst)
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockWebAuthn {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerWebAuthnBoundaryV1 for MockWebAuthn {
    fn issue_challenge(
        &self,
        binding_digest: [u8; 32],
        expires_at_unix_ms: u64,
    ) -> Result<OpaqueEvidenceViewerSecretV1, EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let token = format!("webauthn-{}-{sequence}", hex::encode(binding_digest));
        self.challenges
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .insert(
                token.clone(),
                MockChallenge {
                    binding_digest,
                    expires_at_unix_ms,
                    consumed: false,
                },
            );
        OpaqueEvidenceViewerSecretV1::new(token)
    }

    fn verify_and_consume(
        &self,
        challenge: &str,
        assertion: &[u8],
        binding_digest: [u8; 32],
        rp_id: &str,
        allowed_origins: &[String],
        now_unix_ms: u64,
    ) -> Result<EvidenceViewerWebAuthnResultV1, EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        if !assertion.starts_with(b"valid-webauthn-assertion")
            || rp_id != "review.example"
            || allowed_origins.len() != 1
            || allowed_origins[0] != "https://review.example"
        {
            return Err(EvidenceViewerExternalErrorV1::Rejected);
        }
        let mut challenges = self
            .challenges
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
        let expected = challenges
            .get_mut(challenge)
            .ok_or(EvidenceViewerExternalErrorV1::Rejected)?;
        if expected.consumed
            || expected.binding_digest != binding_digest
            || now_unix_ms >= expected.expires_at_unix_ms
        {
            return Err(EvidenceViewerExternalErrorV1::Rejected);
        }
        expected.consumed = true;
        let mut transcript = blake3::Hasher::new();
        transcript.update(challenge.as_bytes());
        transcript.update(assertion);
        transcript.update(&binding_digest);
        Ok(EvidenceViewerWebAuthnResultV1 {
            attestation_digest: *transcript.finalize().as_bytes(),
            credential_id_digest: [0xA2; 32],
            authenticator_counter: 7,
        })
    }
}

struct MockGrantBoundary {
    handle: String,
    qualification: MockProviderQualification,
    sequence: AtomicU64,
    issued: Mutex<BTreeMap<String, EvidenceViewerGrantClaimsV1>>,
    revoked: Mutex<BTreeSet<[u8; 32]>>,
}

impl fmt::Debug for MockGrantBoundary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockGrantBoundary {
    fn new(handle: &str) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA2),
            sequence: AtomicU64::new(0),
            issued: Mutex::new(BTreeMap::new()),
            revoked: Mutex::new(BTreeSet::new()),
        }
    }

    fn was_revoked(&self, token: &str) -> bool {
        self.revoked
            .lock()
            .expect("grant revocation lock")
            .contains(blake3::hash(token.as_bytes()).as_bytes())
    }

    fn issued_tokens(&self) -> Vec<String> {
        self.issued
            .lock()
            .expect("issued grants lock")
            .keys()
            .cloned()
            .collect()
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockGrantBoundary {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerGrantBoundaryV1 for MockGrantBoundary {
    fn issue(
        &self,
        claims: &EvidenceViewerGrantClaimsV1,
    ) -> Result<OpaqueEvidenceViewerSecretV1, EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        let claims_bytes =
            norito::to_bytes(claims).map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let token = format!(
            "grant-{sequence}-{}",
            hex::encode(&blake3::hash(&claims_bytes).as_bytes()[..16])
        );
        self.issued
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .insert(token.clone(), claims.clone());
        OpaqueEvidenceViewerSecretV1::new(token)
    }

    fn verify(
        &self,
        token: &str,
        claims: &EvidenceViewerGrantClaimsV1,
        now_unix_ms: u64,
    ) -> Result<(), EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        if self
            .revoked
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .contains(blake3::hash(token.as_bytes()).as_bytes())
        {
            return Err(EvidenceViewerExternalErrorV1::Rejected);
        }
        let issued = self
            .issued
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
        if issued.get(token) != Some(claims)
            || now_unix_ms < claims.issued_at_unix_ms
            || now_unix_ms >= claims.expires_at_unix_ms
        {
            return Err(EvidenceViewerExternalErrorV1::Rejected);
        }
        Ok(())
    }

    fn revoke(&self, token_digest: [u8; 32]) -> Result<(), EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        self.revoked
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .insert(token_digest);
        Ok(())
    }
}

struct MockReceiptSigner {
    handle: String,
    qualification: MockProviderQualification,
    signing_key: SigningKey,
    corrupt_signatures: AtomicBool,
    public_key_calls: AtomicUsize,
    sign_calls: AtomicUsize,
}

impl fmt::Debug for MockReceiptSigner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockReceiptSigner {
    fn new(handle: &str, signing_key: SigningKey) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA3),
            signing_key,
            corrupt_signatures: AtomicBool::new(false),
            public_key_calls: AtomicUsize::new(0),
            sign_calls: AtomicUsize::new(0),
        }
    }

    fn set_corrupt_signatures(&self, corrupt: bool) {
        self.corrupt_signatures.store(corrupt, Ordering::SeqCst);
    }

    fn sign_call_count(&self) -> usize {
        self.sign_calls.load(Ordering::SeqCst)
    }

    fn public_key_call_count(&self) -> usize {
        self.public_key_calls.load(Ordering::SeqCst)
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockReceiptSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerReceiptSignerV1 for MockReceiptSigner {
    fn public_key(&self) -> [u8; 32] {
        let _operation = self.qualification.operation_guard();
        self.public_key_calls.fetch_add(1, Ordering::SeqCst);
        self.signing_key.verifying_key().to_bytes()
    }

    fn sign(&self, message: &[u8]) -> Result<[u8; 64], EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        self.sign_calls.fetch_add(1, Ordering::SeqCst);
        let mut signature = self.signing_key.sign(message).to_bytes();
        if self.corrupt_signatures.load(Ordering::SeqCst) {
            signature[0] ^= 1;
        }
        Ok(signature)
    }
}

type MockErasureCallV1 = ([u8; 32], [u8; 16], [u8; 16], [u8; 32]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockErasureInjectedResult {
    Pass,
    Unavailable,
    ZeroDigest,
    CommitThenUnavailable,
}

struct MockErasureBoundary {
    handle: String,
    qualification: MockProviderQualification,
    calls: Mutex<Vec<MockErasureCallV1>>,
    commits: Mutex<BTreeMap<[u8; 32], [u8; 32]>>,
    injected_results: Mutex<VecDeque<MockErasureInjectedResult>>,
    commit_then_unavailable_once: AtomicBool,
}

impl fmt::Debug for MockErasureBoundary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockErasureBoundary {
    fn new(handle: &str) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA4),
            calls: Mutex::new(Vec::new()),
            commits: Mutex::new(BTreeMap::new()),
            injected_results: Mutex::new(VecDeque::new()),
            commit_then_unavailable_once: AtomicBool::new(false),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.lock().expect("erasure calls lock").len()
    }

    fn commit_count(&self) -> usize {
        self.commits.lock().expect("erasure commits lock").len()
    }

    fn commit_then_unavailable_once(&self) {
        self.commit_then_unavailable_once
            .store(true, Ordering::SeqCst);
    }

    fn inject_results(&self, results: &[MockErasureInjectedResult]) {
        *self
            .injected_results
            .lock()
            .expect("erasure injected results lock") = results.iter().copied().collect();
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockErasureBoundary {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerErasureBoundaryV1 for MockErasureBoundary {
    fn erase(
        &self,
        operation_id: [u8; 32],
        quarantine_id: [u8; 16],
        object_id: [u8; 16],
        evidence_digest: [u8; 32],
    ) -> Result<[u8; 32], EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        self.calls
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .push((operation_id, quarantine_id, object_id, evidence_digest));
        let injected_result = {
            let mut injected_results = self
                .injected_results
                .lock()
                .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
            injected_results
                .pop_front()
                .unwrap_or(MockErasureInjectedResult::Pass)
        };
        match injected_result {
            MockErasureInjectedResult::Unavailable => {
                return Err(EvidenceViewerExternalErrorV1::Unavailable);
            }
            MockErasureInjectedResult::ZeroDigest => return Ok([0; 32]),
            MockErasureInjectedResult::Pass | MockErasureInjectedResult::CommitThenUnavailable => {}
        }
        let mut commits = self
            .commits
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
        let commit_digest = commits.get(&operation_id).copied().unwrap_or_else(|| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"sorafs.evidence-viewer.test-erasure.v1");
            hasher.update(&operation_id);
            hasher.update(&quarantine_id);
            hasher.update(&object_id);
            hasher.update(&evidence_digest);
            let commit_digest = *hasher.finalize().as_bytes();
            commits.insert(operation_id, commit_digest);
            commit_digest
        });
        if injected_result == MockErasureInjectedResult::CommitThenUnavailable
            || self
                .commit_then_unavailable_once
                .swap(false, Ordering::SeqCst)
        {
            return Err(EvidenceViewerExternalErrorV1::Unavailable);
        }
        Ok(commit_digest)
    }
}

#[derive(Clone, Default)]
enum MockCheckpointCasMode {
    #[default]
    Normal,
    AmbiguousCommit,
    AmbiguousNoCommit,
    RejectedNoCommit,
    RaceWith(Box<EvidenceViewerCheckpointStoreRecordV1>),
}

struct MockCheckpointStore {
    handle: String,
    qualification: MockProviderQualification,
    latest: Mutex<Option<EvidenceViewerCheckpointStoreRecordV1>>,
    next_cas_mode: Mutex<MockCheckpointCasMode>,
    load_calls: AtomicUsize,
    cas_calls: AtomicUsize,
}

impl fmt::Debug for MockCheckpointStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockCheckpointStore {
    fn new(handle: &str) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA5),
            latest: Mutex::new(None),
            next_cas_mode: Mutex::new(MockCheckpointCasMode::Normal),
            load_calls: AtomicUsize::new(0),
            cas_calls: AtomicUsize::new(0),
        }
    }

    fn current(&self) -> Option<EvidenceViewerCheckpointStoreRecordV1> {
        self.latest
            .lock()
            .expect("checkpoint-store latest lock")
            .clone()
    }

    fn replace_latest(&self, record: Option<EvidenceViewerCheckpointStoreRecordV1>) {
        *self.latest.lock().expect("checkpoint-store latest lock") = record;
    }

    fn set_next_cas_mode(&self, mode: MockCheckpointCasMode) {
        *self
            .next_cas_mode
            .lock()
            .expect("checkpoint-store CAS mode lock") = mode;
    }

    fn load_call_count(&self) -> usize {
        self.load_calls.load(Ordering::SeqCst)
    }

    fn cas_call_count(&self) -> usize {
        self.cas_calls.load(Ordering::SeqCst)
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockCheckpointStore {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerCheckpointStoreV1 for MockCheckpointStore {
    fn load_latest(
        &self,
    ) -> Result<
        Option<EvidenceViewerCheckpointStoreRecordV1>,
        EvidenceViewerCheckpointStoreExternalErrorV1,
    > {
        let _operation = self.qualification.operation_guard();
        self.load_calls.fetch_add(1, Ordering::SeqCst);
        let latest = self
            .latest
            .lock()
            .map_err(|_| EvidenceViewerCheckpointStoreExternalErrorV1::Unavailable)?;
        Ok(latest.clone())
    }

    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &EvidenceViewerCheckpointStoreRecordV1,
    ) -> Result<(), EvidenceViewerCheckpointStoreExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        self.cas_calls.fetch_add(1, Ordering::SeqCst);
        let mut latest = self
            .latest
            .lock()
            .map_err(|_| EvidenceViewerCheckpointStoreExternalErrorV1::Unavailable)?;
        if latest.as_ref().map(|record| record.revision) != expected_revision {
            return Err(EvidenceViewerCheckpointStoreExternalErrorV1::Rejected);
        }
        let mode = std::mem::take(
            &mut *self
                .next_cas_mode
                .lock()
                .map_err(|_| EvidenceViewerCheckpointStoreExternalErrorV1::Unavailable)?,
        );
        match mode {
            MockCheckpointCasMode::Normal => {
                *latest = Some(next.clone());
                Ok(())
            }
            MockCheckpointCasMode::AmbiguousCommit => {
                *latest = Some(next.clone());
                Err(EvidenceViewerCheckpointStoreExternalErrorV1::Ambiguous)
            }
            MockCheckpointCasMode::AmbiguousNoCommit => {
                Err(EvidenceViewerCheckpointStoreExternalErrorV1::Ambiguous)
            }
            MockCheckpointCasMode::RejectedNoCommit => {
                Err(EvidenceViewerCheckpointStoreExternalErrorV1::Rejected)
            }
            MockCheckpointCasMode::RaceWith(record) => {
                *latest = Some(*record);
                Err(EvidenceViewerCheckpointStoreExternalErrorV1::Rejected)
            }
        }
    }
}

struct MockCompactionArchive {
    handle: String,
    qualification: MockProviderQualification,
    archive_id: [u8; 32],
    signing_key: SigningKey,
    artifacts: Mutex<BTreeMap<[u8; 32], ([u8; 32], EvidenceViewerCompactionArchiveReadbackV1)>>,
    install_calls: AtomicUsize,
    read_calls: AtomicUsize,
    append_trailing_on_next_read: AtomicBool,
}

impl fmt::Debug for MockCompactionArchive {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(MOCK_PROVIDER_SECRET)
    }
}

impl MockCompactionArchive {
    fn new(handle: &str) -> Self {
        Self::with_identity(
            handle,
            TEST_COMPACTION_ARCHIVE_ID,
            TEST_COMPACTION_ARCHIVE_SIGNING_SEED,
        )
    }

    fn with_identity(handle: &str, archive_id: [u8; 32], signing_seed: [u8; 32]) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: MockProviderQualification::new(0xA6),
            archive_id,
            signing_key: SigningKey::from_bytes(&signing_seed),
            artifacts: Mutex::new(BTreeMap::new()),
            install_calls: AtomicUsize::new(0),
            read_calls: AtomicUsize::new(0),
            append_trailing_on_next_read: AtomicBool::new(false),
        }
    }

    fn install_call_count(&self) -> usize {
        self.install_calls.load(Ordering::SeqCst)
    }

    fn read_call_count(&self) -> usize {
        self.read_calls.load(Ordering::SeqCst)
    }

    fn retained_artifact_count(&self) -> usize {
        self.artifacts
            .lock()
            .expect("compaction archive artifacts lock")
            .len()
    }

    fn sole_operation_id(&self) -> [u8; 32] {
        *self
            .artifacts
            .lock()
            .expect("compaction archive artifacts lock")
            .keys()
            .next()
            .expect("installed compaction operation")
    }

    fn artifact(&self, operation_id: [u8; 32]) -> Vec<u8> {
        self.artifacts
            .lock()
            .expect("compaction archive artifacts lock")
            .get(&operation_id)
            .map(|(_, readback)| readback.canonical_artifact.clone())
            .expect("installed compaction artifact")
    }

    fn replace_artifact(&self, operation_id: [u8; 32], bytes: Vec<u8>) {
        self.artifacts
            .lock()
            .expect("compaction archive artifacts lock")
            .get_mut(&operation_id)
            .expect("installed compaction artifact")
            .1
            .canonical_artifact = bytes;
    }

    fn remove_artifact(&self, operation_id: [u8; 32]) {
        self.artifacts
            .lock()
            .expect("compaction archive artifacts lock")
            .remove(&operation_id)
            .expect("installed compaction artifact");
    }

    fn append_trailing_on_next_read(&self) {
        self.append_trailing_on_next_read
            .store(true, Ordering::SeqCst);
    }

    fn corrupt_signature(&self, operation_id: [u8; 32]) {
        let mut artifacts = self
            .artifacts
            .lock()
            .expect("compaction archive artifacts lock");
        let (_, readback) = artifacts
            .get_mut(&operation_id)
            .expect("installed compaction artifact");
        readback.signature[0] ^= 1;
    }
}

impl EvidenceViewerRuntimeProviderV1 for MockCompactionArchive {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        EvidenceViewerRuntimeProviderQualificationV1,
        EvidenceViewerRuntimeProviderReadinessErrorV1,
    > {
        self.qualification.observe()
    }
}

impl EvidenceViewerCompactionArchiveV1 for MockCompactionArchive {
    fn archive_id(&self) -> [u8; 32] {
        self.archive_id
    }

    fn signing_public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    fn install(
        &self,
        operation_id: [u8; 32],
        receipt_message: [u8; 32],
        canonical_artifact: &[u8],
    ) -> Result<[u8; 64], EvidenceViewerExternalErrorV1> {
        let _operation = self.qualification.operation_guard();
        self.install_calls.fetch_add(1, Ordering::SeqCst);
        let mut artifacts = self
            .artifacts
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?;
        match artifacts.get(&operation_id) {
            Some((existing_message, existing))
                if *existing_message == receipt_message
                    && existing.canonical_artifact.as_slice() == canonical_artifact =>
            {
                Ok(existing.signature)
            }
            Some(_) => Err(EvidenceViewerExternalErrorV1::Rejected),
            None => {
                let signature = self.signing_key.sign(&receipt_message).to_bytes();
                artifacts.insert(
                    operation_id,
                    (
                        receipt_message,
                        EvidenceViewerCompactionArchiveReadbackV1 {
                            canonical_artifact: canonical_artifact.to_vec(),
                            signature,
                        },
                    ),
                );
                Ok(signature)
            }
        }
    }

    fn read(
        &self,
        operation_id: [u8; 32],
    ) -> Result<Option<EvidenceViewerCompactionArchiveReadbackV1>, EvidenceViewerExternalErrorV1>
    {
        let _operation = self.qualification.operation_guard();
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        let mut bytes = self
            .artifacts
            .lock()
            .map_err(|_| EvidenceViewerExternalErrorV1::Unavailable)?
            .get(&operation_id)
            .map(|(_, readback)| readback.clone());
        if self
            .append_trailing_on_next_read
            .swap(false, Ordering::SeqCst)
            && let Some(readback) = bytes.as_mut()
        {
            readback.canonical_artifact.push(0xA5);
        }
        Ok(bytes)
    }
}

#[derive(Debug)]
struct TestQuarantineKeyWrapper {
    key_id: String,
    key: [u8; 32],
}

impl TestQuarantineKeyWrapper {
    fn nonce(&self, context_digest: [u8; 32]) -> [u8; 12] {
        let mut hasher = blake3::Hasher::new_keyed(&self.key);
        hasher.update(b"sorafs.evidence-viewer.test-wrapper.nonce.v1");
        hasher.update(self.key_id.as_bytes());
        hasher.update(&context_digest);
        let mut nonce = [0; 12];
        nonce.copy_from_slice(&hasher.finalize().as_bytes()[..12]);
        nonce
    }
}

impl ModerationQuarantineKeyWrapper for TestQuarantineKeyWrapper {
    fn provider_handle(&self) -> &str {
        TEST_QUARANTINE_KEY_PROVIDER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        ModerationQuarantineKeyProviderQualificationV1,
        ModerationQuarantineKeyProviderReadinessErrorV1,
    > {
        Ok(TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION)
    }

    fn active_key_id(&self) -> &str {
        &self.key_id
    }

    fn wrap_dek(
        &self,
        context_digest: [u8; 32],
        dek: &[u8; 32],
    ) -> Result<Vec<u8>, ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(self.key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .encrypt(
                self.nonce(context_digest).as_slice(),
                context_digest.as_slice(),
                dek.as_slice(),
            )
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })
    }

    fn unwrap_dek(
        &self,
        key_id: &str,
        context_digest: [u8; 32],
        wrapped_dek: &[u8],
    ) -> Result<[u8; 32], ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        if key_id != self.key_id {
            return Err(ModerationQuarantineKeyOperationErrorV1::StaleOrRevoked);
        }
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(self.key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .decrypt(
                self.nonce(context_digest).as_slice(),
                context_digest.as_slice(),
                wrapped_dek,
            )
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .try_into()
            .map_err(|_| ModerationQuarantineKeyOperationErrorV1::Rejected)
    }
}

struct EvidenceViewerFixture {
    _temp_dir: TempDir,
    config: EvidenceViewerConfigV1,
    deps: EvidenceViewerRuntimeDepsV1,
    node: NodeHandle,
    authorization: Arc<MockAuthorizationReader>,
    webauthn: Arc<MockWebAuthn>,
    grants: Arc<MockGrantBoundary>,
    signer: Arc<MockReceiptSigner>,
    erasure: Arc<MockErasureBoundary>,
    compaction_archive: Arc<MockCompactionArchive>,
    checkpoint_store: Arc<MockCheckpointStore>,
    quarantine_id: [u8; 16],
    object: ModerationQuarantineObjectRecord,
}

impl EvidenceViewerFixture {
    fn new() -> Self {
        let temp_dir = tempfile::tempdir().expect("create evidence-viewer temp dir");
        let root = temp_dir
            .path()
            .canonicalize()
            .expect("canonical evidence-viewer temp dir");
        let storage_config = StorageConfig::builder()
            .enabled(true)
            .data_dir(root.join("storage"))
            .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
            .build();
        let key_wrapper: Arc<dyn ModerationQuarantineKeyWrapper> =
            Arc::new(TestQuarantineKeyWrapper {
                key_id: "kms:test/evidence-quarantine".to_owned(),
                key: [0xD1; 32],
            });
        let node = NodeHandle::try_new_with_quarantine_key_wrapper(storage_config, key_wrapper)
            .expect("start evidence-viewer test node");
        let screening = ModerationScreeningInput {
            subject: "cid:bafy-evidence-viewer".to_owned(),
            subject_digest: *blake3::hash(EVIDENCE_PAYLOAD).as_bytes(),
            manifest_id: [0x12; 16],
            runner_hash: [0x34; 32],
            combined_score_bps: 7_500,
            verdict: ModerationScreeningVerdict::Quarantine,
            screened_at_unix: BASE_UNIX_MS / 1_000 - 10,
            evidence_digest: Some([0xE1; 32]),
            policy_digest: Some([0xC1; 32]),
            notes: None,
        };
        let quarantine_id = node
            .record_moderation_screening_result(screening)
            .expect("record test quarantine")
            .quarantine
            .expect("quarantine verdict")
            .quarantine_id;
        let object = node
            .store_moderation_quarantine_object(ModerationQuarantineObjectInput {
                quarantine_id,
                payload: EVIDENCE_PAYLOAD.to_vec(),
                captured_at_unix: BASE_UNIX_MS / 1_000 - 5,
                content_type: Some("application/octet-stream".to_owned()),
                notes: None,
            })
            .expect("seal test evidence");

        let authorization = Arc::new(MockAuthorizationReader::new(object.payload_digest));
        let webauthn = Arc::new(MockWebAuthn::new("webauthn:prod-evidence-viewer"));
        let grants = Arc::new(MockGrantBoundary::new("kms:prod-evidence-grants"));
        let signing_key = SigningKey::from_bytes(&[0x51; 32]);
        let signer = Arc::new(MockReceiptSigner::new(
            "pkcs11:prod-evidence-receipts",
            signing_key,
        ));
        let erasure = Arc::new(MockErasureBoundary::new("kms:prod-evidence-erasure"));
        let compaction_archive =
            Arc::new(MockCompactionArchive::new(TEST_COMPACTION_ARCHIVE_HANDLE));
        let checkpoint_store = Arc::new(MockCheckpointStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        let mut config = valid_config(signer.public_key());
        config.checkpoint_path = root.join("evidence-viewer.to");
        let deps = EvidenceViewerRuntimeDepsV1 {
            authorization_reader: authorization.clone(),
            webauthn: webauthn.clone(),
            grants: grants.clone(),
            receipt_signer: signer.clone(),
            erasure: erasure.clone(),
            compaction_archive: compaction_archive.clone(),
        };
        Self {
            _temp_dir: temp_dir,
            config,
            deps,
            node,
            authorization,
            webauthn,
            grants,
            signer,
            erasure,
            compaction_archive,
            checkpoint_store,
            quarantine_id,
            object,
        }
    }

    fn open(&self) -> EvidenceViewerServiceV1 {
        self.open_with(self.config.clone(), self.deps.clone())
            .expect("open evidence-viewer service")
    }

    fn open_with(
        &self,
        config: EvidenceViewerConfigV1,
        deps: EvidenceViewerRuntimeDepsV1,
    ) -> Result<EvidenceViewerServiceV1, EvidenceViewerErrorV1> {
        EvidenceViewerServiceV1::open_with_checkpoint_store(
            config,
            deps,
            self.node.clone(),
            TEST_CHECKPOINT_STORE_HANDLE.to_owned(),
            TEST_CHECKPOINT_STORE_QUALIFICATION,
            self.checkpoint_store.clone(),
        )
    }

    fn issue_challenge(
        &self,
        service: &EvidenceViewerServiceV1,
        account: &str,
        role: EvidenceViewerRoleV1,
        idempotency_key: [u8; 32],
        now_unix_ms: u64,
    ) -> EvidenceViewerChallengeIssuedV1 {
        service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: self.quarantine_id,
                viewer_account: account.to_owned(),
                role,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key,
                now_unix_ms,
            })
            .expect("issue evidence challenge")
    }

    fn create_session(
        &self,
        service: &EvidenceViewerServiceV1,
        challenge: &str,
        assertion: &[u8],
        idempotency_key: [u8; 32],
        now_unix_ms: u64,
    ) -> Result<EvidenceViewerSessionIssuedV1, EvidenceViewerErrorV1> {
        service.create_session(EvidenceViewerSessionRequestV1 {
            case_id: CASE_ID.to_owned(),
            round_id: ROUND_ID.to_owned(),
            quarantine_id: self.quarantine_id,
            viewer_account: JUROR_ACCOUNT.to_owned(),
            role: EvidenceViewerRoleV1::Juror,
            purpose: REVIEW_PURPOSE.to_owned(),
            challenge: OpaqueEvidenceViewerSecretV1::new(challenge.to_owned())
                .expect("rebuild opaque challenge"),
            webauthn_assertion: assertion.to_vec(),
            idempotency_key,
            now_unix_ms,
        })
    }
}

fn opaque(value: &str) -> OpaqueEvidenceViewerSecretV1 {
    OpaqueEvidenceViewerSecretV1::new(value.to_owned()).expect("valid test token")
}

fn current_checkpoint_digest(service: &EvidenceViewerServiceV1) -> [u8; 32] {
    service
        .audit_status()
        .expect("read signed checkpoint anchor")
        .checkpoint_anchor
        .checkpoint_digest
}

fn test_erasure_intent(
    quarantine_id: [u8; 16],
    object_id: [u8; 16],
    evidence_digest: [u8; 32],
    idempotency_key: [u8; 32],
    request_digest: [u8; 32],
    requested_at_unix_ms: u64,
) -> EvidenceViewerErasureIntentV1 {
    EvidenceViewerErasureIntentV1 {
        operation_id: erasure_operation_id(
            idempotency_key,
            request_digest,
            quarantine_id,
            object_id,
            evidence_digest,
        ),
        quarantine_id,
        object_id,
        evidence_digest,
        case_id: CASE_ID.to_owned(),
        round_id: ROUND_ID.to_owned(),
        actor_account: LEGAL_ACCOUNT.to_owned(),
        idempotency_key,
        request_digest,
        requested_at_unix_ms,
    }
}

fn persist_test_erasure_intents(
    service: &EvidenceViewerServiceV1,
    intents: impl IntoIterator<Item = EvidenceViewerErasureIntentV1>,
) {
    let mut state = service.state.lock().expect("test erasure state lock");
    for intent in intents {
        assert!(
            state
                .erasure_intents
                .insert(intent.quarantine_id, intent)
                .is_none(),
            "test erasure intents must use distinct quarantine ids"
        );
    }
    service
        .persist_locked(&mut state)
        .expect("persist test erasure intents");
}

fn assert_live_refresh_rejects_historical_archive_damage(
    corrupt_artifact: bool,
    expected_error: EvidenceViewerErrorV1,
) {
    let mut fixture = EvidenceViewerFixture::new();
    fixture.config.compaction_max_records = 1;
    let writer = fixture.open();
    for idempotency_key in [[0xE6; 32], [0xE7; 32]] {
        fixture.issue_challenge(
            &writer,
            JUROR_ACCOUNT,
            EvidenceViewerRoleV1::Juror,
            idempotency_key,
            BASE_UNIX_MS,
        );
    }
    let cutoff = BASE_UNIX_MS + fixture.config.challenge_ttl_ms;
    let first = writer
        .compact_expired_tick(cutoff)
        .expect("first live-refresh archive transition")
        .expect("first expired challenge");
    writer
        .compact_expired_tick(cutoff)
        .expect("second live-refresh archive transition")
        .expect("second expired challenge");

    let mut stale_config = fixture.config.clone();
    stale_config.checkpoint_path =
        fixture
            .config
            .checkpoint_path
            .with_file_name(if corrupt_artifact {
                "archive-corrupt-refresh-replica.to"
            } else {
                "archive-missing-refresh-replica.to"
            });
    let stale = fixture
        .open_with(stale_config.clone(), fixture.deps.clone())
        .expect("open replica before archive damage");
    let stale_state = stale.state.lock().expect("stale state lock").clone();
    let stale_cache =
        fs::read(&stale_config.checkpoint_path).expect("read pre-refresh replica cache");

    fixture.issue_challenge(
        &writer,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xE8; 32],
        cutoff + 1,
    );
    assert_eq!(
        fixture
            .checkpoint_store
            .current()
            .expect("authoritative direct successor")
            .generation,
        stale_state
            .checkpoint_record
            .as_ref()
            .expect("stale checkpoint record")
            .generation
            + 1
    );

    if corrupt_artifact {
        let mut corrupt = fixture.compaction_archive.artifact(first.operation_id);
        let last = corrupt
            .last_mut()
            .expect("non-empty historical archive artifact");
        *last ^= 1;
        fixture
            .compaction_archive
            .replace_artifact(first.operation_id, corrupt);
    } else {
        fixture
            .compaction_archive
            .remove_artifact(first.operation_id);
    }

    assert_eq!(
        stale
            .refresh_authoritative_checkpoint()
            .expect_err("historical archive damage must reject live refresh"),
        expected_error
    );
    assert_eq!(
        *stale.state.lock().expect("post-refresh stale state lock"),
        stale_state,
        "archive verification must precede in-memory adoption"
    );
    assert_eq!(
        fs::read(&stale_config.checkpoint_path).expect("read rejected refresh cache"),
        stale_cache,
        "archive verification must precede local-cache replacement"
    );
}

fn assert_receipt_chain(
    receipts: &[EvidenceViewerSignedReceiptV1],
    config: &EvidenceViewerConfigV1,
) {
    let mut previous = [0; 32];
    for (index, receipt) in receipts.iter().enumerate() {
        assert_eq!(receipt.body.sequence, index as u64 + 1);
        assert_eq!(receipt.body.previous_receipt_digest, previous);
        receipt
            .verify(
                &config.receipt_signer_handle,
                config.receipt_signer_public_key,
            )
            .expect("verify receipt signature");
        previous = receipt.receipt_digest;
    }
}

fn signed_receipt(signing_key: &SigningKey) -> EvidenceViewerSignedReceiptV1 {
    let body = EvidenceViewerReceiptBodyV1 {
        version: EVIDENCE_VIEWER_RECEIPT_VERSION_V1,
        sequence: 1,
        kind: EvidenceViewerReceiptKindV1::RangeAccessed,
        session_id: Some([0x11; 16]),
        case_id: Some("case-1".to_owned()),
        round_id: Some("round-1".to_owned()),
        quarantine_id: [0x22; 16],
        object_id: [0x33; 16],
        evidence_digest: [0x44; 32],
        actor_account_digest: [0x55; 32],
        idempotency_key_digest: [0x66; 32],
        request_digest: [0x77; 32],
        range_start: Some(0),
        range_end: Some(1024),
        issued_at_unix_ms: 1_800_000_000_000,
        previous_receipt_digest: [0; 32],
    };
    let receipt_digest = receipt_body_digest(&body).expect("receipt digest");
    EvidenceViewerSignedReceiptV1 {
        body,
        receipt_digest,
        signer_handle: "pkcs11:prod-evidence-receipts".to_owned(),
        signer_public_key: signing_key.verifying_key().to_bytes(),
        signature: signing_key
            .sign(&receipt_signature_message(receipt_digest))
            .to_bytes(),
    }
}

fn signed_checkpoint_envelope(
    signing_key: &SigningKey,
    config: &EvidenceViewerConfigV1,
    checkpoint: EvidenceViewerCheckpointV1,
) -> EvidenceViewerCheckpointEnvelopeV1 {
    let mut checkpoint_anchor = EvidenceViewerSignedCheckpointAnchorV1 {
        version: EVIDENCE_VIEWER_CHECKPOINT_VERSION_V1,
        checkpoint_generation: 1,
        predecessor_checkpoint_revision: None,
        predecessor_checkpoint_digest: None,
        checkpoint_digest: checkpoint_payload_digest(&checkpoint).expect("checkpoint digest"),
        receipt_count: u64::try_from(checkpoint.receipts.len()).expect("receipt count"),
        chain_head: checkpoint.receipts.last().map(receipt_cursor),
        compaction_archive_head_digest: checkpoint
            .compaction_archive_head
            .as_ref()
            .map(|head| head.head_digest),
        checkpoint_store_handle: TEST_CHECKPOINT_STORE_HANDLE.to_owned(),
        checkpoint_store_revision: TEST_CHECKPOINT_STORE_QUALIFICATION.revision(),
        checkpoint_store_policy_digest: TEST_CHECKPOINT_STORE_QUALIFICATION.policy_digest(),
        signer_handle: config.receipt_signer_handle.clone(),
        signer_public_key: config.receipt_signer_public_key,
        signature: [0; 64],
    };
    checkpoint_anchor.signature = signing_key
        .sign(&checkpoint_anchor_signature_message(&checkpoint_anchor))
        .to_bytes();
    EvidenceViewerCheckpointEnvelopeV1 {
        version: EVIDENCE_VIEWER_CHECKPOINT_VERSION_V1,
        checkpoint,
        checkpoint_anchor,
    }
}

#[test]
fn opaque_secrets_are_bounded_ascii_and_redacted() {
    let secret =
        OpaqueEvidenceViewerSecretV1::new("runtime-token-1".to_owned()).expect("valid token");
    assert_eq!(
        format!("{secret:?}"),
        "OpaqueEvidenceViewerSecretV1(<redacted>)"
    );
    assert!(OpaqueEvidenceViewerSecretV1::new("contains whitespace".to_owned()).is_err());
    assert!(OpaqueEvidenceViewerSecretV1::new("nön-ascii".to_owned()).is_err());
    assert!(
        OpaqueEvidenceViewerSecretV1::new(
            "x".repeat(EVIDENCE_VIEWER_MAX_OPAQUE_TOKEN_BYTES_V1.saturating_add(1))
        )
        .is_err()
    );
}

#[test]
fn config_enforces_fifteen_minute_ceiling_and_https_origin() {
    let key = SigningKey::from_bytes(&[0x41; 32]);
    let mut config = valid_config(key.verifying_key().to_bytes());
    config.validate().expect("valid production policy");
    config.session_ttl_ms = EVIDENCE_VIEWER_MAX_SESSION_TTL_MS_V1.saturating_add(1);
    assert_eq!(config.validate(), Err(EvidenceViewerErrorV1::InvalidConfig));
    config.session_ttl_ms = EVIDENCE_VIEWER_MAX_SESSION_TTL_MS_V1;
    config.webauthn_allowed_origins = vec!["http://review.example".to_owned()];
    assert_eq!(config.validate(), Err(EvidenceViewerErrorV1::InvalidConfig));
    config.webauthn_allowed_origins = vec!["https://review.example/path".to_owned()];
    assert_eq!(config.validate(), Err(EvidenceViewerErrorV1::InvalidConfig));
    config.webauthn_allowed_origins = vec![
        "https://review.example".to_owned(),
        "https://review.example".to_owned(),
    ];
    assert_eq!(config.validate(), Err(EvidenceViewerErrorV1::InvalidConfig));

    for unsafe_handle in [
        "",
        "kms:prod evidence",
        "kms:test/evidence",
        "webauthn:mock-provider",
        "kms:dev/evidence",
        "kms:fake/evidence",
        "kms:dummy/evidence",
        "kms:null/evidence",
        "kms:placeholder/evidence",
        "https://operator:secret@review.example",
        "https://review.example/provider?token=secret",
        "https://review.example/provider#fragment",
        "https://review.example/%70rovider",
        "kms\\evidence",
    ] {
        let mut config = valid_config(key.verifying_key().to_bytes());
        config.erasure_handle = unsafe_handle.to_owned();
        assert_eq!(
            config.validate(),
            Err(EvidenceViewerErrorV1::InvalidConfig),
            "unsafe runtime handle must fail closed: {unsafe_handle:?}"
        );
    }
    for unsafe_handle in ["x".repeat(257), "kms:prød/evidence".to_owned()] {
        let mut config = valid_config(key.verifying_key().to_bytes());
        config.webauthn_handle = unsafe_handle;
        assert_eq!(config.validate(), Err(EvidenceViewerErrorV1::InvalidConfig));
    }
    let mut zero_revision = valid_config(key.verifying_key().to_bytes());
    zero_revision.expected_grant_qualification =
        EvidenceViewerRuntimeProviderQualificationV1::new(0, [0xA2; 32]);
    assert_eq!(
        zero_revision.validate(),
        Err(EvidenceViewerErrorV1::InvalidConfig)
    );
    let mut zero_policy_digest = valid_config(key.verifying_key().to_bytes());
    zero_policy_digest.expected_receipt_signer_qualification =
        EvidenceViewerRuntimeProviderQualificationV1::new(1, [0; 32]);
    assert_eq!(
        zero_policy_digest.validate(),
        Err(EvidenceViewerErrorV1::InvalidConfig)
    );
    let mut zero_archive_id = valid_config(key.verifying_key().to_bytes());
    zero_archive_id.compaction_archive_id = [0; 32];
    assert_eq!(
        zero_archive_id.validate(),
        Err(EvidenceViewerErrorV1::InvalidConfig)
    );
    let mut zero_archive_key = valid_config(key.verifying_key().to_bytes());
    zero_archive_key.compaction_archive_public_key = [0; 32];
    assert_eq!(
        zero_archive_key.validate(),
        Err(EvidenceViewerErrorV1::InvalidConfig)
    );
    for interval_ms in [
        EVIDENCE_VIEWER_MIN_COMPACTION_INTERVAL_MS_V1 - 1,
        EVIDENCE_VIEWER_MAX_COMPACTION_INTERVAL_MS_V1 + 1,
    ] {
        let mut invalid = valid_config(key.verifying_key().to_bytes());
        invalid.compaction_interval_ms = interval_ms;
        assert_eq!(
            invalid.validate(),
            Err(EvidenceViewerErrorV1::InvalidConfig)
        );
    }
    let mut invalid_compaction_bound = valid_config(key.verifying_key().to_bytes());
    invalid_compaction_bound.compaction_max_records = EVIDENCE_VIEWER_MAX_COMPACTION_RECORDS_V1 + 1;
    assert_eq!(
        invalid_compaction_bound.validate(),
        Err(EvidenceViewerErrorV1::InvalidConfig)
    );
}

#[test]
fn case_bound_webauthn_session_rotates_grants_reauthorizes_and_survives_restart() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    assert!(
        !format!("{service:?}").contains(MOCK_PROVIDER_SECRET),
        "runtime provider Debug output must remain outside service logs"
    );
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x01; 32],
        BASE_UNIX_MS,
    );
    assert_eq!(
        challenge.expires_at_unix_ms,
        BASE_UNIX_MS + fixture.config.challenge_ttl_ms
    );
    let challenge_token = challenge.challenge.expose().to_owned();
    let issued = fixture
        .create_session(
            &service,
            &challenge_token,
            b"valid-webauthn-assertion",
            [0x02; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create case-bound session");
    assert_eq!(issued.session.case_id, CASE_ID);
    assert_eq!(issued.session.round_id, ROUND_ID);
    assert_eq!(issued.session.role, EvidenceViewerRoleV1::Juror);
    assert_eq!(
        issued.session.local_session.expires_at_unix_ms,
        BASE_UNIX_MS + 1 + EVIDENCE_VIEWER_MAX_SESSION_TTL_MS_V1
    );
    assert_eq!(
        issued.receipt.body.kind,
        EvidenceViewerReceiptKindV1::SessionIssued
    );
    let session_id = issued.session.local_session.session_id;
    let initial_grant = issued.grant.expose().to_owned();

    let first_manifest = service
        .manifest(
            session_id,
            JUROR_ACCOUNT,
            &opaque(&initial_grant),
            [0x03; 32],
            [0xA3; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("read first manifest");
    assert_eq!(first_manifest.manifest.case_id, CASE_ID);
    assert_eq!(first_manifest.manifest.round_id, ROUND_ID);
    assert_eq!(first_manifest.manifest.quarantine_id, fixture.quarantine_id);
    assert_eq!(first_manifest.manifest.object_id, fixture.object.object_id);
    assert_eq!(
        first_manifest.manifest.evidence_digest,
        fixture.object.payload_digest
    );
    assert_eq!(
        first_manifest.manifest.payload_len,
        EVIDENCE_PAYLOAD.len() as u64
    );
    assert!(
        first_manifest
            .manifest
            .visible_watermark
            .starts_with("CONFIDENTIAL · juror · ")
    );
    assert_eq!(
        first_manifest.receipt.body.kind,
        EvidenceViewerReceiptKindV1::ManifestAccessed
    );
    let second_grant = first_manifest.rotated_grant.expose().to_owned();
    assert_ne!(initial_grant, second_grant);
    assert!(fixture.grants.was_revoked(&initial_grant));
    assert_eq!(
        service
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&initial_grant),
                [0x04; 32],
                [0xA4; 32],
                BASE_UNIX_MS + 3,
            )
            .expect_err("rotated grant must be single use"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );

    drop(service);
    let restarted = fixture.open();
    let second_manifest = restarted
        .manifest(
            session_id,
            JUROR_ACCOUNT,
            &opaque(&second_grant),
            [0x05; 32],
            [0xA5; 32],
            BASE_UNIX_MS + 4,
        )
        .expect("continue rotating grant after restart");
    let third_grant = second_manifest.rotated_grant.expose().to_owned();
    assert!(fixture.grants.was_revoked(&second_grant));
    let receipts = restarted.receipts(None, 16).expect("read receipt chain");
    assert_eq!(receipts.len(), 3);
    assert_receipt_chain(&receipts, &fixture.config);

    fixture
        .authorization
        .set_allowed(JUROR_ACCOUNT, EvidenceViewerRoleV1::Juror, false);
    assert_eq!(
        restarted
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&third_grant),
                [0x06; 32],
                [0xA6; 32],
                BASE_UNIX_MS + 5,
            )
            .expect_err("revoked finalized assignment must fail"),
        EvidenceViewerErrorV1::Forbidden
    );
    fixture
        .authorization
        .set_allowed(JUROR_ACCOUNT, EvidenceViewerRoleV1::Juror, true);
    fixture.authorization.set_policy_digest([0x93; 32]);
    assert_eq!(
        restarted
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&third_grant),
                [0x07; 32],
                [0xA7; 32],
                BASE_UNIX_MS + 6,
            )
            .expect_err("policy substitution must fail"),
        EvidenceViewerErrorV1::Forbidden
    );
    fixture.authorization.set_policy_digest([0x91; 32]);
    let third_manifest = restarted
        .manifest(
            session_id,
            JUROR_ACCOUNT,
            &opaque(&third_grant),
            [0x08; 32],
            [0xA8; 32],
            BASE_UNIX_MS + 7,
        )
        .expect("failed reauthorization must not consume the active grant");
    let fourth_grant = third_manifest.rotated_grant.expose().to_owned();
    assert_eq!(
        restarted
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&fourth_grant),
                [0x09; 32],
                [0xA9; 32],
                issued.session.local_session.expires_at_unix_ms,
            )
            .expect_err("exact expiry boundary must fail"),
        EvidenceViewerErrorV1::SessionInactive,
        "the exact fifteen-minute boundary must be expired"
    );
}

#[test]
fn signed_transparency_projection_is_authoritative_payload_free_and_restart_stable() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x81; 32],
        BASE_UNIX_MS,
    );
    let challenge_token = challenge.challenge.expose().to_owned();
    let issued = fixture
        .create_session(
            &service,
            &challenge_token,
            b"valid-webauthn-assertion-projection",
            [0x82; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create projected session");
    let initial_grant = issued.grant.expose().to_owned();
    let (rotated_grant, _) = service
        .record_interaction(
            issued.session.local_session.session_id,
            JUROR_ACCOUNT,
            &opaque(&initial_grant),
            ModerationEvidenceViewerAccessKind::Viewed,
            Some([0x83; 32]),
            [0x84; 32],
            [0x85; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("record signed interaction");
    let rotated_grant = rotated_grant.expose().to_owned();

    let legacy = fixture
        .node
        .export_moderation_evidence_viewer_snapshot()
        .expect("export legacy evidence viewer snapshot");
    assert!(
        legacy.sessions.is_empty() && legacy.access_events.is_empty(),
        "the production viewer must not populate the competing local registry"
    );

    let checkpoint_digest = current_checkpoint_digest(&service);
    let signer_calls_before_reads = fixture.signer.sign_call_count();
    let first_page = service
        .transparency_projection(checkpoint_digest, None, 1)
        .expect("read first signed projection page");
    assert_eq!(first_page.receipts.len(), 1);
    assert!(first_page.has_more);
    assert_eq!(
        first_page.receipts[0].body.kind,
        EvidenceViewerReceiptKindV1::SessionIssued
    );
    first_page
        .verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        )
        .expect("verify first transparency page");
    let cursor = first_page.next_cursor.expect("first exact cursor");
    let second_page = service
        .transparency_projection(checkpoint_digest, Some(cursor), 16)
        .expect("read second signed projection page");
    assert_eq!(second_page.receipts.len(), 1);
    assert!(!second_page.has_more);
    assert_eq!(
        second_page.receipts[0].body.kind,
        EvidenceViewerReceiptKindV1::InteractionRecorded
    );
    second_page
        .verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        )
        .expect("verify second transparency page");
    let full_projection = service
        .transparency_projection(checkpoint_digest, None, 16)
        .expect("read complete signed projection");
    assert_eq!(full_projection.receipts.len(), 2);
    assert_receipt_chain(&full_projection.receipts, &fixture.config);
    full_projection
        .verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        )
        .expect("verify complete transparency page");

    let mut substituted_cursor = cursor;
    substituted_cursor.receipt_digest[0] ^= 1;
    assert_eq!(
        service
            .transparency_projection(checkpoint_digest, Some(substituted_cursor), 16)
            .expect_err("same-sequence digest substitution must fail"),
        EvidenceViewerErrorV1::InvalidRequest
    );
    assert_eq!(
        fixture.signer.sign_call_count(),
        signer_calls_before_reads,
        "audit reads must return the retained signed anchor without invoking the signer"
    );

    let encoded =
        norito::to_bytes(&full_projection).expect("encode payload-free transparency page");
    for secret in [
        std::str::from_utf8(EVIDENCE_PAYLOAD).expect("ASCII evidence fixture"),
        "valid-webauthn-assertion-projection",
        challenge_token.as_str(),
        initial_grant.as_str(),
        rotated_grant.as_str(),
        JUROR_ACCOUNT,
        MOCK_PROVIDER_SECRET,
    ] {
        assert!(
            !encoded
                .windows(secret.len())
                .any(|window| window == secret.as_bytes()),
            "payload-free projection leaked forbidden material"
        );
    }

    drop(service);
    let restarted = fixture.open();
    assert_eq!(
        restarted
            .transparency_projection(checkpoint_digest, None, 16)
            .expect("rebuild signed projection after restart"),
        full_projection
    );
    let legacy = fixture
        .node
        .export_moderation_evidence_viewer_snapshot()
        .expect("export legacy evidence viewer snapshot");
    assert!(legacy.sessions.is_empty() && legacy.access_events.is_empty());
}

#[test]
fn transparency_projection_binds_signed_checkpoint_limit_and_freshness() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let checkpoint_digest = current_checkpoint_digest(&service);
    let signer_calls_before_reads = fixture.signer.sign_call_count();
    assert_eq!(
        service
            .transparency_projection([0; 32], None, 16)
            .expect_err("zero checkpoint expectation must fail"),
        EvidenceViewerErrorV1::InvalidRequest
    );
    for invalid_limit in [0, 1_025] {
        assert_eq!(
            service
                .transparency_projection(checkpoint_digest, None, invalid_limit)
                .expect_err("out-of-bounds page limit must fail"),
            EvidenceViewerErrorV1::InvalidRequest
        );
    }
    assert_eq!(
        service
            .transparency_projection(
                checkpoint_digest,
                Some(EvidenceViewerReceiptCursorV1 {
                    sequence: 0,
                    receipt_digest: [0xF2; 32],
                }),
                16,
            )
            .expect_err("zero-sequence predecessor must fail"),
        EvidenceViewerErrorV1::InvalidRequest
    );

    let empty_page = service
        .transparency_projection(checkpoint_digest, None, 16)
        .expect("read signed empty checkpoint");
    assert_eq!(empty_page.checkpoint_anchor.receipt_count, 0);
    assert_eq!(empty_page.checkpoint_anchor.chain_head, None);
    assert_eq!(empty_page.next_cursor, None);
    assert!(!empty_page.has_more);
    empty_page
        .verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        )
        .expect("verify signed empty checkpoint");

    let differently_bounded = service
        .transparency_projection(checkpoint_digest, None, 17)
        .expect("read same checkpoint with a different bound");
    assert_ne!(
        differently_bounded.projection_digest, empty_page.projection_digest,
        "the exact requested page bound must be digest-bound"
    );
    assert_eq!(
        fixture.signer.sign_call_count(),
        signer_calls_before_reads,
        "status and projection reads must not invoke the signer"
    );

    let mut tampered_limit = empty_page.clone();
    tampered_limit.page_limit = 15;
    assert_eq!(
        tampered_limit.verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        ),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint)
    );
    let mut tampered_anchor = empty_page;
    tampered_anchor.checkpoint_anchor.receipt_count = 1;
    assert_eq!(
        tampered_anchor.verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        ),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint)
    );

    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xF1; 32],
        BASE_UNIX_MS,
    );
    assert_ne!(current_checkpoint_digest(&service), checkpoint_digest);
    assert_eq!(
        service
            .transparency_projection(checkpoint_digest, None, 16)
            .expect_err("a stale checkpoint expectation must not silently repaginate"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
}

#[test]
fn finalized_reauthorization_rejects_same_height_forks_and_persists_monotonic_head() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x86; 32],
        BASE_UNIX_MS,
    );
    let challenge_token = challenge.challenge.expose().to_owned();

    fixture
        .authorization
        .set_finalized_anchor(77, [0x93; 32], BASE_UNIX_MS - 1_000);
    assert_eq!(
        fixture
            .create_session(
                &service,
                &challenge_token,
                b"valid-webauthn-assertion-fork",
                [0x87; 32],
                BASE_UNIX_MS + 1,
            )
            .expect_err("same-height challenge fork must fail before WebAuthn consumption"),
        EvidenceViewerErrorV1::Forbidden
    );
    fixture
        .authorization
        .set_finalized_anchor(77, [0x92; 32], BASE_UNIX_MS - 1_000);
    let issued = fixture
        .create_session(
            &service,
            &challenge_token,
            b"valid-webauthn-assertion-fork",
            [0x87; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("exact challenge anchor remains usable");
    let session_id = issued.session.local_session.session_id;
    let first_grant = issued.grant.expose().to_owned();

    fixture
        .authorization
        .set_finalized_anchor(78, [0x94; 32], BASE_UNIX_MS - 500);
    let advanced = service
        .manifest(
            session_id,
            JUROR_ACCOUNT,
            &opaque(&first_grant),
            [0x88; 32],
            [0x89; 32],
            BASE_UNIX_MS + 3,
        )
        .expect("strictly newer finalized anchor extends the session");
    assert_eq!(advanced.manifest.finalized_height, 78);
    assert_eq!(advanced.manifest.finalized_block_hash, [0x94; 32]);
    let second_grant = advanced.rotated_grant.expose().to_owned();

    fixture
        .authorization
        .set_finalized_anchor(78, [0x95; 32], BASE_UNIX_MS - 500);
    assert_eq!(
        service
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&second_grant),
                [0x8A; 32],
                [0x8B; 32],
                BASE_UNIX_MS + 4,
            )
            .expect_err("same-height session fork must fail"),
        EvidenceViewerErrorV1::Forbidden
    );
    fixture
        .authorization
        .set_finalized_anchor(77, [0x92; 32], BASE_UNIX_MS - 1_000);
    assert_eq!(
        service
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&second_grant),
                [0x8C; 32],
                [0x8D; 32],
                BASE_UNIX_MS + 5,
            )
            .expect_err("persisted finalized head must reject rollback"),
        EvidenceViewerErrorV1::Forbidden
    );

    drop(service);
    let restarted = fixture.open();
    fixture
        .authorization
        .set_finalized_anchor(79, [0x96; 32], BASE_UNIX_MS);
    let after_restart = restarted
        .manifest(
            session_id,
            JUROR_ACCOUNT,
            &opaque(&second_grant),
            [0x8E; 32],
            [0x8F; 32],
            BASE_UNIX_MS + 6,
        )
        .expect("new finalized head extends the persisted cursor after restart");
    assert_eq!(after_restart.manifest.finalized_height, 79);
    assert_eq!(after_restart.manifest.finalized_block_hash, [0x96; 32]);
}

#[test]
fn missing_checkpoint_capacity_fails_closed_before_service_exposure() {
    let fixture = EvidenceViewerFixture::new();
    let mut config = fixture.config.clone();
    config.checkpoint_max_bytes = 1;
    assert_eq!(
        fixture
            .open_with(config, fixture.deps.clone())
            .expect_err("the initial signed checkpoint must be durable before exposure"),
        EvidenceViewerErrorV1::ResourceExhausted
    );
}

#[test]
fn provider_less_open_fails_before_checkpoint_access() {
    let fixture = EvidenceViewerFixture::new();
    assert_eq!(
        EvidenceViewerServiceV1::open(
            fixture.config.clone(),
            fixture.deps.clone(),
            fixture.node.clone(),
        )
        .expect_err("provider-less startup must fail closed"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );
    assert_eq!(fixture.checkpoint_store.load_call_count(), 0);
    assert_eq!(fixture.checkpoint_store.cas_call_count(), 0);
    assert!(!fixture.config.checkpoint_path.exists());
}

#[test]
fn poisoned_quarantine_object_index_fails_closed_instead_of_masking_not_found() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let object_index = fixture.node.moderation_quarantine_objects.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = object_index
                .write()
                .expect("acquire quarantine object index for poison test");
            panic!("poison quarantine object index");
        })
        .join()
        .is_err()
    );
    let provider_calls = fixture.webauthn.issue_call_count();
    assert_eq!(
        service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xCE; 32],
                now_unix_ms: BASE_UNIX_MS,
            })
            .expect_err("poisoned object state must remain distinguishable from absence"),
        EvidenceViewerErrorV1::StateUnavailable
    );
    assert_eq!(
        fixture.webauthn.issue_call_count(),
        provider_calls,
        "object-state failure must precede every external challenge operation"
    );
}

#[test]
fn checkpoint_genesis_and_successor_use_cas_with_mandatory_readback() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let genesis = fixture
        .checkpoint_store
        .current()
        .expect("authoritative genesis");
    assert_eq!(genesis.generation, 1);
    assert_eq!(genesis.predecessor_revision, None);
    assert_eq!(genesis.predecessor_checkpoint_digest, None);
    assert_eq!(
        genesis.checkpoint_store_handle,
        TEST_CHECKPOINT_STORE_HANDLE
    );
    assert_eq!(
        genesis.checkpoint_store_revision,
        TEST_CHECKPOINT_STORE_QUALIFICATION.revision()
    );
    assert_eq!(
        genesis.checkpoint_store_policy_digest,
        TEST_CHECKPOINT_STORE_QUALIFICATION.policy_digest()
    );
    assert_eq!(genesis.revision, checkpoint_store_record_revision(&genesis));
    let (_, genesis_anchor) =
        verify_checkpoint_store_record(&fixture.config, &service.checkpoint_store, &genesis)
            .expect("genesis record signature and canonical checkpoint");
    assert_eq!(genesis_anchor.checkpoint_generation, genesis.generation);
    assert_eq!(genesis_anchor.predecessor_checkpoint_revision, None);
    assert_eq!(genesis_anchor.predecessor_checkpoint_digest, None);
    assert_eq!(
        genesis_anchor.checkpoint_store_handle,
        TEST_CHECKPOINT_STORE_HANDLE
    );
    assert_eq!(
        genesis_anchor.checkpoint_store_revision,
        TEST_CHECKPOINT_STORE_QUALIFICATION.revision()
    );
    assert_eq!(
        genesis_anchor.checkpoint_store_policy_digest,
        TEST_CHECKPOINT_STORE_QUALIFICATION.policy_digest()
    );
    assert_eq!(fixture.checkpoint_store.cas_call_count(), 1);
    assert_eq!(fixture.checkpoint_store.load_call_count(), 4);

    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC0; 32],
        BASE_UNIX_MS,
    );
    let successor = fixture
        .checkpoint_store
        .current()
        .expect("authoritative successor");
    assert_eq!(successor.generation, 2);
    assert_eq!(successor.predecessor_revision, Some(genesis.revision));
    assert_eq!(
        successor.predecessor_checkpoint_digest,
        Some(genesis.checkpoint_digest)
    );
    let (_, successor_anchor) =
        verify_checkpoint_store_record(&fixture.config, &service.checkpoint_store, &successor)
            .expect("successor record signature and canonical checkpoint");
    assert_eq!(successor_anchor.checkpoint_generation, successor.generation);
    assert_eq!(
        successor_anchor.predecessor_checkpoint_revision,
        Some(genesis.revision)
    );
    assert_eq!(
        successor_anchor.predecessor_checkpoint_digest,
        Some(genesis.checkpoint_digest)
    );
    assert_eq!(fixture.checkpoint_store.cas_call_count(), 2);
    assert_eq!(fixture.checkpoint_store.load_call_count(), 8);
}

#[test]
fn stale_replica_fails_closed_until_verified_authoritative_refresh() {
    let fixture = EvidenceViewerFixture::new();
    let mut stale_config = fixture.config.clone();
    stale_config.checkpoint_path = fixture
        .config
        .checkpoint_path
        .with_file_name("stale-replica.norito");
    let mut writer_config = fixture.config.clone();
    writer_config.checkpoint_path = fixture
        .config
        .checkpoint_path
        .with_file_name("writer-replica.norito");
    let stale_replica = fixture
        .open_with(stale_config.clone(), fixture.deps.clone())
        .expect("open stale replica");
    let writer_replica = fixture
        .open_with(writer_config.clone(), fixture.deps.clone())
        .expect("open writer replica");
    let stale_genesis =
        fs::read(&stale_config.checkpoint_path).expect("read stale replica genesis cache");
    fixture.issue_challenge(
        &writer_replica,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC5; 32],
        BASE_UNIX_MS,
    );
    assert_eq!(
        fs::read(&stale_config.checkpoint_path).expect("read untouched stale cache"),
        stale_genesis,
        "a remote writer must not mutate another replica's local cache"
    );
    assert_eq!(
        stale_replica
            .audit_status()
            .expect_err("stale replica must not serve its process-local projection"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    let writer_status = writer_replica
        .audit_status()
        .expect("writer replica remains current");
    assert_eq!(writer_status.challenge_count, 1);
    let committed_cas_calls = fixture.checkpoint_store.cas_call_count();
    let issued_challenges = fixture.webauthn.issue_call_count();
    assert_eq!(
        stale_replica
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xC6; 32],
                now_unix_ms: BASE_UNIX_MS + 1,
            })
            .expect_err("stale replica must not issue a WebAuthn challenge"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        fixture.webauthn.issue_call_count(),
        issued_challenges,
        "a fenced replica must not issue an untracked runtime challenge"
    );
    assert_eq!(
        fixture.checkpoint_store.cas_call_count(),
        committed_cas_calls,
        "a fenced replica must not attempt a checkpoint CAS"
    );

    let refreshed_anchor = stale_replica
        .refresh_authoritative_checkpoint()
        .expect("verify and install the exact successor");
    assert_eq!(refreshed_anchor, writer_status.checkpoint_anchor);
    assert_eq!(
        fs::read(&stale_config.checkpoint_path).expect("read refreshed local cache"),
        fs::read(&writer_config.checkpoint_path).expect("read authoritative writer cache"),
        "explicit refresh must install the exact authoritative record"
    );
    assert_eq!(
        stale_replica
            .audit_status()
            .expect("refreshed replica serves the authoritative projection")
            .challenge_count,
        1
    );

    fixture.issue_challenge(
        &stale_replica,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC7; 32],
        BASE_UNIX_MS + 2,
    );
    assert_eq!(
        stale_replica
            .audit_status()
            .expect("refreshed replica can acquire the next CAS generation")
            .challenge_count,
        2
    );
    assert_eq!(
        writer_replica
            .audit_status()
            .expect_err("the previous writer is fenced after handoff"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    let writer_cache = fs::read(&writer_config.checkpoint_path).expect("read fenced writer cache");
    fixture.issue_challenge(
        &stale_replica,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC8; 32],
        BASE_UNIX_MS + 3,
    );
    assert_eq!(
        writer_replica
            .refresh_authoritative_checkpoint()
            .expect_err("refresh must not skip a signed predecessor"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        fs::read(&writer_config.checkpoint_path).expect("read rejected writer cache"),
        writer_cache,
        "a rejected refresh must leave the local cache unchanged"
    );
}

#[test]
fn signed_archive_compaction_installs_before_prune_and_replays_idempotently() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let archive = fixture.compaction_archive.clone();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xD1; 32],
        BASE_UNIX_MS,
    );
    fixture
        .create_session(
            &service,
            challenge.challenge.expose(),
            b"archive-compaction-assertion",
            [0xD0; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create expiring session");
    let request = EvidenceViewerCompactionArchiveRequestV1 {
        expected_checkpoint_anchor: service
            .audit_status()
            .expect("source audit status")
            .checkpoint_anchor,
        expected_archive_head_digest: None,
        compacted_through_unix_ms: BASE_UNIX_MS + 1 + EVIDENCE_VIEWER_MAX_SESSION_TTL_MS_V1,
        maximum_records: 2,
    };

    fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::RejectedNoCommit);
    assert_eq!(
        service
            .compact_expired_with_archive(request.clone())
            .expect_err("checkpoint failure follows durable archive install"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        service
            .audit_status()
            .expect("failed checkpoint commit preserves source state")
            .challenge_count,
        1
    );
    assert_eq!(
        service
            .audit_status()
            .expect("failed checkpoint commit preserves source session")
            .session_count,
        1
    );
    assert_eq!(archive.retained_artifact_count(), 1);
    assert_eq!(archive.install_call_count(), 1);

    let head = service
        .compact_expired_with_archive(request.clone())
        .expect("exact archive replay and checkpoint commit");
    head.verify(
        &fixture.config.receipt_signer_handle,
        fixture.config.receipt_signer_public_key,
    )
    .expect("signed archive head");
    assert_eq!(head.generation, 1);
    assert_eq!(head.predecessor_head_digest, None);
    assert_eq!(head.predecessor_operation_id, None);
    assert_eq!(head.challenge_count, 1);
    assert_eq!(head.session_count, 1);
    assert_eq!(archive.retained_artifact_count(), 1);
    assert_eq!(archive.install_call_count(), 2);
    assert_eq!(
        service
            .audit_status()
            .expect("compacted authoritative status")
            .challenge_count,
        0
    );
    assert_eq!(
        service
            .audit_status()
            .expect("expired session was compacted")
            .session_count,
        0
    );
    assert_eq!(
        service
            .compaction_archive_head()
            .expect("read signed archive head"),
        Some(head.clone())
    );
    let compacted_checkpoint = current_checkpoint_digest(&service);
    let projection = service
        .transparency_projection(compacted_checkpoint, None, 16)
        .expect("project exact signed compaction state");
    assert_eq!(projection.compaction_archive_head, Some(head.clone()));
    assert_eq!(
        projection.checkpoint_anchor.compaction_archive_head_digest,
        Some(head.head_digest)
    );
    projection
        .verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        )
        .expect("verify archive-bound transparency projection");
    let mut omitted_archive = projection;
    omitted_archive.compaction_archive_head = None;
    assert_eq!(
        omitted_archive.verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        ),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint)
    );

    let install_calls = archive.install_call_count();
    let read_calls = archive.read_call_count();
    assert_eq!(
        service
            .compact_expired_with_archive(request.clone())
            .expect("completed transition is an exact readback replay"),
        head
    );
    assert_eq!(archive.install_call_count(), install_calls);
    assert_eq!(archive.read_call_count(), read_calls + 1);

    let webauthn_calls = fixture.webauthn.issue_call_count();
    assert_eq!(
        service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xD1; 32],
                now_unix_ms: BASE_UNIX_MS,
            })
            .expect_err("archived challenge idempotency remains fenced"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );
    assert_eq!(
        fixture.webauthn.issue_call_count(),
        webauthn_calls,
        "archive compaction must retain a replay tombstone"
    );

    let reopened = fixture.open();
    assert_eq!(
        reopened
            .compaction_archive_head()
            .expect("reopen signed archive head"),
        Some(head)
    );
    assert_eq!(
        reopened
            .audit_status()
            .expect("reopened compacted checkpoint")
            .challenge_count,
        0
    );
    assert_eq!(
        reopened
            .audit_status()
            .expect("reopened compacted session state")
            .session_count,
        0
    );
}

#[test]
fn supervised_compaction_tick_honors_the_configured_work_bound() {
    let mut fixture = EvidenceViewerFixture::new();
    fixture.config.compaction_interval_ms = EVIDENCE_VIEWER_MIN_COMPACTION_INTERVAL_MS_V1;
    fixture.config.compaction_max_records = 1;
    let service = fixture.open();
    assert_eq!(
        service.compaction_interval_ms(),
        EVIDENCE_VIEWER_MIN_COMPACTION_INTERVAL_MS_V1
    );
    for idempotency_key in [[0xE1; 32], [0xE2; 32]] {
        fixture.issue_challenge(
            &service,
            JUROR_ACCOUNT,
            EvidenceViewerRoleV1::Juror,
            idempotency_key,
            BASE_UNIX_MS,
        );
    }
    let cutoff = BASE_UNIX_MS + fixture.config.challenge_ttl_ms;
    let first = service
        .compact_expired_tick(cutoff)
        .expect("first bounded compaction tick")
        .expect("one expired record");
    assert_eq!(first.challenge_count, 1);
    assert_eq!(first.session_count, 0);
    assert_eq!(
        service
            .audit_status()
            .expect("first bounded compaction status")
            .challenge_count,
        1
    );
    let second = service
        .compact_expired_tick(cutoff)
        .expect("second bounded compaction tick")
        .expect("second expired record");
    assert_eq!(second.generation, first.generation + 1);
    assert_eq!(second.predecessor_head_digest, Some(first.head_digest));
    assert_eq!(second.predecessor_operation_id, Some(first.operation_id));
    assert_eq!(second.challenge_count, 1);
    assert_eq!(
        service
            .audit_status()
            .expect("second bounded compaction status")
            .challenge_count,
        0
    );
    assert_eq!(
        service
            .compact_expired_tick(cutoff)
            .expect("empty bounded compaction tick"),
        None
    );
}
