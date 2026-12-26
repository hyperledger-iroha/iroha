//! Public fixed-column obligations for a private two-parent recursive step.
//! Only these columns admit direct evaluation by any recipient. The private
//! sumcheck tape is constrained in the child. Each native verifier checks the
//! outgoing claim against both installed polynomial tables before accepting.
//! TODO: prove adaptive hiding and recursive Fiat–Shamir composition.
use super::*;
use crate::B;
use circuit::{Ext, Transcript};
use linear::Arithmetic;
use plonky2::iop::{ext_target::ExtensionTarget, target::Target, witness::WitnessWrite};
use std::sync::Arc;
use zeroize::Zeroize;

const LOG_N: usize = 15;
const LOG_COLUMNS: usize = 6;
const LOG: usize = LOG_N + LOG_COLUMNS + 1;
const COLUMNS: usize = 47;
const DOMAIN_TAG: &[u8] = b"KP/SETUP/SUMCHECK/1";
pub(in crate::recursive) const WORDS: usize = 2 * (LOG + 1);
pub(in crate::recursive) type Output = [F; WORDS];
pub(in crate::recursive) type Tables = [Arc<Panel>; 2];
type Message<T> = [T; 2];
type Tape<T> = [Message<T>; LOG];

#[derive(Clone, Copy)]
pub(in crate::recursive) struct Claim<T> {
    active: T,
    context: [T; 24],
    fixed: [T; COLUMNS],
    old: [T; LOG + 1],
}

fn pairs<T: Copy, U, const N: usize>(words: &[T], conv: impl Fn([T; 2]) -> U) -> [U; N] {
    assert_eq!(words.len(), 2 * N);
    std::array::from_fn(|j| conv([words[2 * j], words[2 * j + 1]]))
}

impl Claim<E> {
    pub(in crate::recursive) fn new(active: bool, checked: &Checked, p: &Packed) -> Self {
        Self {
            active: if active { E::ONE } else { E::ZERO },
            context: pairs(&checked.record, QuadraticExtension),
            fixed: checked.fixed,
            old: pairs(&p.setup, QuadraticExtension),
        }
    }
}

pub(super) fn symbolic(
    active: Ext,
    record: pair::Record<Target>,
    y: &[Ext],
    public: &[Target],
) -> Claim<Ext> {
    Claim {
        active,
        context: pairs(&record, ExtensionTarget),
        fixed: y[..COLUMNS].try_into().unwrap(),
        old: pairs(&public[public.len() - WORDS..], ExtensionTarget),
    }
}

fn chi(r: &[E]) -> Vec<E> {
    let mut out = vec![E::ONE];
    for &x in r {
        let n = out.len();
        out.resize(2 * n, E::ZERO);
        for j in 0..n {
            out[n + j] = out[j] * x;
            let hi = out[n + j];
            out[j] -= hi;
        }
    }
    out
}

// The first 15 bits are coefficient indices. The next six are columns,
// padded with zeros. The most significant bit selects inactive or active.
fn value(tables: &Tables, r: &[E]) -> E {
    assert_eq!(r.len(), LOG);
    let cols = chi(&r[LOG_N..]);
    collapse_rows(tables, &r[..LOG_N])
        .iter()
        .zip(cols)
        .map(|(v, c)| v[0] * c)
        .sum()
}
fn collapse_rows(tables: &Tables, r: &[E]) -> [[E; 1]; SLOTS] {
    assert_eq!(r.len(), LOG_N);
    let rows = chi(r);
    let mut folded = [[E::ZERO]; SLOTS];
    folded.par_iter_mut().enumerate().for_each(|(k, dst)| {
        let (role, j) = (k / 64, k % 64);
        if j >= COLUMNS {
            return;
        }
        let p = &tables[role].polynomials[j / 4];
        let mut v = E::ZERO;
        for (c, &w) in p.chunks_exact(4).zip(&rows) {
            v.0[0] += c[j % 4] * w.0[0];
            v.0[1] += c[j % 4] * w.0[1];
        }
        dst[0] = v;
    });
    folded
}

