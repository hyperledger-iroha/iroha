//! One combined functional on the early panel and both late polynomials.
//! The recipient derives its target and multilinear weight from the packet.
//! TODO: authenticate the private dot product and layout against both seals.
//! The private check here supplies no monetary authority.
use super::*;
#[path = "single.rs"]
mod single;
#[path = "span.rs"]
pub(in crate::recursive::whole::gap) mod span;
const DOMAIN: &[u8] = b"KP/ROUTE/CROSS/1";
pub(in crate::recursive::whole::gap) const WORDS: usize = 12 + 4 * single::COUNT;
const _: () = assert!(BITS == 20 && shift::START == LEN - 128 && shift::END == LEN - 64);

#[derive(PartialEq, Eq)]
pub(in crate::recursive::whole::gap) struct Evaluation {
    rho: Q,
    value: Q,
    weight: Q,
    pub(in crate::recursive::whole::gap) seal: [F; 8],
    single: [Q; single::COUNT],
}
impl Evaluation {
    pub(in crate::recursive::whole::gap) fn words(&self) -> impl Iterator<Item = F> {
        [self.rho, self.value, self.weight]
            .into_iter()
            .chain(self.single)
            .flat_map(|x| x.0)
    }
}
fn draw(
    occupied: usize,
    binding: &[F; 8],
    coins: &[F; 29],
    image: &image::Cubics,
) -> (Q, Q, [Q; BITS], [Q; 2], span::Rule) {
    let mut fs = Fs::new();
    for &x in DOMAIN {
        fs.observe_element(F::from_canonical_u8(x));
    }
    fs.observe_element(F::from_canonical_usize(occupied));
    fs.observe_elements(binding);
    fs.observe_elements(coins);
    for row in image {
        fs.observe_extension_elements::<2>(row);
    }
    let mut next = || QuarticExtension(from_fn(|_| fs.get_challenge()));
    let rho = next();
    let sigma = next();
    let rule = span::Rule {
        occupied,
        t: next(),
        eta: next(),
    };
    (rho, sigma, from_fn(|_| next()), from_fn(|_| next()), rule)
}
fn basis(at: &[Q]) -> Vec<Q> {
    let mut a = vec![Q::ONE; 1 << at.len()];
    for (j, &r) in at.iter().enumerate() {
        let n = 1 << j;
        for i in 0..n {
            let add = a[i] * r;
            a[n + i] = add;
            a[i] -= add;
        }
    }
    a
}

// Low bits vary fastest. The two high bits select [Y, 0, U, V] over E.
// The private Y entries embed from F. A single rank-three table suffices
// for both late channels because their coefficients differ by rho.
struct Joint {
    early: Form,
    offsets: [Q; 29],
    pads: [Q; 8],
    target: Q,
    rho: Q,
    late_left: Vec<[Q; 3]>,
}

impl Joint {
    fn new(
        query: &narrow::Query,
        s: &Statement,
        image: &image::Cubics,
        coins: &[F; 29],
        rho: Q,
        sigma: Q,
    ) -> Self {
        let early = Form::new(query, s, image, rho);
        let [u, v] = query.endpoints();
        let roots = [embed(u), embed(v), query.extra.powers[0]];
        let sq = rho * rho;
        let mut lane = [rho, rho * sq, rho * sq * sq].map(|x| sigma * x);
        let mut target = early.target;
        let mut offsets = early.offsets;
        let mut pads = [Q::ZERO; 8];
        for (&z, &alpha) in roots.iter().zip(&lane) {
            let mut power = z;
            let mut g = Q::ONE;
            for &r in &s.point {
                g *= embed(r) + embed(E::ONE - r) * power;
                power *= power;
            }
            // alpha includes sigma. The late residual contributes
            // alpha * (z G dx + (rho - z^(n+1)) dv) to the offset map.
            let dx = z * g;
            let dv = rho - z * power;
            target += alpha * (eval(&image[1], z) + rho * eval(&image[2], z));
            let mut w = alpha;
            for j in 0..4 {
                pads[j] -= w;
                pads[4 + j] -= rho * w;
                for (i, factor) in [(2 * j, dx), (8 + 2 * j, dv)] {
                    let c = w * factor;
                    offsets[i] += c;
                    offsets[i + 1] += c * embed(OMEGA);
                }
                w *= z;
            }
        }
        // Transpose the combined head once. Apply the public shift once
        // to the combined target, independently of the early-only check.
        for j in 0..13 {
            offsets[16 + j] = (0..16)
                .map(|i| offsets[i] * Q::from(query.seed[i + j]))
                .sum();
        }
        for (&d, &c) in coins.iter().zip(&offsets) {
            target -= Q::from(d) * c;
        }
        let stride = roots.map(|z| z.exp_u64(SIDE as u64));
        let late_left = (0..SIDE)
            .map(|_| {
                let here = lane;
                for (x, step) in lane.iter_mut().zip(stride) {
                    *x *= step;
                }
                here
            })
            .collect();
        Self {
            early: early.correct(coins),
            offsets,
            pads,
            target,
            rho,
            late_left,
        }
    }

