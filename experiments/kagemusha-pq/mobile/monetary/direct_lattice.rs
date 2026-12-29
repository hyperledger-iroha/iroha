//! Prover-local check of a direct Ajtai-style commitment to monetary bits.
//! This module emits no witness or proof. A candidate opening must prove the
//! same integer vector has the prescribed centered norm, obeys the linear
//! equations and agrees with the authenticated state and transfer fields.
//! No acceptance rule, binding estimate or noninteractive proof is implied.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha384};
use std::sync::OnceLock;
use zeroize::Zeroizing;

const Q: u64 = 0xffff_ffff_0000_0001;
const BASE: i64 = 1 << 32;
const OLD: usize = 0;
const AMOUNT: usize = 128;
const FEE: usize = 256;
const NEW: usize = 384;
const CARRY: usize = 512;
const SLACK: usize = 518;
const MONEY: usize = 526;
const BLIND: usize = 5120;
const N: usize = MONEY + BLIND;
const ROWS: usize = 64;
const CHECKS: usize = 9;
const TERMS: usize = ROWS + CHECKS;
type Commitment = [u64; ROWS];
type Bits = Zeroizing<Vec<i32>>;
type Pair = [u64; 2];

/// Stream independent 64-bit candidates from public, labelled counters.
/// Rejection depends only on public inputs. No secret is used as a seed here.
fn public_words(domain: &[u8], context: &[u8], n: usize) -> Vec<u64> {
    let mut words = Vec::with_capacity(n);
    for counter in 0u64.. {
        let mut d = Sha384::new();
        d.update(domain);
        d.update((context.len() as u64).to_le_bytes());
        d.update(context);
        d.update(counter.to_le_bytes());
        for block in d.finalize().as_chunks::<8>().0 {
            let x = u64::from_le_bytes(*block);
            if x < Q {
                words.push(x);
            }
            if words.len() == n {
                return words;
            }
        }
    }
    unreachable!()
}

fn matrix() -> &'static [u64] {
    static DATA: OnceLock<Vec<u64>> = OnceLock::new();
    DATA.get_or_init(|| public_words(b"KP/DIRECT-MONEY-MATRIX/1", &[], N * ROWS))
}

fn encode(op: u32, old: u128, amount: u128, fee: u128, new: u128) -> Result<Bits> {
    ensure!(op < 5, "unsupported operation");
    let debit = matches!(op, 2 | 4);
    let mut bits = Zeroizing::new(vec![0_i32; N]);
    for (j, x) in [old, amount, fee, new].into_iter().enumerate() {
        for i in 0..128 {
            bits[128 * j + i] = ((x >> i) & 1) as i32;
        }
    }
    let mut carry = 0_i64;
    for i in 0..3 {
        let limb = |x: u128| ((x >> (32 * i)) as u32) as i64;
        let amount_delta = if debit { -limb(amount) } else { limb(amount) };
        let total = limb(old) + amount_delta - if op == 2 { limb(fee) } else { 0 } + carry;
        carry = total.div_euclid(BASE);
        ensure!((-2..=1).contains(&carry), "carry domain");
        for k in 0..2 {
            bits[CARRY + 2 * i + k] = (((carry + 2) >> k) & 1) as i32;
        }
    }
    let pop = amount.count_ones();
    let t = pop
        .checked_sub(u32::from(op != 0))
        .ok_or_else(|| anyhow::anyhow!("missing amount"))?;
    for i in 0..8 {
        bits[SLACK + i] = ((t >> i) & 1) as i32;
    }
    let mut randomness = Zeroizing::new([0u8; BLIND / 8]);
    getrandom::fill(&mut *randomness).map_err(|_| anyhow::anyhow!("commitment randomness"))?;
    for j in 0..BLIND {
        bits[MONEY + j] = i32::from((randomness[j / 8] >> (j % 8)) & 1);
    }
    Ok(bits)
}

