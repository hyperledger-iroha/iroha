//! Reduce a linear read on the raw monetary circuit to one evaluation.
//! All communication is round-tripped locally and discarded. The recipient
//! still needs a hiding proof at the derived point. This module cannot accept
//! a transfer. TODO: bind that proof to the encoded vector in both slots.
use super::*;
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{WireLayout, WireLayoutGuard, to_bytes_bounded},
};
use plonky2::field::types::Field64;

const WORDS: usize = 983_704;
const BITS: usize = 20;
const SIZE: usize = 1 << BITS;
const PADS: usize = 92;
const COUNT: usize = 2 * BITS - 1;
const BYTES: usize = COUNT * 16;
const MAX_FRAME: usize = BYTES + 64;
const A: usize = WORDS - 2;
const DOMAIN: &[u8] = b"KP/TERMINAL/WEIGHTED/1";
const _: () = assert!(BYTES == 624 && 1234 - BYTES == 610);
type Point = [E; BITS];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pad {
    index: usize,
    anchor: Option<usize>,
}
fn positions() -> [Pad; PADS] {
    let mut places = Vec::with_capacity(PADS);
    for pair in 0_usize..=BITS - 1 {
        let j = if pair == 0 { 0 } else { 1 << pair };
        for k in 0..2 {
            places.push(Pad {
                index: j + k,
                anchor: (pair == 0 || pair == BITS - 1).then_some(0),
            });
            if pair > 0 && pair < BITS - 1 {
                places.push(Pad {
                    index: 3 * j + k,
                    anchor: Some(0),
                });
            }
        }
    }
    for k in 0..16 {
        places.push(Pad {
            index: SIZE - 16 + k,
            anchor: (k % 4 == (k / 4) % 2).then_some(k / 8),
        });
    }
    places.sort_unstable_by_key(|p| p.index);
    places.try_into().ok().expect("fixed guard placement")
}
// The layout is a linear decoder on every possible table, not a promise
// about how its author sampled the pads. Each nonzero label adds that
// coordinate to one of the final two original base words.
fn scatter<T: Copy>(original: &[T], extra: &[T; PADS], zero: T) -> Result<(Vec<T>, [usize; 2])> {
    ensure!(original.len() == WORDS, "linear read width");
    let mut out = vec![zero; SIZE];
    let (mut src, mut dst) = (0, 0);
    let mut anchors = [0; 2];
    for (p, x) in positions().into_iter().zip(extra) {
        ensure!(p.index >= dst && p.index < SIZE);
        let take = (p.index - dst).min(WORDS - src);
        out[dst..dst + take].copy_from_slice(&original[src..src + take]);
        for (j, a) in anchors.iter_mut().enumerate() {
            if (src..src + take).contains(&(A + j)) {
                *a = dst + (A + j - src);
            }
        }
        src += take;
        out[p.index] = *x;
        dst = p.index + 1;
    }
    ensure!(src == WORDS && dst == SIZE && anchors[0] != anchors[1]);
    Ok((out, anchors))
}