    fn at(&self, block: usize, j: usize) -> Q {
        assert!(j < LEN);
        match block {
            0 => match j.checked_sub(shift::START) {
                Some(i @ 0..29) => self.offsets[i],
                Some(i @ 32..40) => self.pads[i - 32],
                Some(29..32 | 40..64) => Q::ZERO,
                _ => self.early.weight(j),
            },
            1 => Q::ZERO,
            2 | 3 => {
                let [x, y, z] = self.late_left[j / SIDE];
                let [a, b, c, _] = self.early.right[j % SIDE];
                let u = x * a + y * b + z * c;
                if block == 2 { u } else { self.rho * u }
            }
            _ => panic!("invalid joint weight block"),
        }
    }

    // Fold the two ten-bit factors separately. Reuse the three low
    // powers in the early table when projecting the late channels.
    fn projections(&self, b: &[Q; BITS]) -> (Q, Q, Q) {
        let lo = basis(&b[..10]);
        let hi = basis(&b[10..]);
        let mut l = [Q::ZERO; 4];
        let mut r = [Q::ZERO; 4];
        let mut u = [Q::ZERO; 3];
        for i in 0..SIDE {
            for j in 0..4 {
                l[j] += hi[i] * self.early.left[i][j];
                r[j] += lo[i] * self.early.right[i][j];
            }
            for (v, &w) in u.iter_mut().zip(&self.late_left[i]) {
                *v += hi[i] * w;
            }
        }
        let full: Q = l.into_iter().zip(r).map(|(x, y)| x * y).sum();
        let late: Q = u.into_iter().zip(r).map(|(x, y)| x * y).sum();
        let prefix = b[7..].iter().copied().product::<Q>() * (Q::ONE - b[6]);
        let mut early = Q::ZERO;
        let mut joint = Q::ZERO;
        for (i, basis) in basis(&b[..6]).into_iter().enumerate() {
            let j = shift::START + i;
            let old = self.early.weight(j);
            early += basis * (self.early.offsets.get(i).copied().unwrap_or(Q::ZERO) - old);
            joint += basis * (self.at(0, j) - old);
        }
        (full + prefix * early, full + prefix * joint, late)
    }

    fn interpolate(&self, b: &[Q; BITS], [a, c]: [Q; 2]) -> Q {
        let (_, y, u) = self.projections(b);
        (Q::ONE - c) * (Q::ONE - a) * y + c * (Q::ONE - a + a * self.rho) * u
    }
}

pub(in crate::recursive::whole::gap) fn derive(
    query: &narrow::Query,
    s: &Statement,
    image: &image::Cubics,
    coins: &[F; 29],
    occupied: usize,
    seal: [F; 8],
) -> Evaluation {
    let (rho, sigma, b, high, rule) = draw(occupied, &query.binding, coins, image);
    let joint = Joint::new(query, s, image, coins, rho, sigma);
    let weight = joint.interpolate(&b, high) + rule.project(&b, high);
    let single = single::read(&joint, rule, &query.binding, sigma, weight, &seal);
    Evaluation {
        rho,
        value: joint.target,
        weight,
        seal,
        single,
    }
}

