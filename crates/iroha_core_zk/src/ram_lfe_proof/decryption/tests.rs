//! Exercise real full-degree transitions and reject incomplete or rebound streams.

use iroha_zkp_vole::quicksilver::Relation;

use super::*;

// Only the combined claim verifier can return an identifier to callers.
// Exercise partial opening streams directly without exposing a second API.
fn check_prefix(
    context: &OpeningContext<'_>,
    material: OpeningMaterial<'_>,
    registered: &[[u8; 48]],
    parts: impl IntoIterator<Item = OpeningPart>,
) -> Result<(), Error> {
    context
        .begin_opening(material, registered, parts)?
        .finish()
        .map(drop)
}

pub(in crate::ram_lfe_proof) fn check_real_opening(
    context: &OpeningContext<'_>,
    key: &IdentifierKey,
    prover: &RamLfeBgvAffineProverV1,
    blinds: &KeyBlinds,
    registered: &[[u8; 48]],
    material: OpeningMaterial<'_>,
    result: &RamLfeBgvAffineResultV1,
) -> DerivationProof {
    let (header, commitments, mut part) = context
        .with_prover(
            key,
            prover,
            blinds,
            material,
            result,
            |eq, inputs, header| {
                let binding = Binding::new(eq, registered, &header, inputs.commitments())?;
                let first = inputs.trace(&binding, 0, &[0; CARRY_BYTES])?;
                assert_eq!(first.images.previous, transition::endpoint::<Weights>());
                assert_eq!(first.images.message, header.packed_plaintext);
                assert_eq!(first.images.block, binding.commitments[0]);
                let second = inputs.trace(&binding, 1, &first.carry)?;
                assert_eq!(second.images.previous, first.images.next);
                assert_ne!(second.images.block, first.images.block);
                let part = binding.prove(0, first)?;
                assert_eq!(part.proof.len(), BLOCK_PROOF_BYTES);
                Ok((header, binding.commitments, part))
            },
        )
        .unwrap();
    let start = || OpeningPart::Derivation(Box::new(header.clone()), commitments.clone());
    // Reconstruct public equations after dropping the private phase.
    let eq = material.equations(context).unwrap();
    let mut binding = Binding::new(&eq, registered, &header, commitments.clone()).unwrap();
    let mut wrong_secret = registered.to_vec();
    wrong_secret[0][0] ^= 1;
    let another = Binding::new(&eq, &wrong_secret, &header, commitments.clone()).unwrap();
    assert_ne!(binding.digest, another.digest);
    assert!(
        another
            .verify(0, transition::endpoint::<Weights>(), &part)
            .is_err()
    );
    assert_eq!(binding.weights.len(), BLOCKS);
    assert!(binding.weights.iter().all(|w| w.len() == EQUATIONS));
    binding
        .verify(0, transition::endpoint::<Weights>(), &part)
        .unwrap();
    assert!(
        binding
            .verify(1, transition::endpoint::<Weights>(), &part)
            .is_err()
    );
    assert!(
        binding
            .verify(BLOCKS - 1, transition::endpoint::<Weights>(), &part)
            .is_err()
    );
    assert!(binding.verify(0, [1; 48], &part).is_err());
    binding.packed[0] ^= 1;
    assert!(
        binding
            .verify(0, transition::endpoint::<Weights>(), &part)
            .is_err()
    );
    binding.packed[0] ^= 1;
    part.next[0] ^= 1;
    assert!(
        binding
            .verify(0, transition::endpoint::<Weights>(), &part)
            .is_err()
    );
    part.next[0] ^= 1;
    let mut changed = commitments.clone();
    changed.swap(BLOCKS - 1, BLOCKS - 2);
    let rebound = Binding::new(&eq, registered, &header, changed).unwrap();
    assert_ne!(binding.digest, rebound.digest);
    assert!(
        rebound
            .verify(0, transition::endpoint::<Weights>(), &part)
            .is_err()
    );

    assert!(matches!(
        check_prefix(context, material, registered, []),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        check_prefix(context, material, registered, [start()]),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        check_prefix(context, material, registered, [start(), start()]),
        Err(Error::Rejected)
    ));
    for count in [0, BLOCKS - 1, BLOCKS + 1] {
        let wrong = OpeningPart::Derivation(Box::new(header.clone()), vec![[0; 48]; count]);
        assert!(matches!(
            check_prefix(context, material, registered, [wrong]),
            Err(Error::Rejected)
        ));
    }
    let malformed = || {
        OpeningPart::Block(DecryptionBlock {
            next: transition::endpoint::<Weights>(),
            proof: Vec::new(),
        })
    };
    assert!(matches!(
        check_prefix(context, material, registered, [malformed()]),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        check_prefix(context, material, registered, [start(), malformed()]),
        Err(Error::Rejected)
    ));
    let duplicate = DecryptionBlock {
        next: part.next,
        proof: part.proof.clone(),
    };
    assert!(matches!(
        check_prefix(
            context,
            material,
            registered,
            [
                start(),
                OpeningPart::Block(duplicate),
                OpeningPart::Block(DecryptionBlock {
                    next: part.next,
                    proof: part.proof.clone()
                })
            ]
        ),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        check_prefix(
            context,
            material,
            registered,
            [start(), OpeningPart::Block(part)]
        ),
        Err(Error::Incomplete)
    ));
    header
}

