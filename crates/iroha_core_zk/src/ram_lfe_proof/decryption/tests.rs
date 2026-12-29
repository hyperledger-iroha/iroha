//! Exercise real full-degree transitions and reject incomplete or rebound streams.

use iroha_zkp_vole::quicksilver::Relation;

use super::*;

// Only the combined claim verifier can return an identifier to callers.
// Exercise partial opening streams directly without exposing a second API.
fn check_prefix(
    context: &OpeningContext<'_>,
    material: OpeningMaterial<'_>,
    parts: impl IntoIterator<Item = OpeningPart>,
) -> Result<(), Error> {
    context.begin_opening(material, parts)?.finish().map(drop)
}

pub(in crate::ram_lfe_proof) fn check_real_opening(
    context: &OpeningContext<'_>,
    key: &IdentifierKey,
    prover: &RamLfeBgvAffineProverV1,
    material: OpeningMaterial<'_>,
    result: &RamLfeBgvAffineResultV1,
) -> DerivationProof {
    let (header, commitments, mut part) = context
        .with_prover(key, prover, material, result, |eq, inputs, header| {
            let binding = Binding::new(eq, &header, inputs.commitments())?;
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
        })
        .unwrap();
    let start = || OpeningPart::Derivation(Box::new(header.clone()), commitments.clone());
    // Reconstruct public equations after dropping the private phase.
    let eq = material.equations(context).unwrap();
    let mut binding = Binding::new(&eq, &header, commitments.clone()).unwrap();
    assert_eq!(binding.weights.len(), BLOCKS);
    assert!(
        binding.weights.iter().all(|w| w.len() == EQUATIONS
            && w.iter().filter(|r| r.phase.is_some()).count() == 2 * ROUNDS)
    );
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
    let rebound = Binding::new(&eq, &header, changed).unwrap();
    assert_ne!(binding.digest, rebound.digest);
    assert!(
        rebound
            .verify(0, transition::endpoint::<Weights>(), &part)
            .is_err()
    );

    assert!(matches!(
        check_prefix(context, material, []),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        check_prefix(context, material, [start()]),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        check_prefix(context, material, [start(), start()]),
        Err(Error::Rejected)
    ));
    for count in [0, BLOCKS - 1, BLOCKS + 1] {
        let wrong = OpeningPart::Derivation(Box::new(header.clone()), vec![[0; 48]; count]);
        assert!(matches!(
            check_prefix(context, material, [wrong]),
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
        check_prefix(context, material, [malformed()]),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        check_prefix(context, material, [start(), malformed()]),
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
        check_prefix(context, material, [start(), OpeningPart::Block(part)]),
        Err(Error::Incomplete)
    ));
    header
}

#[test]
fn block_binds_signed_limits_strides_padding_and_carry() {
    use super::super::circuit;
    let weights: Vec<_> = (0..EQUATIONS)
        .map(|i| Weights {
            prime: 562949954142209,
            constant: if i < 2 * ROUNDS { 258 } else { 2 },
            secret: [1; WIDTH],
            error: [1; WIDTH],
            phase: (i < 2 * ROUNDS).then_some([1; WIDTH]),
        })
        .collect();
    let row = Block {
        index: 0,
        weights: &weights,
        bounds: (1, 256),
    };
    assert_eq!(row.witness_bits(), 2_224_136);
    assert_eq!(row.constraints(), 2_214_017);
    let mut block = Zeroizing::new([0; BLOCK_BYTES]);
    block[0] = 1;
    // -1 secret, -1 error and -256 phase reduce to plaintext one.
    block[32] = 0xfe;
    block[33..41].copy_from_slice(&(-256i64).to_le_bytes());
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
        512,
        513,
        514,
        520,
        622,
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
            bounds: (1, 255),
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(
        Block {
            bounds: (0, 256),
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(Block { index: 1, ..row }.trace(&private).is_err());
    for (position, mask) in [(0, 1), (32, 1), (40, 128), (33, 1), (32 + RECORD + 1, 1)] {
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
    assert_eq!(encode_record(&mut bytes, -1, -21, 1, bound, 0), 0);
    assert_eq!(bytes[0], 2 | (43 << 2));
    let negative_bound = -i64::try_from(bound).expect("test bound fits in i64");
    assert_eq!(&bytes[1..], &negative_bound.to_le_bytes());
    assert_eq!(encode_record(&mut bytes, 1, 21, 0, bound, 0), 0);
    assert_eq!(bytes[0], 1 | (21 << 2));
    assert_eq!(&bytes[1..], &bound.to_le_bytes());
    for (secret, error, sign, lo, hi) in [
        (2, 0, 0, 0, 0),
        (0, -32, 0, 0, 0),
        (0, 0, 2, 1, 0),
        (0, 0, 1, 1 << 63, 0),
        (0, 0, 0, 1, 1),
    ] {
        assert_eq!(encode_record(&mut bytes, secret, error, sign, lo, hi), 1);
    }
}
