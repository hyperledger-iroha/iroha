//! Independent arithmetic reference for one public evaluation conversion.
//! No code in this file authenticates the final scalar. Never use for acceptance.
use std::{
    io::Cursor,
    ops::{Add, Mul, Neg, Sub},
};
pub const WORDS: usize = 983_704;
const D: usize = 20;
const N: usize = 1 << D;
const PAD: usize = 92;
const PACK: usize = 2 * D - 1;
pub const SIZE: usize = 16 * (WORDS + D + PACK + 2);
const P: u64 = 0xffff_ffff_0000_0001;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct F(u64);
const ZERO: F = F(0);
const ONE: F = F(1);
impl Add for F {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self(((self.0 as u128 + o.0 as u128) % P as u128) as u64)
    }
}
impl Neg for F {
    type Output = Self;
    fn neg(self) -> Self {
        if self == ZERO { self } else { Self(P - self.0) }
    }
}
impl Sub for F {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self + (-o)
    }
}
impl Mul for F {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self(((self.0 as u128 * o.0 as u128) % P as u128) as u64)
    }
}
impl F {
    fn inv(self) -> Result<Self> {
        if self == ZERO {
            return Err("base inversion");
        }
        let mut r = ONE;
        for k in (0..64).rev() {
            r = r * r;
            if ((P - 2) >> k) & 1 == 1 {
                r = r * self;
            }
        }
        Ok(r)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct E(F, F);
const Z: E = E(ZERO, ZERO);
const I: E = E(ONE, ZERO);
const W: E = E(ZERO, ONE);
impl Add for E {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self(self.0 + o.0, self.1 + o.1)
    }
}
impl Neg for E {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0, -self.1)
    }
}
impl Sub for E {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self + (-o)
    }
}
impl Mul for E {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self(
            self.0 * o.0 + F(7) * (self.1 * o.1),
            self.1 * o.0 + self.0 * o.1,
        )
    }
}
impl E {
    fn inv(self) -> Result<Self> {
        let t = (self.0 * self.0 - F(7) * (self.1 * self.1)).inv()?;
        Ok(Self(self.0 * t, -self.1 * t))
    }
}
fn lerp(a: E, b: E, r: E) -> E {
    a * (I - r) + b * r
}
fn take(x: &mut Cursor<&[u8]>) -> Result<E> {
    use std::io::Read;
    let mut field = || {
        let mut b = [0; 8];
        x.read_exact(&mut b).map_err(|_| "short packet")?;
        let w = u64::from_le_bytes(b);
        if w < P {
            Ok(F(w))
        } else {
            Err("noncanonical field")
        }
    };
    Ok(E(field()?, field()?))
}
// Label zero is an unrestricted pad. Labels one and two contribute to
// the last two base coordinates of the decoded vector, respectively.
fn pads() -> Vec<(usize, usize)> {
    let mut v = vec![(0, 1), (1, 1)];
    for i in 1..D {
        for b in 0..2 {
            v.push(((1 << i) + b, usize::from(i == D - 1)));
            if i < D - 1 {
                v.push(((3 << i) + b, 1));
            }
        }
    }
    for (group, &(pos, label)) in [(0, 1), (1, 1), (0, 2), (1, 2)].iter().enumerate() {
        for i in 0..4 {
            v.push((N - 16 + 4 * group + i, if i == pos { label } else { 0 }));
        }
    }
    v.sort_unstable();
    v
}

