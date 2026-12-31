//! One link in the registration proof. Four links share the same 128
//! ternary coefficients and each checks 32 of their positions.

use super::{BLOCKS, ERRORS, ROWS, SECRET_DOMAIN, WIDTH};
use crate::ram_lfe_proof::{
    arithmetic::{ResidueSum, reduction_cost, remainder, sextet, sum_bindings, window},
    batch::ROUNDS,
    transition::{Equation, bounded},
};
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

const BITS: usize = 60;
const TERMS: usize = (ERRORS + 1) * WIDTH;
// A 50- or 60-bit prime, 736 weighted terms and two incoming constants.
const fn bindings(width: usize) -> usize {
    sum_bindings(TERMS + 2, width) + 3 * ERRORS * WIDTH + reduction_cost(width + 10, width)
}

pub(super) struct Weights {
    pub(super) prime: u64,
    pub(super) constant: u64,
    pub(super) secret: [u64; WIDTH],
    pub(super) error: [[u64; WIDTH]; ERRORS],
}

impl Equation for Weights {
    type Bounds = u16;
    const ROWS: usize = ROWS;
    const RESIDUE_BITS: usize = BITS;
    const BLOCK_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.key.errors";
    const MESSAGE_DOMAIN: &'static [u8] = SECRET_DOMAIN;
    const CARRY_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.key.carry";
    const BLOCK_BYTES: usize = 32 + WIDTH * ERRORS;
    const MESSAGE_BYTES: usize = 32;
    const BLOCKS: usize = BLOCKS;
    const RECORD_BINDINGS: usize =
        256 + 12 * WIDTH * ERRORS + ROUNDS * (6 * bindings(50) + 2 * bindings(60));
    const RECORD_CHECKS: usize = 1 + WIDTH + 4 * WIDTH * ERRORS + 6 * ROUNDS * 10;

    fn check_records<C: ConstraintSystem<Field = Gf256>>(
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        index: usize,
        bound: u16,
        terms: &[C::Value],
        message: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        let mut zero = cs.bit(true);
        for &v in &message[..256] {
            zero = bind(cs, cs.mul(zero, cs.add_bit(v, true)));
        }
        cs.constrain(zero);
        zero.zeroize();
        let start = 256 + (index % 4) * WIDTH * 2;
        let secret = &message[start..start + WIDTH * 2];
        for pair in secret.chunks_exact(2) {
            cs.constrain(cs.mul(pair[0], pair[1]));
        }
        for error in terms.chunks_exact(8) {
            bounded(cs, bind, &error[..6], u128::from(bound));
            cs.constrain(error[6]);
            cs.constrain(error[7]);
        }
        Zeroizing::new(secret.to_vec())
    }

    fn accumulate<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        prior: &[C::Value],
        terms: &[C::Value],
        secret: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        let q = self.prime;
        let bits = q.ilog2() as usize + 1;
        for &unused in &prior[bits..] {
            cs.constrain(unused);
        }
        let mut sum = ResidueSum::new();
        sum.push(cs, bind, &prior[..bits]);
        let mut term = Zeroizing::new(vec![cs.bit(false); bits]);
        for (i, dst) in term[..bits].iter_mut().enumerate() {
            *dst = cs.bit(self.constant >> i & 1 != 0);
        }
        sum.push(cs, bind, &term);
        for (&mask, pair) in self.secret.iter().zip(secret.chunks_exact(2)) {
            window(cs, pair, mask, (q - mask) % q, q, &mut term);
            sum.push(cs, bind, &term);
        }
        for (&weight, error) in self.error.iter().flatten().zip(terms.chunks_exact(8)) {
            sextet(cs, bind, &error[..6], weight, q, true, &mut term);
            sum.push(cs, bind, &term);
        }
        let total = sum.finish(cs, bind);
        let mut value = remainder(cs, bind, q, &total);
        value.resize(BITS, cs.bit(false));
        value
    }
}
