//! Local coefficient identity for the pending multilinear opening. Two fresh
//! univariate points, no linear combination of entire rows on the wire.
//! TODO: authenticate F, A and B and prove their degree bounds in both
//! parents. A reduced claim is never evidence of a valid transfer.
use super::*;
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{WireLayout, WireLayoutGuard, to_bytes_bounded},
};
use plonky2::field::types::Field64;
use std::io::{Read, Write};
mod reader;

const BITS: usize = 20;
const LEN: usize = 1 << BITS;
const MIDDLE: usize = LEN + 3;
const DOMAIN: &[u8] = b"KP/GAP/TWO-POINTS/1";
const COUNT: usize = 48 + 4 * 16;
const CONTEXT: usize = 8 * P + 48 + 16 * (BITS + 1);
const MAX_FRAME: usize = COUNT + 64;
const MAX_REQUEST: usize = MAX_FRAME + CONTEXT + 80;
const _: () = assert!(COUNT == 112 && 610 - COUNT == 498);

type Pair = [E; 2];
type Raw = [u64; 2];

fn words(x: E) -> Raw {
    x.0.map(|v| v.to_canonical_u64())
}

fn limbs(h: Sha384) -> [F; 8] {
    let data = h.finalize();
    from_fn(|j| {
        let mut bytes = [0; 8];
        bytes[..6].copy_from_slice(&data[6 * j..6 * j + 6]);
        F::from_canonical_u64(u64::from_le_bytes(bytes))
    })
}

pub(super) fn source(inner: [F; 8], pads: &[F; 8]) -> [F; 8] {
    let mut h = Sha384::new();
    h.update(b"KP/GAP/SOURCE/1");
    for v in inner.iter().chain(pads) {
        h.update(v.to_canonical_u64().to_le_bytes());
    }
    limbs(h)
}

// Coefficients in increasing order. Multiply by each sparse binomial,
// preserving high-to-low dependencies. Only one extension multiplication
// per old coefficient. The weights are reversed so bit 0 uses (1-r)*T.
struct Product(Vec<E>);
impl Drop for Product {
    fn drop(&mut self) {
        for x in &mut self.0 {
            for w in &mut x.0 {
                w.0.zeroize();
            }
        }
    }
}
impl Product {
    fn new(v: &Secret, point: &[E; BITS]) -> Result<Self> {
        ensure!(v.encoded.0.len() == LEN, "gap input width");
        let mut c = Self(vec![E::ZERO; 2 * MIDDLE + 1]);
        for (out, &word) in
            c.0.iter_mut()
                .zip(v.pads[..4].iter().chain(&v.encoded.0).chain(&v.pads[4..]))
        {
            *out = E::from(word);
        }
        let mut n = LEN + 8;
        for (i, &r) in point.iter().enumerate() {
            let d = 1 << i;
            for j in (0..n).rev() {
                let old = c.0[j];
                let low = old * r;
                c.0[j + d] += old - low;
                c.0[j] = low;
            }
            n += d;
        }
        ensure!(n == c.0.len());
        Ok(c)
    }
    fn split(&self, y: E) -> Result<(&[E], &[E])> {
        ensure!(
            self.0[MIDDLE] == y,
            "wrong coefficient at the excluded degree"
        );
        Ok((&self.0[..MIDDLE], &self.0[MIDDLE + 1..]))
    }
}

fn split_digest(a: &[E], b: &[E], salt: &[u8; 32]) -> [F; 8] {
    let mut h = Sha384::new();
    h.update(b"KP/GAP/SPLIT/1");
    h.update(salt);
    h.update((MIDDLE as u64).to_le_bytes());
    for x in a.iter().chain(b) {
        for w in words(*x) {
            h.update(w.to_le_bytes());
        }
    }
    limbs(h)
}

