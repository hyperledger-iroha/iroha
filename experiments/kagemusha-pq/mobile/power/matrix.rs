//! Factor the terminal coefficient table, including all digest links, into
//! 14 outer products. Two unused slots round the rank up to 16.
//! TODO: authenticate the remaining bilinear form on the precommitted
//! matrix. This diagnostic never supplies a recipient acceptance decision.
use super::*;
use plonky2::gates::poseidon2::formal_export::mds_light_base;
use std::array::from_fn;

const K: usize = 16;
const WIDTH: usize = 256;
const CORE: usize = 230;
const LAST: usize = BOXES - 12;
const TAG: &[u8] = b"KP/MATRIX-FOLD/1";
const STEPS: usize = 4;
const SENT: usize = 2 * STEPS;
const COST: usize = SENT * 16;
const _: () = assert!(
    LAST * 4 + 12 * 3 == CORE * 2
        && CORE + 10 + K == WIDTH
        && 16 * SIZE * 2 == 1 << 28
        && K == 1 << STEPS
        && 680 - COST == 552
);
type Vec16 = [E; K];
type Page = [[F; 4]; BOXES];
type Core = [E; CORE];
struct Basis {
    core: [Core; 2],
    last: [E; 12],
    input: [E; 12],
    constant: E,
}
fn slot(i: usize) -> (usize, usize) {
    if i < 4 * LAST {
        (i / 4, i % 4)
    } else {
        let j = i - 4 * LAST;
        (LAST + j / 3, j % 3)
    }
}
fn through(a: [E; 12]) -> [E; 12] {
    from_fn(|i| {
        let mut s = [F::ZERO; 12];
        s[i] = F::ONE;
        mds_light_base(&mut s);
        a.into_iter().zip(s).map(|(x, y)| scale(x, y)).sum()
    })
}
struct Route {
    local: [Basis; 2],
    // Left child, right child and overwrites of 1, 3 or 8 words.
    edges: [[[E; 12]; 2]; 5],
    roots: [[E; 12]; 3],
    low: Vec<[E; 2]>,
    high: Vec<[E; 2]>,
    offset: E,
}
fn factors(r: &[E], e: &[E]) -> Vec<[E; 2]> {
    equality(r)
        .into_iter()
        .zip(equality(e))
        .map(|(x, y)| [x * y, x])
        .collect()
}
fn dot2(w: [E; 2], x: E, y: E) -> E {
    w[0] * x + w[1] * y
}
/// Pull one local form back through the affine permutation. Independent
/// z words replace every substitution. Each unit perturbation recovers a
/// column of the affine map. Both bases are reused at all addresses.
impl Basis {
    fn new(q: &Query<E>, weighted: bool) -> Self {
        let t = q.coins.theta;
        let t2 = t * t;
        let t3 = t2 * t;
        let eq = equality(&q.coins.address[..7]);
        let fold = equality(&q.point[..6]);
        let mut dx = [E::ZERO; BOXES];
        let mut coeff = [[E::ZERO; 4]; BOXES];
        for i in 0..BOXES {
            let r = fold[i / 2];
            let a = if weighted { r * eq[i] } else { E::ZERO };
            let b = if weighted { E::ZERO } else { r * q.u[i % 2] };
            let g = q.mix[i % 2];
            dx[i] = a * g * t2 + (t3 + t3) * b;
            coeff[i] = [
                a * (g * t - (t3 + t3) * t2),
                a * (g - (t2 + t2) * t2) - t * b,
                b - a * t3,
                -a,
            ];
        }
        let sample = |index: usize| {
            let mut sum = E::ZERO;
            let bit = |i| if i == index { F::ONE } else { F::ZERO };
            tree::walk(from_fn(bit), |i, x| {
                sum += scale(dx[i], x);
                bit(i + 12)
            });
            sum
        };
        let constant = sample(usize::MAX);
        let input = from_fn(|i| sample(i) - constant);
        for (i, c) in coeff.iter_mut().enumerate() {
            c[3] += sample(12 + i) - constant;
        }
        let last = from_fn(|i| coeff[LAST + i][3]);
        let core = from_fn(|h| {
            from_fn(|j| {
                let (b, k) = slot(h * CORE + j);
                coeff[b][k]
            })
        });
        Self {
            core,
            last,
            input,
            constant,
        }
    }
}
impl Route {
    fn new(q: &Query<E>) -> Self {
        let local = [Basis::new(q, true), Basis::new(q, false)];
        let edges = from_fn(|mode| {
            from_fn(|k| {
                let a = local[k].input;
                through(from_fn(|j| match mode {
                    0 | 1 if j < 4 => a[4 * mode + j],
                    2 if j >= 1 => a[j],
                    3 if j >= 3 => a[j],
                    4 if j >= 8 => a[j],
                    _ => E::ZERO,
                }))
            })
        });
        let roots = from_fn(|i| {
            through(from_fn(
                |j| if j < 4 { q.mix[2 + 4 * i + j] } else { E::ZERO },
            ))
        });
        let r = &q.point[6..];
        let e = &q.coins.address[7..];
        let low = factors(&r[..12], &e[..12]);
        let high = factors(&r[12..], &e[12..]);
        // The sum over all page weights factors. Heap address zero is
        // unused and length tags occur only on the first leaf page.
        let class = factors(&r[BITS..], &e[BITS..]);
        let sum = r[..BITS]
            .iter()
            .zip(&e[..BITS])
            .fold(E::ONE, |a, (&x, &y)| {
                a * ((E::ONE - x) * (E::ONE - y) + x * y)
            });
        let mut offset = E::ZERO;
        for (c, &[a, b]) in class[..15].iter().enumerate() {
            let mut w = [a * sum, b];
            if c >= 12 {
                for k in 0..2 {
                    w[k] -= low[0][k] * high[c << (BITS - 12)][k];
                }
            }
            offset += dot2(w, local[0].constant, local[1].constant);
            if let Some(i) = tree::CLASSES.iter().position(|&first| first == c) {
                let tag = F::from_canonical_usize(WIDTHS[i + 1] + SALT + 1);
                offset += scale(dot2(w, local[0].input[8], local[1].input[8]), tag);
            }
        }
        Self {
            local,
            edges,
            roots,
            low,
            high,
            offset,
        }
    }
    fn weights(&self, class: usize, j: usize) -> [E; 2] {
        let id = class * SIZE + j;
        let a = self.low[id & 4095];
        let b = self.high[id >> 12];
        [a[0] * b[0], a[1] * b[1]]
    }
    fn outgoing(&self, class: usize, j: usize) -> [E; 12] {
        let (mode, next) = if class < 12 {
            let phase = tree::CLASSES.partition_point(|&first| first <= class) - 1;
            let used = (class + 1 - tree::CLASSES[phase]) * 8;
            let len = WIDTHS[phase + 1] + SALT;
            if used < len {
                let mode = match (len - used).min(8) {
                    1 => 2,
                    3 => 3,
                    8 => 4,
                    _ => unreachable!(),
                };
                (mode, self.weights(class + 1, j))
            } else {
                (j % 2, self.weights(12 + phase, (SIZE + j) / 2))
            }
        } else if j == 1 {
            return self.roots[class - 12];
        } else {
            (j % 2, self.weights(class, j / 2))
        };
        let [a, b] = &self.edges[mode];
        from_fn(|k| dot2(next, a[k], b[k]))
    }
}

