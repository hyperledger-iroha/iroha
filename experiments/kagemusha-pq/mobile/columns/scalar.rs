//! Test-only continuation of the two actual parent reductions. Bind all
//! biased response limbs by a fixed length Poseidon2 digest, check each
//! range, and reconstruct the pre-challenge scalar from the terminal value.
//! TODO: authenticate the matrix transcript and derive lambda inside the
//! same circuit. The public diagnostic hash is not a payment commitment.
use super::*;
use crate::column_packet::{BODY, IMAGE};
use plonky2::plonk::config::Hasher;
const D: usize = 9344;
const N: usize = 16 * D;
const _: () = assert!(BODY == IMAGE + 16 + N * 6);

pub(super) struct Opening {
    lambda: E,
    gamma: E,
    encoded: Zeroizing<Vec<u8>>,
}
thread_local! {
    static CURRENT:RefCell<Option<Opening>>=const{RefCell::new(None)};
}

pub(in crate::recursive::whole) fn record(body: &[u8], gamma: E) -> Result<()> {
    ensure!(body.len() == BODY);
    let mut words = [F::ZERO; 2];
    for (word, bytes) in words
        .iter_mut()
        .zip(body[IMAGE..IMAGE + 16].as_chunks::<8>().0)
    {
        let v = u64::from_le_bytes(*bytes);
        ensure!(v < 0xffff_ffff_0000_0001);
        *word = F::from_canonical_u64(v);
    }
    let lambda = QuadraticExtension(words);
    ensure!(lambda != E::ZERO);
    let encoded = Zeroizing::new(body[IMAGE + 16..].to_vec());
    ensure!(
        CURRENT
            .replace(Some(Opening {
                lambda,
                gamma,
                encoded
            }))
            .is_none(),
        "stale response"
    );
    Ok(())
}
pub(super) fn take() -> Result<Opening> {
    CURRENT
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing response"))
}

impl Opening {
    pub(super) fn check(
        &self,
        b: &mut B,
        pw: &mut PartialWitness<F>,
        expected: &mut Vec<F>,
        point: &[X; 20],
        value: X,
    ) -> Result<()> {
        let start = b.num_gates();
        let lambda = b.add_virtual_extension_target();
        pw.set_extension_target(lambda, self.lambda)?;
        let _inverse = b.inverse_extension(lambda);
        let z = b.add_virtual_targets(N);
        let tag = F::from_canonical_u64(0x4b505a343801);
        let mut public = vec![tag];
        public.extend(self.lambda.0);
        for (&x, bytes) in z.iter().zip(self.encoded.as_chunks::<6>().0) {
            let mut limb = [0; 8];
            limb[..6].copy_from_slice(bytes);
            let field = F::from_canonical_u64(u64::from_le_bytes(limb));
            pw.set_target(x, field)?;
            public.push(field);
            // 4^24 = 2^48 < p. One degree-four row per input.
            b.split_le_base::<4>(x, 24)?;
        }
        let ranged = b.num_gates();
        let mut list = vec![b.constant(tag)];
        list.extend(lambda.0);
        list.extend_from_slice(&z);
        let digest = b.hash_n_to_hash_no_pad::<H>(list);
        let hashed = b.num_gates();
        let radix = F::from_canonical_u64(256);
        let geometric = (0..8).fold(F::ZERO, |v, _| radix * v + F::ONE);
        // Each 8 by 8 weighted block contributes the same offset.
        let bias = b.constant(F::from_canonical_u64(1 << 47) * geometric * geometric);
        let mut table = Vec::with_capacity(1024);
        for k in 0..1024 {
            let mut pair = [b.zero(); 2];
            for (half, entry) in pair.iter_mut().enumerate() {
                let mut outer = b.zero();
                for j in (0..8).rev() {
                    let i = (8 * half + j) * D + 8 * k;
                    let mut inner = b.zero();
                    for &x in z[i..i + 8].iter().rev() {
                        inner = b.mul_const_add(radix, inner, x);
                    }
                    outer = b.mul_const_add(radix, outer, inner);
                }
                *entry = b.sub(outer, bias);
            }
            table.push(ExtensionTarget(pair));
        }
        for &t in &point[..10] {
            for i in 0..table.len() / 2 {
                let (a, c) = (table[i * 2], table[i * 2 + 1]);
                let delta = b.sub_extension(c, a);
                table[i] = b.mul_add_extension(t, delta, a);
            }
            table.truncate(table.len() / 2);
        }
        let correction = b.mul_extension(lambda, value);
        let gamma = b.sub_extension(table[0], correction);
        b.register_public_inputs(&lambda.0);
        b.register_public_inputs(&digest.elements);
        b.register_public_inputs(&gamma.0);
        expected.extend(self.lambda.0);
        expected.extend(H::hash_no_pad(&public).elements);
        expected.extend(self.gamma.0);
        eprintln!(
            "column_slot limbs={N} range_and_inverse={} hash={} scalar={} matrix_pending=true",
            ranged - start,
            hashed - ranged,
            b.num_gates() - hashed
        );
        Ok(())
    }
}