fn expand(x: &[E], spots: &[(usize, usize)]) -> Result<(Vec<E>, [usize; 2])> {
    if x.len() != WORDS || x[WORDS - 2] == Z || x[WORDS - 2] * W != x[WORDS - 1] {
        return Err("anchor weights");
    }
    if spots.len() != PAD || spots.windows(2).any(|w| w[0].0 >= w[1].0) {
        return Err("positions");
    }
    let mut g = vec![Z; N];
    let mut src = 0;
    let mut m = 0;
    let mut idx = [0usize; 2];
    for (i, cell) in g.iter_mut().enumerate() {
        if m < spots.len() && spots[m].0 == i {
            let tag = spots[m].1;
            *cell = if tag == 0 { Z } else { x[WORDS - 3 + tag] };
            m += 1;
        } else if src < WORDS {
            *cell = x[src];
            if src >= WORDS - 2 {
                idx[src - (WORDS - 2)] = i;
            }
            src += 1;
        }
    }
    if src != WORDS || m != PAD {
        return Err("unplaced coordinates");
    }
    Ok((g, idx))
}
struct Layers(Vec<Vec<E>>);
impl Layers {
    fn new(g: Vec<E>, r: &[E; D]) -> Result<Self> {
        if r.iter().any(|&a| a == Z || a == I) || r[0].1 == ZERO {
            return Err("challenge guard");
        }
        let mut layers = vec![g];
        for i in 1..D {
            let h: Vec<E> = layers[i - 1]
                .chunks_exact(2)
                .map(|w| lerp(w[0], w[1], r[i - 1]))
                .collect();
            if i < D - 1 && h[0] * h[3] == h[1] * h[2] {
                return Err("minor guard");
            }
            if i == D - 1 && (h[0] == Z || h[1] == Z) {
                return Err("terminal guard");
            }
            layers.push(h);
        }
        Ok(Self(layers))
    }
    // Evaluate each unit basis vector independently. q(0) and the
    // second difference of q at 0,1,2 divided by two are the messages.
    fn basis(&self, mut j: usize, r: &[E; D]) -> [E; PACK] {
        let mut amp = I;
        let mut out = [Z; PACK];
        for i in 0..D - 1 {
            let g = &self.0[i];
            let (a, b) = if j & 1 == 0 { (amp, Z) } else { (Z, amp) };
            let (x, y) = (g[j & !1], g[j | 1]);
            out[2 * i] = x * a;
            out[2 * i + 1] = (b - a) * (y - x);
            amp = lerp(a, b, r[i]);
            j >>= 1;
        }
        if j == 0 {
            out[PACK - 1] = amp;
        }
        out
    }
    fn rank(&self, spots: &[(usize, usize)], idx: [usize; 2], r: &[E; D]) -> Result<usize> {
        let anchors = [[Z; PACK], self.basis(idx[0], r), self.basis(idx[1], r)];
        let mut matrix = vec![[ZERO; PAD]; 2 * PACK];
        for (j, &(pos, tag)) in spots.iter().enumerate() {
            let col = self.basis(pos, r);
            for t in 0..PACK {
                let c = col[t] - anchors[tag][t];
                matrix[2 * t][j] = c.0;
                matrix[2 * t + 1][j] = c.1;
            }
        }
        let mut count = 0;
        for j in 0..PAD {
            if let Some(row) = (count..matrix.len()).find(|&i| matrix[i][j] != ZERO) {
                matrix.swap(count, row);
                let k = matrix[count][j].inv()?;
                let pivot = matrix[count].map(|x| x * k);
                for row in &mut matrix[count + 1..] {
                    let f = row[j];
                    for t in j..PAD {
                        row[t] = row[t] - f * pivot[t];
                    }
                }
                count += 1;
            }
        }
        Ok(count)
    }
    fn terminal(&self, r: &[E; D], m: &[E; PACK], mut y: E) -> Result<E> {
        for i in 0..D - 1 {
            let v = r[i];
            let a = m[2 * i];
            let b = y - a;
            let q2 = m[2 * i + 1];
            y = lerp(a, b, v) + q2 * v * (v - I);
        }
        let g = &self.0[D - 1];
        let x0 = m[PACK - 1];
        let x1 = (y - g[0] * x0) * g[1].inv()?;
        Ok(lerp(x0, x1, r[D - 1]))
    }
}

/// Parse canonical little endian E = F[ω]/(ω²−7) pairs. Input in order is
/// the complete public linear weight vector, challenges, conversion messages,
/// original target and final MLE value. This checks identities only.
pub fn check(packet: &[u8]) -> Result<()> {
    if packet.len() != SIZE {
        return Err("length");
    }
    let mut x = Cursor::new(packet);
    let weights: Vec<_> = (0..WORDS).map(|_| take(&mut x)).collect::<Result<_>>()?;
    let mut r = [Z; D];
    for a in &mut r {
        *a = take(&mut x)?;
    }
    let mut m = [Z; PACK];
    for a in &mut m {
        *a = take(&mut x)?;
    }
    let y = take(&mut x)?;
    let expected = take(&mut x)?;
    let spots = pads();
    let (g, idx) = expand(&weights, &spots)?;
    let l = Layers::new(g, &r)?;
    if l.rank(&spots, idx, &r)? != 2 * PACK {
        return Err("rank");
    }
    if l.terminal(&r, &m, y)? != expected {
        return Err("terminal scalar");
    }
    Ok(())
}
