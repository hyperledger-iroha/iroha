//! Support of the joint source and the endpoints of the late product.
//! The layout is public. Its private polynomial must vanish for an honest
//! input. TODO: verify the combined linear read under the two actual seals.
use super::*;

const PAD: usize = shift::START + 32;
pub(super) const BELOW: usize = 72;
const FIRST: usize = (3 << 17) + 2;
const STOP: usize = LEN / 2;
const _: () = assert!(BITS == 20 && LEN == 1 << BITS && PAD == LEN - 96);

// Occupied classes precede the two labels at STOP. After that cutoff,
// these disjoint runs are the only positions permitted to carry data.
pub(super) const RUNS: [(usize, usize); 7] = [
    (STOP, STOP + 2),
    (3 * LEN / 4, 3 * LEN / 4 + 2),
    (983_434, 983_780),
    (shift::START, shift::START + 29),
    (PAD, PAD + 8),
    (point::FREE, point::FREE + point::FRESH),
    (LEN - 16, LEN),
];

fn allowed(j: usize, cut: usize) -> bool {
    j < cut || RUNS.iter().any(|&(lo, hi)| lo <= j && j < hi)
}

// An independent check against the actual scatter at the fixed point.
// Each anchor is an ordinary coordinate. Adding its labels back is the
// inverse of the subtraction in the scatter, with no new free words.
pub(in crate::recursive::whole) fn verify_layout(occupied: usize) -> Result<()> {
    ensure!(
        (FIRST - BELOW..=STOP - 456).contains(&occupied),
        "class cutoff"
    );
    let cut = occupied + BELOW;
    let mut present = vec![false; LEN];
    for (j, anchor) in indices(occupied)? {
        ensure!(!present[j] && allowed(j, cut), "class or label position");
        present[j] = true;
        if let Some(k) = anchor {
            ensure!(
                k != j && present[k] && (983_778..983_780).contains(&k),
                "anchor position"
            );
        }
    }
    for j in (shift::START..shift::START + 29).chain(PAD..PAD + 8) {
        ensure!(!present[j], "reserved position");
        present[j] = true;
    }
    ensure!(
        present
            .iter()
            .enumerate()
            .all(|(j, &x)| x == allowed(j, cut)),
        "support coverage"
    );
    ensure!(present.iter().filter(|&&x| x).count() == occupied + 456 + 37);
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Rule {
    pub(super) occupied: usize,
    pub(super) t: Q,
    pub(super) eta: Q,
}

impl Rule {
    // Decompose [0,m) into dyadic subtrees read from high to low. This
    // reader has neither the streaming prover table nor the circuit scan.
    pub(super) fn project(self, b: &[Q; BITS], [lo, hi]: [Q; 2]) -> Q {
        let mut t = self.t;
        let mut whole = [Q::ONE; BITS + 1];
        let upper: [Q; BITS] = from_fn(|i| {
            let d = b[i] * t;
            whole[i + 1] = whole[i] * (Q::ONE - b[i] + d);
            t *= t;
            d
        });
        let prefix = |m: usize| {
            if m == LEN {
                return whole[BITS];
            }
            let mut path = Q::ONE;
            let mut total = Q::ZERO;
            for i in (0..BITS).rev() {
                let low = Q::ONE - b[i];
                if m >> i & 1 == 1 {
                    total += path * low * whole[i];
                    path *= upper[i];
                } else {
                    path *= low;
                }
            }
            total
        };
        let mut gaps = whole[BITS] - prefix(self.occupied + BELOW);
        for (a, z) in RUNS {
            gaps -= prefix(z) - prefix(a);
        }
        let delta = |j: usize| {
            b.iter()
                .enumerate()
                .map(|(i, &x)| if j >> i & 1 == 1 { x } else { Q::ONE - x })
                .product::<Q>()
        };
        let head = t * self.t;
        let y = gaps - head * delta(PAD);
        let u = head * delta(0);
        let v = t * delta(LEN - 1);
        self.eta * ((Q::ONE - hi) * (Q::ONE - lo) * y + hi * ((Q::ONE - lo) * u + lo * v))
    }

    // Derive the new weight at each streamed source position. Keep
    // the two endpoint terms separate from the early zero positions.
    pub(super) fn adjust(self, j: usize, power: Q, last: Q, w: &mut [Q; 4]) {
        if !allowed(j, self.occupied + BELOW) {
            w[0] += power;
        }
        if j == PAD {
            w[0] -= last * self.t;
        }
        if j == 0 {
            w[2] += last * self.t;
        }
        if j == LEN - 1 {
            w[3] += last;
        }
    }
}

// Evaluate a bounded prefix by adding one high bit at each step.
// For the moving endpoint, selectors come from the layout itself.
// Constant endpoints can skip the zero initial portion of the scan.
pub(super) fn prefix(b: &mut B, data: &[[Wide; 3]; BITS], end: usize, moving: bool) -> Wide {
    let zero = b.zero_extension();
    let mut acc = Wide(zero, zero);
    let start = if moving {
        0
    } else {
        end.trailing_zeros() as usize
    };
    for (i, &[left, right, skip]) in data.iter().enumerate().skip(start) {
        let bit = (end >> i) & 1;
        if moving {
            // Wire each bit to a constant without specializing the gate
            // pattern to the Hamming weight of the previous pass's count.
            let value = b.constant(F::from_canonical_usize(bit));
            let fixed = b.add_virtual_target();
            b.connect(fixed, value);
            let select = b.convert_to_ext(fixed);
            let branch = right.minus(b, left).mac(b, select, left);
            let offset = skip.scale(b, select);
            acc = acc.mul(b, branch).plus(b, offset);
        } else if bit == 0 {
            acc = acc.mul(b, left);
        } else {
            acc = acc.mul(b, right).plus(b, skip);
        }
    }
    acc
}

pub(super) fn constrain(
    b: &mut B,
    occupied: usize,
    t: Wide,
    eta: Wide,
    at: &[Wide; BITS],
    [lo, hi]: [Wide; 2],
) -> Wide {
    let zero = b.zero_extension();
    let unit = Wide(b.one_extension(), zero);
    let mut full = unit;
    let mut step = t;
    let mut at_zero = unit;
    let mut at_last = unit;
    let mut at_pad = unit;
    let data = from_fn(|i| {
        let left = unit.minus(b, at[i]);
        let right = step.mul(b, at[i]);
        let skip = full.mul(b, left);
        let both = left.plus(b, right);
        full = full.mul(b, both);
        step = step.mul(b, step);
        at_zero = at_zero.mul(b, left);
        at_last = at_last.mul(b, at[i]);
        at_pad = at_pad.mul(b, if PAD >> i & 1 == 0 { left } else { at[i] });
        [left, right, skip]
    });
    let occupied_prefix = prefix(b, &data, occupied + BELOW, true);
    let mut gaps = full.minus(b, occupied_prefix);
    for (a, z) in RUNS {
        let start = prefix(b, &data, a, false);
        let end = if z == LEN {
            full
        } else {
            prefix(b, &data, z, false)
        };
        let live = end.minus(b, start);
        gaps = gaps.minus(b, live);
    }
    let head = step.mul(b, t);
    let pad = at_pad.mul(b, head);
    let early = gaps.minus(b, pad);
    let low = unit.minus(b, lo);
    let bottom = unit.minus(b, hi);
    let y = early.mul(b, low).mul(b, bottom);
    let u = at_zero.mul(b, head).mul(b, low);
    let v = at_last.mul(b, step).mul(b, lo);
    let late = u.plus(b, v).mul(b, hi);
    y.plus(b, late).mul(b, eta)
}

#[test]
fn support_matches_scatter_and_both_endpoints() -> Result<()> {
    for cut in [FIRST, FIRST + 1, 467_147, STOP - 456 + BELOW] {
        verify_layout(cut - BELOW)?;
    }
    ensure!(verify_layout(FIRST - BELOW - 1).is_err());
    ensure!(verify_layout(STOP - 456 + 1).is_err());
    let rule = Rule {
        occupied: 467_075,
        t: scalar(3),
        eta: scalar(4),
    };
    let last = rule.eta * rule.t.exp_u64(LEN as u64);
    let mut total = Q::ZERO;
    for (j, block, sign) in [(0, 2, 1), (PAD, 0, -1), (LEN - 1, 3, 1)] {
        let mut w = [Q::ZERO; 4];
        rule.adjust(j, rule.eta * rule.t.exp_u64(j as u64), last, &mut w);
        let want = if block == 3 {
            last
        } else if sign == 1 {
            last * rule.t
        } else {
            -last * rule.t
        };
        ensure!(w[block] == want && want != Q::ZERO);
        if block != 3 {
            total += w[block];
        }
    }
    ensure!(total == Q::ZERO);
    Ok(())
}

#[test]
fn interval_scan_matches_the_stream_and_reader() -> Result<()> {
    use plonky2::iop::witness::WitnessWrite;
    let occupied = 467_075;
    let mut b = crate::recursive::builder(2);
    let mut slot = || {
        Wide(
            b.add_virtual_extension_target(),
            b.add_virtual_extension_target(),
        )
    };
    let t = slot();
    let eta = slot();
    let at = from_fn(|_| slot());
    let high = from_fn(|_| slot());
    let w = constrain(&mut b, occupied, t, eta, &at, high);
    let mut out = Vec::new();
    w.push(&mut out);
    let data = b.build::<Config>();
    let verify = |rule: Rule, point: [Q; BITS], block: [Q; 2], expected: Q| -> Result<()> {
        let mut pw = PartialWitness::new();
        for (v, x) in [t, eta]
            .iter()
            .chain(&at)
            .chain(&high)
            .zip([rule.t, rule.eta].into_iter().chain(point).chain(block))
        {
            let [a, c] = pair(x);
            pw.set_extension_target(v.0, a)?;
            pw.set_extension_target(v.1, c)?;
        }
        let result = generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
        ensure!(rule.project(&point, block) == expected);
        ensure!(result.get_targets(&out) == expected.0);
        Ok(())
    };
    let r = Rule {
        occupied,
        t: scalar(5),
        eta: scalar(6),
    };
    let last = r.eta * r.t.exp_u64(LEN as u64);
    for j in RUNS
        .into_iter()
        .flat_map(|(a, z)| [a - 1, a, z - 1, z % LEN])
        .chain([0, occupied + BELOW - 1, occupied + BELOW, LEN - 1])
    {
        let point = from_fn(|i| Q::from(F::from_canonical_usize((j >> i) & 1)));
        let mut w = [Q::ZERO; 4];
        r.adjust(j, r.eta * r.t.exp_u64(j as u64), last, &mut w);
        for (id, v) in w.into_iter().enumerate() {
            let block = from_fn(|i| Q::from(F::from_canonical_usize((id >> i) & 1)));
            verify(r, point, block, v)?;
        }
    }
    let point = from_fn(|i| scalar(i + 2));
    let high = [scalar(23), scalar(24)];
    for (t, eta) in [
        (Q::ZERO, Q::ONE),
        (Q::ONE, Q::ONE),
        (r.t, Q::ZERO),
        (r.t, r.eta),
    ] {
        let rule = Rule { occupied, t, eta };
        verify(rule, point, high, rule.project(&point, high))?;
    }
    Ok(())
}
