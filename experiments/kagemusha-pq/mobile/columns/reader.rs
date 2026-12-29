//! Independent public arithmetic for the oversized byte-column experiment.
//! A matching transcript alone carries no monetary authorization or security claim.

use sha2::{Digest, Sha384};
use std::sync::OnceLock;

const Q: u64 = 0xffff_ffff_0000_0001;
const COUNT: usize = 1024;
const HEIGHT: usize = 128;
const D: usize = 9344;
const U_BYTES: usize = COUNT * HEIGHT * 8;
const BODY_BYTES: usize = U_BYTES + 16 + 16 * D * 6;
const BIAS: i64 = 1 << 47;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct E(u64, u64);

fn reduce(x: u128) -> u64 {
    (x % u128::from(Q)) as u64
}

fn signed(x: i128) -> u64 {
    x.rem_euclid(i128::from(Q)) as u64
}

impl E {
    const ZERO: Self = Self(0, 0);
    const ONE: Self = Self(1, 0);

    fn read([a, b]: [u64; 2]) -> Result<Self, &'static str> {
        if a < Q && b < Q {
            Ok(Self(a, b))
        } else {
            Err("noncanonical extension element")
        }
    }

    fn bytes(self) -> [u8; 16] {
        let mut out = [0; 16];
        out[..8].copy_from_slice(&self.0.to_le_bytes());
        out[8..].copy_from_slice(&self.1.to_le_bytes());
        out
    }

    fn plus(self, rhs: Self) -> Self {
        Self(
            reduce(u128::from(self.0) + u128::from(rhs.0)),
            reduce(u128::from(self.1) + u128::from(rhs.1)),
        )
    }

    fn minus(self, rhs: Self) -> Self {
        Self(
            signed(i128::from(self.0) - i128::from(rhs.0)),
            signed(i128::from(self.1) - i128::from(rhs.1)),
        )
    }

    fn scale(self, c: u64) -> Self {
        Self(
            reduce(u128::from(self.0) * u128::from(c)),
            reduce(u128::from(self.1) * u128::from(c)),
        )
    }

    fn times(self, rhs: Self) -> Self {
        // Reduce products before adding them, including the omega squared term.
        let imag = self.scale(rhs.1);
        self.scale(rhs.0)
            .plus(Self(reduce(7 * u128::from(imag.1)), imag.0))
    }
}

fn chi(coordinates: &[E]) -> Vec<E> {
    (0..COUNT)
        .map(|index| {
            coordinates
                .iter()
                .enumerate()
                .fold(E::ONE, |acc, (bit, &x)| {
                    acc.times(if (index >> bit) & 1 == 0 {
                        E::ONE.minus(x)
                    } else {
                        x
                    })
                })
        })
        .collect()
}

fn pair(raw: &[u8; 16]) -> Result<E, &'static str> {
    let (a, b) = raw.split_at(8);
    E::read([
        u64::from_le_bytes(a.try_into().expect("eight low bytes")),
        u64::from_le_bytes(b.try_into().expect("eight high bytes")),
    ])
}

fn draw(seed: &[u8; 48]) -> Result<E, &'static str> {
    for counter in 0..32u64 {
        let block = Sha384::new()
            .chain_update(b"KP/BYTE-DRAW/1")
            .chain_update(seed)
            .chain_update(counter.to_le_bytes())
            .finalize();
        if let Ok(x) = pair(block[..16].try_into().expect("sixteen bytes from SHA-384"))
            && x != E::ZERO
        {
            return Ok(x);
        }
    }
    Err("challenge draw exhausted")
}

fn matrix() -> &'static [u64] {
    // Cache only the fixed public matrix. Rejections apply to individual words.
    static A: OnceLock<Vec<u64>> = OnceLock::new();
    A.get_or_init(|| {
        let mut out = Vec::with_capacity(HEIGHT * D);
        for counter in 0..=u64::MAX {
            let block = Sha384::new()
                .chain_update(b"KP/BYTE-MATRIX/1")
                .chain_update(counter.to_le_bytes())
                .finalize();
            for chunk in block.as_slice().as_chunks::<8>().0 {
                let x = u64::from_le_bytes(*chunk);
                if x < Q {
                    out.push(x);
                    if out.len() == HEIGHT * D {
                        return out;
                    }
                }
            }
        }
        unreachable!("fixed public matrix fits in the specified counter range")
    })
}

