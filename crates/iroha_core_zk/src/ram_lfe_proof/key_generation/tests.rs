//! Full-profile key registration, stream rejection and field-boundary checks.

use super::*;
use iroha_zkp_vole::quicksilver::Relation;
use std::sync::mpsc::sync_channel;

// Replay every projected key equation with signed integer arithmetic before
// paying for a full stream. No circuit digit selection or modular adders are
// used here. Even 32,768 * 23 products of 60-bit weights and 6-bit signed
// coefficients fit in i128.
fn check_registration_sums(inputs: &Records, binding: &Binding, first: &[u8]) {
    let mut totals = Zeroizing::new([0i128; ROWS]);
    for (index, rows) in binding.weights.iter().enumerate() {
        let secret = &inputs.secret[index / 4][32 + index % 4 * (WIDTH / 4)..];
        let errors = &inputs.errors[index][32..];
        for (r, row) in rows.iter().enumerate() {
            let mut sum = i128::from(row.constant);
            for (position, &weight) in row.secret.iter().enumerate() {
                let pair = secret[position / 4] >> (2 * (position % 4)) & 3;
                assert!(pair < 3);
                sum += i128::from(weight) * (i128::from(pair & 1) - i128::from(pair >> 1));
            }
            for (&weight, &raw) in row.error.iter().flatten().zip(errors) {
                let signed = i128::from(raw & 31) - i128::from(raw & 32);
                sum += i128::from(weight) * signed;
            }
            totals[r] += sum;
            if index == 0 {
                let offset = 32 + 8 * r;
                let value = u64::from_le_bytes(first[offset..offset + 8].try_into().unwrap());
                assert!(i128::from(value) == sum.rem_euclid(i128::from(row.prime)));
            }
        }
    }
    for (r, row) in binding.weights[0].iter().enumerate() {
        assert!(
            totals[r].rem_euclid(i128::from(row.prime)) == 0,
            "registration row {r}"
        );
    }
}

pub(in crate::ram_lfe_proof) fn registration(
    keys: KeyMaterial<'_>,
    prover: &RamLfeBgvAffineProverV1,
    complete: bool,
) -> (KeyBlinds, Option<VerifiedKeys>, Vec<[u8; 48]>) {
    let mut other = *keys.policy;
    other.prf_key = super::super::IdentifierKey::generate()
        .unwrap()
        .commitment()
        .unwrap();
    if complete {
        let (blinds, verified) = std::thread::scope(|scope| {
            let (tx, rx) = sync_channel(0);
            let sender = scope.spawn(move || {
                keys.prove(prover, |part| tx.send(part).map_err(|_| Error::Incomplete))
            });
            let mut count = 0;
            let mut bytes = 0u64;
            let verified = keys
                .verify(rx.into_iter().inspect(|part| {
                    if let KeyPart::Block { proof, .. } = part {
                        count += 1;
                        bytes += proof.len() as u64;
                        if count % 64 == 0 {
                            eprintln!("Received {count} registration blocks");
                        }
                    }
                }))
                .unwrap();
            assert_eq!(count, 1024);
            assert_eq!(bytes, 6_864_556_032);
            eprintln!("Verified {count} registration proofs and {bytes} proof bytes");
            (sender.join().unwrap().unwrap(), verified)
        });
        assert!(verified.images(&other).is_err());
        let images = verified.images(keys.policy).unwrap().to_vec();
        return (blinds, Some(verified), images);
    }

    let sanitized = RamLfePolicyV1 {
        relation: iroha_crypto::RamLfeBgvAffineSanitizerV1::relation_id().unwrap(),
        ..*keys.policy
    };
    // A local masking policy cannot take the unmasked registration path.
    assert!(matches!(
        KeyMaterial {
            policy: &sanitized,
            ..keys
        }
        .verify([KeyPart::Commitments {
            secret: vec![],
            errors: vec![]
        }]),
        Err(Error::Policy)
    ));
    assert!(matches!(keys.verify([]), Err(Error::Incomplete)));
    assert!(matches!(
        keys.verify([KeyPart::Block {
            next: [0; 48],
            proof: vec![]
        }]),
        Err(Error::Rejected)
    ));
    let public = keys.public().unwrap();
    let blinds = KeyBlinds {
        policy: public.policy,
        salts: (0..CHUNKS).map(|_| random_bytes().unwrap()).collect(),
    };
    assert!(blinds.open(&other, &[0; N]).is_err());
    assert!(blinds.open(keys.policy, &[0; N - 1]).is_err());
    assert!(blinds.open(keys.policy, &[-2; N]).is_err());
    let inputs = keys.records(prover, &public, &blinds).unwrap();
    let registered: Vec<_> = inputs.secret.iter().map(image).collect();
    let errors: Vec<_> = inputs
        .errors
        .iter()
        .enumerate()
        .map(|(i, v)| transition::commitment::<Weights>(i, &v[..]))
        .collect();
    assert!(
        public
            .bind(keys.profile, registered.clone(), vec![])
            .is_err()
    );
    assert!(public.bind(keys.profile, vec![], errors.clone()).is_err());
    let mut binding = public
        .bind(keys.profile, registered.clone(), errors)
        .unwrap();
    let zero = transition::endpoint::<Weights>();
    let first = inputs.trace(&binding, 0, &[0; Weights::CARRY]).unwrap();
    check_registration_sums(&inputs, &binding, &first.carry);
    let next = first.images.next;
    assert_eq!(first.images.previous, zero);
    let second = inputs.trace(&binding, 1, &first.carry).unwrap();
    assert_eq!(second.images.previous, next);
    assert_eq!(second.images.message, first.images.message);
    assert_ne!(second.images.block, first.images.block);
    let mut proof = backend::prove_key(
        &binding.block(0),
        &first.images.statement(binding.digest, 0),
        &first.images,
        &first.bytes,
    )
    .unwrap();
    binding.verify(0, zero, next, &proof).unwrap();
    assert!(binding.verify(0, [1; 48], next, &proof).is_err());
    assert!(binding.verify(1, zero, next, &proof).is_err());
    assert!(binding.verify(BLOCKS - 1, zero, next, &proof).is_err());
    binding.secret[0][0] ^= 1;
    assert!(binding.verify(0, zero, next, &proof).is_err());
    binding.secret[0][0] ^= 1;
    proof[0] ^= 1;
    assert!(binding.verify(0, zero, next, &proof).is_err());
    assert!(binding.verify(0, zero, next, &proof[1..]).is_err());
    (blinds, None, registered)
}