/// Inputs to internal pages are routed through the children's z coordinates.
pub(super) struct Index<'a> {
    pub(super) class: usize,
    pub(super) j: usize,
    pub(super) raw: &'a [F],
    pub(super) kernel: E,
}
impl Index<'_> {
    pub(super) fn heap(class: usize, j: usize) -> Self {
        Self {
            class,
            j,
            raw: &[],
            kernel: E::ZERO,
        }
    }
}
pub(super) struct Plan<'a> {
    route: Route,
    q: &'a Query<E>,
    read: &'a Readout<'a>,
    terminal: Option<(Vec16, [E; WIDTH])>,
}
fn scalar(a: &[E], b: &[E]) -> E {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(&x, &y)| x * y).sum()
}
fn inner(a: &[E], b: &[F]) -> E {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(&x, &y)| scale(x, y)).sum()
}

/// Four dense factors, 10 selectors and 16 reserved pad columns.
impl<'a> Plan<'a> {
    pub(super) fn new(q: &'a Query<E>, read: &'a Readout<'a>) -> Self {
        Self {
            route: Route::new(q),
            q,
            read,
            terminal: None,
        }
    }
    fn columns(&self, which: usize) -> [E; WIDTH] {
        let mut b = [E::ZERO; WIDTH];
        if which < 4 {
            b[..CORE].copy_from_slice(&self.route.local[which % 2].core[which / 2]);
        } else if which < 14 {
            b[CORE + which - 4] = E::ONE;
        }
        b[240 + which] = E::ONE;
        b
    }
    /// Leaf words carry both the input of the current permutation and
    /// the public kernel of the last masked projection.
    fn left(&self, id: &Index<'_>) -> [Vec16; 2] {
        let Index {
            class,
            j,
            raw,
            kernel,
        } = *id;
        let w = self.route.weights(class, j);
        let route = self.route.outgoing(class, j);
        let [a, b] = &self.route.local;
        let mut l = [[E::ZERO; K]; 2];
        for (half, row) in l.iter_mut().enumerate() {
            row[2 * half..2 * half + 2].copy_from_slice(&w);
            for (k, z) in row[4..10].iter_mut().enumerate() {
                let i = 6 * half + k;
                *z = route[i] + dot2(w, a.last[i], b.last[i]);
            }
        }
        if class < 12 {
            let phase = tree::CLASSES.partition_point(|&first| first <= class);
            let start = (class - tree::CLASSES[phase - 1]) * 8;
            let base = OFFSETS[phase] - OFFSETS[1];
            for i in 0..raw.len() {
                let g = start + i;
                let mut c = dot2(w, a.input[i], b.input[i]);
                if g < WIDTHS[phase] {
                    let mut x = kernel * self.read.q.weights[base + g];
                    if phase == 3 && g + 1 == WIDTHS[phase] && j < 112 {
                        x += self.read.coefficient(j);
                    }
                    c += self.q.mix[14] * x;
                }
                l[i / 4][10 + i % 4] = c;
            }
        }
        l
    }
    fn row(&self, out: &mut Acc, l: &Vec16, raw: &[F; WIDTH]) {
        if let Some((a, b)) = &self.terminal {
            out.single += scalar(a, l) * inner(b, raw);
        } else {
            let mut r = [E::ZERO; K];
            for (j, x) in r.iter_mut().enumerate() {
                *x = E::from(raw[240 + j]);
                if j < 4 {
                    *x += inner(&self.route.local[j % 2].core[j / 2], &raw[..CORE]);
                } else if j < 14 {
                    *x += E::from(raw[CORE + j - 4]);
                }
            }
            for (dst, &x) in out.entries.iter_mut().zip(l) {
                if x != E::ZERO {
                    for (v, y) in dst.iter_mut().zip(r) {
                        *v += x * y;
                    }
                }
            }
        }
        out.rows += 1;
    }
    pub(super) fn page(&self, out: &mut Acc, id: &Index<'_>, p: &Page) {
        let left = self.left(id);
        let mut row = [F::ZERO; WIDTH];
        for (half, l) in left.iter().enumerate() {
            for (j, x) in row[..CORE].iter_mut().enumerate() {
                let (i, k) = slot(half * CORE + j);
                *x = p[i][k];
            }
            for j in 0..6 {
                row[CORE + j] = p[LAST + 6 * half + j][3];
            }
            for j in 0..4 {
                row[CORE + 6 + j] = id.raw.get(half * 4 + j).copied().unwrap_or(F::ZERO);
            }
            self.row(out, l, &row);
        }
    }

