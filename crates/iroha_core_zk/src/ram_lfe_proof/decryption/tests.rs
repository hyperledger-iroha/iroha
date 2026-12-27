//! Exercise real full-degree key and phase proofs and reject partial delivery.

use iroha_zkp_vole::quicksilver::Relation;

use super::*;

pub(in crate::ram_lfe_proof) fn check_real_opening(
    context: &OpeningContext<'_>,
    key: &IdentifierKey,
    prover: &RamLfeBgvAffineProverV1,
    material: OpeningMaterial<'_>,
    result: &RamLfeBgvAffineResultV1,
) -> DerivationProof {
    let (header, last) = context
        .with_prover(key, prover, material, result, |eq, inputs, header| {
            let binding = Binding::new(&header)?;
            let key_row = eq.row(0, 0);
            assert_eq!(key_row.witness_bits(), 3_931_648);
            assert_eq!(key_row.constraints(), 3_896_949);
            let first = binding.prove(&key_row, &inputs.coefficient(0))?;
            let last = binding.prove(&eq.row(0, eq.width() - 1), &inputs.coefficient(0))?;
            assert_eq!(first.secret, last.secret);
            assert_eq!(first.coefficient, last.coefficient);
            assert_eq!(first.proof.len(), ROW_PROOF_BYTES);
            // Exercise the independent witness constructor at off-stride
            // positions and at the last nonzero position of the embedding.
            for index in [1, N - N / 128, N - 1] {
                for position in [eq.primes.len() - 1, eq.primes.len()] {
                    let (_, images) = eq.row(index, position).trace(&inputs.coefficient(index))?;
                    assert_eq!(first.secret, images.secret);
                    assert_ne!(first.coefficient, images.coefficient);
                    assert_eq!(header.packed_plaintext, images.packed);
                }
            }
            // Stream the complete first coefficient through the public
            // verifier, including the boundary from key to ciphertext.
            // Retain the final row for independent checks after the
            // producer drops its private phase.
            let mut consumed = 0;
            let last_row = DecryptionRow {
                secret: last.secret,
                coefficient: last.coefficient,
                proof: last.proof.clone(),
            };
            let rows = std::iter::once(first)
                .chain((1..eq.width() - 1).map(|position| {
                    binding
                        .prove(&eq.row(0, position), &inputs.coefficient(0))
                        .unwrap()
                }))
                .chain(std::iter::once(last_row))
                .inspect(|_| consumed += 1)
                .map(OpeningPart::Row);
            let parts =
                std::iter::once(OpeningPart::Derivation(Box::new(header.clone()))).chain(rows);
            assert!(matches!(
                context.verify_opening(material, parts),
                Err(Error::Incomplete)
            ));
            assert_eq!(consumed, eq.width());
            Ok((header, last))
        })
        .unwrap();
    // Rebuild verifier inputs after dropping the entire private phase.
    let eq = material.equations(context).unwrap();
    let binding = Binding::new(&header).unwrap();
    assert_eq!(material.output.level(), 1);
    assert_eq!(eq.width(), 8);
    binding.verify(&eq.row(0, eq.width() - 1), &last).unwrap();
    assert!(binding.verify(&eq.row(0, 1), &last).is_err());
    let start = || OpeningPart::Derivation(Box::new(header.clone()));
    assert!(matches!(
        context.verify_opening(material, []),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        context.verify_opening(material, [start()]),
        Err(Error::Incomplete)
    ));
    assert!(matches!(
        context.verify_opening(material, [start(), start()]),
        Err(Error::Rejected)
    ));
    assert!(matches!(
        context.verify_opening(material, [start(), OpeningPart::Row(last)]),
        Err(Error::Rejected)
    ));
    let missing_header = OpeningPart::Row(DecryptionRow {
        secret: [0; 48],
        coefficient: [0; 48],
        proof: Vec::new(),
    });
    assert!(matches!(
        context.verify_opening(material, [missing_header]),
        Err(Error::Rejected)
    ));

    header
}

#[test]
fn direct_rows_require_exact_secret_error_phase_and_packing() {
    use super::super::circuit::Trace;
    use iroha_zkp_vole::quicksilver::is_satisfied;
    let mut mask = [0; 256];
    mask[0] = 257;
    let mut secret = [0; 256];
    secret[0] = -1;
    let mut packed = [0; 256];
    packed[0] = 1;
    let private = Private {
        salt: &[0x25; 32],
        blinding: &[0x61; 32],
        packed: &packed,
        secret: &secret,
        error: -1,
        negative: 1,
        magnitude: &[256],
    };
    let row = Row {
        n: 256,
        index: 0,
        key: false,
        prime: 562949954142209,
        mask: &mask,
        constant: 1,
        error_bound: 1,
        phase_bound: &[256],
    };
    let (witness, images) = row.trace(&private).unwrap();
    assert!(is_satisfied(&row, &images, &witness).unwrap());
    let key = Row {
        key: true,
        constant: 0,
        ..row
    };
    let (_, key_images) = key.trace(&private).unwrap();
    assert_eq!(key_images.secret, images.secret);
    assert_eq!(key_images.coefficient, images.coefficient);
    let mut invalid = Trace::empty(0);
    invalid.bytes = witness;
    for bit in [
        256,
        512,
        768,
        8 * 352,
        8 * 353,
        8 * 355,
        8 * 395,
        8 * 395 + 1,
        row.witness_bits() - 1,
    ] {
        invalid.bytes[bit / 8] ^= 1 << (bit % 8);
        invalid.invalid = false;
        row.emit(&images, &mut invalid);
        assert!(invalid.invalid, "bit {bit}");
        invalid.bytes[bit / 8] ^= 1 << (bit % 8);
    }
    assert!(
        Row {
            phase_bound: &[255],
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(
        Row {
            error_bound: 0,
            ..key
        }
        .trace(&private)
        .is_err()
    );
    assert!(Row { constant: 2, ..row }.trace(&private).is_err());
    assert!(
        Row {
            index: 1,
            constant: row.prime - 256,
            ..row
        }
        .trace(&private)
        .is_err()
    );
    assert!(
        row.trace(&Private {
            negative: 1,
            magnitude: &[0],
            ..private
        })
        .is_err()
    );
    assert!(
        key.trace(&Private {
            error: 1,
            ..private
        })
        .is_err()
    );
    let mut wrong = secret;
    wrong[0] = 0;
    assert!(
        row.trace(&Private {
            secret: &wrong,
            ..private
        })
        .is_err()
    );
    assert!(
        row.trace(&Private {
            salt: &[0; 32],
            ..private
        })
        .is_err()
    );
}