fn response(six: &[u8; 6]) -> i64 {
    let mut eight = [0; 8];
    eight[..6].copy_from_slice(six);
    i64::from_le_bytes(eight) - BIAS
}

fn linear(beta: &[E], z: &[i64]) -> E {
    // Only the first 8192 positions enter L. Horner intermediates fit in 104 bits.
    beta.iter()
        .zip(z[..COUNT * 8].as_chunks::<8>().0.iter())
        .fold(E::ZERO, |sum, (b, digits)| {
            let packed = digits
                .iter()
                .rev()
                .fold(0i128, |acc, &digit| 256 * acc + i128::from(digit));
            sum.plus(b.scale(signed(packed)))
        })
}

fn row_residual(a: &[u64], z: &[i64], u: &[u64], c: &[[u8; 16]], j: usize) -> u64 {
    // 9344 signed products have combined magnitude below 2^125.
    // The 1024 public byte products add less than 2^82.
    let az: i128 = a
        .iter()
        .zip(z)
        .map(|(&x, &y)| i128::from(x) * i128::from(y))
        .sum();
    let uc: i128 = u
        .iter()
        .zip(c)
        .map(|(&x, bytes)| i128::from(x) * i128::from(bytes[j]))
        .sum();
    signed(az - uc)
}

/// Recompute the public transcript over a single, exactly sized control body.
pub(super) fn check(
    context: &[u8; 48],
    digest: &[u8; 48],
    point: [[u64; 2]; 20],
    value: [u64; 2],
    body: &[u8],
) -> Result<(), &'static str> {
    if body.len() != BODY_BYTES {
        return Err("invalid byte-column body length");
    }
    let point = point
        .into_iter()
        .map(E::read)
        .collect::<Result<Vec<_>, _>>()?;
    let value = E::read(value)?;
    let (columns, rest) = body.split_at(U_BYTES);
    let (lambda_bytes, responses) = rest.split_at(16);
    let lambda = pair(lambda_bytes.try_into().expect("fixed challenge width"))?;
    if lambda == E::ZERO {
        return Err("zero challenge");
    }
    let recomputed = Sha384::new()
        .chain_update(b"KP/BYTE-COLUMNS/1")
        .chain_update(columns)
        .finalize();
    if recomputed.as_slice() != digest {
        return Err("byte-column digest mismatch");
    }
    // Transpose once so every subsequent row product sees contiguous data.
    let mut rows = vec![0; HEIGHT * COUNT];
    for (n, word) in columns.as_chunks::<8>().0.iter().enumerate() {
        let x = u64::from_le_bytes(*word);
        if x >= Q {
            return Err("noncanonical column");
        }
        rows[(n % HEIGHT) * COUNT + n / HEIGHT] = x;
    }
    let beta = chi(&point[..10]);
    let c: Vec<_> = chi(&point[10..])
        .into_iter()
        .map(|alpha| lambda.times(alpha).bytes())
        .collect();
    let mut transcript = Sha384::new()
        .chain_update(b"KP/BYTE-CHALLENGE/1")
        .chain_update(context)
        .chain_update(digest);
    for x in point {
        transcript.update(x.bytes());
    }
    transcript.update(value.bytes());
    let mut gamma = E::ZERO.minus(lambda.times(value));
    for (j, raw) in responses.as_chunks::<{ 6 * D }>().0.iter().enumerate() {
        let z: Vec<_> = raw.as_chunks::<6>().0.iter().map(response).collect();
        for (a, u) in matrix()
            .as_chunks::<D>()
            .0
            .iter()
            .zip(rows.as_chunks::<COUNT>().0.iter())
        {
            transcript.update(row_residual(a, &z, u, &c, j).to_le_bytes());
        }
        let power = 1u64 << (8 * (j % 8));
        let eta = if j < 8 { E(power, 0) } else { E(0, power) };
        gamma = gamma.plus(eta.times(linear(&beta, &z)));
    }
    transcript.update(gamma.bytes());
    if draw(&transcript.finalize().into())? != lambda {
        return Err("byte-column transcript mismatch");
    }
    Ok(())
}

#[cfg(test)]
#[path = "reader_suite.rs"]
mod tests;
