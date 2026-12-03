//! Compiled constraint evaluation shared by the prover (base field, over the quotient domain) and
//! the verifier (extension field, at the out-of-domain point).
//!
//! A row buffer is two consecutive rows of `[main | public]`: the current row then the next row, so
//! a window of a row-major tile is a buffer without copying. Auxiliary (LogUp) values are extension
//! elements: `helpers[0..h] | table helper | accumulator`.

use std::{
    collections::BTreeMap,
    ops::{Add, Mul, Neg, Sub},
};

use crate::circuit::{Circuit, Lin, Var};
use crate::field::{Fp, Fp4};

/// Field operations needed to evaluate constraints.
pub trait Element:
    Copy
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Neg<Output = Self>
    + Send
    + Sync
{
    /// Zero.
    const ZERO: Self;
    /// Embeds a base element.
    #[must_use]
    fn from_fp(value: Fp) -> Self;
    /// Multiplies by a base element.
    #[must_use]
    fn mul_fp(self, value: Fp) -> Self;
    /// Embeds into the extension.
    fn to_fp4(self) -> Fp4;
    /// `alpha * self` in the extension.
    fn scale_ext(self, alpha: Fp4) -> Fp4;
    /// `h * prod_i(beta - a_i) - sum_i prod_{j != i}(beta - a_j)` for up to four values.
    fn helper_identity(helper: Fp4, values: &[Self], beta: &BetaPowers) -> Fp4;
}

/// `beta^0..=beta^4` for the LogUp helper identities.
#[derive(Clone, Copy, Debug)]
pub struct BetaPowers(pub [Fp4; 5]);

impl BetaPowers {
    /// Powers of `beta`.
    #[must_use]
    pub fn new(beta: Fp4) -> Self {
        let mut powers = [Fp4::ONE; 5];
        for i in 1..5 {
            powers[i] = powers[i - 1] * beta;
        }
        Self(powers)
    }
}

/// Generic helper identity (extension-valued lookups).
fn helper_identity_generic(helper: Fp4, values: &[Fp4], beta: Fp4) -> Fp4 {
    let mut buffer = [Fp4::ZERO; 4];
    for (slot, a) in buffer.iter_mut().zip(values) {
        *slot = beta - *a;
    }
    match &buffer[..values.len()] {
        [d0] => helper * *d0 - Fp4::ONE,
        [d0, d1] => helper * *d0 * *d1 - (*d0 + *d1),
        [d0, d1, d2] => helper * *d0 * *d1 * *d2 - (*d1 * *d2 + *d0 * *d2 + *d0 * *d1),
        [d0, d1, d2, d3] => {
            let (p01, p23) = (*d0 * *d1, *d2 * *d3);
            helper * p01 * p23 - (p23 * (*d0 + *d1) + p01 * (*d2 + *d3))
        }
        _ => unreachable!("helper sizes are 1..=4"),
    }
}

impl Element for Fp {
    const ZERO: Self = Fp::ZERO;
    #[inline]
    fn from_fp(value: Fp) -> Self {
        value
    }
    #[inline]
    fn mul_fp(self, value: Fp) -> Self {
        self * value
    }
    #[inline]
    fn to_fp4(self) -> Fp4 {
        Fp4::from_base(self)
    }
    #[inline]
    fn scale_ext(self, alpha: Fp4) -> Fp4 {
        alpha.mul_base(self)
    }
    /// Base-field lookups: with elementary symmetric sums `e_k` of the values,
    /// `prod(beta - a_i) = sum_k (-1)^k e_k beta^(m-k)` and the numerator is its derivative in `beta`.
    #[inline]
    fn helper_identity(helper: Fp4, values: &[Self], beta: &BetaPowers) -> Fp4 {
        let b = &beta.0;
        if let &[a0, a1, a2, a3] = values {
            // Multiply the two monic quadratics for the pairs. Their coefficients give
            // P(X) = X^4 - e1 X^3 + e2 X^2 - e3 X + e4 and its formal derivative.
            let (s01, s23) = (a0 + a1, a2 + a3);
            let (p01, p23) = (a0 * a1, a2 * a3);
            let e1 = s01 + s23;
            let e2 = p01 + p23 + s01 * s23;
            let e3 = s01 * p23 + s23 * p01;
            let e4 = p01 * p23;
            let product =
                (b[4] - b[3].mul_base(e1) + b[2].mul_base(e2) - b[1].mul_base(e3)).add_base(e4);
            let derivative = (b[3].mul_base(Fp::new(4)) - b[2].mul_base(e1 + e1 + e1)
                + b[1].mul_base(e2 + e2))
            .add_base(-e3);
            return helper * product - derivative;
        }
        let m = values.len();
        // e[k] for k = 0..=m.
        let mut e = [Fp::ZERO; 5];
        e[0] = Fp::ONE;
        for (i, a) in values.iter().enumerate() {
            for k in (1..=i + 1).rev() {
                e[k] += e[k - 1] * *a;
            }
        }
        let mut product = Fp4::ZERO;
        let mut derivative = Fp4::ZERO;
        for k in 0..=m {
            let coefficient = if k % 2 == 0 { e[k] } else { -e[k] };
            let degree = m - k;
            product += b[degree].mul_base(coefficient);
            if degree > 0 {
                derivative += b[degree - 1].mul_base(coefficient * Fp::new(degree as u64));
            }
        }
        helper * product - derivative
    }
}

