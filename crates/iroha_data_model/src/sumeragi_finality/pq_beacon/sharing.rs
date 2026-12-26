//! Symmetric bivariate rows and cross-point checks, following the idea in
//! [SodsMPC §VI](https://eprint.iacr.org/2020/1346.pdf#page=9). The caller
//! authenticates a single complete tag vector per dealer. These operations
//! alone do not establish delivery, qualification or agreement.
//!
//! Each of the 48 byte lanes is a polynomial over GF(2^8) modulo 0x11b.
//! Seat i owns F(i+1, Y). Both coefficient and tag triangles are upper,
//! row-major, including their diagonals. Only the first uses degree indices.

use iroha_model_base::topology::is_valid_committee_size;
use sha3::{Digest, Sha3_384};
use zeroize::Zeroizing;

use super::{BeaconError, RowV1, Word};

const CROSS_POINT: &[u8] = b"iroha:sumeragi-pq-beacon:cross-point:v1\0";

fn width(n: u8) -> Result<usize, BeaconError> {
    let n = usize::from(n);
    if !is_valid_committee_size(n) {
        return Err(BeaconError::Shape);
    }
    Ok((n - 1) / 3 + 1)
}

// All dimensions come from the checked 4..=31 committee geometry.
fn triangle(side: usize) -> usize {
    side * (side + 1) / 2
}

fn index(side: usize, i: usize, j: usize) -> usize {
    let low = i.min(j);
    low * side - triangle(low) + i.max(j)
}

// Exactly eight carryless multiply/reduce steps, without secret-dependent
// branches or lookup tables. The implicit ninth bit cancels the x^8 term.
#[inline]
fn mul(mut x: u8, mut y: u8) -> u8 {
    let mut product = 0;
    for _ in 0..8 {
        product ^= x & 0u8.wrapping_sub(y & 1);
        x = (x << 1) ^ (0x1b & 0u8.wrapping_sub(x >> 7));
        y >>= 1;
    }
    product
}

// Only used on a product of differences of distinct public coordinates.
fn inverse(x: u8) -> u8 {
    let mut power = x;
    let mut result = 1;
    for _ in 0..7 {
        power = mul(power, power);
        result = mul(result, power);
    }
    result // x^(2 + 4 + ... + 128) = x^254
}

fn horner_step(acc: &mut Word, coordinate: u8, coefficient: &Word) {
    for (lane, addend) in acc.iter_mut().zip(coefficient) {
        *lane = mul(*lane, coordinate) ^ addend;
    }
}

fn tag(domain: &Word, row: &RowV1, other: u8) -> Word {
    let mut point = Zeroizing::new([0; 48]);
    for coefficient in row.coefficients.iter().rev() {
        horner_step(&mut point, other + 1, coefficient);
    }
    let mut hash = Sha3_384::new();
    hash.update(CROSS_POINT);
    hash.update(domain);
    hash.update([row.seat.min(other), row.seat.max(other)]);
    hash.update(point.as_slice());
    hash.finalize().into()
}

/// Use one independently uniform word per distinct coefficient of F, including
/// F(0,0). The caller owns and clears the original entropy after this call.
pub(super) fn distribute(
    n: u8,
    domain: &Word,
    entropy: &[Word],
) -> Result<(Vec<Word>, Vec<RowV1>), BeaconError> {
    let k = width(n)?;
    if entropy.len() != triangle(k) {
        return Err(BeaconError::Shape);
    }
    let mut tags = Vec::with_capacity(triangle(usize::from(n)));
    let mut rows = Vec::with_capacity(usize::from(n));
    for seat in 0..n {
        // Write directly into the zeroizing owner, in ascending powers of Y.
        let mut row = RowV1 {
            seat,
            coefficients: vec![[0; 48]; k],
        };
        for (y, coefficient) in row.coefficients.iter_mut().enumerate() {
            for x in (0..k).rev() {
                horner_step(coefficient, seat + 1, &entropy[index(k, x, y)]);
            }
        }
        for other in seat..n {
            tags.push(tag(domain, &row, other));
        }
        rows.push(row);
    }
    Ok((tags, rows))
}