// Stream the defining private contraction and the public interpolation
// independently. Preserve the original unbatched early check as well.
pub(in crate::recursive::whole::gap) fn check(
    query: &narrow::Query,
    s: &Statement,
    image: &image::Cubics,
    shifts: &[F; 29],
    secret: &Secret,
    source: &Support<'_>,
    occupied: usize,
    late: [&[E]; 2],
) -> Result<Evaluation> {
    let start = Instant::now();
    ensure!(shift::empty(&secret.encoded.0));
    let [u, v] = late;
    ensure!(u.len() == LEN && v.len() == LEN, "late coefficient bounds");
    let (rho, sigma, b, high, rule) = draw(occupied, &query.binding, shifts, image);
    let joint = Joint::new(query, s, image, shifts, rho, sigma);
    let lo = basis(&b[..10]);
    let hi = basis(&b[10..]);
    let blocks = basis(&high);
    let last = rule.eta * rule.t.exp_u64(LEN as u64);
    ensure!(
        u[0] == E::from(secret.pads[0]) && v[LEN - 1] == E::ZERO,
        "late endpoints"
    );
    let [early, early_weight, value, weight, check, projected_check] = (0..SIDE)
        .into_par_iter()
        .map(|i| {
            let mut power = rule.eta * rule.t.exp_u64((i * SIDE) as u64);
            let mut check = Q::ZERO;
            let mut projected_check = Q::ZERO;
            let mut early = Q::ZERO;
            let mut early_weight = Q::ZERO;
            let mut value = Q::ZERO;
            let mut projected = [Q::ZERO; 4];
            for (k, &a) in lo.iter().enumerate() {
                let j = i * SIDE + k;
                let panel = j.checked_sub(shift::START);
                let word = match panel {
                    Some(t @ 0..29) => secret.coins[t],
                    Some(t @ 32..40) => secret.pads[t - 32],
                    _ => secret.encoded.0[j],
                };
                let coeff = from_fn::<_, 4, _>(|block| joint.at(block, j));
                let mut added = [Q::ZERO; 4];
                rule.adjust(j, power, last, &mut added);
                power *= rule.t;
                check += added[0] * Q::from(word) + added[2] * embed(u[j]) + added[3] * embed(v[j]);
                let add: Q = added.into_iter().zip(&blocks).map(|(x, &w)| x * w).sum();
                projected_check += add * a;
                let y = coeff[0] * Q::from(word);
                value += y + coeff[2] * embed(u[j]) + coeff[3] * embed(v[j]);
                for (out, w) in projected.iter_mut().zip(coeff) {
                    *out += a * w;
                }
                if let Some(t @ 0..64) = panel {
                    let old = joint.early.offsets.get(t).copied().unwrap_or(Q::ZERO);
                    early += old * Q::from(word);
                    early_weight += a * old;
                } else {
                    early += y;
                    early_weight += a * coeff[0];
                }
            }
            let weight: Q = projected
                .into_iter()
                .zip(&blocks)
                .map(|(x, &w)| x * w)
                .sum();
            [
                early,
                early_weight * hi[i],
                value,
                weight * hi[i],
                check,
                projected_check * hi[i],
            ]
        })
        .reduce(|| [Q::ZERO; 6], |x, y| from_fn(|i| x[i] + y[i]));
    ensure!(
        early == joint.early.target
            && early == joint.early.evaluate(source, occupied, &secret.coins)?,
        "private panel query"
    );
    ensure!(
        early_weight == joint.projections(&b).0,
        "full weight projection"
    );
    eprintln!(
        "panel_query terms={LEN} width={} offsets=29 source_pads=8 checked_us={} compact_match=true weight_match=true source_opening=false",
        source.width() + 29,
        start.elapsed().as_micros()
    );
    ensure!(value == joint.target, "joint source and late query");
    ensure!(
        weight == joint.interpolate(&b, high),
        "joint weight projection"
    );
    eprintln!(
        "joint_query terms={} padded={} axes=22 late={} offsets=29 source_pads=8 checked_us={} weight_match=true private_match=true source_opening=false",
        3 * LEN,
        4 * LEN,
        2 * LEN,
        start.elapsed().as_micros()
    );
    ensure!(
        check == Q::ZERO && value + check == joint.target,
        "combined support read"
    );
    ensure!(
        projected_check == rule.project(&b, high),
        "layout weight projection"
    );
    let weight = weight + projected_check;
    let value = value + check;
    eprintln!(
        "support_read occupied={occupied} forbidden={} endpoints=2 checked_us={} full_match=true authenticated=false",
        LEN - occupied - 456 - 37,
        start.elapsed().as_micros()
    );
    let (seal, single) = single::prove(&joint, rule, &query.binding, sigma, weight, secret, late)?;
    Ok(Evaluation {
        rho,
        value,
        weight,
        seal,
        single,
    })
}