impl Element for Fp4 {
    const ZERO: Self = Fp4::ZERO;
    #[inline]
    fn from_fp(value: Fp) -> Self {
        Fp4::from_base(value)
    }
    #[inline]
    fn mul_fp(self, value: Fp) -> Self {
        self.mul_base(value)
    }
    #[inline]
    fn to_fp4(self) -> Fp4 {
        self
    }
    #[inline]
    fn scale_ext(self, alpha: Fp4) -> Fp4 {
        self * alpha
    }
    fn helper_identity(helper: Fp4, values: &[Self], beta: &BetaPowers) -> Fp4 {
        helper_identity_generic(helper, values, beta.0[1])
    }
}

#[derive(Clone, Debug)]
struct CLin {
    constant: Fp,
    /// `(slot, coefficient, kind)` with kind 1 = +1, 2 = -1, 0 = general.
    terms: Vec<(u32, Fp, u8)>,
}

impl CLin {
    fn compile(lin: &Lin, layout: &Layout) -> Self {
        Self {
            constant: Fp::from_i64(lin.constant),
            terms: lin
                .terms
                .iter()
                .map(|(var, c)| {
                    let kind = match *c {
                        1 => 1,
                        -1 => 2,
                        _ => 0,
                    };
                    (layout.slot(*var), Fp::from_i64(*c), kind)
                })
                .collect(),
        }
    }

    #[inline]
    fn eval<E: Element>(&self, row: &[E]) -> E {
        let mut acc = E::from_fp(self.constant);
        for (slot, c, kind) in &self.terms {
            let v = row[*slot as usize];
            acc = match kind {
                1 => acc + v,
                2 => acc - v,
                _ => acc + v.mul_fp(*c),
            };
        }
        acc
    }
}

#[derive(Clone, Debug)]
struct CConstraint {
    lin: CLin,
    products: Vec<(Fp, CLin, CLin)>,
    gate: Option<CLin>,
    transition: bool,
}

impl CConstraint {
    #[inline]
    fn eval<E: Element>(&self, row: &[E]) -> E {
        let mut acc = self.lin.eval(row);
        for (c, left, right) in &self.products {
            let product = left.eval(row) * right.eval(row);
            acc = if *c == Fp::ONE {
                acc + product
            } else {
                acc + product.mul_fp(*c)
            };
        }
        match &self.gate {
            Some(gate) => acc * gate.eval(row),
            None => acc,
        }
    }
}

/// Positions of each variable in a row buffer.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Main columns.
    pub main: usize,
    /// Public columns.
    pub public: usize,
}

impl Layout {
    /// Slot of a variable.
    pub fn slot(&self, var: Var) -> u32 {
        let slot = match var {
            Var::Main(i) => i as usize,
            Var::Public(i) => self.main + i as usize,
            Var::Next(i) => self.row() + i as usize,
        };
        u32::try_from(slot).expect("small")
    }

    /// Width of one row (`main + public`).
    pub const fn row(&self) -> usize {
        self.main + self.public
    }

    /// Row buffer length (two rows).
    pub const fn width(&self) -> usize {
        2 * self.row()
    }
}