/// E times the monetary bits equals d, as integers. In particular a
/// receiver uses the signed sender fee in the fee block and pays zero.
struct Relation {
    e: [[i64; MONEY]; CHECKS],
    d: [i64; CHECKS],
}
impl Relation {
    fn new(op: u32) -> Result<Self> {
        ensure!(op < 5, "unsupported operation");
        let mut e = [[0; MONEY]; CHECKS];
        let mut d = [0; CHECKS];
        let s = if matches!(op, 2 | 4) { -1 } else { 1 };
        for j in 0..4 {
            for i in 0..32 {
                let k = 32 * j + i;
                let u = 1_i64 << i;
                e[j][OLD + k] = u;
                e[j][AMOUNT + k] = s * u;
                e[j][FEE + k] = if op == 2 { -u } else { 0 };
                e[j][NEW + k] = -u;
            }
            if j > 0 {
                e[j][CARRY + 2 * (j - 1)] = 1;
                e[j][CARRY + 2 * (j - 1) + 1] = 2;
                d[j] += 2;
            }
            if j < 3 {
                e[j][CARRY + 2 * j] = -BASE;
                e[j][CARRY + 2 * j + 1] = -2 * BASE;
                d[j] -= 2 * BASE;
            }
        }
        d[4] = i64::from(op != 0);
        for i in 0..8 {
            e[4][SLACK + i] = -(1 << i);
        }
        for i in 0..128 {
            e[4][AMOUNT + i] = 1;
            e[5][AMOUNT + i] = i64::from(op == 0);
            e[6][OLD + i] = i64::from(matches!(op, 0 | 1));
            e[7][FEE + i] = i64::from(!matches!(op, 2 | 3));
            e[8][NEW + i] = i64::from(op == 4);
        }
        Ok(Self { e, d })
    }
    fn exact(&self, x: &[i32]) -> bool {
        if !centered(x) {
            return false;
        }
        self.e.iter().zip(self.d).all(|(r, v)| {
            r.iter()
                .zip(x)
                .map(|(&c, &b)| c * i64::from(b))
                .sum::<i64>()
                == v
        })
    }
}

fn centered(x: &[i32]) -> bool {
    x.len() == N
        && x.iter()
            .map(|&a| {
                let z = i128::from(a) * 2 - 1;
                z * z
            })
            .sum::<i128>()
            == N as i128
}

fn reduce(x: u128) -> u64 {
    (x % u128::from(Q)) as u64
}
fn add(a: u64, b: u64) -> u64 {
    reduce(u128::from(a) + u128::from(b))
}
fn mac(a: u64, b: u64, c: u64) -> u64 {
    reduce(u128::from(a) * u128::from(b) + u128::from(c))
}
fn field(x: i64) -> u64 {
    i128::from(x).rem_euclid(i128::from(Q)) as u64
}

fn commit(x: &[i32]) -> Result<Commitment> {
    ensure!(centered(x), "binary domain");
    let mut c = [0; ROWS];
    for (b, r) in c.iter_mut().zip(matrix().chunks_exact(N)) {
        let sum: u128 = r
            .iter()
            .zip(x)
            .map(|(&a, &v)| u128::from(a) * (v as u128))
            .sum();
        *b = reduce(sum);
    }
    Ok(c)
}

/// Sample two independent base-field rows in a transcript branch for the
/// local study. These inputs do not cover the full recursive statement.
fn weights(op: u32, c: &Commitment) -> [Pair; TERMS] {
    let mut header = op.to_le_bytes().to_vec();
    for word in c {
        header.extend_from_slice(&word.to_le_bytes());
    }
    let w = public_words(b"KP/DIRECT-MONEY-WEIGHTS/1", &header, 2 * TERMS);
    std::array::from_fn(|j| [w[2 * j], w[2 * j + 1]])
}

struct Pending {
    a: Vec<Pair>,
    b: Pair,
}
impl Pending {
    /// Public projection of [H;E], independent of the opening.
    fn project(r: &Relation, c: &Commitment, w: &[Pair; TERMS]) -> Self {
        let mut a = vec![[0_u64; 2]; N];
        let mut b = [0_u64; 2];
        for (j, row) in matrix().chunks_exact(N).enumerate() {
            for k in 0..2 {
                b[k] = mac(c[j], w[j][k], b[k]);
                for (p, &x) in a.iter_mut().zip(row) {
                    p[k] = mac(x, w[j][k], p[k]);
                }
            }
        }
        for (j, row) in r.e.iter().enumerate() {
            for k in 0..2 {
                b[k] = mac(field(r.d[j]), w[ROWS + j][k], b[k]);
                for (p, &x) in a.iter_mut().zip(row) {
                    p[k] = mac(field(x), w[ROWS + j][k], p[k]);
                }
            }
        }
        Self { a, b }
    }

