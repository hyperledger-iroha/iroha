//! One quartic test of the same residual as the two quadratic tests.
//! Three private remainders are shared by all tests, never sent to a reader.
//! TODO: prove that each remainder is the reduction of its committed vector.
use super::*;
use plonky2::{
    field::extension::quartic::QuarticExtension,
    iop::{challenger::RecursiveChallenger, ext_target::ExtensionTarget, target::BoolTarget},
};
#[path = "block_mask.rs"]
pub(super) mod block_mask;
#[path = "image.rs"]
pub(super) mod image;
#[path = "inverse.rs"]
mod inverse;
#[path = "linear_form.rs"]
pub(super) mod linear_form;
#[path = "middle.rs"]
pub(super) mod middle;
#[path = "scalar.rs"]
pub(super) mod scalar;
#[path = "tiled.rs"]
pub(super) mod tiled;
type Q = QuarticExtension<F>;
type X = ExtensionTarget<2>;
const DOMAIN: &[u8] = b"KP/ROUTE/QUARTIC/1";
const OMEGA: E = QuadraticExtension([F::ZERO, F::ONE]);
pub(super) const WIDTH: usize = 4 * (BITS + 4);

// E = F[w]/(w²−7), K = E[z]/(z²−w). The native basis is 1,z,z²,z³.
fn embed(x: E) -> Q {
    QuarticExtension([x.0[0], F::ZERO, x.0[1], F::ZERO])
}
fn pair(q: Q) -> Pair {
    let [a, b, c, d] = q.0;
    [QuadraticExtension([a, c]), QuadraticExtension([b, d])]
}

#[derive(PartialEq, Eq)]
pub(super) struct Query {
    lambda: Q,
    powers: [Q; BITS],
    step: Q,
    scale: Q,
    rhs: Q,
}
impl Query {
    pub(super) fn derive(fs: &mut Fs, ends: Pair, point: &[E; BITS], y: E) -> Result<Self> {
        for &x in DOMAIN {
            fs.observe_element(F::from_canonical_u8(x));
        }
        fs.observe_extension_elements::<2>(&ends);
        let lambda = QuarticExtension(from_fn(|_| fs.get_challenge()));
        Self::from_draw(lambda, ends, point, y)
    }

    fn from_draw(lambda: Q, [u, v]: Pair, point: &[E; BITS], y: E) -> Result<Self> {
        ensure!(u != v && pair(lambda)[1] != E::ZERO, "quartic domain");
        let t = embed(u) + lambda * embed(v - u);
        ensure!(pair(t)[1] != E::ZERO, "quartic point in subfield");
        let mut power = t;
        let powers = from_fn(|_| {
            let p = power;
            power *= p;
            p
        });
        let g: Q = point
            .iter()
            .zip(powers)
            .map(|(&r, p)| embed(r) + embed(E::ONE - r) * p)
            .product();
        ensure!(g != Q::ZERO, "quartic weight vanishes");
        joint::check([u, v], t)?;
        block_mask::check(point, [u, v], t)?;
        Ok(Self {
            lambda,
            powers,
            step: t * power,
            scale: t * g,
            rhs: power * embed(y),
        })
    }

    pub(super) fn words(&self) -> impl Iterator<Item = F> {
        [self.lambda]
            .into_iter()
            .chain(self.powers)
            .chain([self.step, self.scale, self.rhs])
            .flat_map(|x| x.0)
    }

    pub(super) fn check(
        &self,
        z: Pair,
        secret: &Secret,
        s: &Statement,
        u: &[E],
        v: &[E],
    ) -> Result<Residues> {
        let t = self.powers[0];
        block_mask::audit(&s.point, z, t)?;
        let x = &secret.encoded.0;
        ensure!(x.len() == LEN && u.len() == LEN && v.len() == LEN);
        let (r, independent) = rayon::join(
            || Residues::reduce(z, t, x, u, v),
            || verify::check(&s.point, s.y, x, u, v, &secret.pads, t),
        );
        let direct = independent?;
        let r = r?;
        let [a, b, c] = r.0.map(|row| eval(&row, t));
        ensure!([a, b, c] == direct, "individual quartic remainders");
        // The combined difference U + t^(n+1)V - t G X + t^n y
        // equals L + t^(n+1)R. Reconstruct all eight words at once.
        let endpoint_values = z.map(|e| {
            let p = embed(e);
            let [a, b, c] = r.0.map(|row| eval(&row, p));
            let mut power = p;
            let mut g = Q::ONE;
            for &axis in &s.point {
                g *= embed(axis) + embed(E::ONE - axis) * power;
                power *= power;
            }
            let value = b + p * power * c - p * g * a + power * embed(s.y);
            pair(value)[0]
        });
        joint::recover(
            z,
            t,
            &secret.pads,
            endpoint_values,
            b + self.step * c - self.scale * a + self.rhs,
        )?;
        let l = eval(&from_fn(|i| E::from(secret.pads[i])), t);
        let h = eval(&from_fn(|i| E::from(secret.pads[i + 4])), t);
        ensure!(
            self.scale * a + l - b + self.step * (h - c) == self.rhs,
            "quartic residue"
        );
        Ok(r)
    }
}