/// Number of quotient chunks for identities of a given maximum degree.
pub fn quotient_chunks(max_degree: u32) -> usize {
    (max_degree as usize - 1).max(1)
}

/// Log of the evaluation-domain blowup needed for those chunks.
pub fn quotient_log_blowup(max_degree: u32) -> u32 {
    let chunks = quotient_chunks(max_degree);
    chunks.next_power_of_two().trailing_zeros()
}

/// The two quotient groups: circuit/boundary/accumulator identities (low degree) and LogUp helper
/// identities (degree `lookups_per_helper + 1`). Each group has its own quotient chunks and
/// evaluation domain, so wide helpers do not double the cost of evaluating the circuit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotientShape {
    /// Maximum degree of the low group.
    pub low_degree: u32,
    /// Maximum degree of the helper group (0 without lookups).
    pub high_degree: u32,
}

impl QuotientShape {
    /// Chunks of the low group.
    pub fn low_chunks(&self) -> usize {
        quotient_chunks(self.low_degree)
    }

    /// Chunks of the helper group.
    pub fn high_chunks(&self) -> usize {
        if self.high_degree == 0 {
            0
        } else {
            quotient_chunks(self.high_degree)
        }
    }

    /// All chunks.
    pub fn chunks(&self) -> usize {
        self.low_chunks() + self.high_chunks()
    }
}

/// The quotient groups of a circuit (independent of any statement).
pub fn quotient_shape(circuit: &Circuit) -> QuotientShape {
    let low_degree = circuit
        .constraints
        .iter()
        .map(crate::circuit::Constraint::degree)
        .max()
        .unwrap_or(1)
        .max(2);
    let high_degree = if circuit.has_lookups() {
        u32::try_from(circuit.lookups_per_helper).expect("small") + 1
    } else {
        0
    };
    QuotientShape {
        low_degree,
        high_degree,
    }
}

/// Challenge-weighted low identities for a base-field quotient row.
pub(crate) struct LowPlan<'a> {
    every: LowPolynomial<'a>,
    transition: LowPolynomial<'a>,
    accumulator: Option<(usize, Fp4, Fp4)>,
}

#[derive(Default)]
struct LowPolynomial<'a> {
    constant: Fp4,
    linear: Vec<(u32, Fp4)>,
    quadratic: Vec<((u32, u32), Fp4)>,
    products: Vec<(&'a CLin, &'a CLin, Fp4)>,
    gated: Vec<(&'a CConstraint, Fp4)>,
}

impl LowPolynomial<'_> {
    fn evaluate(&self, row: &[Fp]) -> Fp4 {
        self.constant
            + Fp4::weighted_sum(self.linear.iter().map(|&(i, w)| (row[i as usize], w)))
            + Fp4::weighted_sum(
                self.quadratic
                    .iter()
                    .map(|&((i, j), w)| (row[i as usize] * row[j as usize], w)),
            )
            + Fp4::weighted_sum(
                self.products
                    .iter()
                    .map(|&(left, right, w)| (left.eval(row) * right.eval(row), w)),
            )
            + Fp4::weighted_sum(
                self.gated
                    .iter()
                    .map(|&(constraint, w)| (constraint.eval(row), w)),
            )
    }
}

impl LowPlan<'_> {
    pub(crate) fn evaluate(&self, row: &[Fp], aux: &[Fp4], next: Fp4) -> (Fp4, Fp4) {
        let mut every = self.every.evaluate(row);
        if let Some((helpers, table_per_row, alpha)) = self.accumulator {
            let sum = aux[..helpers].iter().fold(aux[helpers], |sum, v| sum + *v);
            every += (next - sum + table_per_row) * alpha;
        }
        (every, self.transition.evaluate(row))
    }
}

/// Transcript-weighted coefficients for evaluating one LogUp identity on base-field rows.
struct HelperWeights {
    /// alpha * beta^d for d = 0..=4.
    powers: [Fp4; 5],
    /// -d * alpha * beta^(d - 1) for d = 1..=3, in ascending order.
    derivative: [Fp4; 3],
}

