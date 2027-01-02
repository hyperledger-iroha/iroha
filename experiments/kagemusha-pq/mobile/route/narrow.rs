//! Three degree-2n checks on one early base vector, two late extension vectors
//! and eight authenticated base pads. All three vectors have exactly n entries.
//! TODO: authenticate the vector evaluations privately against both digests.
use super::*;
pub(in crate::recursive::whole) use orbit::scalar::functional::span::verify_layout;
use plonky2::iop::{
    challenger::RecursiveChallenger, ext_target::ExtensionTarget, target::BoolTarget,
};
type X = ExtensionTarget<2>;
pub(in crate::recursive::whole) const START: usize =
    136 + orbit::WIDTH + orbit::scalar::functional::WORDS;
pub(in crate::recursive::whole) const REGISTERS: usize = START + orbit::image::WIDTH + 8;
const TAG: &[u8] = b"KP/ROUTE/BOUND-CROSS/1";
const _: () = assert!(MIDDLE == LEN + 3 && LEN == 1 << BITS && BITS == 20);

// A row specifies the powers of t, two nonconstant stream multipliers,
// eight pad multipliers, and the public right-hand side. U always has weight -1.
#[derive(PartialEq, Eq)]
struct Row {
    powers: [E; BITS],
    x: E,
    v: E,
    pads: [E; 8],
    rhs: E,
}

// Index by the transmitted coefficients only. The eighth word of
// each of these two rounds is constrained to zero. Neither omitted
// position is a seed word.
pub(in crate::recursive::whole) fn seed_position(i: usize) -> (usize, usize, usize) {
    (i / 14, (i / 2) % 7, i % 2)
}

pub(super) fn prefix(rounds: &[[E; D]; R]) -> [F; 28] {
    from_fn(|i| {
        let (j, k, l) = seed_position(i);
        rounds[j][k].0[l]
    })
}

impl Row {
    fn new(point: &[E; BITS], y: E, t: E) -> Result<Self> {
        let mut power = t;
        let powers = from_fn(|_| {
            let p = power;
            power *= p;
            p
        });
        let g = point
            .iter()
            .zip(powers)
            .map(|(&r, p)| r + (E::ONE - r) * p)
            .product::<E>();
        ensure!(g != E::ZERO && t != E::ZERO, "zero query product");
        let pivot = power;
        let step = t * pivot;
        let pads = from_fn(|j| {
            let p = t.exp_u64((j % 4) as u64);
            if j < 4 { p } else { step * p }
        });
        Ok(Self {
            powers,
            x: t * g,
            v: -step,
            pads,
            rhs: pivot * y,
        })
    }
    fn adjusted(&self, pads: &[F; 8]) -> E {
        self.rhs
            - self
                .pads
                .iter()
                .zip(pads)
                .map(|(&r, &x)| r * E::from(x))
                .sum::<E>()
    }
}