pub(super) struct Encoded(pub(super) Vec<F>);
impl Drop for Encoded {
    fn drop(&mut self) {
        for word in &mut self.0 {
            word.0.zeroize();
        }
    }
}
impl Encoded {
    pub(super) fn sample(words: &[F], rng: &mut ChaCha20Rng) -> Result<Self> {
        ensure!(words.len() == WORDS);
        let mut pads: [F; PADS] = from_fn(|_| F::sample(rng));
        let (x, locations) = scatter(words, &pads, F::ZERO)?;
        let mut table = Self(x);
        for (p, v) in positions().into_iter().zip(&mut pads) {
            if let Some(i) = p.anchor {
                table.0[locations[i]] -= *v;
            }
            v.0.zeroize();
        }
        table.corresponds(words)?;
        Ok(table)
    }
    fn corresponds(&self, words: &[F]) -> Result<()> {
        ensure!(self.0.len() == SIZE && words.len() == WORDS);
        let mut spots = positions().into_iter().peekable();
        let mut j = 0;
        let mut decoded = [F::ZERO; 2];
        for (i, &v) in self.0.iter().enumerate() {
            if spots.peek().is_some_and(|p| p.index == i) {
                if let Some(a) = spots.next().unwrap().anchor {
                    decoded[a] += v;
                }
            } else {
                if j < A {
                    ensure!(v == words[j], "source binding");
                } else if j < WORDS {
                    decoded[j - A] += v;
                } else {
                    ensure!(v == F::ZERO, "canonical unused slot");
                }
                j += 1;
            }
        }
        ensure!(
            decoded == words[A..] && spots.next().is_none(),
            "anchor binding"
        );
        Ok(())
    }
    pub(super) fn digest(&self, salt: &[u8; 32]) -> [F; 8] {
        let mut h = Sha384::new();
        h.update(b"KP/TERMINAL/ENCODED/1");
        h.update(salt);
        h.update((SIZE as u64).to_le_bytes());
        for x in &self.0 {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        let d = h.finalize();
        from_fn(|j| {
            let mut limb = [0; 8];
            limb[..6].copy_from_slice(&d[6 * j..6 * j + 6]);
            F::from_canonical_u64(u64::from_le_bytes(limb))
        })
    }
    // Independent tensor contraction. No transcript messages or weights
    // from the sumcheck are used as private hints.
    fn value(&self, r: &Point) -> E {
        let (lo, hi) = r.split_at(BITS / 2);
        let (a, b) = (chi(lo), chi(hi));
        self.0
            .par_chunks_exact(a.len())
            .zip(b.par_iter())
            .map(|(x, &scale)| x.iter().zip(&a).map(|(&v, &w)| E::from(v) * w).sum::<E>() * scale)
            .sum()
    }
}
fn public_table(q: &Query) -> Result<(Vec<E>, [usize; 2])> {
    let omega = QuadraticExtension([F::ZERO, F::ONE]);
    ensure!(
        q.weights.len() == WORDS
            && q.weights[A] != E::ZERO
            && q.weights[A + 1] == omega * q.weights[A],
        "missing final pad pair"
    );
    let pads = positions().map(|p| p.anchor.map_or(E::ZERO, |a| q.weights[A + a]));
    scatter(&q.weights, &pads, E::ZERO)
}
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::PointReductionV1")]
struct Frame {
    version: u8,
    messages: Vec<u8>,
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Messages(pub(super) [E; COUNT]);
impl Messages {
    fn encode(&self) -> Result<Vec<u8>> {
        let mut messages = Vec::with_capacity(BYTES);
        for e in &self.0 {
            for x in e.0 {
                messages.extend(x.to_canonical_u64().to_le_bytes());
            }
        }
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(to_bytes_bounded(
            &Frame {
                version: 1,
                messages,
            },
            MAX_FRAME,
        )?)
    }
    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            (BYTES..=MAX_FRAME).contains(&bytes.len()),
            "point frame length"
        );
        let frame: Frame = norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(BYTES, MAX_FRAME, MAX_FRAME, 8192, 8),
        )?;
        ensure!(
            frame.version == 1 && frame.messages.len() == BYTES,
            "point layout"
        );
        let mut out = [E::ZERO; COUNT];
        for (e, w) in out.iter_mut().zip(frame.messages.as_chunks::<16>().0) {
            for (v, &limb) in e.0.iter_mut().zip(w.as_chunks::<8>().0) {
                let x = u64::from_le_bytes(limb);
                ensure!(x < F::ORDER, "noncanonical terminal limb");
                *v = F::from_canonical_u64(x);
            }
        }
        Ok(Self(out))
    }
}
fn transcript(p: &[F], tape: &Tape, target: E) -> Result<Fs> {
    ensure!(p.len() == P && tape.digest.iter().all(|x| x.to_canonical_u64() < 1 << 48));
    let mut fs = Fs::new();
    for &v in DOMAIN {
        fs.observe_element(F::from_canonical_u8(v));
    }
    fs.observe_elements(p);
    fs.observe_elements(&tape.digest);
    for m in &tape.rounds {
        fs.observe_extension_elements::<2>(m);
    }
    fs.observe_extension_elements::<2>(&tape.wires);
    fs.observe_extension_elements::<2>(&[target]);
    Ok(fs)
}
fn next(fs: &mut Fs, m: &[E], i: usize) -> Result<E> {
    fs.observe_extension_elements::<2>(m);
    let [r] = draw(fs)?;
    ensure!(
        i != 0 || r.0[1] != F::ZERO,
        "first fold must span the extension"
    );
    Ok(r)
}
fn mix(x: E, y: E, r: E) -> E {
    x + r * (y - x)
}
fn fold(x: &mut [E], r: E) {
    for j in 0..x.len() / 2 {
        x[j] = mix(x[2 * j], x[2 * j + 1], r);
    }
}

