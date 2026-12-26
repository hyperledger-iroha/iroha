//! Public admission checks with deterministic provider credentials and independent requests.

use iroha_crypto::{
    Algorithm, HiddenRamFheInstruction as Op, HiddenRamFheProgram, KeyPair,
    PhoneControlProviderKeyIdV1, PhoneNumberBlindingV1, PhoneNumberCommitmentDigestV1,
    PhoneNumberCommitmentV1, PhoneNumberV1, RamLfeBgvAffineEvaluationV1, RamLfeClassV1,
    RamLfeEncryptionKeyCommitmentV1, RamLfeEvaluationKeyCommitmentV1, RamLfeFunctionIdentityV1,
    RamLfeInitialMemoryV1, RamLfeInitializedMemoryCommitmentV1, RamLfeOpeningKeyCommitmentV1,
    RamLfeOrderedOutputV1, RamLfeOutputBlindingV1, RamLfeOutputCiphertextCommitmentV1,
    RamLfeOutputCommitmentV1, RamLfePrfKeyCommitmentV1, RamLfeProfileIdV1, RamLfeProgramKeyV1,
    RamLfeQueryLimitV1, RamLfeRelationIdV1,
};
use iroha_data_model::{
    phone_control::{PhoneControlChallengeV1, PhoneControlCredentialV1},
    ram_lfe::RamLfeReplayV1,
};
use iroha_test_samples::{ALICE_ID, BOB_ID};

use super::{super::test_network, *};

struct Fixture {
    network: NetworkId,
    authority: AccountId,
    now_ms: u64,
    policy: RamLfePolicyV1,
    providers: PhoneControlProviderPolicyV1,
    receipts: u64,
    openings: u32,
    consumed: Option<RamLfeExecutionContextV1>,
    spent: Option<PhoneControlChallengeIdV1>,
    bounds: Vec<u64>,
    request: RamLfeRequestV1,
    receipt: RamLfeReceiptV1,
    opening: RamLfeOpeningV1,
    evidence: PhoneControlEvidenceV1,
}

impl RequestView for Fixture {
    fn network(&self) -> &NetworkId {
        &self.network
    }
    fn now_ms(&self) -> u64 {
        self.now_ms
    }
    fn authority(&self) -> &AccountId {
        &self.authority
    }
    fn policy(&self, program: &RamLfeProgramId) -> Option<&RamLfePolicyV1> {
        (program.name.as_ref() == "phone_retail").then_some(&self.policy)
    }
    fn consumed(&self, context: &RamLfeExecutionContextV1) -> bool {
        self.consumed.as_ref() == Some(context)
    }
    fn receipts(&self, function: &RamLfeFunctionIdV1) -> u64 {
        assert_eq!(*function, self.policy.function.id().unwrap());
        self.receipts
    }
    fn openings(&self, function: &RamLfeFunctionIdV1, beneficiary: &AccountId) -> u32 {
        assert_eq!(*function, self.policy.function.id().unwrap());
        assert_eq!(beneficiary, &self.request.beneficiary);
        self.openings
    }
    fn phone_providers(&self, program: &RamLfeProgramId) -> Option<&PhoneControlProviderPolicyV1> {
        self.policy(program).map(|_| &self.providers)
    }
    fn challenge_expiry(&self, challenge: &PhoneControlChallengeIdV1) -> Option<u64> {
        (self.spent.as_ref() == Some(challenge)).then_some(1900)
    }
    fn expiry_bounds_ms(&self, context: &RamLfeExecutionContextV1) -> &[u64] {
        assert_eq!(context, &self.request.context);
        &self.bounds
    }
}

fn policy(key: &RamLfeProgramKeyV1) -> RamLfePolicyV1 {
    let mut tape = HiddenRamFheProgram::builder().unwrap();
    for op in [Op::LoadInput(0, 1), Op::MulPlain(0, 0, 5), Op::Output(0)] {
        tape.push(op).unwrap();
    }
    RamLfePolicyV1 {
        function: RamLfeFunctionIdentityV1::commit(
            RamLfeClassV1::Affine,
            key,
            &tape.finish().unwrap(),
            RamLfeQueryLimitV1::new(3, 2).unwrap(),
        )
        .unwrap(),
        profile: RamLfeProfileIdV1::from_descriptor(b"profile").unwrap(),
        encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(b"encryption").unwrap(),
        evaluation_key: RamLfeEvaluationKeyCommitmentV1::commit(b"evaluation").unwrap(),
        opening_key: RamLfeOpeningKeyCommitmentV1::commit(b"opening").unwrap(),
        prf_key: RamLfePrfKeyCommitmentV1::commit(b"prf").unwrap(),
        relation: RamLfeRelationIdV1::from_descriptor(b"relation").unwrap(),
    }
}