    /// Only the prover holds x. Returning success is a private consistency
    /// check, never a decision on a transmitted record.
    fn agrees(&self, x: &[i32]) -> bool {
        if !centered(x) {
            return false;
        }
        let mut l = [0_u64; 2];
        for (&v, a) in x.iter().zip(&self.a) {
            for k in 0..2 {
                l[k] = add(l[k], a[k] * (v as u64));
            }
        }
        l == self.b
    }
}

/// Check the value arithmetic, opening and two independent contractions.
/// The caller must retain all transition, grant, signature, parent, and
/// settlement checks. TODO: prove the same vector opens these commitments
/// and the authenticated wallet fields, including the exact norm.
pub(crate) fn audit(op: u32, old: u128, amount: u128, fee: u128, new: u128) -> Result<()> {
    let r = Relation::new(op)?;
    let x = encode(op, old, amount, fee, new)?;
    let c = commit(&x)?;
    let z = Pending::project(&r, &c, &weights(op, &c));
    ensure!(r.exact(&x) && z.agrees(&x), "direct monetary projection");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_transitions_and_boundaries() {
        let top = u128::MAX;
        for (op, o, v, f, n) in [
            (0, 0, 0, 0, 0),
            (1, 0, top, 0, top),
            (2, 100, 98, 2, 0),
            (3, 0, 1, top, 1),
            (2, 2 << 96, (1 << 96) - 1, (1 << 96) - 1, 2),
            (3, (1 << 96) - 1, 1, 0, 1 << 96),
            (4, top, top, 0, 0),
        ] {
            audit(op, o, v, f, n).unwrap();
        }
        for (op, o, v, f, n) in [
            (0, 1, 0, 0, 1),
            (0, 0, 1, 0, 1),
            (1, 1, 1, 0, 2),
            (2, 1, 1, 1, top),
            (2, 0, 0, 0, 0),
            (3, top, 1, 0, 0),
            (3, 0, 2, 1, 1),
            (4, 5, 3, 0, 2),
            (4, 5, 4, 1, 0),
            (5, 0, 0, 0, 0),
        ] {
            assert!(audit(op, o, v, f, n).is_err());
        }
    }
    #[test]
    fn exact_centering_carries_and_freshness() {
        let mut x = encode(2, 2 << 96, (1 << 96) - 1, (1 << 96) - 1, 2).unwrap();
        let y = encode(2, 2 << 96, (1 << 96) - 1, (1 << 96) - 1, 2).unwrap();
        let c = commit(&x).unwrap();
        assert_ne!(c, commit(&y).unwrap());
        assert_eq!(&x[CARRY..SLACK], &[0; 6]);
        assert_eq!(&x[..MONEY], &y[..MONEY]);
        assert!(centered(&x));
        x[0] = -1;
        assert!(commit(&x).is_err());
        x[0] = i32::MAX;
        assert!(!centered(&x));
        x[0] = i32::MIN;
        assert!(!centered(&x));
        assert!(!centered(&x[1..]));
    }
    #[test]
    fn each_row_and_direction() {
        let mut x = encode(2, 40, 7, 1, 32).unwrap();
        let r = Relation::new(2).unwrap();
        let mut c = commit(&x).unwrap();
        let fixed = weights(2, &c);
        let a = Pending::project(&r, &c, &fixed);
        assert!(a.agrees(&x));
        for j in 0..N {
            x[j] ^= 1;
            assert!(!a.agrees(&x));
            x[j] ^= 1;
        }
        for j in 0..ROWS {
            c[j] = add(c[j], 1);
            assert!(!Pending::project(&r, &c, &fixed).agrees(&x));
            c[j] = add(c[j], Q - 1);
        }
        assert_ne!(weights(3, &c), fixed);
        c[0] = add(c[0], 1);
        assert_ne!(weights(2, &c), fixed);
        x[0] = 2;
        assert!(!a.agrees(&x));
    }
}
