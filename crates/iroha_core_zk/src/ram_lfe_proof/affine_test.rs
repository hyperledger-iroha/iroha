//! Stream the client, evaluator and opener proofs for the same full-degree BGV result.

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
#[ignore = "1,024 registration proofs and 498 claim proofs, streamed without persistent storage"]
fn complete_affine_claim_stream() {
    exercise_claim(true);
}

fn exercise_claim(complete: bool) {
    let key = IdentifierKey::generate().unwrap();
    let profile = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    let (prover, public, policy, request, result, tape, encrypted, client, evaluation) = {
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
        let (encrypted, client) = input::InputMaterial {
            policy: &policy,
            profile: &profile,
            public: &public,
        }
        .encrypt(&input)
        .unwrap();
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
            prover, public, policy, request, result, tape, encrypted, client, evaluation,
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
    let keys = key_generation::KeyMaterial {
        policy: &policy,
        profile: &profile,
        public: &public,
        evaluation: &evaluation,
    };
    let (blinds, verified_keys, registered) =
        key_generation::tests::registration(keys, &prover, complete);
    let seals = &blinds;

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
    // the ordinary suite, ending the client stream after one transition.
    let mut first_packed = None;
    let mut input_prefix = Vec::new();
    std::thread::scope(|scope| {
        let (inputs, input_rx) = sync_channel(0);
        let submitted = &request;
        let sender = scope.spawn(move || {
            client.prove(submitted, 1, |part| {
                let is_header = matches!(part, input::InputPart::Commitments { .. });
                inputs.send(part).map_err(|_| Error::Incomplete)?;
                if complete || is_header {
                    Ok(())
                } else {
                    Err(Error::Incomplete)
                }
            })
        });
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
            opener_context.prove_opening(secret, owner, seals, material, evaluated, |part| {
                openings.send(part).map_err(|_| Error::Incomplete)?;
                if complete {
                    Ok(())
                } else {
                    Err(Error::Incomplete)
                }
            })
        });
        let mut counts = [0u64; 5];
        let [input_blocks, columns, blocks, transitions, headers] = &mut counts;
        let mut bytes = [0u64; 5];
        let [
            input_bytes,
            projection_bytes,
            product_bytes,
            decryption_bytes,
            derivation_bytes,
        ] = &mut bytes;
        let input_stream = input_rx.into_iter().inspect(|part| match part {
            input::InputPart::Commitments { message, blocks } => {
                assert_eq!(blocks.len(), input::BLOCKS);
                if !complete {
                    input_prefix.push(input::InputPart::Commitments {
                        message: *message,
                        blocks: blocks.clone(),
                    });
                }
            }
            input::InputPart::Block { next, proof } => {
                if !complete {
                    input_prefix.push(input::InputPart::Block {
                        next: *next,
                        proof: proof.clone(),
                    });
                }
                *input_blocks += 1;
                *input_bytes += proof.len() as u64;
                if complete && (*input_blocks).is_multiple_of(16) {
                    eprintln!("Received {input_blocks} client blocks");
                }
            }
        });
        let execution_stream = execution_rx.into_iter().inspect(|part| match part {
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
        });
        let opening_stream = opening_rx.into_iter().inspect(|part| match part {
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
        });
        let verified = if let Some(keys) = verified_keys.as_ref() {
            context().verify_claim(
                keys,
                execution_material,
                input_stream,
                execution_stream,
                opening_stream,
            )
        } else {
            // A prefix test can only exercise rejection. It never constructs
            // a verified registration or reaches the public success path.
            context().verify_streams(
                &registered,
                execution_material,
                input_stream,
                execution_stream,
                opening_stream,
            )
        };
        let client_result = sender.join().unwrap();
        let execution_result = evaluator.join().unwrap();
        let opening_result = opener.join().unwrap();
        if complete {
            client_result.unwrap();
            execution_result.unwrap();
            opening_result.unwrap();
            assert_eq!(verified.unwrap(), expected.identifier);
            let schedule = proof_workload().unwrap();
            assert_eq!(counts, schedule.map(|row| row.repetitions));
            assert_eq!(
                bytes,
                schedule.map(|row| row.repetitions * row.proof_bytes as u64)
            );
            assert_eq!(bytes.iter().sum::<u64>(), 2_460_950_636);
            eprintln!("Verified {counts:?} proofs and {bytes:?} proof bytes by relation");
        } else {
            assert!(matches!(client_result, Err(Error::Incomplete)));
            assert!(matches!(execution_result, Err(Error::Incomplete)));
            assert!(matches!(opening_result, Err(Error::Incomplete)));
            assert!(matches!(verified, Err(Error::Incomplete)));
            assert_eq!(counts, [1, 0, 0, 0, 1]);
        }
    });
    if complete {
        return;
    }
    check_input_prefix(
        input::InputMaterial {
            policy: &policy,
            profile: &profile,
            public: &public,
        },
        &request,
        execution_material.input,
        &input_prefix,
    );
    drop(input_prefix);
    execution::check_real_execution(&execution, execution_material, &tape);
    let mut proof = decryption::tests::check_real_opening(
        &context(),
        &key,
        &prover,
        seals,
        &registered,
        material,
        &result,
    );
    assert_ne!(first_packed.unwrap(), proof.packed_plaintext);
    let header = |evidence: &DerivationProof| {
        decryption::OpeningPart::Derivation(
            Box::new(evidence.clone()),
            vec![[0; 48]; decryption::BLOCKS],
        )
    };
    assert!(matches!(
        context().verify_streams(&registered, execution_material, [], [], [header(&proof)]),
        Err(Error::Incomplete)
    ));
    context().verify_derivation(&proof).unwrap();
    assert_eq!(proof.opening.receipt, receipt.commitment().unwrap());
    assert_eq!(proof.opening.opening_key, policy.opening_key);
    assert_eq!(proof.opening.prf_key, policy.prf_key);

    proof.packed_plaintext[47] ^= 1;
    let no_execution = std::iter::from_fn(|| panic!("invalid opening consumed execution"));
    assert!(matches!(
        context().verify_streams(
            &registered,
            execution_material,
            [],
            no_execution,
            [header(&proof)]
        ),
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
                .verify_streams(
                    &registered,
                    execution_material,
                    [],
                    no_read,
                    [header(&proof)]
                )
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
            .prove_opening(&key, &prover, seals, material, &result, |_| panic!(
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

fn check_input_prefix(
    material: input::InputMaterial<'_>,
    request: &RamLfeRequestV1,
    ciphertext: &iroha_fhe::bgv::Ciphertext,
    prefix: &[input::InputPart],
) {
    use input::InputPart::{Block, Commitments};

    let [Commitments { message, blocks }, Block { next, proof }] = prefix else {
        panic!("expected the client header and first transition");
    };
    let header = || Commitments {
        message: *message,
        blocks: blocks.clone(),
    };
    let block = || Block {
        next: *next,
        proof: proof.clone(),
    };
    // A valid prefix reaches EOF. A bad transition must take precedence
    // over the EOF encountered while filling the same verification window.
    assert!(matches!(
        material.verify(request, 1, ciphertext, [header(), block()]),
        Err(Error::Incomplete)
    ));
    let reject = |parts| {
        assert!(matches!(
            material.verify(request, 1, ciphertext, parts),
            Err(Error::Rejected)
        ));
    };
    reject(vec![block(), header()]);
    reject(vec![header(), header()]);
    reject(vec![header(), block(), block()]);
    reject(vec![Commitments {
        message: *message,
        blocks: blocks[1..].to_vec(),
    }]);
    let mut changed_message = *message;
    changed_message[0] ^= 1;
    reject(vec![
        Commitments {
            message: changed_message,
            blocks: blocks.clone(),
        },
        block(),
    ]);
    // The first transition must bind the order of the final two commitments.
    let mut reordered = blocks.clone();
    reordered.swap(input::BLOCKS - 2, input::BLOCKS - 1);
    reject(vec![
        Commitments {
            message: *message,
            blocks: reordered,
        },
        block(),
    ]);
    let mut changed_next = *next;
    changed_next[0] ^= 1;
    reject(vec![
        header(),
        Block {
            next: changed_next,
            proof: proof.clone(),
        },
    ]);
    reject(vec![
        header(),
        Block {
            next: *next,
            proof: proof[..proof.len() - 1].to_vec(),
        },
    ]);

    let mut nonce = request.clone();
    nonce.context.replay.nonce[0] ^= 1;
    let mut recipient = request.clone();
    recipient.beneficiary = beneficiary();
    let mut ad = request.clone();
    ad.associated_data = iroha_crypto::RamLfeAssociatedDataHashV1::commit(b"other data").unwrap();
    let mut extended = request.clone();
    extended.expires_at_ms += 1;
    for changed in [nonce, recipient, ad, extended] {
        assert!(matches!(
            material.verify(&changed, 1, ciphertext, [header(), block()]),
            Err(Error::Rejected)
        ));
    }

    let no_read = || std::iter::from_fn(|| panic!("invalid client material consumed a proof"));
    assert!(matches!(
        material.verify(request, request.expires_at_ms, ciphertext, no_read()),
        Err(Error::Policy)
    ));
    let (other, _) = material
        .encrypt(&RamLfeReferenceInputV1::from_bytes(b"other input").unwrap())
        .unwrap();
    assert!(matches!(
        material.verify(request, 1, other.ciphertext(), no_read()),
        Err(Error::Policy)
    ));
    let wrong_policy = RamLfePolicyV1 {
        encryption_key: iroha_crypto::RamLfeEncryptionKeyCommitmentV1::commit(b"other key")
            .unwrap(),
        ..material.policy.clone()
    };
    let wrong_key = input::InputMaterial {
        policy: &wrong_policy,
        ..material
    };
    assert!(matches!(
        wrong_key.verify(request, 1, ciphertext, no_read()),
        Err(Error::Policy)
    ));
}