impl Wide {
    fn minus(self, b: &mut B, other: Self) -> Self {
        Self(
            b.sub_extension(self.0, other.0),
            b.sub_extension(self.1, other.1),
        )
    }
    fn mac(self, b: &mut B, x: X, acc: Self) -> Self {
        Self(
            b.mul_add_extension(self.0, x, acc.0),
            b.mul_add_extension(self.1, x, acc.1),
        )
    }
}

// One lane per site. At each bit, the left and right branches differ by
// the corresponding power and a reversed prefix term. Remove the fixed
// high prefix of the panel before the final six steps. Those steps are
// linear in the shared weight and lanes, so they need only be run once.
fn project(
    b: &mut B,
    point: &[X; BITS],
    sites: [Wide; 3],
    at: &[Wide; BITS],
    mut lanes: [Wide; 3],
    mut prefix: [Wide; 3],
    panel: Wide,
    sigma: Wide,
    rho: Wide,
    high_bits: [Wide; 2],
) -> Wide {
    let zero = b.zero_extension();
    let one = b.one_extension();
    let unit = Wide(one, zero);
    let mut powers = sites;
    let mut data = [[(unit, unit); 3]; BITS];
    for (i, &r) in point.iter().enumerate() {
        let inv = b.sub_extension(one, r);
        for j in 0..3 {
            let jump = powers[j].minus(b, unit);
            let carry = prefix[j].scale(b, inv);
            data[i][j] = (jump, carry);
            if i + 1 < BITS {
                let next = carry.mul(b, jump);
                prefix[j] = prefix[j].plus(b, next);
                powers[j] = powers[j].mul(b, powers[j]);
            }
        }
    }
    let mut g = unit;
    let mut path = unit;
    let mut pinned = lanes;
    // U and V use all powers, without the early panel substitution.
    let mut late = lanes;
    let mut high = one;
    for i in (0..BITS).rev() {
        let r = point[i];
        let inv = b.sub_extension(one, r);
        let delta = b.sub_extension(r, inv);
        let selected = at[i].mul(b, g);
        for j in 0..3 {
            let (jump, carry) = data[i][j];
            let ratio = jump.mul(b, at[i]).plus(b, unit);
            late[j] = late[j].mul(b, ratio);
            let diff = lanes[j].mul(b, jump);
            let step = diff.mul(b, at[i]);
            let addition = selected.mul(b, carry);
            lanes[j] = lanes[j].plus(b, step).plus(b, addition);
            if i > 6 {
                let advance = pinned[j].mul(b, jump);
                let advance = carry.mac(b, high, advance);
                pinned[j] = pinned[j].plus(b, advance);
            }
        }
        let lo = g.scale(b, inv);
        g = selected.mac(b, delta, lo);
        if i > 6 {
            high = b.mul_extension(high, r);
            path = path.mul(b, at[i]);
        } else if i == 6 {
            let low = unit.minus(b, at[i]);
            path = path.mul(b, low);
            high = b.mul_extension(high, inv);
            let bias = path.scale(b, high);
            g = g.minus(b, bias);
            for j in 0..3 {
                let bias = path.mul(b, pinned[j]);
                lanes[j] = lanes[j].minus(b, bias);
            }
        }
    }
    let remaining = lanes.into_iter().fold(g, |sum, x| sum.plus(b, x));
    let inserted = panel.mul(b, path);
    let early = remaining.plus(b, inserted);
    let late = late
        .into_iter()
        .fold(Wide(zero, zero), |sum, x| sum.plus(b, x));
    let [lo, hi] = high_bits;
    let below = unit.minus(b, hi);
    let early_weight = unit.minus(b, lo).mul(b, below);
    let mix = rho.minus(b, unit).mul(b, lo).plus(b, unit);
    let late_weight = mix.mul(b, hi).mul(b, sigma);
    let first = early.mul(b, early_weight);
    let second = late.mul(b, late_weight);
    first.plus(b, second)
}

