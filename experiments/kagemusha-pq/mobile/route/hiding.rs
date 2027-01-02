//! Compressed Halevi–Micali commitments to fixed-length vector digests.
//! The secret coins stay with the vector. Recomputing this commitment
//! requires the entire digest and coins. TODO: authenticate evaluations
//! in zero knowledge without handing either to the next wallet.
use super::*;

const M: usize = 8;
const KERNEL: usize = 13;
const INPUT: usize = M + KERNEL;
const SEED: usize = INPUT - 1;
const COINS: usize = INPUT + SEED;
type DigestWords = [F; M];

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Role {
    Source = 1,
    #[cfg(test)]
    Product = 2,
    #[cfg(test)]
    Diagonal = 3,
}

// No Debug, Clone, Default, public serialization or caller-selected coins.
pub(super) struct Blind([F; COINS]);
impl Drop for Blind {
    fn drop(&mut self) {
        for v in &mut self.0 {
            v.0.zeroize();
        }
    }
}

impl Blind {
    pub(super) fn sample() -> Result<Self> {
        let mut coins = Self([F::ZERO; COINS]);
        sample_words(&mut coins.0)?;
        Ok(coins)
    }

    // For fixed differences with delta_B != 0, take the last nonzero
    // index j. Each equation fixes s[i+j] after earlier seed coordinates.
    // When only A changes, a collision is impossible.
    fn pad(&self) -> DigestWords {
        from_fn(|i| (0..KERNEL).fold(self.0[i], |a, j| a + self.0[M + j] * self.0[INPUT + i + j]))
    }

    pub(super) fn seal(&self, role: Role, message: DigestWords) -> DigestWords {
        let mut tag = Sha384::new();
        tag.update(b"KP/HM/R/1");
        tag.update([role as u8]);
        for x in &self.0[..INPUT] {
            tag.update(x.to_canonical_u64().to_le_bytes());
        }
        let mut h = Sha384::new();
        h.update(b"KP/HM/C/1");
        h.update([role as u8]);
        h.update(tag.finalize());
        for x in &self.0[INPUT..] {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        let mut pad = self.pad();
        for (x, y) in pad.iter_mut().zip(message) {
            h.update((*x + y).to_canonical_u64().to_le_bytes());
            x.0.zeroize();
        }
        let bytes = h.finalize();
        from_fn(|i| {
            let mut word = [0u8; 8];
            word[..6].copy_from_slice(&bytes[6 * i..6 * i + 6]);
            F::from_canonical_u64(u64::from_le_bytes(word))
        })
    }

    // Private correspondence test. Assemble the two fixed preimages
    // separately and multiply by the seed matrix column by column.
    #[cfg(test)]
    pub(super) fn check(
        &self,
        role: Role,
        message: DigestWords,
        expected: DigestWords,
    ) -> Result<()> {
        ensure!(
            message
                .iter()
                .chain(&expected)
                .all(|x| x.to_canonical_u64() < 1 << 48),
            "digest width"
        );
        let mut r = Zeroizing::new(Vec::from(*b"KP/HM/R/1"));
        r.push(role as u8);
        for &x in &self.0[..INPUT] {
            r.extend_from_slice(&x.to_canonical_u64().to_le_bytes());
        }
        let mut c = Zeroizing::new(Vec::from(*b"KP/HM/C/1"));
        c.push(role as u8);
        c.extend_from_slice(&Sha384::digest(&*r));
        let seed = &self.0[INPUT..];
        for &x in seed {
            c.extend_from_slice(&x.to_canonical_u64().to_le_bytes());
        }
        let mut value: DigestWords = from_fn(|i| message[i] + self.0[i]);
        for (j, &b) in self.0[M..INPUT].iter().enumerate() {
            for (acc, &s) in value.iter_mut().zip(&seed[j..j + M]) {
                *acc += b * s;
            }
        }
        for x in &mut value {
            c.extend_from_slice(&x.to_canonical_u64().to_le_bytes());
            x.0.zeroize();
        }
        ensure!(r.len() == 178 && c.len() == 282);
        let bytes = Sha384::digest(&*c);
        for (&x, part) in expected.iter().zip(bytes.chunks_exact(6)) {
            ensure!(
                &x.to_canonical_u64().to_le_bytes()[..6] == part,
                "vector commitment"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_seals_and_private_correspondence() -> Result<()> {
        let mut a = Blind::sample()?;
        let b = Blind::sample()?;
        let m = from_fn(|i| F::from_canonical_u64((1 << 48) - 1 - i as u64));
        for role in [Role::Source, Role::Product, Role::Diagonal] {
            let seal = a.seal(role, m);
            a.check(role, m, seal)?;
            ensure!(b.check(role, m, seal).is_err());
            for j in 0..COINS {
                let old = a.0[j];
                a.0[j] += F::ONE;
                ensure!(a.check(role, m, seal).is_err());
                a.0[j] = old;
            }
            for j in 0..M {
                let mut changed = m;
                changed[j] -= F::ONE;
                ensure!(a.check(role, changed, seal).is_err());
                let mut different = seal;
                different[j] += F::ONE;
                ensure!(a.check(role, m, different).is_err());
            }
        }
        let seal = a.seal(Role::Source, m);
        ensure!(a.check(Role::Product, m, seal).is_err());
        ensure!(a.check(Role::Diagonal, m, seal).is_err());
        let large = F::from_canonical_u64(1 << 48);
        ensure!(a.check(Role::Source, [large; M], seal).is_err());
        ensure!(a.check(Role::Source, m, [large; M]).is_err());
        Ok(())
    }

    #[test]
    fn each_last_nonzero_coordinate_gives_eight_free_outputs() -> Result<()> {
        for last in 0..KERNEL {
            let mut x = Blind(from_fn(|i| F::from_canonical_usize(2 + i * i)));
            x.0[M + last + 1..INPUT].fill(F::ZERO);
            let wanted = from_fn(|i| F::from_canonical_usize(3 * i + 4));
            for (i, &target) in wanted.iter().enumerate() {
                let v = x.pad()[i];
                x.0[INPUT + last + i] += (target - v) * x.0[M + last].inverse();
            }
            ensure!(x.pad() == wanted);
        }
        Ok(())
    }
}