pub(super) fn decide(tables: &Tables, active: bool, output: &Output) -> Result<()> {
    if active {
        let q: [E; LOG + 1] = pairs(output, QuadraticExtension);
        ensure!(q[LOG] == value(tables, &q[..LOG]), "fixed setup endpoint");
    } else {
        ensure!(*output == [F::ZERO; WORDS], "inactive setup");
    }
    Ok(())
}

pub(super) fn evaluate(panel: &Panel, z: E) -> [E; COLUMNS] {
    let rows: Vec<_> = panel
        .polynomials
        .par_iter()
        .map(|p| {
            let mut acc = [E::ZERO; 4];
            for c in p.chunks_exact(4).rev() {
                for (x, &a) in acc.iter_mut().zip(c) {
                    *x = *x * z + E::from(a);
                }
            }
            acc
        })
        .collect();
    std::array::from_fn(|j| rows[j / 4][j % 4])
}

struct Mix<T> {
    c: [[T; COLUMNS]; 2],
    carry: [T; 2],
    rhs: T,
}
fn begin<T: Copy>(
    a: &mut impl Arithmetic<T = T>,
    salt: [T; 4],
    keys: [T; 8],
    parents: &[Claim<T>; 2],
) -> Result<Mix<T>> {
    let tag = DOMAIN_TAG
        .iter()
        .map(|&x| a.constant(F::from_canonical_u8(x)))
        .collect::<Vec<_>>();
    a.absorb(&tag);
    a.absorb(&salt);
    a.absorb(&keys);
    for p in parents {
        a.absorb(&[p.active]);
        a.absorb(&p.context);
        a.absorb(&p.fixed);
        a.absorb(&p.old);
    }
    let coins = a.sample(2 * (COLUMNS + 1));
    let mut nz = a.constant(F::ONE);
    for &x in &coins {
        nz = a.mul(nz, x);
    }
    a.inverse(nz)?;
    let mut rhs = a.constant(F::ZERO);
    let c = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let t = coins[i * COLUMNS + j];
            rhs = a.mac(t, parents[i].fixed[j], rhs);
            t
        })
    });
    let carry = std::array::from_fn(|i| {
        let t = a.mul(parents[i].active, coins[2 * COLUMNS + i]);
        rhs = a.mac(t, parents[i].old[LOG], rhs);
        t
    });
    Ok(Mix { c, carry, rhs })
}

// g(0)+g(1)=claim. Sending g(0) and [X²]g fixes the remaining coefficient.
fn round<T: Copy>(a: &mut impl Arithmetic<T = T>, sum: T, msg: Message<T>) -> (T, T) {
    a.absorb(&msg);
    let r = a.sample(1)[0];
    let twice = a.add(msg[0], msg[0]);
    let rest = a.sub(sum, twice);
    let middle = a.sub(rest, msg[1]);
    let line = a.mac(msg[1], r, middle);
    (r, a.mac(line, r, msg[0]))
}

fn at<T: Copy>(
    a: &mut impl Arithmetic<T = T>,
    mix: &Mix<T>,
    parents: &[Claim<T>; 2],
    r: &[T; LOG],
) -> T {
    // Evaluate W at the final sumcheck point in factored form.
    let zero = a.constant(F::ZERO);
    let one = a.constant(F::ONE);
    let mut w = zero;
    for (i, p) in parents.iter().enumerate() {
        let mut column = mix.c[i].to_vec();
        column.resize(1 << LOG_COLUMNS, zero);
        for &x in &r[LOG_N..LOG - 1] {
            column = column
                .chunks_exact(2)
                .map(|pair| {
                    let diff = a.sub(pair[1], pair[0]);
                    a.mac(x, diff, pair[0])
                })
                .collect();
        }
        let mut term = column[0];
        let mut z = p.context[12];
        for &x in &r[..LOG_N] {
            let diff = a.sub(z, one);
            let v = a.mac(diff, x, one);
            term = a.mul(term, v);
            z = a.mul(z, z);
        }
        // chi_u(r) is the MLE of the Boolean equality row at u.
        let mut eq = |x: T, y: T| {
            let xy = a.mul(x, y);
            let twice = a.add(xy, xy);
            let s = a.add(x, y);
            let t = a.sub(one, s);
            a.add(t, twice)
        };
        let role = eq(p.active, r[LOG - 1]);
        let prev = std::array::from_fn::<_, LOG, _>(|j| eq(p.old[j], r[j]));
        let mut inherited = mix.carry[i];
        for v in prev {
            inherited = a.mul(inherited, v);
        }
        w = a.mac(term, role, w);
        w = a.add(inherited, w);
    }
    w
}