fn fold(b: &mut B, values: &mut [Wide], coords: &[Wide]) -> Wide {
    assert_eq!(values.len(), 1 << coords.len());
    for (i, &t) in coords.iter().enumerate() {
        for j in 0..(values.len() >> (i + 1)) {
            let a = values[2 * j];
            let diff = values[2 * j + 1].minus(b, a);
            let part = t.mul(b, diff);
            values[j] = a.plus(b, part);
        }
    }
    values[0]
}

// Pair consecutive base weights into one quadratic coefficient. Multiplying
// that coefficient by a tower element performs both low and high terms.
fn offsets(
    b: &mut B,
    packet: &image::Targets,
    lhs: Wide,
    mut head: [Wide; 8],
    mut pads: [Wide; 8],
    at: &[Wide; BITS],
) -> (Wide, Wide, [Wide; 16]) {
    let zero = b.zero_extension();
    let one = b.one_extension();
    let unit = Wide(one, zero);
    let mut tail = [Wide(zero, zero); 16];

    let mut correction = Wide(zero, zero);
    for (i, &h) in head.iter().enumerate() {
        let d = ExtensionTarget([packet.coins[2 * i], packet.coins[2 * i + 1]]);
        correction = h.mac(b, d, correction);
        for (j, w) in tail[..13].iter_mut().enumerate() {
            let k = 2 * i + j;
            let s = ExtensionTarget([packet.seed[k], packet.seed[k + 1]]);
            *w = h.mac(b, s, *w);
        }
    }
    for (&w, &d) in tail[..13].iter().zip(&packet.coins[16..]) {
        let d = b.convert_to_ext(d);
        correction = w.mac(b, d, correction);
    }
    let value = lhs.minus(b, correction);
    let a = fold(b, &mut head, &at[1..4]);
    let omega = b.constant_extension(OMEGA - E::ONE);
    let low = at[0].mac(b, omega, unit);
    let a = a.mul(b, low);
    let saved = tail;
    let c = fold(b, &mut tail, &at[..4]);
    let offsets = fold(b, &mut [a, c], &at[4..5]);
    // Positions 32..40 are the two base-field pads. All other
    // entries in the upper half of the panel have zero weight.
    let p = fold(b, &mut pads, &at[..3]);
    let select = unit.minus(b, at[3]);
    let select4 = unit.minus(b, at[4]);
    let p = p.mul(b, select).mul(b, select4);
    let panel = fold(b, &mut [offsets, p], &at[5..6]);
    (value, panel, saved)
}