#[derive(Clone, PartialEq, Eq)]
struct Statement {
    public: [F; P],
    source: [F; 8],
    point: [E; BITS],
    y: E,
}
impl Statement {
    fn challenges(&self, seal: &[F; 8]) -> Pair {
        let mut fs = Fs::new();
        fs.observe_elements(
            &DOMAIN
                .iter()
                .copied()
                .map(F::from_canonical_u8)
                .collect::<Vec<_>>(),
        );
        fs.observe_elements(&self.public);
        fs.observe_elements(&self.source);
        fs.observe_extension_elements::<2>(&self.point);
        fs.observe_extension_elements::<2>(&[self.y]);
        fs.observe_elements(seal);
        from_fn(|_| fs.get_extension_challenge::<2>())
    }
    fn context(&self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(CONTEXT);
        for x in self.public {
            out.extend(x.to_canonical_u64().to_le_bytes());
        }
        put_seal(&mut out, &self.source)?;
        for &x in self.point.iter().chain([&self.y]) {
            put_ext(&mut out, x);
        }
        Ok(out)
    }
    fn parse(mut s: &[u8]) -> Result<Self> {
        ensure!(s.len() == CONTEXT, "gap context length");
        let mut public = [F::ZERO; P];
        for v in &mut public {
            *v = read_base(&mut s)?;
        }
        let source = read_seal(&mut s)?;
        let mut point = [E::ZERO; BITS];
        for v in &mut point {
            *v = read_ext(&mut s)?;
        }
        let y = read_ext(&mut s)?;
        ensure!(s.is_empty());
        Ok(Self {
            public,
            source,
            point,
            y,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Packet {
    seal: [F; 8],
    f: Pair,
    a: Pair,
}
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::GapTargetsV1")]
struct Frame {
    version: u8,
    body: Vec<u8>,
}
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::GapReaderV1")]
struct Request {
    version: u8,
    context: Vec<u8>,
    packet: Vec<u8>,
}

fn put_seal(out: &mut Vec<u8>, d: &[F; 8]) -> Result<()> {
    for w in d {
        let v = w.to_canonical_u64();
        ensure!(v < 1 << 48, "gap digest width");
        out.extend(&v.to_le_bytes()[..6]);
    }
    Ok(())
}
fn put_ext(out: &mut Vec<u8>, x: E) {
    for w in words(x) {
        out.extend(w.to_le_bytes());
    }
}
fn read_base(s: &mut &[u8]) -> Result<F> {
    let mut bytes = [0; 8];
    s.read_exact(&mut bytes)?;
    let v = u64::from_le_bytes(bytes);
    ensure!(v < F::ORDER, "gap word out of range");
    Ok(F::from_canonical_u64(v))
}
fn read_seal(s: &mut &[u8]) -> Result<[F; 8]> {
    let mut out = [F::ZERO; 8];
    for w in &mut out {
        let mut bytes = [0; 8];
        s.read_exact(&mut bytes[..6])?;
        *w = F::from_canonical_u64(u64::from_le_bytes(bytes));
    }
    Ok(out)
}
fn read_ext(s: &mut &[u8]) -> Result<E> {
    Ok(QuadraticExtension([read_base(s)?, read_base(s)?]))
}

impl Packet {
    fn encode(&self) -> Result<Vec<u8>> {
        let mut body = Vec::with_capacity(COUNT);
        put_seal(&mut body, &self.seal)?;
        for &v in self.f.iter().chain(&self.a) {
            put_ext(&mut body, v);
        }
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(to_bytes_bounded(&Frame { version: 1, body }, MAX_FRAME)?)
    }
    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            (COUNT..=MAX_FRAME).contains(&bytes.len()),
            "gap packet length"
        );
        let frame: Frame = norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(COUNT, MAX_FRAME, MAX_FRAME, 8192, 8),
        )?;
        ensure!(
            frame.version == 1 && frame.body.len() == COUNT,
            "gap packet layout"
        );
        let mut s = frame.body.as_slice();
        let seal = read_seal(&mut s)?;
        let f = [read_ext(&mut s)?, read_ext(&mut s)?];
        let a = [read_ext(&mut s)?, read_ext(&mut s)?];
        ensure!(s.is_empty());
        Ok(Self { seal, f, a })
    }
}

impl Request {
    fn encode(&self) -> Result<Vec<u8>> {
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(to_bytes_bounded(self, MAX_REQUEST)?)
    }
    fn reduce(bytes: &[u8]) -> Result<Record> {
        ensure!(
            (CONTEXT + COUNT..=MAX_REQUEST).contains(&bytes.len()),
            "gap request length"
        );
        let req: Self = norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(CONTEXT, MAX_REQUEST, MAX_REQUEST, 65536, 8),
        )?;
        ensure!(req.version == 1, "gap request version");
        let s = Statement::parse(&req.context)?;
        let packet = Packet::decode(&req.packet)?;
        let z = s.challenges(&packet.seal);
        let b = reader::reduce(
            s.point.map(words),
            words(s.y),
            z.map(words),
            packet.f.map(words),
            packet.a.map(words),
        )
        .map_err(anyhow::Error::msg)?
        .map(|w| QuadraticExtension(w.map(F::from_canonical_u64)));
        Ok(Record { packet, z, b })
    }
}

#[derive(Clone)]
pub(super) struct Record {
    packet: Packet,
    z: Pair,
    b: Pair,
}
impl Record {
    fn response(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        for &x in self.z.iter().chain(&self.b) {
            put_ext(&mut out, x);
        }
        out
    }
}