// W[d,k] has four separable terms. For the first 15 folds, contract
// each column weight vector with the fixed coefficients before drawing
// any row coordinates. This retains the two evaluation points and the
// two inherited equality rows even if both roles are active.
const SLOTS: usize = 1 << (LOG - LOG_N);
const TERMS: usize = 4;

fn project(
    tables: &Tables,
    mix: &Mix<E>,
    parents: &[Claim<E>; 2],
) -> ([[E; SLOTS]; TERMS], Vec<[E; TERMS]>, Vec<[E; TERMS]>) {
    let mut c = [[E::ZERO; SLOTS]; TERMS];
    let mut low = vec![[E::ZERO; TERMS]; N];
    for (i, p) in parents.iter().enumerate() {
        let base = if p.active == E::ONE { 64 } else { 0 };
        c[2 * i][base..base + COLUMNS].copy_from_slice(&mix.c[i]);
        for (weight, x) in c[2 * i + 1].iter_mut().zip(chi(&p.old[LOG_N..LOG])) {
            *weight = x * mix.carry[i];
        }
        let power = p.context[12].powers();
        for ((dst, x), y) in low.iter_mut().zip(power).zip(chi(&p.old[..LOG_N])) {
            dst[2 * i] = x;
            dst[2 * i + 1] = y;
        }
    }
    let mut sums = vec![[E::ZERO; TERMS]; N];
    sums.par_chunks_mut(512)
        .enumerate()
        .for_each(|(block, out)| {
            for (i, panel) in tables.iter().enumerate() {
                for j in 0..COLUMNS {
                    let k = i * 64 + j;
                    let w = c.each_ref().map(|a| a[k]);
                    let start = 4 * 512 * block;
                    let source = &panel.polynomials[j / 4][start..start + 4 * out.len()];
                    for (v, chunk) in out.iter_mut().zip(source.chunks_exact(4)) {
                        let x = chunk[j % 4];
                        for (y, z) in v.iter_mut().zip(w) {
                            y.0[0] += x * z.0[0];
                            y.0[1] += x * z.0[1];
                        }
                    }
                }
            }
        });
    (c, sums, low)
}

// Sumcheck on K dot products sharing the same row axis.
fn compress<const K: usize>(
    fs: &mut Fs,
    sum: &mut E,
    a: &mut [[E; K]],
    b: &mut [[E; K]],
    rs: &mut [E],
    transcript: &mut [Message<E>],
) {
    assert_eq!(a.len(), 1 << rs.len());
    assert_eq!(b.len(), a.len());
    assert_eq!(transcript.len(), rs.len());
    let mut n = a.len();
    for (r, msg) in rs.iter_mut().zip(transcript) {
        let mut out = [E::ZERO; 2];
        for (u, v) in a[..n].chunks_exact(2).zip(b[..n].chunks_exact(2)) {
            for j in 0..K {
                out[0] += u[0][j] * v[0][j];
                out[1] += (u[1][j] - u[0][j]) * (v[1][j] - v[0][j]);
            }
        }
        *msg = out;
        (*r, *sum) = round(fs, *sum, out);
        n /= 2;
        for values in [&mut *a, &mut *b] {
            for i in 0..n {
                let (left, right) = (values[2 * i], values[2 * i + 1]);
                values[i] = std::array::from_fn(|j| left[j] + *r * (right[j] - left[j]));
            }
        }
    }
}