struct Scratch(Vec<E>);
impl Drop for Scratch {
    fn drop(&mut self) {
        for x in &mut self.0 {
            for limb in &mut x.0 {
                limb.0.zeroize();
            }
        }
    }
}
fn prove(p: &[F], tape: &Tape, q: &Query, x: &Encoded) -> Result<Messages> {
    let mut fs = transcript(p, tape, q.target)?;
    let (mut g, _) = public_table(q)?;
    let mut f = Scratch(x.0.iter().copied().map(E::from).collect());
    let mut m = [E::ZERO; COUNT];
    let mut y = q.target;
    for i in 0..BITS - 1 {
        let n = SIZE >> i;
        let (left, right, high) = f.0[..n]
            .par_chunks_exact(2)
            .zip(g[..n].par_chunks_exact(2))
            .map(|(v, w)| (v[0] * w[0], v[1] * w[1], (v[1] - v[0]) * (w[1] - w[0])))
            .reduce(
                || (E::ZERO, E::ZERO, E::ZERO),
                |(a, b, c), (d, e, f)| (a + d, b + e, c + f),
            );
        ensure!(left + right == y, "product sum mismatch");
        m[2 * i] = left;
        m[2 * i + 1] = high;
        let r = next(&mut fs, &m[2 * i..2 * i + 2], i)?;
        y = mix(left, right, r) + r * (r - E::ONE) * high;
        fold(&mut f.0[..n], r);
        fold(&mut g[..n], r);
    }
    ensure!(
        g[0] * f.0[0] + g[1] * f.0[1] == y,
        "final two-coordinate identity"
    );
    m[COUNT - 1] = f.0[0];
    Ok(Messages(m))
}

// Jacobian of the 39 transmitted extension words with respect to the
// 92 random base words, holding all transcript challenges fixed. Each
// variation is the difference of at most two Boolean basis vectors.
type Jacobian = Vec<[F; PADS]>;
fn full_rank(mut m: Jacobian) -> bool {
    if m.len() != 2 * COUNT {
        return false;
    }
    for i in 0..m.len() {
        let Some(pivot) = (i..PADS).find(|&j| m[i][j] != F::ZERO) else {
            return false;
        };
        for row in &mut m {
            row.swap(pivot, i);
        }
        let factor = m[i][i].inverse();
        let lead = m[i].map(|x| x * factor);
        for row in &mut m[i + 1..] {
            let c = row[i];
            for j in i..PADS {
                row[j] -= lead[j] * c;
            }
        }
    }
    true
}
struct Effects {
    basis: [[(usize, E); 2]; PADS],
    matrix: Jacobian,
}
impl Effects {
    fn new(anchors: [usize; 2]) -> Self {
        let basis = positions().map(|p| {
            [
                (p.index, E::ONE),
                p.anchor.map_or((0, E::ZERO), |j| (anchors[j], -E::ONE)),
            ]
        });
        Self {
            basis,
            matrix: vec![[F::ZERO; PADS]; 2 * COUNT],
        }
    }
    fn step(&mut self, i: usize, g: &[E], r: E) {
        for (j, column) in self.basis.iter_mut().enumerate() {
            for (index, c) in column {
                let l = *index & !1;
                let d = g[l + 1] - g[l];
                let low = *index == l;
                let a = if low { *c * g[l] } else { E::ZERO };
                let b = if low { -d * *c } else { d * *c };
                for k in 0..2 {
                    self.matrix[4 * i + k][j] += a.0[k];
                    self.matrix[4 * i + 2 + k][j] += b.0[k];
                }
                *index >>= 1;
                *c *= if low { E::ONE - r } else { r };
            }
        }
    }
    fn finish(mut self) -> Result<()> {
        for (j, column) in self.basis.into_iter().enumerate() {
            for (index, c) in column {
                if index == 0 {
                    for k in 0..2 {
                        self.matrix[2 * (COUNT - 1) + k][j] += c.0[k];
                    }
                }
            }
        }
        ensure!(
            full_rank(self.matrix),
            "insufficient independent mask coordinates"
        );
        Ok(())
    }
}