pub(in crate::recursive::whole::gap::orbit) struct Inputs<'a> {
    pub(in crate::recursive::whole::gap::orbit) seal: [Target; 8],
    pub(in crate::recursive::whole::gap::orbit) occupied: usize,
    pub(in crate::recursive::whole::gap::orbit) binding: [Target; 8],
    pub(in crate::recursive::whole::gap::orbit) ends: [X; 2],
    pub(in crate::recursive::whole::gap::orbit) tower: Wide,
    pub(in crate::recursive::whole::gap::orbit) factors: [[Wide; 2]; 3],
    pub(in crate::recursive::whole::gap::orbit) point: &'a [X; BITS],
    pub(in crate::recursive::whole::gap::orbit) y: X,
    pub(in crate::recursive::whole::gap::orbit) pads: &'a [Target; 8],
    pub(in crate::recursive::whole::gap::orbit) packet: &'a image::Targets,
    pub(in crate::recursive::whole::gap::orbit) rows: &'a Rows,
}
impl Inputs<'_> {
    pub(in crate::recursive::whole::gap::orbit) fn constrain(
        &self,
        b: &mut B,
        out: &mut Vec<Target>,
    ) {
        let start = b.num_gates();
        let mut fs = RecursiveChallenger::<F, H, 2>::new(b);
        for &x in DOMAIN {
            fs.observe_element(b.constant(F::from_canonical_u8(x)));
        }
        fs.observe_element(b.constant(F::from_canonical_usize(self.occupied)));
        fs.observe_elements(&self.binding);
        fs.observe_elements(&self.packet.coins);
        for row in self.packet.image {
            fs.observe_extension_elements(&row);
        }
        let mut next = || {
            let [a, c, d, e] = from_fn(|_| fs.get_challenge(b));
            Wide(ExtensionTarget([a, d]), ExtensionTarget([c, e]))
        };
        let rho = next();
        let sigma = next();
        let t = next();
        let eta = next();
        let at = from_fn(|_| next());
        let high = from_fn(|_| next());
        let zero = b.zero_extension();
        let blank = Wide(zero, zero);
        let sites = [
            Wide(self.ends[0], zero),
            Wide(self.ends[1], zero),
            self.tower,
        ];
        let sq = rho.mul(b, rho);
        let cube = sq.mul(b, rho);
        let a = [rho, cube, cube.mul(b, sq)];
        let beta = a.map(|x| x.mul(b, rho));
        let mut head = [blank; 8];
        let mut direct = Wide(self.y, zero);
        let mut raw = direct;
        let mut pads = [blank; 8];
        for (i, z) in sites.into_iter().enumerate() {
            let [scale, step] = self.factors[i];
            let u = sigma.mul(b, a[i]);
            let v = sigma.mul(b, beta[i]);
            let vx = v.plus(b, beta[i]);
            // Weights on (dx,dv) after substituting the late packet.
            let da = u.mul(b, scale).plus(b, a[i]);
            let dc = u.mul(b, step);
            let db = vx.minus(b, dc);
            let mut power = Wide(b.one_extension(), zero);
            for j in 0..4 {
                let du = da.mul(b, power);
                let dv = db.mul(b, power);
                head[j] = head[j].plus(b, du);
                head[j + 4] = head[j + 4].plus(b, dv);
                let left = u.mul(b, power);
                let right = v.mul(b, power);
                pads[j] = pads[j].minus(b, left);
                pads[j + 4] = pads[j + 4].minus(b, right);
                let first = a[i].mul(b, power);
                let third = vx.mul(b, power);
                raw = first.mac(b, self.packet.image[0][j], raw);
                raw = left.mac(b, self.packet.image[1][j], raw);
                raw = third.mac(b, self.packet.image[2][j], raw);
                if j < 3 {
                    power = power.mul(b, z);
                }
            }
            // Independent Horner evaluation on the reconstructed
            // cubics, removing both public pads.
            let mut values = [blank; 3];
            for j in (0..4).rev() {
                for (row, acc) in values.iter_mut().enumerate() {
                    let mut x = self.rows[row][j];
                    if row != 0 {
                        let pad = b.convert_to_ext(self.pads[4 * (row - 1) + j]);
                        x = b.sub_extension(x, pad);
                    }
                    *acc = acc.mul(b, z);
                    acc.0 = b.add_extension(acc.0, x);
                }
            }
            for (x, w) in values.into_iter().zip([a[i], u, vx]) {
                let term = x.mul(b, w);
                direct = direct.plus(b, term);
            }
        }
        let (value, panel, tail) = offsets(b, self.packet, raw, head, pads, &at);
        b.connect_extension(direct.0, value.0);
        b.connect_extension(direct.1, value.1);
        let mid = b.num_gates();
        let w = project(b, self.point, sites, &at, a, beta, panel, sigma, rho, high);
        let before = b.num_gates();
        let layout = span::constrain(b, self.occupied, t, eta, &at, high);
        let w = w.plus(b, layout);
        eprintln!(
            "support_slot occupied={} gates={} added_bytes=0 authenticated=false",
            self.occupied,
            b.num_gates() - before
        );
        for x in [rho, value, w] {
            x.push(out);
        }
        eprintln!(
            "panel_slot target_and_offset={} weight={} total={} added_bytes=0 authenticated=false",
            mid - start,
            b.num_gates() - mid,
            b.num_gates() - start
        );
        let before = b.num_gates();
        single::Circuit {
            point: self.point,
            sites,
            head,
            tail,
            pads,
            a,
            beta,
            occupied: self.occupied,
        }
        .constrain(
            b,
            &self.binding,
            [rho, sigma, t, eta, value, w],
            &self.seal,
            out,
        );
        eprintln!(
            "single_slot gates={} new_seal_bytes=48 values_sent=0 authenticated=false",
            b.num_gates() - before
        );
    }
}