fn prove(
    tables: &Tables,
    parents: &[Claim<E>; 2],
    salt: [E; 4],
    keys: [E; 8],
) -> Result<(Tape<E>, Output)> {
    let mut fs = Fs::new();
    let mix = begin(&mut fs, salt, keys, parents)?;
    let mut sum = mix.rhs;
    let mut tape = [[E::ZERO; 2]; LOG];
    let mut point = [E::ZERO; LOG];
    let (c, mut sums, mut low) = project(tables, &mix, parents);
    compress(
        &mut fs,
        &mut sum,
        &mut sums,
        &mut low,
        &mut point[..LOG_N],
        &mut tape[..LOG_N],
    );
    let weights = low[0];
    drop((sums, low));
    let mut f = collapse_rows(tables, &point[..LOG_N]);
    let mut w: [[E; 1]; SLOTS] =
        std::array::from_fn(|k| [(0..TERMS).map(|i| weights[i] * c[i][k]).sum()]);
    compress(
        &mut fs,
        &mut sum,
        &mut f,
        &mut w,
        &mut point[LOG_N..],
        &mut tape[LOG_N..],
    );
    ensure!(
        sum == f[0][0] * w[0][0] && w[0][0] == at(&mut fs, &mix, parents, &point),
        "setup sumcheck"
    );
    let mut result = [F::ZERO; WORDS];
    for (word, v) in result
        .chunks_exact_mut(2)
        .zip(point.into_iter().chain([f[0][0]]))
    {
        word.copy_from_slice(&v.0);
    }
    decide(tables, true, &result)?;
    #[cfg(test)]
    {
        let reference = dense(tables, parents, salt, keys)?;
        ensure!(reference == (tape, result), "setup projection mismatch");
    }
    Ok((tape, result))
}

// The larger computation is retained only as a differential test.
#[cfg(test)]
fn materialize(tables: &Tables, mix: &Mix<E>, parents: &[Claim<E>; 2]) -> (Vec<E>, Vec<E>) {
    let powers = parents.map(|p| p.context[12].powers().take(N).collect::<Vec<_>>());
    let lo = parents.map(|p| chi(&p.old[..LOG_N]));
    let hi = parents.map(|p| chi(&p.old[LOG_N..LOG]));
    let mut f = vec![E::ZERO; 1 << LOG];
    let mut w = vec![E::ZERO; 1 << LOG];
    f.par_chunks_mut(N)
        .zip(w.par_chunks_mut(N))
        .enumerate()
        .for_each(|(k, (y, weight))| {
            let (role, j) = (k >> LOG_COLUMNS, k % 64);
            if j < COLUMNS {
                for (dst, chunk) in y
                    .iter_mut()
                    .zip(tables[role].polynomials[j / 4].chunks_exact(4))
                {
                    *dst = E::from(chunk[j % 4]);
                }
            }
            for i in 0..2 {
                let add = mix.carry[i] * hi[i][k];
                let here =
                    if j < COLUMNS && parents[i].active == E::from(F::from_canonical_usize(role)) {
                        mix.c[i][j]
                    } else {
                        E::ZERO
                    };
                for (d, dst) in weight.iter_mut().enumerate() {
                    *dst += add * lo[i][d] + here * powers[i][d];
                }
            }
        });
    (f, w)
}
#[cfg(test)]
fn fold(v: &mut Vec<E>, r: E) {
    let half = v.len() / 2;
    for i in 0..half {
        v[i] = v[2 * i] + r * (v[2 * i + 1] - v[2 * i]);
    }
    v.truncate(half);
}