/// Derive two challenges and two pending targets from a bounded request on stdin.
/// This command has no access to a witness and returns no acceptance decision.
pub fn read_gap() -> Result<()> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_REQUEST + 1));
    std::io::stdin()
        .take((MAX_REQUEST + 1) as u64)
        .read_to_end(&mut bytes)?;
    let r = Request::reduce(&bytes)?;
    std::io::stdout().write_all(&r.response())?;
    Ok(())
}

#[cfg(not(test))]
fn separate(bytes: &[u8], expected: &[u8]) -> Result<()> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe()?)
        .arg("derive-gap")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing gap pipe"))?
        .write_all(bytes);
    let output = child.wait_with_output()?;
    write?;
    ensure!(
        output.status.success() && output.stdout == expected,
        "separate target derivation"
    );
    Ok(())
}

// The evaluator streams both points in one pass. Each polynomial is
// evaluated independently, without constructing a batched response.
fn eval(iter: impl DoubleEndedIterator<Item = E>, z: Pair) -> Pair {
    iter.rev()
        .fold([E::ZERO; 2], |v, c| [v[0] * z[0] + c, v[1] * z[1] + c])
}
fn base(cs: &[F], z: Pair) -> Pair {
    eval(cs.iter().copied().map(E::from), z)
}

// A second algorithm for the unpadded product, using the two triangles
// i<k and i>k of X_i * chi_k. It uses no coefficient of the split product.
// After removing z^m, the lower triangle has powers z^(i-k).
fn triangles(x: &[F], chi: &[E], z: E, middle: E) -> (E, E) {
    let rev = z.inverse();
    let mut suffix = E::ZERO;
    let mut a = E::ZERO;
    for (&xi, &w) in x.iter().zip(chi).rev() {
        a += E::from(xi) * suffix;
        suffix = (suffix + w) * rev;
    }
    let mut prefix = E::ZERO;
    let mut b = E::ZERO;
    for (&xi, &w) in x.iter().zip(chi) {
        b += E::from(xi) * prefix;
        prefix = prefix * z + w;
    }
    (middle * a, b)
}

// For fixed admissible points the two pairs of pad polynomials act
// bijectively on the four extension elements. Check the actual inverse
// using a separate base-field implementation. This is conditional on
// challenges, not a simulator for the digest or Fiat-Shamir transcript.
fn check_pads(v: &Secret, s: &Statement, r: &Record, x: Pair) -> Result<()> {
    let z = r.z;
    let weights = chi(&s.point);
    let p = base(&v.pads[..4], z);
    let q = base(&v.pads[4..], z);
    let mut prefix = [E::ZERO; 2];
    let mut suffix = [E::ZERO; 2];
    for j in 0..2 {
        let mut power = z[j];
        let mut weight = E::ONE;
        for t in s.point {
            weight *= power + t * (E::ONE - power);
            power *= power;
        }
        let z2 = z[j] * z[j];
        let shift = z2 * z2;
        ensure!(weight != E::ZERO && power != E::ZERO);
        let middle = power * z2 * z[j];
        let (a0, b0) = triangles(&v.encoded.0, &weights, z[j], middle);
        ensure!(r.b[j] == b0 + q[j] * weight, "upper triangle");
        prefix[j] = (r.packet.a[j] - a0) * weight.inverse();
        suffix[j] = (r.packet.f[j] - shift * x[j] - prefix[j]) * (power * shift).inverse();
        ensure!(prefix[j] == p[j] && suffix[j] == q[j], "pad contributions");
    }
    for (j, values) in [prefix, suffix].into_iter().enumerate() {
        let got = reader::pads(z.map(words), values.map(words)).map_err(anyhow::Error::msg)?;
        for (w, pad) in got.iter().zip(&v.pads[4 * j..4 * j + 4]) {
            ensure!(*w == pad.to_canonical_u64(), "gap pad inverse");
        }
    }
    Ok(())
}