/// Check every intersection of one row against the same dealer commitment.
pub(super) fn check(n: u8, domain: &Word, tags: &[Word], row: &RowV1) -> Result<(), BeaconError> {
    let k = width(n)?;
    let side = usize::from(n);
    if tags.len() != triangle(side) || row.seat >= n || row.coefficients.len() != k {
        return Err(BeaconError::Shape);
    }
    // Return one verdict after processing all points, including the diagonal.
    let mut difference = 0u8;
    for other in 0..n {
        let expected = &tags[index(side, usize::from(row.seat), usize::from(other))];
        let actual = tag(domain, row, other);
        for (a, b) in actual.iter().zip(expected) {
            difference |= a ^ b;
        }
    }
    if difference != 0 {
        return Err(BeaconError::Commitment);
    }
    Ok(())
}

/// Recover F(0,0) from exactly f+1 rows already checked against one complete
/// tag vector. In characteristic two the Lagrange factor is x_j / (x_i XOR x_j).
pub(super) fn reconstruct(n: u8, rows: &[RowV1]) -> Result<Word, BeaconError> {
    let k = width(n)?;
    if rows.len() != k
        || rows
            .iter()
            .any(|row| row.seat >= n || row.coefficients.len() != k)
        || rows.windows(2).any(|pair| pair[0].seat >= pair[1].seat)
    {
        return Err(BeaconError::Shape);
    }
    let mut result = Zeroizing::new([0; 48]);
    for row in rows {
        let x = row.seat + 1;
        let mut numerator = 1;
        let mut denominator = 1;
        for other in rows {
            if other.seat != row.seat {
                let y = other.seat + 1;
                numerator = mul(numerator, y);
                denominator = mul(denominator, x ^ y);
            }
        }
        let weight = mul(numerator, inverse(denominator));
        for (lane, constant) in result.iter_mut().zip(&row.coefficients[0]) {
            *lane ^= mul(*constant, weight);
        }
    }
    Ok(*result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOMAIN: Word = [0xa5; 48];

    #[test]
    fn every_field_product_matches_polynomial_long_division() {
        for x in 0..=u8::MAX {
            if x != 0 {
                assert_eq!(mul(x, inverse(x)), 1);
            }
            for y in 0..=u8::MAX {
                let mut expanded = 0u16;
                for bit in 0..8 {
                    if y & (1 << bit) != 0 {
                        expanded ^= u16::from(x) << bit;
                    }
                }
                for bit in (8..=14).rev() {
                    if expanded & (1 << bit) != 0 {
                        expanded ^= 0x11b << (bit - 8);
                    }
                }
                assert_eq!(u16::from(mul(x, y)), expanded);
            }
        }
    }

    #[test]
    fn four_seat_coefficient_order_and_cross_point_known_answers() {
        // F(X,Y) = 57 + 83(X + Y) + ca XY in hexadecimal. The three
        // independent digests cover both ends and an off-diagonal pair.
        let (tags, rows) = distribute(4, &DOMAIN, &[[0x57; 48], [0x83; 48], [0xca; 48]]).unwrap();
        assert_eq!(tags.len(), 10);
        assert_eq!(rows.len(), 4);
        let expected: [(u8, u8); 4] = [(0xd4, 0x49), (0x4a, 0x0c), (0xc9, 0xc6), (0x6d, 0x86)];
        for (row, (constant, slope)) in rows.iter().zip(expected) {
            assert_eq!(row.coefficients, [[constant; 48], [slope; 48]]);
        }
        assert_eq!(
            tags[0],
            hex_literal::hex!(
                "ca73e8658fdec7daae110108e8a80457cd9022edaa2c9bea05ef90cad4b740bb0af469e6d317ecc638bbd70f2ab15fee"
            )
        );
        assert_eq!(
            tags[6],
            hex_literal::hex!(
                "543d4e7dc701ba7de01b30ac98790c4abfcdc445ec57aea97ec78b21e557f01a822013cdbe613f1f632811f3b5e8e78a"
            )
        );
        assert_eq!(
            tags[9],
            hex_literal::hex!(
                "3e1352d09385de77572f0d20ab14fc4178e700299c3d98ca21ec64f3b9789d497b2a47e6066f06903c4ed26261c0d5c7"
            )
        );
    }

    // Fixed distinct lane patterns for exercising every coefficient position.
    fn fixture(n: u8) -> (Word, Vec<Word>, Vec<RowV1>) {
        let input: Vec<Word> = (0..triangle(width(n).unwrap()))
            .map(|i| std::array::from_fn(|j| u8::try_from(i + j).unwrap() ^ 0xb7))
            .collect();
        let (tags, rows) = distribute(n, &DOMAIN, &input).unwrap();
        for (seat, row) in rows.iter().enumerate() {
            assert_eq!(usize::from(row.seat), seat);
            check(n, &DOMAIN, &tags, row).unwrap();
        }
        (input[0], tags, rows)
    }

    fn subset(rows: &[RowV1], mask: u32) -> Vec<RowV1> {
        rows.iter()
            .filter(|row| mask & (1 << row.seat) != 0)
            .map(|row| RowV1 {
                seat: row.seat,
                coefficients: row.coefficients.clone(),
            })
            .collect()
    }

    #[test]
    fn all_small_committee_subsets_require_exactly_f_plus_one_rows() {
        for n in [4, 7, 10] {
            let (secret, _, rows) = fixture(n);
            for mask in 0..(1 << n) {
                let selected = subset(&rows, mask);
                if selected.len() == width(n).unwrap() {
                    assert_eq!(reconstruct(n, &selected).unwrap(), secret);
                } else {
                    assert!(matches!(reconstruct(n, &selected), Err(BeaconError::Shape)));
                }
            }
        }
    }

    #[test]
    fn maximum_committee_recovers_from_disjoint_and_spread_subsets() {
        let (secret, tags, rows) = fixture(31);
        assert_eq!(tags.len(), 496);
        assert_eq!(rows.len(), 31);
        assert_eq!(reconstruct(31, &rows[..11]).unwrap(), secret);
        assert_eq!(reconstruct(31, &rows[20..]).unwrap(), secret);
        let spread = subset(&rows, (0..=10).fold(0, |mask, i| mask | (1 << (3 * i))));
        assert_eq!(reconstruct(31, &spread).unwrap(), secret);
    }

    #[test]
    fn each_changed_intersection_fails_at_both_endpoints() {
        let (_, mut tags, mut rows) = fixture(7);
        let mut position = 0;
        for i in 0..7 {
            for j in i..7 {
                tags[position][47] ^= 1;
                for row in [&rows[i], &rows[j]] {
                    assert!(matches!(
                        check(7, &DOMAIN, &tags, row),
                        Err(BeaconError::Commitment)
                    ));
                }
                tags[position][47] ^= 1;
                position += 1;
            }
        }
        assert_eq!(position, tags.len());
        assert!(matches!(
            check(7, &[0x5a; 48], &tags, &rows[1]),
            Err(BeaconError::Commitment)
        ));
        rows[1].coefficients[2][0] ^= 1;
        assert!(matches!(
            check(7, &DOMAIN, &tags, &rows[1]),
            Err(BeaconError::Commitment)
        ));

        // Equal evaluations at all positions still have distinct seat bindings.
        let (mut constant_tags, constant_rows) = distribute(4, &DOMAIN, &[[0; 48]; 3]).unwrap();
        check(4, &DOMAIN, &constant_tags, &constant_rows[1]).unwrap();
        constant_tags.swap(1, 2);
        assert!(matches!(
            check(4, &DOMAIN, &constant_tags, &constant_rows[1]),
            Err(BeaconError::Commitment)
        ));
    }

    #[test]
    fn malformed_geometry_coordinates_and_lengths_are_refused() {
        for n in 0..=u8::MAX {
            assert_eq!(width(n).is_ok(), (4..=31).contains(&n) && n % 3 == 1);
        }
        for count in [0, 2, 4] {
            assert!(matches!(
                distribute(4, &DOMAIN, &vec![[0; 48]; count]),
                Err(BeaconError::Shape)
            ));
        }
        let (_, tags, mut rows) = fixture(4);
        assert!(matches!(
            check(4, &DOMAIN, &tags[..9], &rows[0]),
            Err(BeaconError::Shape)
        ));
        rows.swap(0, 1);
        assert!(matches!(
            reconstruct(4, &rows[..2]),
            Err(BeaconError::Shape)
        ));
        rows[0].seat = rows[1].seat;
        assert!(matches!(
            reconstruct(4, &rows[..2]),
            Err(BeaconError::Shape)
        ));
        rows[1].seat = u8::MAX;
        assert!(matches!(
            check(4, &DOMAIN, &tags, &rows[1]),
            Err(BeaconError::Shape)
        ));
        assert!(matches!(
            reconstruct(4, &rows[..2]),
            Err(BeaconError::Shape)
        ));
        rows[1].seat = 1;
        rows[1].coefficients.clear();
        assert!(matches!(
            check(4, &DOMAIN, &tags, &rows[1]),
            Err(BeaconError::Shape)
        ));
        assert!(matches!(
            reconstruct(4, &rows[..2]),
            Err(BeaconError::Shape)
        ));
    }
}
