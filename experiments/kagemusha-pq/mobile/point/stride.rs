//! Public projection contribution of the regular Poseidon thirds alone.
//! Input order is First, Middle, Last. The caller binds every omitted
//! occurrence and applies signed corrections for any template exceptions.
use super::{B, E, X};
use plonky2::field::types::Field;

pub(super) const COPIES: usize = 7471;

/// Slots 0 and 1 are reserved. Slots 2..=111 cover internal wires.
/// Only use 112..=123 when also accounting for Last output exceptions.
pub(super) fn slot(phase: usize, wire: usize, include_last: bool) -> Option<usize> {
    match (phase, wire) {
        (0, 12..=23) => Some(wire - 12 + 2),
        (0, 25..=52) => Some(wire - 25 + 14),
        (1, 0..=11) => Some(wire + 2),
        (1, 12..=52) => Some(wire - 12 + 42),
        (2, 0..=11) => Some(wire + 42),
        (2, 12..=23) if include_last => Some(wire - 12 + 112),
        (2, 24..=52) => Some(wire - 24 + 83),
        _ => None,
    }
}

/// This is an ENCODED table address, before applying the inverse scatter.
pub(super) fn address(k: usize, s: usize) -> usize {
    assert!(k < COPIES && (2..=123).contains(&s));
    128 * (k + 2) + s
}

trait Arithmetic {
    type T: Copy;
    fn zero(&mut self) -> Self::T;
    fn one(&mut self) -> Self::T;
    fn sub(&mut self, x: Self::T, y: Self::T) -> Self::T;
    fn mul(&mut self, x: Self::T, y: Self::T) -> Self::T;
    fn madd(&mut self, x: Self::T, y: Self::T, z: Self::T) -> Self::T;
}

struct Native;
impl Arithmetic for Native {
    type T = E;
    fn zero(&mut self) -> E {
        E::ZERO
    }
    fn one(&mut self) -> E {
        E::ONE
    }
    fn sub(&mut self, x: E, y: E) -> E {
        x - y
    }
    fn mul(&mut self, x: E, y: E) -> E {
        x * y
    }
    fn madd(&mut self, x: E, y: E, z: E) -> E {
        x * y + z
    }
}

struct Circuit<'a>(&'a mut B);
impl Arithmetic for Circuit<'_> {
    type T = X;
    fn zero(&mut self) -> X {
        self.0.zero_extension()
    }
    fn one(&mut self) -> X {
        self.0.one_extension()
    }
    fn sub(&mut self, x: X, y: X) -> X {
        self.0.sub_extension(x, y)
    }
    fn mul(&mut self, x: X, y: X) -> X {
        self.0.mul_extension(x, y)
    }
    fn madd(&mut self, x: X, y: X, z: X) -> X {
        self.0.mul_add_extension(x, y, z)
    }
}

/// Low coordinate first. Only the seven slot bits and the top three row
/// bits need their complete tables.
fn chi<A: Arithmetic, const N: usize>(a: &mut A, point: &[A::T]) -> [A::T; N] {
    assert_eq!(N, 1 << point.len());
    let mut out = [a.zero(); N];
    out[0] = a.one();
    for (i, &r) in point.iter().enumerate() {
        for j in 0..1 << i {
            let v = a.mul(out[j], r);
            out[j + (1 << i)] = v;
            out[j] = a.sub(out[j], v);
        }
    }
    out
}

type Products<T> = [[[T; 2]; 2]; 12];

/// Sum over t=k+2. The address is 128*t+slot and row is base+t-2.
/// At bit i the state indexes the addition carry into i and the borrow
/// into i for (low twelve bits of t) minus a public threshold.
fn paired<A: Arithmetic>(
    a: &mut A,
    base: usize,
    h: usize,
    products: &Products<A::T>,
    top: &[A::T; 8],
) -> A::T {
    assert!(base <= (1 << 15) - COPIES && h < 2);
    // Arithmetic modulo 2^15 also covers base=0 or 1. On valid k the
    // unwrapped row base+k is in range by the assertion above.
    let offset = (base + (1 << 15) - 2) & ((1 << 15) - 1);
    let limit = if h == 0 { 2 } else { COPIES + 2 - (1 << 12) };
    let zero = a.zero();
    let mut state = [[zero; 2]; 2];
    state[0][0] = a.one();
    for (i, weights) in products.iter().enumerate() {
        let mut next = [[zero; 2]; 2];
        for (carry, array) in state.into_iter().enumerate() {
            for (bit, factors) in weights.iter().enumerate() {
                let sum = bit + ((offset >> i) & 1) + carry;
                for (borrow, v) in array.into_iter().enumerate() {
                    let under = usize::from(bit < ((limit >> i) & 1) + borrow);
                    let dst = &mut next[sum >> 1][under];
                    *dst = a.madd(v, factors[sum & 1], *dst);
                }
            }
        }
        state = next;
    }
    // h=0 selects low>=2 (no borrow). h=1 selects low<3377 (borrow).
    let mut value = zero;
    for (carry, array) in state.into_iter().enumerate() {
        let row_hi = ((offset >> 12) + h + carry) & 7;
        value = a.madd(array[h], top[row_hi], value);
    }
    value
}

fn contract<A: Arithmetic>(
    a: &mut A,
    bases: [usize; 3],
    r: &[A::T; 15],
    z: &[A::T; 20],
    gamma: &[A::T; 53],
    include_last: bool,
) -> [A::T; 2] {
    let slot_weights = chi::<_, 128>(a, &z[..7]);
    let top = chi::<_, 8>(a, &r[12..]);
    let one = a.one();
    let products: Products<A::T> = std::array::from_fn(|i| {
        let w = [a.sub(one, z[i + 7]), z[i + 7]];
        let u = [a.sub(one, r[i]), r[i]];
        w.map(|x| u.map(|y| a.mul(x, y)))
    });
    let mut out = [a.zero(); 2];
    for (phase, base) in bases.into_iter().enumerate() {
        let mut lanes = a.zero();
        for (wire, &g) in gamma.iter().enumerate() {
            if let Some(s) = slot(phase, wire, include_last) {
                lanes = a.madd(g, slot_weights[s], lanes);
            }
        }
        for (h, y) in out.iter_mut().enumerate() {
            let factor = paired(a, base, h, &products, &top);
            *y = a.madd(lanes, factor, *y);
        }
    }
    out
}

/// Evaluate the two template contributions with native arithmetic.
pub(super) fn native(
    bases: [usize; 3],
    r: &[E; 15],
    z: &[E; 20],
    gamma: &[E; 53],
    include_last: bool,
) -> [E; 2] {
    contract(&mut Native, bases, r, z, gamma, include_last)
}

/// Build the very same two terms from actual transcript targets.
pub(super) fn circuit(
    b: &mut B,
    bases: [usize; 3],
    r: &[X; 15],
    z: &[X; 20],
    gamma: &[X; 53],
    include_last: bool,
) -> [X; 2] {
    contract(&mut Circuit(b), bases, r, z, gamma, include_last)
}