impl HelperWeights {
    /// Given the non-leading coefficients of the monic P, evaluate alpha*(h*P - P').
    /// The plan sums the derivative of each leading monomial once outside the row loop.
    #[inline]
    fn weighted<const N: usize>(&self, h: Fp4, coefficients: [Fp; N]) -> Fp4 {
        let product = self.powers[N] + Fp4::weighted_sum(coefficients.into_iter().zip(self.powers));
        let derivative = Fp4::weighted_sum(coefficients[1..].iter().copied().zip(self.derivative));
        h * product + derivative
    }

    #[inline]
    fn evaluate(&self, helper: Fp4, values: &[Fp]) -> Fp4 {
        match *values {
            [a] => self.weighted(helper, [-a]),
            [a, b] => self.weighted(helper, [a * b, -(a + b)]),
            [a, b, c] => {
                let (first_sum, first_product) = (a + b, a * b);
                self.weighted(
                    helper,
                    [
                        -(first_product * c),
                        first_product + first_sum * c,
                        -(first_sum + c),
                    ],
                )
            }
            [a, b, c, d] => {
                let (first_sum, second_sum) = (a + b, c + d);
                let (first_product, second_product) = (a * b, c * d);
                self.weighted(
                    helper,
                    [
                        first_product * second_product,
                        -(first_sum * second_product + second_sum * first_product),
                        first_product + second_product + first_sum * second_sum,
                        -(first_sum + second_sum),
                    ],
                )
            }
            _ => unreachable!("helper sizes are 1..=4"),
        }
    }
}

/// Prover-only plan for a single set of challenges and one compiled relation.
pub(crate) struct BaseHelperPlan<'a> {
    air: &'a CompiledAir,
    weights: Vec<HelperWeights>,
    leading_derivative: Fp4,
}

/// A dense layout of the current/next columns used by the high quotient alone.
/// Variables have identical cyclic row offsets in the dense and full layouts.
pub(crate) struct CompactHelperRows {
    pub(crate) columns: Vec<usize>,
    pub(crate) public_used: Vec<bool>,
    lookups: Vec<CLin>,
}

impl BaseHelperPlan<'_> {
    pub(crate) fn compact_rows(&self) -> CompactHelperRows {
        let layout = self.air.layout;
        let width = layout.row();
        let mut used = vec![false; width];
        for lookup in &self.air.lookups {
            for &(slot, _, _) in &lookup.terms {
                used[slot as usize % width] = true;
            }
        }
        let columns: Vec<_> = (0..width).filter(|&c| used[c]).collect();
        let mut remap = vec![0; width];
        for (index, &column) in columns.iter().enumerate() {
            remap[column] = index;
        }
        let mut lookups = self.air.lookups.clone();
        for lookup in &mut lookups {
            for (slot, _, _) in &mut lookup.terms {
                let old = *slot as usize;
                let base = remap[old % width];
                let shifted = if old >= width {
                    base + columns.len()
                } else {
                    base
                };
                *slot = u32::try_from(shifted).expect("compact layout fits original slots");
            }
        }
        CompactHelperRows {
            columns,
            public_used: used[layout.main..].to_vec(),
            lookups,
        }
    }

    /// Sum all weighted helper identities at one base-field quotient point.
    pub(crate) fn evaluate(&self, row: &[Fp], aux: &[Fp4]) -> Fp4 {
        self.evaluate_lookups(&self.air.lookups, row, aux)
    }

    pub(crate) fn evaluate_compact(
        &self,
        compact: &CompactHelperRows,
        row: &[Fp],
        aux: &[Fp4],
    ) -> Fp4 {
        self.evaluate_lookups(&compact.lookups, row, aux)
    }

    fn evaluate_lookups(&self, lookups: &[CLin], row: &[Fp], aux: &[Fp4]) -> Fp4 {
        let mut total = self.leading_derivative;
        let mut values = [Fp::ZERO; 4];
        for (h, &(start, end)) in self.air.helpers.iter().enumerate() {
            for (out, lookup) in values.iter_mut().zip(&lookups[start..end]) {
                *out = lookup.eval(row);
            }
            total += self.weights[h].evaluate(aux[h], &values[..end - start]);
        }
        total
    }
}

