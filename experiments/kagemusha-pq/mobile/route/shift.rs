//! One hiding seal for the encoded source and all private translations.
//! Only the seal and the masked image travel. Both parties derive the
//! extra public translation from the reconstructed parent and this seal.
//! TODO: authenticate the linear read of the sealed input and its degrees.
use super::*;

pub(in crate::recursive::whole) const DOMAIN: &[u8] = b"KP/ROUTE/SHIFT/1";

#[derive(PartialEq, Eq)]
pub(in crate::recursive::whole) struct Public {
    pub(in crate::recursive::whole) inner: [F; 8],
    pub(in crate::recursive::whole) pads: [F; 8],
    pub(in crate::recursive::whole) coins: [F; 29],
}

// X is zero throughout the reserved block. Hash Y with the 29 offsets
// and both pads here, leaving X itself unchanged for the product.
pub(super) const START: usize = LEN - 128;
pub(super) const END: usize = START + 64;
const _: () = assert!(START.is_multiple_of(64) && END == point::FREE);
const TABLE: &[u8] = b"KP/ROUTE/PANEL/1";

pub(super) fn empty(x: &[F]) -> bool {
    x.len() == LEN && x[START..END].iter().all(|a| *a == F::ZERO)
}
fn message(secret: &Secret) -> [F; 8] {
    let x = &secret.encoded.0;
    assert!(empty(x), "private table layout");
    let mut h = Sha384::new();
    h.update(TABLE);
    h.update(&secret.salt[..]);
    h.update((LEN as u64).to_le_bytes());
    for word in x[..START]
        .iter()
        .chain(&secret.coins)
        .chain(&[F::ZERO; 3])
        .chain(&secret.pads)
        .chain(&[F::ZERO; 24])
        .chain(&x[END..])
    {
        h.update(word.to_canonical_u64().to_le_bytes());
    }
    limbs(h)
}

impl Public {
    pub(in crate::recursive::whole) fn derive(p: &[F], inner: [F; 8]) -> Self {
        assert_eq!(p.len(), P + 28);
        let mut fs = Fs::new();
        for &x in DOMAIN {
            fs.observe_element(F::from_canonical_u8(x));
        }
        fs.observe_elements(p);
        fs.observe_elements(&inner);
        let pads = from_fn(|_| fs.get_challenge());
        let coins = from_fn(|_| fs.get_challenge());
        Self { inner, pads, coins }
    }
    pub(in crate::recursive::whole) fn bind(p: &[F], secret: &Secret) -> Self {
        let m = message(secret);
        Self::derive(p, secret.source_blind.seal(hiding::Role::Source, m))
    }
    pub(in crate::recursive::whole) fn digest(&self) -> [F; 8] {
        source(self.inner, &self.pads, &self.coins)
    }
    pub(super) fn check(&self, x: &point::Encoded, v: &Secret) -> Result<()> {
        // Independent hash by absolute address, retaining zero padding.
        ensure!(empty(&x.0), "occupied private panel");
        let mut h = Sha384::new();
        h.update(TABLE);
        h.update(&v.salt[..]);
        h.update((LEN as u64).to_le_bytes());
        for (i, &word) in x.0.iter().enumerate() {
            let word = if (START..START + 29).contains(&i) {
                v.coins[i - START]
            } else if (START + 32..START + 40).contains(&i) {
                v.pads[i - START - 32]
            } else {
                word
            };
            h.update(word.to_canonical_u64().to_le_bytes());
        }
        v.source_blind
            .check(hiding::Role::Source, limbs(h), self.inner)
    }
}

pub(super) struct Sum(pub [F; 29]);
impl Sum {
    pub(super) fn new(v: &Secret, share: &Public) -> Self {
        Self(from_fn(|i| v.coins[i] + share.coins[i]))
    }
}
impl Drop for Sum {
    fn drop(&mut self) {
        for x in &mut self.0 {
            x.0.zeroize();
        }
    }
}

#[test]
fn seal_covers_private_inputs_and_every_public_coordinate() -> Result<()> {
    let p = [F::TWO; P + 28];
    let mut s = Secret::new((0..983_704 - 2 * MASKS).map(|_| F::ONE))?;
    let public = Public::bind(&p, &s);
    public.check(&s.encoded, &s)?;
    let m = message(&s);
    for i in START..END {
        s.encoded.0[i] = F::ONE;
        ensure!(public.check(&s.encoded, &s).is_err());
        s.encoded.0[i] = F::ZERO;
    }
    ensure!(!empty(&s.encoded.0[..LEN - 1]));
    for w in 0..45 {
        let change = |s: &mut Secret, d: F| match w {
            0..8 => s.encoded.0[[0, 1, START - 1, END, 983778, 983779, LEN - 16, LEN - 1][w]] += d,
            8..16 => s.pads[w - 8] += d,
            _ => s.coins[w - 16] += d,
        };
        change(&mut s, F::ONE);
        let other = message(&s);
        change(&mut s, -F::ONE);
        ensure!(
            other != m
                && s.source_blind
                    .check(hiding::Role::Source, other, public.inner)
                    .is_err()
        );
    }
    for j in 0..p.len() + 8 {
        let mut q = p;
        let mut h = public.inner;
        if j < p.len() {
            q[j] += F::ONE;
        } else {
            h[j - p.len()] += F::ONE;
        }
        let a = Public::derive(&q, h);
        ensure!(a.pads != public.pads && a.coins != public.coins && a.digest() != public.digest());
    }
    let total = Sum::new(&s, &public);
    ensure!((0..29).all(|j| total.0[j] - public.coins[j] == s.coins[j]));
    s.context = Some(Box::new(p));
    ensure!(s.digest() == public.digest());
    Ok(())
}
