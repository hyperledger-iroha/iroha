//! Full-degree component proofs and incomplete stream rejection for one BGV result.

use iroha_crypto::{
    Algorithm, Hash, HashOf, HiddenRamFheInstruction as Op, HiddenRamFheProgram, KeyPair,
    RamLfeBgvAffineFunctionV1, RamLfeBgvAffinePlanV1, RamLfeBgvAffineProverV1, RamLfeClassV1,
    RamLfeFunctionIdentityV1, RamLfePolicyV1, RamLfeProfileIdV1, RamLfeProgramKeyV1,
    RamLfeQueryLimitV1, RamLfeReferenceInputV1,
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    ram_lfe::{
        RamLfeExecutionContextV1, RamLfeReceiptV1, RamLfeReplayDomainV1, RamLfeReplayV1,
        RamLfeRequestV1,
    },
};
use iroha_fhe::bgv::{BgvCandidate, BgvProfile};

use super::*;

fn beneficiary() -> AccountId {
    AccountId::new(
        KeyPair::random_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

#[test]
fn affine_opening_proves_derivation_and_rejects_substitutions() {
    let key = IdentifierKey::generate().unwrap();
    let profile = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    let (prover, public, policy, request, result, tape, encrypted, evaluation) = {
        let plan = RamLfeBgvAffinePlanV1::for_proof(&profile).unwrap();
        let (prover, public, evaluation) =
            RamLfeBgvAffineProverV1::generate(&profile, &plan).unwrap();
        let opening_key = prover.opening_key();
        let program_key = RamLfeProgramKeyV1::from_bytes([0x93; 32]).unwrap();
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        // Emit F257 value 256 and a trailing zero. All 64 padded slots must
        // survive the transition from local decryption to derivation.
        for op in [
            Op::LoadInput(0, 1),
            Op::AddPlain(0, 0, 1),
            Op::Output(0),
            Op::Output(1),
        ] {
            builder.push(op).unwrap();
        }
        let tape = builder.finish().unwrap();
        let policy = RamLfePolicyV1 {
            function: RamLfeFunctionIdentityV1::commit(
                RamLfeClassV1::Affine,
                &program_key,
                &tape,
                RamLfeQueryLimitV1::new(1, 1).unwrap(),
            )
            .unwrap(),
            profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())
                .unwrap(),
            encryption_key: opening_key.encryption_key(),
            evaluation_key: opening_key.evaluation_key(),
            opening_key: opening_key.opening_key(),
            prf_key: key.commitment().unwrap(),
            relation: super::relation_id().unwrap(),
        };
        let input = RamLfeReferenceInputV1::from_bytes(&[255]).unwrap();
        let encrypted = plan.encrypt(&policy, &profile, &public, &input).unwrap();
        let ad = b"affine opening";
        let request = RamLfeRequestV1::from_ciphertext(
            RamLfeExecutionContextV1 {
                network: NetworkId::from_genesis_hash(
                    HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                        b"affine opening test genesis",
                    )),
                ),
                program_id: "phone_retail".parse().unwrap(),
                replay: RamLfeReplayV1 {
                    domain: RamLfeReplayDomainV1::IdentifierClaim,
                    nonce: [0x5a; 32],
                },
            },
            beneficiary(),
            ad,
            &encrypted.ciphertext().to_bytes(&profile).unwrap(),
            10,
        )
        .unwrap();
        let evaluator =
            RamLfeBgvAffineFunctionV1::prepare(&policy.function, &program_key, &tape, &plan)
                .unwrap()
                .bind_policy(&policy, &profile, &public, &evaluation)
                .unwrap();
        let result = evaluator
            .evaluate(&encrypted, ad, request.context.id().unwrap())
            .unwrap();
        (
            prover, public, policy, request, result, tape, encrypted, evaluation,
        )
    };
    let receipt =
        RamLfeReceiptV1::from_affine_evaluation(&policy, &request, result.statement(), 1).unwrap();
    let execution = execution::ExecutionContext {
        policy: &policy,
        request: &request,
        receipt: &receipt,
        now_ms: 1,
    };
    let material = execution::ExecutionMaterial {
        profile: &profile,
        public: &public,
        keys: &evaluation,
        input: encrypted.ciphertext(),
        output: result.ciphertext(),
    };
    execution::check_real_execution(&execution, material, &tape);
    let execution_material = material;

    let context = || OpeningContext {
        policy: &policy,
        receipt: &receipt,
        request: &request,
        requester: &request.beneficiary,
        now_ms: 1,
    };
    let material = decryption::OpeningMaterial {
        profile: &profile,
        public: &public,
        output: result.ciphertext(),
    };
    let mut proof =
        decryption::tests::check_real_opening(&context(), &key, &prover, material, &result);
    assert!(matches!(
        context().verify_execution_and_opening(execution_material, &proof, [], []),
        Err(Error::Incomplete)
    ));
    context().verify_derivation(&proof).unwrap();
    assert_eq!(proof.opening.receipt, receipt.commitment().unwrap());
    assert_eq!(proof.opening.opening_key, policy.opening_key);
    assert_eq!(proof.opening.prf_key, policy.prf_key);

    proof.packed_plaintext[47] ^= 1;
    assert!(matches!(
        context().verify_derivation(&proof),
        Err(Error::Rejected)
    ));
    proof.packed_plaintext[47] ^= 1;

    // The test program emits 255 + 1 followed by zero. Compare against the
    // expected private vector under an independent blinding.
    let mut expected_slots = [0; 64];
    expected_slots[0] = 256;
    let (_, expected) = circuit::Circuit::get()
        .unwrap()
        .trace(
            policy.function.id().unwrap().as_hash(),
            &key.0,
            &[0x73; 32],
            &expected_slots,
        )
        .unwrap();
    assert_eq!(proof.identifier, expected.identifier);

    let mut changed_receipt = receipt.clone();
    changed_receipt.output_ciphertext =
        iroha_crypto::RamLfeOutputCiphertextCommitmentV1::commit(b"other evaluated frame").unwrap();
    let mut changed_request = request.clone();
    changed_request.context.replay.nonce[0] ^= 1;
    let other = beneficiary();
    let changed_policy = RamLfePolicyV1 {
        prf_key: IdentifierKey::generate().unwrap().commitment().unwrap(),
        ..policy
    };
    for changed in [
        OpeningContext {
            receipt: &changed_receipt,
            ..context()
        },
        OpeningContext {
            request: &changed_request,
            ..context()
        },
        OpeningContext {
            requester: &other,
            ..context()
        },
        OpeningContext {
            policy: &changed_policy,
            ..context()
        },
        OpeningContext {
            now_ms: request.expires_at_ms,
            ..context()
        },
    ] {
        assert!(changed.verify_derivation(&proof).is_err());
        let no_read = std::iter::from_fn(|| panic!("invalid authority consumed a proof"));
        assert!(
            changed
                .verify_execution_and_opening(execution_material, &proof, no_read, [])
                .is_err()
        );
    }

    // Rebuild all public bindings for another nonce. Every public check
    // succeeds, but the proof transcript still belongs to the first receipt.
    let mut rebound = receipt.clone();
    rebound.replay = changed_request.context.replay;
    let replay = OpeningContext {
        receipt: &rebound,
        request: &changed_request,
        ..context()
    };
    proof.opening.receipt = rebound.commitment().unwrap();
    assert!(matches!(
        replay.verify_derivation(&proof),
        Err(Error::Rejected)
    ));
    assert!(
        replay
            .prove_opening(&key, &prover, material, &result, |_| panic!(
                "invalid request produced a proof"
            ))
            .is_err()
    );
    proof.opening.receipt = receipt.commitment().unwrap();

    proof.key_image[0] ^= 1;
    assert!(context().verify_derivation(&proof).is_err());
    proof.key_image[0] ^= 1;
    proof.identifier[0] ^= 1;
    assert!(context().verify_derivation(&proof).is_err());
    proof.identifier[0] ^= 1;
    assert!(proof.proof.pop().is_some());
    assert!(context().verify_derivation(&proof).is_err());
}