/// Only a public evaluation claim. The digest is recomputed by the local
/// correspondence check, never supplied to a trusted opening oracle.
pub(super) struct Claim {
    pub(super) point: Point,
    pub(super) weights: [E; 2],
    pub(super) value: E,
}
pub(super) fn reduce(p: &[F], tape: &Tape, q: &Query, m: &Messages) -> Result<Claim> {
    let mut fs = transcript(p, tape, q.target)?;
    let (mut g, anchors) = public_table(q)?;
    let mut effects = Effects::new(anchors);
    let mut point = [E::ZERO; BITS];
    let mut y = q.target;
    for i in 0..BITS - 1 {
        let n = SIZE >> i;
        let left = m.0[2 * i];
        let high = m.0[2 * i + 1];
        let r = next(&mut fs, &[left, high], i)?;
        point[i] = r;
        y = left + r * (y - left - left + (r - E::ONE) * high);
        effects.step(i, &g[..n], r);
        fold(&mut g[..n], r);
        if n > 4 {
            ensure!(g[0] * g[3] != g[1] * g[2], "singular public mask minor");
        }
    }
    effects.finish()?;
    ensure!(
        g[0] != E::ZERO && g[1] != E::ZERO,
        "singular final projection"
    );
    let x0 = m.0[COUNT - 1];
    let x1 = (y - g[0] * x0) * g[1].inverse();
    let last = next(&mut fs, &[x0], BITS - 1)?;
    point[BITS - 1] = last;
    Ok(Claim {
        point,
        value: mix(x0, x1, last),
        weights: [g[0], g[1]],
    })
}