/// A circuit compiled for evaluation.
#[derive(Clone, Debug)]
pub struct CompiledAir {
    layout: Layout,
    constraints: Vec<CConstraint>,
    /// Range lookups, then table lookups.
    lookups: Vec<CLin>,
    /// Lookup ranges per helper: the range lookups' helpers, then the table lookups'.
    helpers: Vec<(usize, usize)>,
    /// Helpers of range lookups (they use the range challenge; later helpers use the table challenge).
    range_helpers: usize,
    shape: QuotientShape,
    /// Identity count: circuit and boundary identities, the accumulator, then helpers.
    pub total_constraints: usize,
}

impl CompiledAir {
    /// Compiles the circuit's identities plus boundary identities for one statement: the first
    /// row equals `initial`, the last step's row equals `final_state` and the checkpoint row (if
    /// the statement has one; otherwise its selector is zero everywhere) equals `checkpoint`.
    pub fn new(
        circuit: &Circuit,
        initial: &[i64],
        final_state: &[i64],
        checkpoint: &[i64],
    ) -> Self {
        let layout = Layout {
            main: circuit.columns.len(),
            public: circuit.public.len(),
        };
        let mut constraints: Vec<CConstraint> = circuit
            .constraints
            .iter()
            .map(|c| CConstraint {
                lin: CLin::compile(&c.body.lin, &layout),
                products: c
                    .body
                    .products
                    .iter()
                    .map(|p| {
                        (
                            Fp::from_i64(p.coeff),
                            CLin::compile(&p.left, &layout),
                            CLin::compile(&p.right, &layout),
                        )
                    })
                    .collect(),
                gate: c.gate.as_ref().map(|g| CLin::compile(g, &layout)),
                transition: c.transition,
            })
            .collect();
        // Boundary identities: first * (reg - initial), last * (reg - final) and
        // checkpoint * (reg - checkpoint value).
        for (register, ((init, fin), mid)) in circuit
            .registers
            .iter()
            .zip(initial.iter().zip(final_state).zip(checkpoint))
        {
            for (selector, value) in [
                (crate::circuit::PUBLIC_FIRST, *init),
                (crate::circuit::PUBLIC_LAST, *fin),
                (crate::circuit::PUBLIC_CHECKPOINT, *mid),
            ] {
                constraints.push(CConstraint {
                    lin: CLin::compile(&Lin::default(), &layout),
                    products: vec![(
                        Fp::ONE,
                        CLin::compile(&Lin::var(Var::Public(selector)), &layout),
                        CLin::compile(
                            &Lin {
                                constant: -value,
                                terms: vec![(Var::Main(register.column), 1)],
                            },
                            &layout,
                        ),
                    )],
                    gate: None,
                    transition: false,
                });
            }
        }
        let lookups: Vec<CLin> = circuit
            .lookups
            .iter()
            .chain(&circuit.table_lookups)
            .map(|l| CLin::compile(l, &layout))
            .collect();
        // Helpers never mix the two arguments: each range or table helper sums up to `per` lookups of
        // its own kind.
        let per = circuit.lookups_per_helper;
        let chunks = |start: usize, end: usize| {
            (start..end)
                .step_by(per)
                .map(move |first| (first, (first + per).min(end)))
        };
        let range_end = circuit.lookups.len();
        let helpers: Vec<(usize, usize)> = chunks(0, range_end)
            .chain(chunks(range_end, lookups.len()))
            .collect();
        debug_assert_eq!(helpers.len(), circuit.helper_count());
        let shape = quotient_shape(circuit);
        let total_constraints = constraints.len()
            + if lookups.is_empty() {
                0
            } else {
                1 + helpers.len()
            };
        Self {
            layout,
            constraints,
            lookups,
            helpers,
            range_helpers: circuit.range_helper_count(),
            shape,
            total_constraints,
        }
    }

    /// Row-buffer layout.
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    /// Quotient groups.
    pub const fn shape(&self) -> QuotientShape {
        self.shape
    }

    /// Number of extension-valued auxiliary columns (helpers then the accumulator).
    pub fn aux_columns(&self) -> usize {
        if self.lookups.is_empty() {
            0
        } else {
            self.helpers.len() + 1
        }
    }

    /// Evaluates every lookup value of a base-field row.
    pub fn lookup_values(&self, row: &[Fp], out: &mut Vec<Fp>) {
        out.clear();
        out.extend(self.lookups.iter().map(|l| l.eval(row)));
    }