fn provider_evidence(
    receipt: &RamLfeReceiptV1,
) -> (PhoneControlProviderPolicyV1, PhoneControlEvidenceV1) {
    let provider = KeyPair::try_from_seed(vec![0x11; 32], Algorithm::MlDsa87).unwrap();
    let mut providers =
        PhoneControlProviderPolicyV1::new("phone#retail".parse().unwrap(), 1000, 500).unwrap();
    providers
        .register_key(provider.public_key().clone(), 100, 100)
        .unwrap();
    let challenge = PhoneControlChallengeV1 {
        provider: PhoneControlProviderKeyIdV1::commit(provider.public_key()).unwrap(),
        network: receipt.network,
        identifier_policy: providers.identifier_policy.clone(),
        policy: receipt.policy,
        beneficiary: receipt.beneficiary.clone(),
        number: PhoneNumberCommitmentV1::commit(
            PhoneNumberCommitmentDigestV1::GoldilocksDigest384V1,
            &PhoneNumberV1::from_canonical(b"+15551234567").unwrap(),
            &PhoneNumberBlindingV1::from_bytes([0x42; 32]).unwrap(),
        ),
        client_nonce: [0xC1; 32],
        provider_nonce: [0xB2; 32],
        expires_at_ms: 1900,
    };
    let credential = PhoneControlCredentialV1::answering(&challenge, 1000)
        .unwrap()
        .sign(&provider)
        .unwrap();
    (
        providers,
        PhoneControlEvidenceV1 {
            credential,
            challenge,
        },
    )
}

impl Fixture {
    fn new(domain: RamLfeReplayDomainV1) -> Self {
        let key = RamLfeProgramKeyV1::from_bytes([7; 32]).unwrap();
        let policy = policy(&key);
        let network = test_network(1);
        let request = RamLfeRequestV1::from_ciphertext(
            RamLfeExecutionContextV1 {
                network,
                program_id: "phone_retail".parse().unwrap(),
                replay: RamLfeReplayV1 {
                    domain,
                    nonce: [0x5A; 32],
                },
            },
            ALICE_ID.clone(),
            b"request",
            b"input",
            1800,
        )
        .unwrap();
        // Synthetic public commitments exercise statement assembly only.
        let evaluation = RamLfeBgvAffineEvaluationV1 {
            policy: policy.commitment().unwrap(),
            context: request.context.id().unwrap(),
            associated_data: request.associated_data,
            initialized_memory: RamLfeInitializedMemoryCommitmentV1::commit(
                &key,
                policy.function.id().unwrap(),
                request.associated_data,
                request.context.id().unwrap(),
                &RamLfeInitialMemoryV1::from_lanes(&[9; 32]).unwrap(),
            )
            .unwrap(),
            input_ciphertext: request.input_ciphertext,
            output_ciphertext: RamLfeOutputCiphertextCommitmentV1::commit(b"output").unwrap(),
        };
        let receipt =
            RamLfeReceiptV1::from_affine_evaluation(&policy, &request, &evaluation, 1000).unwrap();
        let output = RamLfeOutputCommitmentV1::commit(
            &RamLfeOrderedOutputV1::from_scalars(&[7]).unwrap(),
            &RamLfeOutputBlindingV1::from_bytes([42; 32]).unwrap(),
        )
        .unwrap();
        let opening = RamLfeOpeningV1::new(&policy, &receipt, output).unwrap();
        let (providers, evidence) = provider_evidence(&receipt);
        Self {
            network,
            authority: ALICE_ID.clone(),
            now_ms: 1010,
            policy,
            providers,
            receipts: 2,
            openings: 1,
            consumed: None,
            spent: None,
            bounds: Vec::new(),
            request,
            receipt,
            opening,
            evidence,
        }
    }

    fn claim(&self) -> Result<PendingPhoneClaim, Error> {
        phone_claim(
            self,
            &self.request,
            &self.receipt,
            &self.opening,
            &self.evidence,
        )
    }

    fn execution(&self) -> Result<PendingReceipt, Error> {
        execution(self, &self.request, &self.receipt)
    }
}

#[test]
fn fresh_execution_uses_the_registered_function_and_exact_replay_domain() {
    let mut fixture = Fixture::new(RamLfeReplayDomainV1::Execution);
    assert!(matches!(fixture.claim(), Err(Error::WrongContext)));
    let mut other_scope = fixture.request.context.clone();
    other_scope.replay.domain = RamLfeReplayDomainV1::IdentifierClaim;
    fixture.consumed = Some(other_scope);
    let pending = fixture.execution().unwrap();
    let snapshot = pending;
    assert_eq!(snapshot.receipt, fixture.receipt.commitment().unwrap());
    assert_eq!(pending.function, fixture.policy.function.id().unwrap());
    assert_eq!(pending.next_receipts, 3);
    assert_eq!(fixture.receipts, 2);
    fixture.consumed = Some(fixture.request.context.clone());
    assert!(matches!(fixture.execution(), Err(Error::Replay)));
    fixture.consumed = None;
    fixture.receipts = 3;
    assert!(matches!(
        fixture.execution(),
        Err(Error::Statement(RamLfeError::ReceiptLimitExhausted { .. }))
    ));
}