#[path = "reference.rs"]
mod reference;
fn independent(q: &Query, m: &Messages, c: &Claim) -> Result<()> {
    let mut b = Zeroizing::new(Vec::with_capacity(reference::SIZE));
    for x in q
        .weights
        .iter()
        .chain(c.point.iter())
        .chain(m.0.iter())
        .chain([&q.target, &c.value])
    {
        for limb in x.0 {
            b.extend(limb.to_canonical_u64().to_le_bytes());
        }
    }
    reference::check(&b).map_err(anyhow::Error::msg)?;
    #[cfg(test)]
    {
        let last = b.len() - 16;
        b[last] ^= 1;
        ensure!(reference::check(&b).is_err(), "changed scalar");
    }
    Ok(())
}
fn check_private(v: &Secret, t: &Tape, c: &Claim) -> Result<()> {
    v.encoded.corresponds(&v.words)?;
    ensure!(t.digest == v.digest(), "different encoded vector");
    ensure!(
        v.encoded.value(&c.point) == c.value,
        "inconsistent multilinear value"
    );
    Ok(())
}
pub(super) fn audit(p: &[F], t: &Tape, q: &Query, v: &Secret) -> Result<(Messages, Claim)> {
    let timer = Instant::now();
    let msg = prove(p, t, q, &v.encoded)?;
    let proved = timer.elapsed().as_micros();
    let bytes = Zeroizing::new(msg.encode()?);
    let recovered = Messages::decode(&bytes)?;
    ensure!(msg == recovered, "terminal codec");
    let claim = reduce(p, t, q, &recovered)?;
    let read = timer.elapsed().as_micros();
    check_private(v, t, &claim)?;
    let local = timer.elapsed().as_micros();
    independent(q, &msg, &claim)?;
    let independent_us = timer.elapsed().as_micros() - local;
    #[cfg(test)]
    {
        for j in [0, 1, 2 * BITS - 4, COUNT - 1] {
            let mut changed = msg.clone();
            changed.0[j] += E::ONE;
            ensure!(
                reduce(p, t, q, &changed)
                    .and_then(|c| check_private(v, t, &c))
                    .is_err(),
                "altered sumcheck slot"
            );
        }
        let mut wrong = Claim {
            point: claim.point,
            weights: claim.weights,
            value: claim.value + E::ONE,
        };
        ensure!(check_private(v, t, &wrong).is_err(), "altered MLE");
        wrong.value = claim.value;
        wrong.point[BITS - 1] += E::ONE;
        ensure!(check_private(v, t, &wrong).is_err(), "altered point");
        eprintln!("point_reference=ok independent_rank=78 negative_checks=7");
    }
    ensure!(claim.weights.iter().all(|&v| v != E::ZERO));
    eprintln!(
        "point_reduction=ok words={WORDS} encoded={SIZE} masks={PADS} rank=78 messages={COUNT} raw_bytes={BYTES} frame_bytes={} pending_authentication=true prove_us={proved} reduce_and_decode_us={} local_us={local} independent_rank=78 independent_us={independent_us}",
        bytes.len(),
        read - proved
    );
    Ok((recovered, claim))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_encoding_and_schema() -> Result<()> {
        let msg = Messages(from_fn(|i| {
            QuadraticExtension([F::from_canonical_usize(i), -F::ONE])
        }));
        let b = msg.encode()?;
        ensure!(Messages::decode(&b)? == msg);
        for n in [0, BYTES - 1, b.len() - 1] {
            assert!(Messages::decode(&b[..n]).is_err());
        }
        let mut tail = b.clone();
        tail.push(0);
        assert!(Messages::decode(&tail).is_err());
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        for (version, len) in [(2, BYTES), (1, BYTES - 1), (1, BYTES), (1, BYTES + 1)] {
            let mut messages = vec![0; len];
            if version == 1 && len == BYTES {
                messages[..8].copy_from_slice(&F::ORDER.to_le_bytes());
            }
            let b = to_bytes_bounded(&Frame { version, messages }, MAX_FRAME)?;
            assert!(Messages::decode(&b).is_err());
        }
        Ok(())
    }
    #[test]
    fn layout_masks_and_binding() -> Result<()> {
        let p = positions();
        assert!(p.windows(2).all(|w| w[0].index < w[1].index));
        assert_eq!(p.last().unwrap().index, SIZE - 1);
        let word = vec![F::TWO; WORDS];
        let mut rng =
            ChaCha20Rng::try_from_rng(&mut SysRng).map_err(|_| anyhow::anyhow!("test entropy"))?;
        let mut x = Encoded::sample(&word, &mut rng)?;
        let y = Encoded::sample(&word, &mut rng)?;
        assert_ne!(x.digest(&[0; 32]), y.digest(&[0; 32]));
        let (_, anchors) = scatter(&word, &[F::ZERO; PADS], F::ZERO)?;
        for j in [p[0].index, anchors[0], anchors[1], SIZE - 17] {
            x.0[j] += F::ONE;
            assert!(x.corresponds(&word).is_err());
            x.0[j] -= F::ONE;
        }
        x.corresponds(&word)?;
        assert!(scatter(&word[1..], &[F::ONE; PADS], F::ZERO).is_err());
        Ok(())
    }
    #[test]
    fn full_row_rank_is_mandatory() {
        let mut z = vec![[F::ZERO; PADS]; 2 * COUNT];
        for (i, row) in z.iter_mut().enumerate() {
            row[PADS - 1 - i] = F::TWO;
        }
        assert!(full_rank(z.clone()));
        z[4] = z[3];
        assert!(!full_rank(z));
        assert!(!full_rank(vec![]));
    }
}