pub(super) fn audit(p: &[F], t: &Tape, v: &Secret, c: &point::Claim) -> Result<Record> {
    let begin = Instant::now();
    let s = Statement {
        public: p.try_into()?,
        source: t.digest,
        point: c.point,
        y: c.value,
    };
    let product = Product::new(v, &s.point)?;
    let (a, b) = product.split(s.y)?;
    let made = begin.elapsed().as_micros();
    let mut salt = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *salt).map_err(|_| anyhow::anyhow!("gap seal entropy"))?;
    let seal = split_digest(a, b, &salt);
    let z = s.challenges(&seal);
    let sealed = begin.elapsed().as_micros();
    let ((fa, xa), (av, bv)) = rayon::join(
        || {
            rayon::join(
                || {
                    eval(
                        v.pads[..4]
                            .iter()
                            .chain(&v.encoded.0)
                            .chain(&v.pads[4..])
                            .copied()
                            .map(E::from),
                        z,
                    )
                },
                || base(&v.encoded.0, z),
            )
        },
        || rayon::join(|| eval(a.iter().copied(), z), || eval(b.iter().copied(), z)),
    );
    let evaluated = begin.elapsed().as_micros();
    let packet = Packet { seal, f: fa, a: av };
    let req = Request {
        version: 1,
        context: s.context()?,
        packet: packet.encode()?,
    };
    let bytes = Zeroizing::new(req.encode()?);
    let r = Request::reduce(&bytes)?;
    ensure!(
        r.z == z && r.packet == packet && r.b == bv,
        "gap references disagree"
    );
    check_pads(v, &s, &r, xa)?;
    #[cfg(not(test))]
    separate(&bytes, &r.response())?;
    #[cfg(test)]
    {
        ensure!(product.split(c.value + E::ONE).is_err());
        for j in 0..4 {
            let mut bad = packet.clone();
            if j < 2 {
                bad.f[j] += E::ONE;
            } else {
                bad.a[j - 2] += E::ONE;
            }
            let changed = Request {
                version: 1,
                context: s.context()?,
                packet: bad.encode()?,
            };
            ensure!(
                Request::reduce(&changed.encode()?)?.b != bv,
                "changed evaluation matched private reference"
            );
        }
        let inner = v.encoded.digest(&v.salt);
        for j in 0..8 {
            let mut pads = v.pads;
            pads[j] += F::ONE;
            ensure!(source(inner, &pads) != t.digest, "changed source pad");
        }
    }
    eprintln!(
        "gap_reduction=ok pivot={MIDDLE} points=2 product_us={made} split_hash_us={} evaluations_us={} reader_and_checks_us={} bytes={COUNT} frame={} remaining_inline={} separate_reader={} authentication_pending=true",
        sealed - made,
        evaluated - sealed,
        begin.elapsed().as_micros() - evaluated,
        req.packet.len(),
        610 - COUNT,
        !cfg!(test)
    );
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_and_transcript() -> Result<()> {
        let mut s = Statement {
            public: [F::ZERO; P],
            source: [F::ONE; 8],
            point: [E::ONE; BITS],
            y: E::ONE,
        };
        let mut packet = Packet {
            seal: [F::ONE; 8],
            f: [E::ZERO; 2],
            a: [E::ONE; 2],
        };
        let mut req = Request {
            version: 1,
            context: s.context()?,
            packet: packet.encode()?,
        };
        let bytes = req.encode()?;
        let r = Request::reduce(&bytes)?;
        ensure!(
            r.packet == packet && r.response().len() == 64 && Statement::parse(&req.context)? == s
        );
        for n in 0..bytes.len() {
            ensure!(Request::reduce(&bytes[..n]).is_err());
        }
        let mut extended = bytes.clone();
        extended.push(0);
        ensure!(Request::reduce(&extended).is_err());
        for n in 0..req.packet.len() {
            ensure!(Packet::decode(&req.packet[..n]).is_err());
        }
        req.version = 2;
        ensure!(Request::reduce(&req.encode()?).is_err());
        req.version = 1;
        for offset in [0, P * 8 + 48, CONTEXT - 8] {
            req.context = s.context()?;
            req.context[offset..offset + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            ensure!(Request::reduce(&req.encode()?).is_err());
        }
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        let mut frame = Frame {
            version: 2,
            body: vec![0; COUNT],
        };
        ensure!(Packet::decode(&to_bytes_bounded(&frame, MAX_FRAME)?).is_err());
        frame.version = 1;
        for i in (48..COUNT).step_by(8) {
            frame.body.fill(0);
            frame.body[i..i + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            ensure!(Packet::decode(&to_bytes_bounded(&frame, MAX_FRAME)?).is_err());
        }
        packet.seal[0] += F::ONE;
        ensure!(s.challenges(&packet.seal) != r.z);
        packet.seal[0] = F::from_canonical_u64(1 << 48);
        ensure!(packet.encode().is_err());
        for j in 0..4 {
            let mut changed = s.clone();
            match j {
                0 => changed.public[P - 1] += F::ONE,
                1 => changed.source[7] += F::ONE,
                2 => changed.point[0] += E::ONE,
                _ => changed.y += E::ONE,
            }
            ensure!(changed.challenges(&r.packet.seal) != r.z);
        }
        s.source[0] = F::from_canonical_u64(1 << 48);
        ensure!(s.context().is_err());
        Ok(())
    }
}