    /// Rows 0..13 of class 15 contain the original 136 mask words.
    /// Rows 16..47 hold the two base coordinates of each off-diagonal
    /// pad, with distinct selectors on the left and right.
    pub(super) fn extra(&self, out: &mut Acc, blind: &Blind) {
        let half = E::TWO.inverse();
        let w = self.q.point.into_iter().product::<E>();
        let basis = QuadraticExtension([F::ZERO, F::ONE]);
        let words: Vec<_> = blind.mask.iter().flatten().chain(&blind.pad).collect();
        for row in 0..14 {
            let mut raw = [F::ZERO; WIDTH];
            let mut l = [E::ZERO; K];
            for i in 0..10 {
                let j = row * 10 + i;
                if j >= 136 {
                    break;
                }
                let t = j / 2;
                raw[CORE + i] = words[t].0[j % 2];
                let c = if t < 66 {
                    let r = self.q.point[t / 2];
                    if t % 2 == 0 { r - half } else { r * r - half }
                } else {
                    w * self.q.mix[t - 66]
                };
                l[4 + i] = if j % 2 == 0 { c } else { c * basis };
            }
            self.row(out, &l, &raw);
        }
        for i in 0..K {
            for k in 0..2 {
                let mut raw = [F::ZERO; WIDTH];
                let mut l = [E::ZERO; K];
                l[i] = if k == 0 { E::ONE } else { basis };
                for (s, [c, d]) in blind.cross.iter().enumerate() {
                    if i == 0 {
                        raw[240 + (1 << s)] = c.0[k];
                    }
                    if i == 1 << s {
                        raw[240] = d.0[k];
                    }
                }
                self.row(out, &l, &raw);
            }
        }
    }
    pub(super) fn fold(&mut self, fs: &Fs, x: &Acc) -> Result<E> {
        let start = self.q.answer - self.route.offset;
        let tape = x.messages(fs, start)?;
        let q = reduce(&mut fs.clone(), start, &tape)?;
        let mut col = [E::ZERO; WIDTH];
        for (i, &r) in q.right.iter().enumerate() {
            for (dest, src) in col.iter_mut().zip(self.columns(i)) {
                *dest += src * r;
            }
        }
        let y: E = q
            .left
            .iter()
            .zip(&x.entries)
            .map(|(&a, row)| a * scalar(&q.right, row))
            .sum();
        ensure!(y == q.value, "rank replay");
        self.terminal = Some((q.left, col));
        Ok(y)
    }
}