#[test]
fn panel_projection_preserves_every_reserved_coordinate() -> Result<()> {
    use plonky2::iop::witness::WitnessWrite;
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point: block_mask::test_point(),
        y: OMEGA + E::TWO,
    };
    let seed = from_fn(|i| F::from_canonical_usize(i * i + 1));
    let q = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], seed)?;
    let coins = from_fn(|j| F::from_canonical_usize(29 + j));
    let image =
        from_fn(|i| from_fn(|j| QuadraticExtension([F::from_canonical_usize(7 * i + j), F::TWO])));
    let (rho, sigma, probe, high, _) = draw(467_075, &q.binding, &coins, &image);
    let f = Joint::new(&q, &s, &image, &coins, rho, sigma);
    let mut b = crate::recursive::builder(2);
    let mut constant = |v: Q| {
        let [a, c] = pair(v);
        Wide(b.constant_extension(a), b.constant_extension(c))
    };
    let [u, v] = q.endpoints();
    let sites = [embed(u), embed(v), q.extra.powers[0]].map(&mut constant);
    let square = rho * rho;
    let a = [rho, rho * square, rho * square * square];
    let beta = a.map(|x| constant(x * rho));
    let a = a.map(&mut constant);
    let mut entries: [Wide; 64] = from_fn(|i| constant(f.at(0, shift::START + i)));
    let sigma = constant(sigma);
    let rho = constant(rho);
    let point = s.point.map(|x| b.constant_extension(x));
    let mut coord = || {
        Wide(
            b.add_virtual_extension_target(),
            b.add_virtual_extension_target(),
        )
    };
    let coords = from_fn(|_| coord());
    let upper = from_fn(|_| coord());
    let panel = fold(&mut b, &mut entries, &coords[..6]);
    let answer = project(
        &mut b, &point, sites, &coords, a, beta, panel, sigma, rho, upper,
    );
    let mut out = Vec::new();
    answer.push(&mut out);
    let data = b.build::<Config>();
    let verify = |bits: [Q; BITS], selectors: [Q; 2], expected: Q| -> Result<()> {
        let mut pw = PartialWitness::new();
        for (t, x) in coords
            .iter()
            .chain(&upper)
            .zip(bits.into_iter().chain(selectors))
        {
            let [lo, hi] = pair(x);
            pw.set_extension_target(t.0, lo)?;
            pw.set_extension_target(t.1, hi)?;
        }
        let w = generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
        ensure!(w.get_targets(&out) == expected.0);
        Ok(())
    };
    for index in (shift::START - 1..=shift::END).chain([0, 1, 983_778, 983_779, LEN - 1]) {
        let bits = from_fn(|i| Q::from(F::from_canonical_usize((index >> i) & 1)));
        for block in 0..4 {
            let selectors = from_fn(|j| Q::from(F::from_canonical_usize((block >> j) & 1)));
            let expected = f.at(block, index);
            ensure!(f.interpolate(&bits, selectors) == expected);
            verify(bits, selectors, expected)?;
        }
    }
    verify(probe, high, f.interpolate(&probe, high))?;
    let mut fixed = probe;
    fixed[6] = Q::ZERO;
    fixed[7..].fill(Q::ONE);
    let projected: Q = basis(&fixed[..6])
        .into_iter()
        .enumerate()
        .map(|(i, w)| w * f.at(0, shift::START + i))
        .sum();
    let low = [Q::ZERO; 2];
    ensure!(f.interpolate(&fixed, low) == projected);
    verify(fixed, low, projected)?;
    Ok(())
}