#[cfg(test)]
fn dense(
    tables: &Tables,
    parents: &[Claim<E>; 2],
    salt: [E; 4],
    keys: [E; 8],
) -> Result<(Tape<E>, Output)> {
    let mut fs = Fs::new();
    let mix = begin(&mut fs, salt, keys, parents)?;
    let (mut f, mut w) = materialize(tables, &mix, parents);
    let mut sum = mix.rhs;
    let mut tape = [[E::ZERO; 2]; LOG];
    let mut point = [E::ZERO; LOG];
    for (r, msg) in point.iter_mut().zip(&mut tape) {
        *msg = f
            .par_chunks_exact(2)
            .zip(w.par_chunks_exact(2))
            .map(|(a, b)| [a[0] * b[0], (a[1] - a[0]) * (b[1] - b[0])])
            .reduce(|| [E::ZERO; 2], |x, y| [x[0] + y[0], x[1] + y[1]]);
        (*r, sum) = round(&mut fs, sum, *msg);
        fold(&mut f, *r);
        fold(&mut w, *r);
    }
    ensure!(
        sum == f[0] * w[0] && w[0] == at(&mut fs, &mix, parents, &point),
        "setup sumcheck"
    );
    let mut result = [F::ZERO; WORDS];
    for (word, v) in result
        .chunks_exact_mut(2)
        .zip(point.into_iter().chain([f[0]]))
    {
        word.copy_from_slice(&v.0);
    }
    decide(tables, true, &result)?;
    Ok((tape, result))
}

pub(in crate::recursive) struct Merge {
    salt: [Target; 8],
    tape: Tape<Ext>,
    result: Ext,
}