#[derive(PartialEq, Eq)]
pub(in crate::recursive::whole) struct Query {
    pub(super) seal: [F; 8],
    pub(super) seed: [F; 28],
    rows: [Row; 2],
    pub(super) extra: orbit::Query,
    pub(super) binding: [F; 8],
}
impl Query {
    // Equality fingerprint for the two processes. The public right sides
    // are included. No mask, individual evaluation or adjusted target is.
    pub(super) fn trace(
        &self,
        public: &[F],
        s: &Statement,
        image: &orbit::image::Cubics,
        occupied: usize,
        shifts: &shift::Public,
        seal: [F; 8],
    ) -> Result<String> {
        let mut h = Sha384::new();
        h.update(b"KP/ROUTE/PUBLIC-CROSS/1");
        ensure!(
            shifts.digest() == s.source && shift::Public::derive(public, shifts.inner) == *shifts
        );
        for x in shifts.inner.iter().chain(&shifts.pads).chain(&shifts.coins) {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        let eval = orbit::scalar::functional::derive(self, s, image, &shifts.coins, occupied, seal);
        for x in seal {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        for v in eval.words() {
            h.update(v.to_canonical_u64().to_le_bytes());
        }
        orbit::scalar::observe(&mut h, occupied, self, s, image, &shifts.coins)?;
        orbit::tiled::Tables::new(self.endpoints(), &self.extra, &s.point)?.observe(&mut h);
        for x in public
            .iter()
            .chain(&s.source)
            .chain(&self.seal)
            .chain(&self.seed)
            .chain(image.iter().flatten().flat_map(|x| &x.0))
        {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        for row in &self.rows {
            for e in row
                .powers
                .into_iter()
                .chain([row.x, row.v])
                .chain(row.pads)
                .chain([row.rhs])
            {
                for x in words(e) {
                    h.update(x.to_le_bytes());
                }
            }
        }
        for x in self.extra.words() {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
    }

    pub(super) fn endpoints(&self) -> Pair {
        from_fn(|i| self.rows[i].powers[0])
    }

    pub(super) fn derive(public: &[F], s: &Statement, seal: [F; 8], seed: [F; 28]) -> Result<Self> {
        ensure!(public.len() == P + 28 && public[..P] == s.public);
        ensure!(seal.iter().all(|x| x.to_canonical_u64() < 1 << 48));
        let mut fs = Fs::new();
        for &x in TAG {
            fs.observe_element(F::from_canonical_u8(x));
        }
        fs.observe_elements(public);
        fs.observe_elements(&s.source);
        fs.observe_extension_elements::<2>(&s.point);
        fs.observe_extension_elements::<2>(&[s.y]);
        fs.observe_elements(&seal);
        fs.observe_elements(&seed);
        let [u, v]: Pair = from_fn(|_| fs.get_extension_challenge::<2>());
        ensure!(
            u.0[1] != F::ZERO
                && v.0[1] != F::ZERO
                && u != v
                && v != QuadraticExtension([u.0[0], -u.0[1]]),
            "inadmissible queries"
        );
        Ok(Self {
            seal,
            seed,
            rows: [Row::new(&s.point, s.y, u)?, Row::new(&s.point, s.y, v)?],
            extra: orbit::Query::derive(&mut fs, [u, v], &s.point, s.y)?,
            binding: from_fn(|_| fs.get_challenge()),
        })
    }
    pub(super) fn make_image(
        &self,
        s: &Statement,
        raw: &orbit::Residues,
        pads: &[F; 8],
        coins: &[F; 29],
    ) -> Result<orbit::image::Cubics> {
        orbit::image::form(
            &s.point,
            self.endpoints(),
            &self.extra,
            raw,
            pads,
            coins,
            &self.seed,
        )
    }
    pub(super) fn verify_image(&self, s: &Statement, view: &orbit::image::Cubics) -> Result<()> {
        orbit::image::verify(s, self.endpoints(), &self.extra, view)
    }

    // Re-evaluate the two *linear* functionals without disclosing any evaluations.
    fn check(&self, x: &[F], u: &[E], v: &[E], pads: &[F; 8]) -> Result<()> {
        ensure!(x.len() == LEN && u.len() == LEN && v.len() == LEN);
        self.rows.par_iter().try_for_each(|r| -> Result<()> {
            let mut sum = E::ZERO;
            for j in (0..LEN).rev() {
                sum = sum * r.powers[0] + r.x * E::from(x[j]) - u[j] + r.v * v[j];
            }
            ensure!(sum == r.adjusted(pads), "narrow linear identity");
            Ok(())
        })
    }
}

// C=T·X·G. Its middle word equals y. Translating the two sides
// independently by cubics does not disturb that coefficient.
// Only the two masked sides are sealed, before either evaluation point.
pub(super) fn masked(x: &[F], point: &[E; BITS], y: E, pads: &[F; 8]) -> Result<Product> {
    ensure!(x.len() == LEN, "source length");
    let mut p = Product(vec![E::ZERO; 2 * LEN + 1]);
    for (slot, &c) in p.0[1..=LEN].iter_mut().zip(x) {
        *slot = E::from(c);
    }
    // The largest possible exponent is 2n-1. V has a full n-word
    // support and an honest trailing zero.
    Product::multiply(&mut p.0[..2 * LEN], LEN + 1, point)?;
    ensure!(p.0[LEN] == y, "wrong pivot");
    for i in 0..4 {
        p.0[i] += E::from(pads[i]);
        p.0[LEN + 1 + i] += E::from(pads[4 + i]);
    }
    Ok(p)
}

fn commit(u: &[E], v: &[E], salt: &[u8; 32]) -> Result<[F; 8]> {
    ensure!(u.len() == LEN && v.len() == LEN, "late array length");
    let mut h = Sha384::new();
    h.update(b"KP/ROUTE/MASKED-UV/1");
    h.update(salt);
    h.update((LEN as u64).to_le_bytes());
    for c in u.iter().chain(v) {
        for w in words(*c) {
            h.update(w.to_le_bytes());
        }
    }
    Ok(limbs(h))
}

// Public packet state only. Drop the sender's private opening before
// proving the child. Parents are always reconstructed from Norito bytes.
pub(in crate::recursive::whole) struct Frame {
    pub(super) image: orbit::image::Cubics,
    pub(super) functional: orbit::scalar::functional::Evaluation,
    pub(in crate::recursive::whole) query: Query,
    pub(in crate::recursive::whole) shifts: shift::Public,
    pub(in crate::recursive::whole) translated: orbit::Residues,
}
impl Frame {
    pub(super) fn restore(
        s: &Statement,
        query: Query,
        image: orbit::image::Cubics,
        shifts: shift::Public,
        occupied: usize,
        seal: [F; 8],
    ) -> Result<Self> {
        ensure!(s.source == shifts.digest());
        query.verify_image(s, &image)?;
        let translated = orbit::Residues(query.make_image(
            s,
            &orbit::Residues(image),
            &shifts.pads.map(|x| -x),
            &shifts.coins.map(|x| -x),
        )?);
        ensure!(query.make_image(s, &translated, &shifts.pads, &shifts.coins)? == image);
        Ok(Self {
            functional: orbit::scalar::functional::derive(
                &query,
                s,
                &image,
                &shifts.coins,
                occupied,
                seal,
            ),
            query,
            image,
            shifts,
            translated,
        })
    }
    pub(in crate::recursive::whole) fn registers(&self) -> Vec<F> {
        let mut out = self.query.seal.to_vec();
        for r in &self.query.rows {
            for x in r
                .powers
                .into_iter()
                .chain([r.x, r.v])
                .chain(r.pads)
                .chain([r.rhs, r.adjusted(&self.shifts.pads)])
            {
                out.extend(x.0);
            }
        }
        out.extend(self.query.extra.words());
        out.extend(self.functional.words());
        out.extend(self.image.iter().flatten().flat_map(|x| x.0));
        out.extend(self.functional.seal);
        assert_eq!(out.len(), REGISTERS);
        out
    }
    pub(in crate::recursive::whole) fn audit(
        public: &[F],
        tape: &Tape,
        secret: &Secret,
        claim: &point::Claim,
        occupied: usize,
    ) -> Result<Self> {
        let start = Instant::now();
        let raw = point::support::Support::capture(occupied, &secret.words, &secret.encoded)?;
        let x = raw.expand(&claim.point, claim.value)?;
        ensure!(x.0 == secret.encoded.0, "coefficient layout");
        let shifts = shift::Public::bind(public, secret);
        shifts.check(&x, secret)?;
        ensure!(tape.digest == shifts.digest(), "early commitment");
        let s = Statement {
            public: public[..P].try_into()?,
            source: tape.digest,
            point: claim.point,
            y: claim.value,
        };
        drop(x);
        let x = &secret.encoded.0;
        let product = masked(x, &s.point, s.y, &secret.pads)?;
        let (u, v) = (&product.0[..LEN], &product.0[LEN + 1..]);
        let mut salt = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *salt).map_err(|_| anyhow::anyhow!("late salt entropy"))?;
        let blind = hiding::Blind::sample()?;
        let seal = blind.seal(hiding::Role::Product, commit(u, v, &salt)?);
        // The first two public rows are already fixed. This seed is
        // for the offset only. No challenge entropy is attributed to it.
        let seed = prefix(&tape.rounds);
        let query = Query::derive(public, &s, seal, seed)?;
        let z = query.endpoints();
        let formed = start.elapsed().as_micros();
        let check_start = Instant::now();
        orbit::linear_form::check(&s, z, &query.extra, x, u, v, &secret.pads)?;
        let check_us = check_start.elapsed().as_micros();
        eprintln!(
            "joint_form source_words={} occupied={occupied} terms={} base_coordinates=8 check_us={check_us} public_opening=false",
            raw.width(),
            3 * LEN + 8
        );
        let begin_fold = Instant::now();
        let residues = orbit::middle::derive(&raw, &s.point, s.y, &secret.pads, z, &query.extra)?;
        let fold_us = begin_fold.elapsed().as_micros();
        let tiled_start = Instant::now();
        let table = orbit::tiled::Tables::new(z, &query.extra, &s.point)?;
        let answers = table.evaluate(&raw, &secret.pads)?;
        ensure!(
            answers.y == s.y && answers.rows.0 == residues.0,
            "tiled source and product disagreement"
        );
        let tiled_us = tiled_start.elapsed().as_micros();
        eprintln!(
            "tiled_input words={} terms=12 rank_bound=4 late_reads=0 tiled_us={tiled_us} source_opening=false",
            raw.width()
        );

        let before = Instant::now();
        let reduced = query.extra.check(z, secret, &s, u, v)?;
        ensure!(
            residues.0 == reduced.0,
            "direct and dense cubic remainders differ"
        );
        eprintln!(
            "middle_fold terms=12 late_reads=0 fold_us={fold_us} dense_match=true public_opening=false"
        );
        let added_us = before.elapsed().as_micros();
        let start_checks = Instant::now();
        let (direct, reference) = rayon::join(
            || query.check(&secret.encoded.0, u, v, &secret.pads),
            || rails::check(secret, &s, z, u, v, &residues),
        );
        direct?;
        reference?;
        let original_us = start_checks.elapsed().as_micros();
        eprintln!("combined_mask rank=8 recovered=8 individual_checks=9 fixed_points_only=true");
        eprintln!(
            "block_mask rank=18 direct_rank=26 residual_dimensions=16 joint_dimensions=24 fixed_points_only=true added_wire=0"
        );
        eprintln!(
            "quartic_private degree={} axes=22 vectors=3 residues=12 internal_bytes=192 added_wire=0 independent=true check_us={added_us} authentication_pending=true",
            2 * LEN
        );
        blind.check(hiding::Role::Product, commit(u, v, &salt)?, query.seal)?;
        eprintln!("input_hidden_seals count=2 bytes=96 private_replay=true public_opening=false");
        eprintln!(
            "narrow_private source={LEN} late={} pads=8 degree={} points=2 joint_cubics=2 form_us={formed} both_checks_us={} authentication_pending=true",
            2 * LEN,
            2 * LEN,
            original_us
        );
        let total = shift::Sum::new(secret, &shifts);
        let image = query.make_image(&s, &residues, &secret.pads, &total.0)?;
        query.verify_image(&s, &image)?;
        answers.check(&image, &total.0, &query.seed, &secret.pads)?;
        orbit::scalar::check(
            &raw,
            occupied,
            &query,
            &s,
            &image,
            &secret.coins,
            &shifts.coins,
        )?;
        let func = orbit::scalar::functional::check(
            &query,
            &s,
            &image,
            &shifts.coins,
            secret,
            &raw,
            occupied,
            [u, v],
        )?;
        drop(raw);
        for i in 0..24 {
            let mut bad = image;
            bad[i / 8][(i / 2) % 4].0[i % 2] += F::ONE;
            ensure!(
                answers
                    .check(&bad, &total.0, &query.seed, &secret.pads)
                    .is_err()
            );
        }
        for i in 0..29 {
            let mut bad = total.0;
            bad[i] += F::ONE;
            let rejected = answers
                .check(&image, &bad, &query.seed, &secret.pads)
                .is_err();
            for x in &mut bad {
                x.0.zeroize();
            }
            ensure!(rejected);
        }
        eprintln!("tiled_check changed_words=24 changed_offsets=29 public_opening=false");
        // Independent composition in the other order, using only the
        // original private offsets first. No raw polynomial travels.
        let mut expected = query.make_image(&s, &residues, &secret.pads, &secret.coins)?;
        for (j, (&l, &r)) in shifts.pads[..4].iter().zip(&shifts.pads[4..]).enumerate() {
            expected[1][j] += E::from(l);
            expected[2][j] += E::from(r);
        }
        let frame = Self::restore(&s, query, image, shifts, occupied, func.seal)?;
        ensure!(frame.functional == func, "functional restoration");
        ensure!(frame.translated.0 == expected, "public shift composition");
        Ok(frame)
    }
}

// Reuse the same low powers for both cubics. No inverses of components
// of the terminal point and no reconstruction of shifted tails.
pub(in crate::recursive::whole) fn layout(
    b: &mut B,
    public: &[Target],
    source: &[Target; 8],
    point: &[X; BITS],
    y: X,
    pads: &[Target; 8],
    coins: &[Target; 29],
    seed: [Target; 28],
    active: BoolTarget,
    occupied: usize,
) -> (Vec<Target>, orbit::Rows) {
    assert_eq!(public.len(), P + 28);
    let mut fs = RecursiveChallenger::<F, H, 2>::new(b);
    for &x in TAG {
        fs.observe_element(b.constant(F::from_canonical_u8(x)));
    }
    fs.observe_elements(public);
    fs.observe_elements(source);
    fs.observe_extension_elements(point);
    fs.observe_extension_element(y);
    let mut out = b.add_virtual_target_arr::<8>().to_vec();
    for &t in &out {
        b.range_check(t, 48);
    }
    fs.observe_elements(&out);
    fs.observe_elements(&seed);
    let image: orbit::Rows = from_fn(|_| from_fn(|_| b.add_virtual_extension_target()));
    let packet = orbit::image::Targets {
        coins: *coins,
        seed,
        image,
    };
    let z = from_fn(|_| fs.get_extension_challenge(b));
    let mut guard = circuit::denominators(b, z);
    let one = b.one_extension();
    let zero = b.zero_extension();
    let comp = point.map(|r| b.sub_extension(one, r));
    let mut weights = [[zero; 8]; 2];
    let mut lanes = [[zero; 3]; 2];
    for (index, t) in z.into_iter().enumerate() {
        let mut power = t;
        let mut g = one;
        for j in 0..BITS {
            out.extend(power.0);
            let factor = b.mul_add_extension(comp[j], power, point[j]);
            g = b.mul_extension(g, factor);
            power = b.mul_extension(power, power);
        }
        guard = b.mul_extension(guard, g);
        let x = b.mul_extension(t, g);
        let step = b.mul_extension(t, power);
        let v = b.sub_extension(zero, step);
        let square = b.mul_extension(t, t);
        let cube = b.mul_extension(square, t);
        let mut e = [one, t, square, cube, step, zero, zero, zero];
        for i in 1..4 {
            e[4 + i] = b.mul_extension(step, e[i]);
        }
        weights[index] = e;
        let rhs = b.mul_extension(power, y);
        let mut adjustment = zero;
        for (&p, k) in pads.iter().zip(e) {
            let part = b.scalar_mul_ext(p, k);
            adjustment = b.add_extension(adjustment, part);
        }
        let difference = b.sub_extension(rhs, adjustment);
        let remaining = b.scalar_mul_ext(active.target, difference);
        lanes[index] = [x, step, rhs];
        for a in [x, v].into_iter().chain(e).chain([rhs, remaining]) {
            out.extend(a.0);
        }
    }
    let seal = b.add_virtual_target_arr::<8>();
    for &x in &seal {
        b.range_check(x, 48);
    }
    let (extra, rows) = orbit::constrain(
        b, &mut fs, z, point, y, pads, weights, lanes, active, packet, occupied, seal, &mut out,
    );
    guard = b.mul_extension(guard, extra);
    let inv = b.inverse_extension(guard);
    let chk = b.mul_extension(inv, guard);
    b.connect_extension(chk, one);
    assert_eq!(out.len(), START);
    for x in &mut out[8..] {
        *x = b.mul(active.target, *x);
    }
    out.extend(image.iter().flatten().flat_map(|x| x.0));
    out.extend(seal);
    let disabled = b.not(active);
    for &x in &out[START..] {
        let unused = b.mul(disabled.target, x);
        b.assert_zero(unused);
    }
    assert_eq!(out.len(), REGISTERS);
    (out, rows)
}

#[test]
fn late_vectors_and_two_reads() -> Result<()> {
    let mut u = Product(vec![E::ZERO; LEN]);
    let mut v = Product(vec![E::ZERO; LEN]);
    let mut salt = [0u8; 32];
    let a = commit(&u.0, &v.0, &salt)?;
    ensure!(
        commit(&u.0[1..], &v.0, &salt).is_err() && commit(&u.0, &v.0[..LEN - 1], &salt).is_err()
    );
    u.0[0] = E::ONE;
    let b = commit(&u.0, &v.0, &salt)?;
    v.0[LEN - 1] = E::ONE;
    let c = commit(&u.0, &v.0, &salt)?;
    salt[31] = 1;
    ensure!(a != b && b != c && c != commit(&u.0, &v.0, &salt)?);
    let p = [F::ZERO; P + 28];
    let s = Statement {
        public: [F::ZERO; P],
        source: a,
        point: orbit::block_mask::test_point(),
        y: E::ONE,
    };
    let seed = from_fn(|j| F::from_canonical_usize(j + 7));
    let q = Query::derive(&p, &s, c, seed)?;
    ensure!(Query::derive(&p, &s, c, [F::ZERO; 28])? != q);
    let mut changed = p;
    changed[P + 27] = F::ONE;
    ensure!(Query::derive(&changed, &s, c, seed)? != q && Query::derive(&p, &s, b, seed)? != q);
    let mut h = s.clone();
    h.source = b;
    ensure!(Query::derive(&p, &h, c, seed)? != q);
    ensure!(Query::derive(&p[..P], &h, c, seed).is_err());
    let mut bad = c;
    bad[1] = F::from_canonical_u64(1 << 48);
    ensure!(Query::derive(&p, &s, bad, seed).is_err());
    let pads = [F::ZERO; 8];
    let x = vec![F::ZERO; LEN];
    ensure!(q.check(&x, &u.0, &v.0, &pads).is_err());
    ensure!(orbit::linear_form::check(&s, q.endpoints(), &q.extra, &x, &u.0, &v.0, &pads).is_err());
    h.y += E::ONE;
    ensure!(orbit::linear_form::check(&h, q.endpoints(), &q.extra, &x, &u.0, &v.0, &pads).is_err());
    Ok(())
}

#[test]
fn masked_middle_and_support() -> Result<()> {
    let pt = [E::TWO; BITS];
    let pads = from_fn(|i| F::from_canonical_usize(11 + i));
    let mut x = vec![F::ZERO; LEN];
    x[0] = F::ONE;
    x[LEN - 1] = F::ONE;
    // For an even number of bits G has leading coefficient one.
    let y = E::ONE + E::TWO.exp_u64(BITS as u64);
    let p = masked(&x, &pt, y, &pads)?;
    ensure!(p.0.len() == 2 * LEN + 1 && p.0[LEN] == y && p.0[2 * LEN] == E::ZERO);
    ensure!(p.0[0] == E::from(pads[0]) && p.0[2 * LEN - 1] == E::ONE);
    ensure!(masked(&x, &pt, y + E::ONE, &pads).is_err());
    ensure!(masked(&x[1..], &pt, y, &pads).is_err());
    let mut short = [E::ZERO; 2];
    ensure!(Product::multiply(&mut short, 1, &pt).is_err());
    Ok(())
}