#[test]
fn panel_scalar_is_drawn_after_the_entire_packet() -> Result<()> {
    let binding = [F::TWO; 8];
    let coins = [F::ONE; 29];
    let image = [[E::TWO; 4]; 3];
    let expected = draw(467_075, &binding, &coins, &image);
    let changed = draw(467_076, &binding, &coins, &image);
    ensure!(
        changed.0 != expected.0 && changed.4.t != expected.4.t && changed.4.eta != expected.4.eta
    );
    for j in 0..61 {
        let (mut prefix, mut shift, mut rows) = (binding, coins, image);
        match j {
            0..8 => prefix[j] += F::ONE,
            8..37 => shift[j - 8] += F::ONE,
            _ => {
                let i = j - 37;
                rows[i / 8][i / 2 % 4].0[i % 2] += F::ONE;
            }
        }
        let (rho, sigma, at, high, rule) = draw(467_075, &prefix, &shift, &rows);
        ensure!(
            rho != expected.0
                && sigma != expected.1
                && at != expected.2
                && high != expected.3
                && rule.t != expected.4.t
                && rule.eta != expected.4.eta
        );
    }
    Ok(())
}

#[test]
fn stack_transpose_matches_individual_channels() -> Result<()> {
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point: block_mask::test_point(),
        y: OMEGA + E::TWO,
    };
    let seed = from_fn(|i| F::from_canonical_usize(3 * i * i + 7));
    let q = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], seed)?;
    let coins = from_fn(|j| F::from_canonical_usize(j * j + 27));
    let image =
        from_fn(|i| from_fn(|j| QuadraticExtension([F::from_canonical_usize(7 * i + j), F::TWO])));
    let (rho, sigma, _, _, _) = draw(467_075, &q.binding, &coins, &image);
    let [u, v] = q.endpoints();
    let sites = [embed(u), embed(v), q.extra.powers[0]];
    for (r, t) in [
        (rho, sigma),
        (Q::ZERO, sigma),
        (rho, Q::ZERO),
        (Q::ONE, Q::ONE),
    ] {
        let f = Joint::new(&q, &s, &image, &coins, r, t);
        // Evaluate each late channel using untransposed offsets at the
        // original sites. This also tests the two challenge degeneracies.
        let late = |input: [F; 29], packet: bool| {
            let shift: [F; 16] =
                from_fn(|i| input[i] + (0..13).map(|j| input[16 + j] * seed[i + j]).sum::<F>());
            let cubic = |off: usize| {
                from_fn(|j| QuadraticExtension([shift[off + 2 * j], shift[off + 2 * j + 1]]))
            };
            let mut out = Q::ZERO;
            for (i, z) in sites.into_iter().enumerate() {
                let a = t * r.exp_u64(2 * i as u64 + 1);
                let dx = eval(&cubic(0), z);
                let dv = eval(&cubic(8), z);
                let g: Q = s
                    .point
                    .iter()
                    .enumerate()
                    .map(|(k, &x)| embed(x) + embed(E::ONE - x) * z.exp_u64(1 << k))
                    .product();
                let mut v = z * g * dx + (r - z.exp_u64(LEN as u64 + 1)) * dv;
                if packet {
                    v -= eval(&image[1], z) + r * eval(&image[2], z);
                }
                out += a * v;
            }
            out
        };
        ensure!(f.target == f.early.target - late(coins, true));
        for i in 0..29 {
            let mut delta = [F::ZERO; 29];
            delta[i] = F::ONE;
            ensure!(f.at(0, shift::START + i) == f.early.offsets[i] + late(delta, false));
        }
        for j in [0, 1, 2, 3, 1023, 1024, 1025, shift::START, LEN - 1] {
            let expected: Q = sites
                .into_iter()
                .enumerate()
                .map(|(i, z)| t * r.exp_u64(2 * i as u64 + 1) * z.exp_u64(j as u64))
                .sum();
            ensure!(f.at(2, j) == expected && f.at(3, j) == r * expected);
            if j < 4 {
                ensure!(f.at(0, shift::START + 32 + j) == -expected);
                ensure!(f.at(0, shift::START + 36 + j) == -r * expected);
            }
        }
    }
    Ok(())
}