#[test]
fn block_binds_signed_limits_strides_padding_and_carry() {
    use super::super::circuit;
    let weights: Vec<_> = (0..EQUATIONS)
        .map(|_| Weights {
            prime: 562949954142209,
            constant: 257,
            secret: [1; WIDTH],
            phase: [1; WIDTH],
        })
        .collect();
    let mut secret = Zeroizing::new([0; 64]);
    secret[0] = 1;
    secret[32] = 2;
    let registered = key_generation::image(&secret);
    let row = Block {
        index: 0,
        weights: &weights,
        bounds: (registered, 256),
    };
    assert_eq!(row.witness_bits(), 1_465_616);
    assert_eq!(row.constraints(), 1_457_337);
    let mut block = Zeroizing::new([0; BLOCK_BYTES]);
    block[0] = 1;
    // The registered secret starts with -1. Phase -256 reduces to plaintext one.
    block[32..96].copy_from_slice(&secret[..]);
    block[96..104].copy_from_slice(&(-256i64).to_le_bytes());
    let mut packed = [0; 256];
    packed[0] = 1;
    let private = Private {
        block: &block[..],
        blinding: &[0x91; 32],
        message: &packed,
        previous: &[0; CARRY_BYTES],
        next_salt: &[0; 32],
    };
    let trace = row.trace(&private).unwrap();
    assert_eq!(
        trace.images.block,
        transition::commitment::<Weights>(0, &block[..])
    );
    assert_eq!(trace.images.previous, transition::endpoint::<Weights>());
    assert_eq!(trace.images.next, transition::endpoint::<Weights>());
    assert_eq!(*trace.carry, [0; CARRY_BYTES]);
    let mut check = circuit::Trace::empty(0);
    check.bytes = trace.bytes;
    row.emit(&trace.images, &mut check);
    assert!(!check.invalid);
    assert_eq!(check.constraints, row.constraints());
    for bit in [
        256,
        8 * (32 + 32), // registered salt
        8 * (32 + 64), // first secret trit
        8 * (32 + 64) + 1,
        8 * (32 + 96),              // first phase
        8 * (32 + 96 + RECORD) - 1, // phase sign
        8 * (32 + BLOCK_BYTES),
        8 * (64 + BLOCK_BYTES),
        8 * (320 + BLOCK_BYTES),
        8 * (320 + BLOCK_BYTES + CARRY_BYTES),
        row.witness_bits() - 1,
    ] {
        check.bytes[bit / 8] ^= 1 << (bit % 8);
        check.invalid = false;
        row.emit(&trace.images, &mut check);
        assert!(check.invalid, "bit {bit}");
        check.bytes[bit / 8] ^= 1 << (bit % 8);
    }
    assert!(
        Block {
            bounds: (registered, 255),
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(
        Block {
            bounds: ([0; 48], 256),
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(Block { index: 1, ..row }.trace(&private).is_err());
    for (position, mask) in [(0, 1), (32, 1), (64, 1), (96, 1), (96 + RECORD, 1)] {
        let mut bad = block.clone();
        bad[position] ^= mask;
        assert!(
            row.trace(&Private {
                block: &bad[..],
                ..private
            })
            .is_err()
        );
    }
    let mut previous = [0; CARRY_BYTES];
    previous[39] = 128;
    assert!(
        row.trace(&Private {
            previous: &previous,
            ..private
        })
        .is_err()
    );
    previous[39] = 0;
    previous[32] = 1;
    let linked = row
        .trace(&Private {
            previous: &previous,
            ..private
        })
        .unwrap();
    assert_ne!(linked.images.next, transition::endpoint::<Weights>());
    assert_eq!(linked.carry[32], 1);
}

#[test]
fn record_encoding_rejects_truncation_before_commitment() {
    let mut bytes = [0; RECORD];
    let bound = 4_666_572_550_426_329_344;
    assert_eq!(encode_record(&mut bytes, 1, bound, 0), 0);
    let negative_bound = -i64::try_from(bound).expect("test bound fits in i64");
    assert_eq!(&bytes[..], &negative_bound.to_le_bytes());
    assert_eq!(encode_record(&mut bytes, 0, bound, 0), 0);
    assert_eq!(&bytes[..], &bound.to_le_bytes());
    for (sign, lo, hi) in [(2, 1, 0), (0, 1 << 63, 0), (1, 1, 1)] {
        assert_eq!(encode_record(&mut bytes, sign, lo, hi), 1);
    }
}