#[test]
fn execution_uses_block_time_and_independent_request_and_policy() {
    let mut fixture = Fixture::new(RamLfeReplayDomainV1::Execution);
    fixture.network = test_network(2);
    assert!(matches!(fixture.execution(), Err(Error::WrongContext)));
    fixture.network = test_network(1);
    fixture.now_ms = fixture.request.expires_at_ms;
    assert!(matches!(fixture.execution(), Err(Error::Statement(_))));
    fixture.now_ms -= 1;
    fixture.execution().unwrap();
    fixture.receipt.expires_at_ms += 1;
    assert!(matches!(fixture.execution(), Err(Error::Statement(_))));
    fixture.receipt.expires_at_ms -= 1;
    fixture.policy.relation = RamLfeRelationIdV1::from_descriptor(b"another").unwrap();
    assert!(matches!(fixture.execution(), Err(Error::Statement(_))));
    fixture.request.context.program_id = "unknown".parse().unwrap();
    assert!(matches!(fixture.execution(), Err(Error::MissingPolicy)));
}

#[test]
fn paired_claim_binds_opening_requester_output_and_lifetime_count() {
    let mut fixture = Fixture::new(RamLfeReplayDomainV1::IdentifierClaim);
    assert!(matches!(fixture.execution(), Err(Error::WrongContext)));
    let pending = fixture.claim().unwrap();
    let snapshot = pending;
    assert_eq!(
        snapshot.execution.receipt,
        fixture.receipt.commitment().unwrap()
    );
    assert_eq!(pending.opening, fixture.opening.commitment().unwrap());
    assert_eq!(pending.next_openings, 2);
    assert_eq!(pending.execution.next_receipts, 3);
    assert_eq!(pending.challenge_expires_at_ms, 1900);
    assert_eq!(pending.binding_expires_at_ms, 1500);
    assert_eq!(
        pending.control.challenge(),
        &fixture.evidence.challenge.id().unwrap()
    );
    fixture.openings = 2;
    assert!(matches!(
        fixture.claim(),
        Err(Error::Statement(
            RamLfeError::BeneficiaryOpeningLimitExhausted { .. }
        ))
    ));
    fixture.openings = 1;
    fixture.authority = BOB_ID.clone();
    assert!(matches!(
        fixture.claim(),
        Err(Error::Statement(RamLfeError::UnauthorizedOpeningRequester))
    ));
    fixture.authority = ALICE_ID.clone();
    fixture.receipt.output_ciphertext =
        RamLfeOutputCiphertextCommitmentV1::commit(b"other").unwrap();
    assert!(matches!(fixture.claim(), Err(Error::Statement(_))));
}

#[test]
fn paired_claim_expires_with_the_receipt_and_requires_the_retail_registry() {
    let mut fixture = Fixture::new(RamLfeReplayDomainV1::IdentifierClaim);
    fixture.request.expires_at_ms = 1050;
    fixture.receipt.expires_at_ms = 1050;
    fixture.opening =
        RamLfeOpeningV1::new(&fixture.policy, &fixture.receipt, fixture.opening.output).unwrap();
    assert_eq!(fixture.claim().unwrap().binding_expires_at_ms, 1050);
    fixture.providers.identifier_policy = "phone#wholesale".parse().unwrap();
    assert!(matches!(fixture.claim(), Err(Error::MissingPolicy)));
}

#[test]
fn paired_claim_checks_the_original_lease_challenge_and_provider_status() {
    let mut fixture = Fixture::new(RamLfeReplayDomainV1::IdentifierClaim);
    fixture.bounds = vec![1700, 1100];
    assert_eq!(fixture.claim().unwrap().binding_expires_at_ms, 1100);
    fixture.now_ms = 1100;
    assert!(matches!(
        fixture.claim(),
        Err(Error::Phone(PhoneControlError::BindingExpired))
    ));
    fixture.now_ms -= 1;
    fixture.spent = Some(fixture.evidence.challenge.id().unwrap());
    assert!(matches!(
        fixture.claim(),
        Err(Error::Phone(PhoneControlError::ChallengeReplayed))
    ));
    fixture.spent = None;
    fixture
        .providers
        .revoke_key(&fixture.evidence.challenge.provider, 900)
        .unwrap();
    assert!(matches!(
        fixture.claim(),
        Err(Error::Phone(PhoneControlError::ProviderKeyRevoked))
    ));
}