    /// Helper values of one row given `1/(beta - a)` for each lookup (`beta_tables` for table lookups).
    pub fn helper_values(&self, inverses: &[Fp4], out: &mut Vec<Fp4>) {
        out.clear();
        for (start, end) in &self.helpers {
            let mut sum = Fp4::ZERO;
            for inv in &inverses[*start..*end] {
                sum += *inv;
            }
            out.push(sum);
        }
    }

    /// Absorb the composition weights into linear coefficients and repeated simple
    /// monomials once. General products and gated constraints remain in factored form.
    pub(crate) fn low_plan(&self, alphas: &[Fp4], table_per_row: Fp4) -> LowPlan<'_> {
        let compile = |transition| {
            let mut poly = LowPolynomial::default();
            let mut linear = BTreeMap::<u32, Fp4>::new();
            let mut quadratic = BTreeMap::<(u32, u32), Fp4>::new();
            for (constraint, &alpha) in self.constraints.iter().zip(alphas) {
                if constraint.transition != transition {
                    continue;
                }
                if constraint.gate.is_some() {
                    poly.gated.push((constraint, alpha));
                    continue;
                }
                poly.constant += alpha.mul_base(constraint.lin.constant);
                for &(slot, coefficient, _) in &constraint.lin.terms {
                    *linear.entry(slot).or_default() += alpha.mul_base(coefficient);
                }
                for (coefficient, left, right) in &constraint.products {
                    let weight = alpha.mul_base(*coefficient);
                    if let ([(i, a, _)], [(j, b, _)]) =
                        (left.terms.as_slice(), right.terms.as_slice())
                    {
                        // (l + ax)(r + by) = lr + arx + bly + abxy.
                        poly.constant += weight.mul_base(left.constant * right.constant);
                        *linear.entry(*i).or_default() += weight.mul_base(*a * right.constant);
                        *linear.entry(*j).or_default() += weight.mul_base(*b * left.constant);
                        let pair = ((*i).min(*j), (*i).max(*j));
                        *quadratic.entry(pair).or_default() += weight.mul_base(*a * *b);
                    } else {
                        poly.products.push((left, right, weight));
                    }
                }
            }
            poly.linear = linear.into_iter().filter(|(_, w)| !w.is_zero()).collect();
            poly.quadratic = quadratic
                .into_iter()
                .filter(|(_, w)| !w.is_zero())
                .collect();
            poly
        };
        LowPlan {
            every: compile(false),
            transition: compile(true),
            accumulator: (!self.lookups.is_empty()).then(|| {
                (
                    self.helpers.len(),
                    table_per_row,
                    alphas[self.constraints.len()],
                )
            }),
        }
    }

    /// Low group at one point: circuit and boundary identities split by zerofier, plus the cyclic
    /// accumulator identity `S(next) - S - sum(helpers) + table/n = 0` on every row.
    ///
    /// Returns `(every_row_sum, transition_sum)`.
    pub fn combine_low<E: Element>(
        &self,
        row: &[E],
        aux: &[Fp4],
        aux_next_accumulator: Fp4,
        table_per_row: Fp4,
        alphas: &[Fp4],
    ) -> (Fp4, Fp4) {
        let mut every = Fp4::ZERO;
        let mut transition = Fp4::ZERO;
        for (constraint, alpha) in self.constraints.iter().zip(alphas) {
            let value = constraint.eval(row).scale_ext(*alpha);
            if constraint.transition {
                transition += value;
            } else {
                every += value;
            }
        }
        if !self.lookups.is_empty() {
            let helper_count = self.helpers.len();
            let mut helper_sum = Fp4::ZERO;
            for helper in &aux[..helper_count] {
                helper_sum += *helper;
            }
            let accumulator = aux[helper_count];
            every += (aux_next_accumulator - accumulator - helper_sum + table_per_row)
                * alphas[self.constraints.len()];
        }
        (every, transition)
    }

    /// Helper group at one point: `h * prod(beta - a_i) - sum_i prod_{s != i}(beta - a_s)`.
    ///
    /// Range helpers use the range challenge `beta`; table helpers use the table challenge
    /// `beta_tables`.
    pub fn combine_helpers<E: Element>(
        &self,
        row: &[E],
        aux: &[Fp4],
        beta: &BetaPowers,
        beta_tables: &BetaPowers,
        alphas: &[Fp4],
    ) -> Fp4 {
        let mut total = Fp4::ZERO;
        let base = self.constraints.len() + 1;
        let mut values = [E::ZERO; 4];
        for (h, (start, end)) in self.helpers.iter().enumerate() {
            let count = end - start;
            for (slot, lookup) in values.iter_mut().zip(&self.lookups[*start..*end]) {
                *slot = lookup.eval(row);
            }
            let challenge = if h < self.range_helpers {
                beta
            } else {
                beta_tables
            };
            total += E::helper_identity(aux[h], &values[..count], challenge) * alphas[base + h];
        }
        total
    }

    /// Bind the existing composition weights to the lookup powers once per proof.
    pub(crate) fn base_helper_plan(
        &self,
        beta: &BetaPowers,
        beta_tables: &BetaPowers,
        alphas: &[Fp4],
    ) -> BaseHelperPlan<'_> {
        let mut leading_derivative = Fp4::ZERO;
        let weights = self
            .helpers
            .iter()
            .enumerate()
            .map(|(h, &(start, end))| {
                let alpha = alphas[self.constraints.len() + 1 + h];
                let beta = if h < self.range_helpers {
                    beta
                } else {
                    beta_tables
                };
                let powers = beta.0.map(|power| alpha * power);
                let degree = end - start;
                leading_derivative -= powers[degree - 1].mul_base(Fp::new(degree as u64));
                let derivative =
                    std::array::from_fn(|i| -powers[i].mul_base(Fp::new((i + 1) as u64)));
                HelperWeights { powers, derivative }
            })
            .collect();
        BaseHelperPlan {
            air: self,
            weights,
            leading_derivative,
        }
    }

    /// Lookups of the range argument (the first lookups of a row); the rest are table lookups.
    pub fn range_lookups(&self) -> usize {
        self.helpers
            .get(self.range_helpers)
            .map_or(self.lookups.len(), |(start, _)| *start)
    }

    /// Evaluates one circuit constraint (diagnostics).
    pub fn eval_constraint(&self, index: usize, row: &[Fp]) -> Fp {
        self.constraints[index].eval(row)
    }

    /// Number of circuit and boundary identities (without LogUp).
    pub fn base_constraint_count(&self) -> usize {
        self.constraints.len()
    }

    /// Whether constraint `index` is a transition identity.
    pub fn is_transition(&self, index: usize) -> bool {
        self.constraints[index].transition
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_low_plan_agrees_with_the_generic_composition_on_arbitrary_rows() {
        use crate::games::race_v1::{self, Track};

        let mut state = 2753u64;
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            Fp::new(state)
        };
        for cars in [2, 8] {
            let circuit = race_v1::circuit(Track::NeonTokyo, cars);
            let boundary: Vec<_> = (0..circuit.registers.len())
                .map(|i| i64::try_from(i).expect("small register index") - 17)
                .collect();
            let air = CompiledAir::new(&circuit, &boundary, &boundary, &boundary);
            for alpha in [Fp4::ZERO, Fp4::ONE, Fp4([5, 7, 11, 13].map(Fp::new))] {
                let powers: Vec<_> = std::iter::successors(Some(Fp4::ONE), |p| Some(*p * alpha))
                    .take(air.total_constraints)
                    .collect();
                let table = Fp4(std::array::from_fn(|_| random()));
                let plan = air.low_plan(&powers, table);
                for _ in 0..8 {
                    let row: Vec<_> = (0..air.layout().width()).map(|_| random()).collect();
                    let aux: Vec<_> = (0..air.aux_columns())
                        .map(|_| Fp4(std::array::from_fn(|_| random())))
                        .collect();
                    let next = Fp4(std::array::from_fn(|_| random()));
                    let ext: Vec<_> = row.iter().copied().map(Fp4::from_base).collect();
                    assert_eq!(
                        plan.evaluate(&row, &aux, next),
                        air.combine_low(&ext, &aux, next, table, &powers)
                    );
                }
            }
        }
    }

    #[test]
    fn quartic_helper_identity_handles_repeated_values_and_roots() {
        let helper = Fp4([5, 6, 7, 8].map(Fp::new));
        for values in [
            [Fp::ZERO; 4],
            [Fp::ONE; 4],
            [Fp::ZERO, Fp::ONE, -Fp::ONE, Fp::TWO],
            [-Fp::ONE, Fp::TWO, -Fp::ONE, Fp::TWO],
        ] {
            let ext = values.map(Fp4::from_base);
            for beta in [Fp4::ZERO, ext[1], Fp4([9, 3, 2, 5].map(Fp::new))] {
                assert_eq!(
                    Fp::helper_identity(helper, &values, &BetaPowers::new(beta)),
                    helper_identity_generic(helper, &ext, beta)
                );
            }
        }
    }

    #[test]
    fn weighted_base_helpers_match_extension_evaluation() {
        use crate::games::race_v1::{Track, circuit};
        for per in 1..=4 {
            let mut stock = circuit(Track::NeonTokyo, 2);
            stock.lookups_per_helper = per;
            let initial = vec![0; stock.registers.len()];
            let air = CompiledAir::new(&stock, &initial, &initial, &initial);
            let value = |i: usize| {
                Fp4(std::array::from_fn(|j| {
                    Fp::new((19 * i + 7 * j + 3) as u64)
                }))
            };
            let alphas: Vec<_> = (0..air.total_constraints).map(value).collect();
            let aux: Vec<_> = (0..air.aux_columns()).map(value).collect();
            for (range, table) in [
                (Fp4::ZERO, value(1)),
                (value(4), Fp4::ZERO),
                (value(8), value(5)),
            ] {
                let beta = BetaPowers::new(range);
                let beta_tables = BetaPowers::new(table);
                let plan = air.base_helper_plan(&beta, &beta_tables, &alphas);
                for row in [
                    vec![Fp::ZERO; air.layout().width()],
                    (0..air.layout().width())
                        .map(|i| -Fp::new(i as u64))
                        .collect(),
                ] {
                    let extension: Vec<_> = row.iter().copied().map(Fp4::from_base).collect();
                    assert_eq!(
                        plan.evaluate(&row, &aux),
                        air.combine_helpers(&extension, &aux, &beta, &beta_tables, &alphas)
                    );
                }
            }
        }
    }

    #[test]
    fn lookup_only_rows_preserve_rotations_public_and_constants() {
        use crate::games::race_v1::{Track, circuit};
        let mut stock = circuit(Track::NeonTokyo, 2);
        stock.table_lookups.clear();
        let tested = [
            Lin {
                constant: -7,
                terms: vec![(Var::Next(16), 2), (Var::Main(16), -1), (Var::Public(1), 3)],
            },
            Lin {
                constant: 11,
                terms: vec![],
            },
        ];
        let initial = vec![0; stock.registers.len()];
        for lookups in [tested.to_vec(), vec![tested[1].clone()], vec![]] {
            stock.lookups = lookups;
            let air = CompiledAir::new(&stock, &initial, &initial, &initial);
            let alphas = vec![Fp4::ONE; air.total_constraints];
            let beta = BetaPowers::new(Fp4([1, 3, 5, 7].map(Fp::new)));
            let plan = air.base_helper_plan(&beta, &beta, &alphas);
            let compact = plan.compact_rows();
            let row: Vec<_> = (0..air.layout.width())
                .map(|i| Fp::new(5 + 11 * i as u64))
                .collect();
            let width = air.layout.row();
            let mut dense = Vec::new();
            for start in [0, width] {
                dense.extend(compact.columns.iter().map(|&slot| row[start + slot]));
            }
            let aux = vec![Fp4::ONE; air.aux_columns()];
            assert_eq!(
                plan.evaluate(&row, &aux),
                plan.evaluate_compact(&compact, &dense, &aux)
            );
        }
    }

    #[test]
    fn symmetric_helper_identity_matches_the_generic_form() {
        let beta = Fp4([Fp::new(11), Fp::new(22), Fp::new(33), Fp::new(44)]);
        let powers = BetaPowers::new(beta);
        let helper = Fp4([Fp::new(5), Fp::new(6), Fp::new(7), Fp::new(8)]);
        for count in 1..=4 {
            let values: Vec<Fp> = (0..count).map(|i| Fp::new(1000 + 37 * i as u64)).collect();
            let ext: Vec<Fp4> = values.iter().map(|v| Fp4::from_base(*v)).collect();
            assert_eq!(
                <Fp as Element>::helper_identity(helper, &values, &powers),
                helper_identity_generic(helper, &ext, beta)
            );
        }
    }
}