impl Merge {
    pub(in crate::recursive) fn constrain(
        b: &mut B,
        keys: [super::super::KeyTarget; 2],
        parents: [Claim<Ext>; 2],
    ) -> Self {
        let salt = b.add_virtual_target_arr::<8>();
        let words = keys
            .iter()
            .flatten()
            .flat_map(|h| h.elements)
            .collect::<Vec<_>>();
        let tape: Tape<Ext> =
            std::array::from_fn(|_| std::array::from_fn(|_| b.add_virtual_extension_target()));
        let result = b.add_virtual_extension_target();
        let mut c = Transcript::new(b);
        let mut a = linear::Recursive(b, &mut c);
        let mix = begin(
            &mut a,
            pairs(&salt, ExtensionTarget),
            pairs(&words, ExtensionTarget),
            &parents,
        )
        .expect("symbolic setup");
        let mut sum = mix.rhs;
        let point = std::array::from_fn(|j| {
            let (r, next) = round(&mut a, sum, tape[j]);
            sum = next;
            r
        });
        let w = at(&mut a, &mix, &parents, &point);
        let expected = b.mul_extension(w, result);
        b.connect_extension(sum, expected);
        for v in point.into_iter().chain([result]) {
            b.register_public_inputs(&v.0);
        }
        Self { salt, tape, result }
    }
    pub(in crate::recursive) fn set(
        &self,
        pw: &mut PartialWitness<F>,
        tables: &Tables,
        keys: [Key; 2],
        parents: &[Claim<E>; 2],
    ) -> Result<()> {
        let now = Instant::now();
        let words = keys
            .iter()
            .flatten()
            .flat_map(|h| h.elements)
            .collect::<Vec<_>>();
        let mut salt = pair::sample::<8>()?;
        let result = (|| {
            let (tape, out) = prove(
                tables,
                parents,
                pairs(&salt, QuadraticExtension),
                pairs(&words, QuadraticExtension),
            )?;
            #[cfg(test)]
            tests::exercise(
                parents,
                pairs(&salt, QuadraticExtension),
                pairs(&words, QuadraticExtension),
                &tape,
                &out,
            );
            pw.set_target_arr(&self.salt, &salt)?;
            pw.set_extension_targets(self.tape.as_flattened(), tape.as_flattened())?;
            pw.set_extension_target(
                self.result,
                QuadraticExtension(out[WORDS - 2..].try_into()?),
            )?;
            eprintln!(
                "setup_merge=ok active={}+{} columns=47 rounds={LOG} setup_us={}",
                parents[0].active.0[0].to_canonical_u64(),
                parents[1].active.0[0].to_canonical_u64(),
                now.elapsed().as_micros()
            );
            Ok(())
        })();
        for x in &mut salt {
            x.0.zeroize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Exercise the real private tape before assigning its witness targets.
    // The public setup claim has already been decided independently.
    pub(super) fn exercise(
        parents: &[Claim<E>; 2],
        salt: [E; 4],
        keys: [E; 8],
        tape: &Tape<E>,
        out: &Output,
    ) {
        let output: [E; LOG + 1] = pairs(out, QuadraticExtension);
        let point = output[..LOG].try_into().unwrap();
        let replay = |claims: &[Claim<E>; 2], salt, keys, msgs: &Tape<E>| -> Result<()> {
            let mut c = Fs::new();
            let mix = begin(&mut c, salt, keys, claims)?;
            let mut s = mix.rhs;
            for (&x, &m) in output.iter().zip(msgs) {
                let (r, next) = round(&mut c, s, m);
                ensure!(r == x);
                s = next;
            }
            ensure!(s == at(&mut c, &mix, claims, &point) * output[LOG]);
            Ok(())
        };
        replay(parents, salt, keys, tape).unwrap();
        let bad = |p| assert!(replay(&p, salt, keys, tape).is_err());
        for i in 0..2 {
            for j in 0..COLUMNS {
                let mut p = *parents;
                p[i].fixed[j] += E::ONE;
                bad(p);
            }
            for j in 0..=LOG {
                let mut p = *parents;
                p[i].old[j] += E::ONE;
                bad(p);
            }
            for j in 0..24 {
                let mut p = *parents;
                p[i].context[j] += E::ONE;
                bad(p);
            }
            let mut p = *parents;
            p[i].active = E::ONE - p[i].active;
            bad(p);
        }
        if parents[0].context != parents[1].context {
            bad([parents[1], parents[0]]);
        }
        for k in 0..2 * LOG {
            let mut t = *tape;
            t[k / 2][k % 2] += E::ONE;
            assert!(replay(parents, salt, keys, &t).is_err());
        }
        for i in 0..keys.len() {
            let mut h = keys;
            h[i] += E::ONE;
            assert!(replay(parents, salt, h, tape).is_err());
        }
        let mut seed = salt;
        seed[0] += E::ONE;
        assert!(replay(parents, seed, keys, tape).is_err());
    }

    #[test]
    fn equality_rows_and_every_boolean_address() {
        let u: Vec<_> = (0..7)
            .map(|i| QuadraticExtension([F::from_canonical_usize(i + 2), F::ONE]))
            .collect();
        let row = chi(&u);
        assert_eq!(row.iter().copied().sum::<E>(), E::ONE);
        for (i, &x) in row.iter().enumerate() {
            let mut f = row.clone();
            for j in 0..u.len() {
                fold(&mut f, E::from(F::from_canonical_usize((i >> j) & 1)));
            }
            assert_eq!(f, [x]);
        }
    }

    #[test]
    fn role_and_column_padding_keep_inherited_weights() {
        let mut p = Claim {
            active: E::ONE,
            context: [E::ONE; 24],
            fixed: [E::ZERO; COLUMNS],
            old: [E::ONE; LOG + 1],
        };
        let mut c = Fs::new();
        let mix = Mix {
            c: [[E::ONE; COLUMNS]; 2],
            carry: [E::ONE, E::ZERO],
            rhs: E::ZERO,
        };
        // The last index is padded, so only the first inherited row contributes.
        assert_eq!(at(&mut c, &mix, &[p; 2], &[E::ONE; LOG]), E::ONE);
        p.old[LOG - 1] = E::ZERO;
        assert_eq!(at(&mut c, &mix, &[p; 2], &[E::ONE; LOG]), E::ZERO);
        let mut r = [E::ZERO; LOG];
        r[LOG - 1] = E::ONE;
        assert_eq!(at(&mut c, &mix, &[p; 2], &r), E::ONE + E::ONE);
    }
}

#[cfg(test)]
pub(in crate::recursive) fn check_inactive(tables: &Tables, output: &Output) {
    assert!(decide(tables, false, output).is_err());
    assert!(tables[0].open(0).is_err());
    assert!(tables[1].open(0).is_err());
}