fn eval(row: &[E; 4], t: Q) -> Q {
    row.iter().rev().fold(Q::ZERO, |a, &x| a * t + embed(x))
}

// The monic modulus is (T-u)(T-v)((T-a)²-w b²), t=a+z b.
// Its first two factors are distinct and its quadratic factor is irreducible.
fn modulus([u, v]: Pair, t: Q) -> Result<[E; 4]> {
    let [a, b] = pair(t);
    ensure!(u != v && b != E::ZERO, "noncanonical common divisor");
    let s = -(u + v);
    let p = u * v;
    let d = -(a + a);
    let e = a * a - OMEGA * b * b;
    Ok([p * e, s * e + p * d, p + s * d + e, s + d])
}

fn reduce_row(row: impl DoubleEndedIterator<Item = E>, m: [E; 4]) -> [E; 4] {
    row.rev().fold([E::ZERO; 4], |[a, b, c, d], x| {
        [x - d * m[0], a - d * m[1], b - d * m[2], c - d * m[3]]
    })
}

pub(in crate::recursive::whole) struct Residues(pub(in crate::recursive::whole) [[E; 4]; 3]);
impl Drop for Residues {
    fn drop(&mut self) {
        for v in self.0.iter_mut().flatten() {
            for x in &mut v.0 {
                x.0.zeroize();
            }
        }
    }
}
impl Residues {
    fn reduce(ends: Pair, t: Q, x: &[F], u: &[E], v: &[E]) -> Result<Self> {
        ensure!(x.len() == u.len() && x.len() == v.len());
        let m = modulus(ends, t)?;
        let (x, (u, v)) = rayon::join(
            || reduce_row(x.iter().copied().map(E::from), m),
            || {
                rayon::join(
                    || reduce_row(u.iter().copied(), m),
                    || reduce_row(v.iter().copied(), m),
                )
            },
        );
        Ok(Self([x, u, v]))
    }
}

// Each tower coordinate is one ordinary quadratic circuit element.
#[derive(Clone, Copy)]
struct Wide(X, X);
impl Wide {
    fn push(self, out: &mut Vec<Target>) {
        out.extend([self.0.0[0], self.1.0[0], self.0.0[1], self.1.0[1]]);
    }
    fn plus(self, b: &mut B, other: Self) -> Self {
        Self(
            b.add_extension(self.0, other.0),
            b.add_extension(self.1, other.1),
        )
    }
    fn scale(self, b: &mut B, c: X) -> Self {
        Self(b.mul_extension(self.0, c), b.mul_extension(self.1, c))
    }
    fn mul(self, b: &mut B, other: Self) -> Self {
        let w = b.constant_extension(OMEGA);
        let hi = b.mul_extension(self.1, other.1);
        let carry = b.mul_extension(w, hi);
        let low = b.mul_add_extension(self.0, other.0, carry);
        let cross = b.mul_extension(self.0, other.1);
        Self(low, b.mul_add_extension(self.1, other.0, cross))
    }
    fn norm(self, b: &mut B) -> X {
        let w = b.constant_extension(OMEGA);
        let sq = b.mul_extension(self.1, self.1);
        let c = b.mul_extension(w, sq);
        let a = b.mul_extension(self.0, self.0);
        b.sub_extension(a, c)
    }
}

pub(in crate::recursive::whole) type Rows = [[X; 4]; 3];

