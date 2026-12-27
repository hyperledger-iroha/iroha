//! Stream the evaluator and opener proofs for the same full-degree BGV result.

use std::sync::mpsc::sync_channel;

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
    exercise_claim(false);
}

#[test]
#[ignore = "370 proofs totalling 4.60 GB, streamed without persistent storage"]
fn complete_affine_claim_stream() {
    exercise_claim(true);
}

fn exercise_claim(complete: bool) {
    let key = IdentifierKey::generate().unwrap();
    let profile = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    let (prover, public, policy, request, result, tape, encrypted, evaluation) = {
        let plan = RamLfeBgvAffinePlanV1::for_proof(&profile).unwrap();
        let (prover, public, evaluation) =
            RamLfeBgvAffineProverV1::generate(&profile, &plan).unwrap();
        let opening_key = prover.opening_key();
        let program_key = RamLfeProgramKeyV1::from_bytes([0x93; 32]).unwrap();
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        // One nonzero column per block. The last three inputs sum to 257,
        // preserving the first result 255 + 1 and its trailing zero.
        for op in [
            Op::LoadInput(0, 1),
            Op::AddPlain(0, 0, 1),
            Op::LoadInput(2, 17),
            Op::Add(0, 0, 2),
            Op::LoadInput(2, 33),
            Op::Add(0, 0, 2),
            Op::LoadInput(2, 63),
            Op::Add(0, 0, 2),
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
        let mut bytes = [0; 63];
        for (slot, value) in [(1, 255), (17, 2), (33, 3), (63, 252)] {
            bytes[slot - 1] = value;
        }
        let input = RamLfeReferenceInputV1::from_bytes(&bytes).unwrap();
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
    // The three other inputs sum to zero modulo 257. Use a separate
    // blinding to compute the expected identifier for [256, 0, ..., 0].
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

    // Rendezvous channels bound memory even if the opener is ready long
    // before the final product. Move the senders into the producers so
    // that EOF means the producer actually returned. Run the same path in
    // the ordinary suite, stopping each producer after its first part.
    let mut first_packed = None;
    std::thread::scope(|scope| {
        let (products, execution_rx) = sync_channel(0);
        let (openings, opening_rx) = sync_channel(0);
        let program = &tape;
        let evaluator = scope.spawn(move || {
            execution.prove_execution(execution_material, &[0x93; 32], program, |part| {
                products.send(part).map_err(|_| Error::Incomplete)?;
                if complete {
                    Ok(())
                } else {
                    Err(Error::Incomplete)
                }
            })
        });
        let opener_context = context();
        let (secret, owner, evaluated) = (&key, &prover, &result);
        let opener = scope.spawn(move || {
            opener_context.prove_opening(secret, owner, material, evaluated, |part| {
                openings.send(part).map_err(|_| Error::Incomplete)?;
                if complete {
                    Ok(())
                } else {
                    Err(Error::Incomplete)
                }
            })
        });
        let mut counts = [0u64; 4];
        let [columns, blocks, transitions, headers] = &mut counts;
        let mut bytes = [0u64; 4];
        let [
            projection_bytes,
            product_bytes,
            decryption_bytes,
            derivation_bytes,
        ] = &mut bytes;
        let verified = context().verify_execution_and_opening(
            execution_material,
            execution_rx.into_iter().inspect(|part| match part {
                execution::ExecutionPart::Projection(p) => {
                    *columns += 1;
                    if complete && (*columns).is_multiple_of(16) {
                        eprintln!("Received {columns} columns");
                    }
                    *projection_bytes += p.proof.len() as u64
                }
                execution::ExecutionPart::Product { proof, .. } => {
                    *blocks += 1;
                    if complete && (*blocks).is_multiple_of(16) {
                        eprintln!("Received {blocks} blocks");
                    }
                    *product_bytes += proof.len() as u64
                }
            }),
            opening_rx.into_iter().inspect(|part| match part {
                decryption::OpeningPart::Derivation(sent, commitments) => {
                    assert_eq!(commitments.len(), decryption::BLOCKS);
                    *derivation_bytes += sent.proof.len() as u64;
                    assert_eq!(sent.identifier, expected.identifier);
                    first_packed = Some(sent.packed_plaintext);
                    *headers += 1;
                }
                decryption::OpeningPart::Block(p) => {
                    *transitions += 1;
                    if complete && (*transitions).is_multiple_of(32) {
                        eprintln!("Received {transitions} transitions");
                    }
                    *decryption_bytes += p.proof.len() as u64
                }
            }),
        );
        let execution_result = evaluator.join().unwrap();
        let opening_result = opener.join().unwrap();
        if complete {
            execution_result.unwrap();
            opening_result.unwrap();
            assert_eq!(verified.unwrap(), expected.identifier);
            let schedule = proof_workload().unwrap();
            assert_eq!(counts, schedule.map(|row| row.repetitions));
            assert_eq!(
                bytes,
                schedule.map(|row| row.repetitions * row.proof_bytes as u64)
            );
            assert_eq!(bytes.iter().sum::<u64>(), 4_598_369_648);
            eprintln!("Verified {counts:?} proofs and {bytes:?} proof bytes by relation");
        } else {
            assert!(matches!(execution_result, Err(Error::Incomplete)));
            assert!(matches!(opening_result, Err(Error::Incomplete)));
            assert!(matches!(verified, Err(Error::Incomplete)));
            assert_eq!(counts, [1, 0, 0, 1]);
        }
    });
    if complete {
        return;
    }
    execution::check_real_execution(&execution, execution_material, &tape);
    let mut proof =
        decryption::tests::check_real_opening(&context(), &key, &prover, material, &result);
    assert_ne!(first_packed.unwrap(), proof.packed_plaintext);
    let header = |evidence: &DerivationProof| {
        decryption::OpeningPart::Derivation(
            Box::new(evidence.clone()),
            vec![[0; 48]; decryption::BLOCKS],
        )
    };
    assert!(matches!(
        context().verify_execution_and_opening(execution_material, [], [header(&proof)]),
        Err(Error::Incomplete)
    ));
    context().verify_derivation(&proof).unwrap();
    assert_eq!(proof.opening.receipt, receipt.commitment().unwrap());
    assert_eq!(proof.opening.opening_key, policy.opening_key);
    assert_eq!(proof.opening.prf_key, policy.prf_key);

    proof.packed_plaintext[47] ^= 1;
    let no_execution = std::iter::from_fn(|| panic!("invalid opening consumed execution"));
    assert!(matches!(
        context().verify_execution_and_opening(execution_material, no_execution, [header(&proof)]),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        context().verify_derivation(&proof),
        Err(Error::Rejected)
    ));
    proof.packed_plaintext[47] ^= 1;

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
                .verify_execution_and_opening(execution_material, no_read, [header(&proof)])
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