pub(super) struct Acc {
    entries: [Vec16; K],
    pub(super) single: E,
    pub(super) rows: u64,
}
impl Acc {
    pub(super) const ZERO: Self = Self {
        entries: [[E::ZERO; K]; K],
        single: E::ZERO,
        rows: 0,
    };
    pub(super) fn merge(&mut self, part: Self) {
        self.rows += part.rows;
        self.single += part.single;
        for (a, b) in self
            .entries
            .as_flattened_mut()
            .iter_mut()
            .zip(part.entries.as_flattened())
        {
            *a += *b;
        }
    }

    fn diagonal(&self, n: usize) -> E {
        (0..n).map(|i| self.entries[i][i]).sum()
    }

    /// The Gram matrix includes all eight pads before the first message.
    /// Each pair becomes off-diagonal at just one round.
    fn messages(&self, fs: &Fs, start: E) -> Result<[E; SENT]> {
        ensure!(self.diagonal(K) == start, "matrix affine read");
        let mut a = fs.clone();
        begin(&mut a, start);
        let mut z = self.entries;
        let mut n = K;
        let mut tape = [E::ZERO; SENT];
        for pair in tape.as_chunks_mut::<2>().0 {
            let c = (0..n).step_by(2).map(|i| z[i][i + 1]).sum();
            let d = (0..n).step_by(2).map(|i| z[i + 1][i]).sum();
            *pair = [c, d];
            let r = transcript::challenge(&mut a, *pair);
            ensure!(r != E::ZERO && r != E::ONE, "rank challenge");
            n /= 2;
            for i in 0..n {
                for j in 0..n {
                    let x = 2 * i;
                    let y = 2 * j;
                    z[i][j] = z[x][y + 1] + r * (z[x][y] + z[x + 1][y + 1] + r * z[x + 1][y]);
                }
            }
        }
        Ok(tape)
    }
}

fn begin<A: Arithmetic>(a: &mut A, start: A::T) {
    let tag: Vec<_> = TAG
        .iter()
        .map(|&x| a.constant(F::from_canonical_u8(x)))
        .collect();
    a.absorb(&tag);
    a.absorb(&[start]);
}

/// This replay returns a pending private comparison, never an acceptance.
struct Claim<T> {
    left: [T; K],
    right: [T; K],
    value: T,
}

fn reduce<A: Arithmetic>(a: &mut A, mut value: A::T, tape: &[A::T]) -> Result<Claim<A::T>> {
    ensure!(tape.len() == SENT, "rank packet width");
    begin(a, value);
    let one = a.constant(F::ONE);
    let mut guard = one;
    let mut left = [one; K];
    let mut right = [one; K];
    for (i, &[c, d]) in tape.as_chunks::<2>().0.iter().enumerate() {
        let r = transcript::challenge(a, [c, d]);
        let y = a.sub(one, r);
        let t = a.mul(r, y);
        guard = a.mul(guard, t);
        let v = a.mac(r, d, value);
        value = a.mac(r, v, c);
        // The two challenge weight vectors are complements.
        for j in 0..(1 << i) {
            left[j + (1 << i)] = a.mul(left[j], r);
        }
    }
    a.inverse(guard)?;
    right.copy_from_slice(&left);
    right.reverse();
    Ok(Claim { left, right, value })
}

pub(super) fn report(timer: Instant, rows: u64) {
    eprintln!(
        "rank_query=ok roots=3 rank=14 folds={STEPS} matrix_rows={} columns={WIDTH} visited={rows} raw_bytes={COST} remaining={} public_authentication_pending=true elapsed_ms={}",
        1usize << 28,
        680 - COST,
        timer.elapsed().as_millis()
    );
}
#[cfg(test)]
#[path = "matrix_tests.rs"]
mod tests;