pub(super) fn constrain(
    b: &mut B,
    fs: &mut RecursiveChallenger<F, H, 2>,
    z: [X; 2],
    point: &[X; BITS],
    y: X,
    pads: &[Target; 8],
    weights: [[X; 8]; 2],
    lanes: [[X; 3]; 2],
    active: BoolTarget,
    packet: image::Targets,
    occupied: usize,
    seal: [Target; 8],
    out: &mut Vec<Target>,
) -> (X, Rows) {
    for &c in DOMAIN {
        fs.observe_element(b.constant(F::from_canonical_u8(c)));
    }
    fs.observe_extension_elements(&z);
    let [a, c, d, e] = from_fn(|_| fs.get_challenge(b));
    let lambda = Wide(ExtensionTarget([a, d]), ExtensionTarget([c, e]));
    lambda.push(out);
    let delta = b.sub_extension(z[1], z[0]);
    let mut t = lambda.scale(b, delta);
    t.0 = b.add_extension(z[0], t.0);
    let one = b.one_extension();
    let zero = b.zero_extension();
    let mut power = t;
    let mut g = Wide(one, zero);
    for &r in point {
        power.push(out);
        let rho = b.sub_extension(one, r);
        let mut factor = power.scale(b, rho);
        factor.0 = b.add_extension(factor.0, r);
        g = g.mul(b, factor);
        power = power.mul(b, power);
    }
    let step = t.mul(b, power);
    let scale = t.mul(b, g);
    let rhs = power.scale(b, y);
    for k in [step, scale, rhs] {
        k.push(out);
    }
    let rows = inverse::recover(b, &packet, pads, z, lanes, t, [scale, step]);
    linear_form::constrain(b, active, rows, pads, z, lanes, t, [scale, step, rhs]);
    packet.link(b, pads, rows);
    let blank = [b.zero(); 8];
    linear_form::constrain(
        b,
        active,
        packet.image,
        &blank,
        z,
        lanes,
        t,
        [scale, step, rhs],
    );
    let binding = from_fn(|_| fs.get_challenge(b));
    let function = scalar::functional::Inputs {
        seal,
        occupied,
        binding,
        ends: z,
        tower: t,
        factors: [
            [Wide(lanes[0][0], zero), Wide(lanes[0][1], zero)],
            [Wide(lanes[1][0], zero), Wide(lanes[1][1], zero)],
            [scale, step],
        ],
        point,
        y,
        pads,
        packet: &packet,
        rows: &rows,
    };
    function.constrain(b, out);
    // Rows are native base coordinates in the order u, v, tau.
    let square = t.mul(b, t);
    let cube = square.mul(b, t);
    let low = [Wide(one, zero), t, square, cube];
    let high = low.map(|v| v.mul(b, step));
    let mut matrix = [[b.zero(); 8]; 8];
    for (j, w) in low.into_iter().chain(high).enumerate() {
        for i in 0..4 {
            matrix[i][j] = weights[i / 2][j].0[i % 2];
        }
        let [a, c] = w.0.0;
        let [d, e] = w.1.0;
        for (row, value) in matrix[4..].iter_mut().zip([a, d, c, e]) {
            row[j] = value;
        }
    }
    block_mask::constrain(b, point, z, t, active);
    let determinant = joint::determinant(b, matrix);
    let base_one = b.one();
    let rank = b.select(active, determinant, base_one);
    let norm = g.norm(b);
    let norm = b.scalar_mul_ext(rank, norm);
    // t's high coordinate is nonzero iff lambda's is, as the endpoints differ.
    (b.mul_extension(t.1, norm), rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::iop::witness::WitnessWrite;

    #[test]
    fn all_four_roots_match_the_unreduced_polynomial() -> Result<()> {
        let q = QuarticExtension([F::ONE, F::TWO, F::ONE, F::TWO]);
        let conjugate = QuarticExtension([F::ONE, -F::TWO, F::ONE, -F::TWO]);
        let ends = [OMEGA + E::ONE, OMEGA + E::TWO];
        let m = modulus(ends, q)?;
        ensure!(modulus([ends[0]; 2], q).is_err());
        ensure!(modulus(ends, embed(OMEGA)).is_err());
        let point = [E::TWO; BITS];
        ensure!(Query::from_draw(Q::ONE, ends, &point, E::ONE).is_err());
        ensure!(Query::from_draw(q, [ends[1]; 2], &point, E::ONE).is_err());
        let data: Vec<_> = (0..201)
            .map(|i| E::from_canonical_usize(1 + i * i) + OMEGA)
            .collect();
        for len in [0, 1, 2, 3, 4, 5, 15, 200, 201] {
            let r = reduce_row(data[..len].iter().copied(), m);
            for z in [embed(ends[0]), embed(ends[1]), q, conjugate] {
                ensure!(eval(&m, z) + z.exp_u64(4) == Q::ZERO);
                let sum: Q = data[..len]
                    .iter()
                    .enumerate()
                    .map(|(i, &x)| embed(x) * z.exp_u64(i as u64))
                    .sum();
                ensure!(eval(&r, z) == sum);
            }
        }
        ensure!(Residues::reduce(ends, q, &[F::ZERO], &[], &[]).is_err());
        Ok(())
    }

    #[test]
    fn native_and_circuit_match_one_shared_private_remainder() -> Result<()> {
        // X=0 and y=0 give U=L, V=R for any admissible point.
        // The three exact remainders hence have degree at most three.
        let mut b = crate::recursive::builder(2);
        let active = b.add_virtual_bool_target_safe();
        let public = b.add_virtual_target_arr::<{ P + 28 }>();
        let source = b.add_virtual_target_arr::<8>();
        let pads = b.add_virtual_target_arr::<8>();
        let r = block_mask::test_point();
        let point = r.map(|x| b.constant_extension(x));
        let y = b.zero_extension();
        let mask = b.add_virtual_target_arr::<29>();
        let seed_vars = b.add_virtual_target_arr::<28>();
        let (out, rows) = narrow::layout(
            &mut b, &public, &source, &point, y, &pads, &mask, seed_vars, active, 467_075,
        );
        let data = b.build::<Config>();
        let pad: [F; 8] = from_fn(|i| F::from_canonical_usize(3 * i + 11));
        let expected = [
            [E::ZERO; 4],
            from_fn(|i| E::from(pad[i])),
            from_fn(|i| E::from(pad[i + 4])),
        ];
        let s = Statement {
            public: [F::ZERO; P],
            source: [F::ONE; 8],
            point: r,
            y: E::ZERO,
        };
        let coins = from_fn(|i| F::from_canonical_usize(i + 3));
        let seed = from_fn(|i| F::from_canonical_usize(2 * i + 1));
        let query = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], seed)?;
        let image = query.make_image(&s, &Residues(expected), &pad, &coins)?;
        let native = narrow::Frame {
            functional: scalar::functional::derive(
                &query,
                &s,
                &image,
                &coins,
                467_075,
                [F::TWO; 8],
            ),
            query,
            shifts: shift::Public {
                inner: [F::ZERO; 8],
                pads: pad,
                coins,
            },
            translated: Residues(expected),
            image,
        };
        let wire = native.registers();
        let assign = |values: [[E; 4]; 3], payload: &[F]| -> Result<PartialWitness<F>> {
            let mut pw = PartialWitness::new();
            pw.set_bool_target(active, true)?;
            pw.set_target_arr(&public, &[F::ZERO; P + 28])?;
            pw.set_target_arr(&source, &[F::ONE; 8])?;
            pw.set_target_arr(&out[..8], &[F::TWO; 8])?;
            pw.set_target_arr(&pads, &pad)?;
            pw.set_target_arr(&mask, &coins)?;
            pw.set_target_arr(&seed_vars, &seed)?;
            pw.set_target_arr(&out[narrow::START..], payload)?;
            for (&t, &a) in rows.iter().flatten().zip(values.iter().flatten()) {
                pw.set_extension_target(t, a)?;
            }
            Ok(pw)
        };
        let witness = |values| -> Result<_> {
            generate_partial_witness::<F, Config, 2>(
                assign(values, &wire[narrow::START..])?,
                &data.prover_only,
                &data.common,
            )
        };
        let w = witness(expected)?;
        ensure!(w.get_targets(&out) == native.registers());
        // These derived words are not supplied to either parent. A
        // separately imposed wrong scalar, target or weight must fail.
        for i in narrow::START - scalar::functional::WORDS..narrow::START {
            let mut pw = assign(expected, &wire[narrow::START..])?;
            pw.set_target(out[i], wire[i] + F::ONE)?;
            ensure!(
                generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)
                    .is_err(),
                "changed public functional"
            );
        }
        // The seal is an input. Altering it changes the derived equation.
        // It cannot establish the missing authentication on its own.
        for i in wire.len() - 8..wire.len() {
            let mut bad = wire.clone();
            bad[i] += F::ONE;
            let changed = generate_partial_witness::<F, Config, 2>(
                assign(expected, &bad[narrow::START..])?,
                &data.prover_only,
                &data.common,
            )?;
            let z = narrow::START - 24;
            ensure!(changed.get_targets(&out[z..z + 4]) != wire[z..z + 4]);
        }
        for i in narrow::START..wire.len() - 8 {
            let mut bad = wire.clone();
            bad[i] += F::ONE;
            ensure!(
                generate_partial_witness::<F, Config, 2>(
                    assign(expected, &bad[narrow::START..])?,
                    &data.prover_only,
                    &data.common
                )
                .is_err(),
                "changed image word"
            );
        }
        let proof = data.prove(assign(expected, &wire[narrow::START..])?)?;
        data.verify(proof)?;
        for j in 0..3 {
            for k in 0..4 {
                for delta in [E::ONE, OMEGA] {
                    let mut changed = expected;
                    changed[j][k] += delta;
                    ensure!(witness(changed).is_err(), "changed private coefficient");
                }
            }
        }
        // A multiple of (T-u)(T-v) vanishes at both original points.
        // Its nonzero value at the quartic point must also be checked.
        let [u, v] = native.query.endpoints();
        let mut changed = expected;
        changed[1][0] += u * v;
        changed[1][1] -= u + v;
        changed[1][2] += E::ONE;
        ensure!(witness(changed).is_err(), "extra quartic evaluation");
        Ok(())
    }
}