#[test]
fn key_block_checks_all_error_bits_shared_trits_and_special_limbs() {
    let profile = iroha_fhe::bgv::BgvCandidate::AffineF257
        .review_parameters()
        .unwrap();
    let mut weights = vec![];
    for &q in profile.main_primes.iter().chain(&profile.special_primes) {
        for _ in 0..ROUNDS {
            let mut weight = Weights {
                prime: q,
                constant: 0,
                secret: [q - 1; WIDTH],
                error: [[q - 1; WIDTH]; ERRORS],
            };
            // (-1)*(-1) + (-21)*(-1) + 21*(-1) = 1.
            weight.constant = q - 1;
            weights.push(weight);
        }
    }
    let block = Block {
        index: 3,
        weights: &weights,
        bounds: 21,
    };
    assert_eq!(
        (block.witness_bits(), block.constraints()),
        (2_433_720, 2_428_418)
    );
    let mut errors = [0u8; Weights::BLOCK_BYTES];
    errors[0] = 1;
    errors[32] = 43;
    errors[Weights::BLOCK_BYTES - 1] = 21;
    let mut message = [0; 32];
    message[31] = 2 << 6;
    let trace = |errors: &[u8], message: &[u8], previous: &[u8]| {
        block.trace(&Private {
            block: errors,
            blinding: &[1; 32],
            message,
            previous,
            next_salt: &[0; 32],
        })
    };
    let zero = [0; Weights::CARRY];
    let result = trace(&errors, &message, &zero).unwrap();
    assert_eq!(result.images.next, transition::endpoint::<Weights>());
    assert!(trace(&errors, &message, &zero[1..]).is_err());
    let mut bad = zero;
    bad[39] = 0x80;
    assert!(trace(&errors, &message, &bad).is_err());
    bad[39] = 1;
    assert!(trace(&errors, &message, &bad).is_err());
    for value in [22, 42, 64, 128] {
        let mut modified = errors;
        modified[Weights::BLOCK_BYTES - 1] = value;
        assert!(trace(&modified, &message, &zero).is_err());
    }
    message[31] = 3 << 6;
    assert!(trace(&errors, &message, &zero).is_err());
}
