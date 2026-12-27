//! Differential checks on arbitrary field assignments. No wallet proof
//! or accepting route is constructed by these tests.
use super::*;
use crate::{B, suite};
use circuit::Transcript;
use plonky2::iop::witness::WitnessWrite;

fn query(rng: &mut ChaCha20Rng) -> (Query<E>, fold::Claim<E>) {
    let mut next = || E::sample(rng);
    let q = Query {
        coins: Coins {
            theta: next(),
            address: from_fn(|_| next()),
        },
        point: from_fn(|_| next()),
        u: [next(), next()],
        mix: from_fn(|_| next()),
        answer: next(),
    };
    let f = fold::Claim {
        degree: from_fn(|_| next()),
        axes: from_fn(|_| next()),
        weights: from_fn(|_| next()),
        value: next(),
    };
    (q, f)
}

fn chi(x: &[E], j: usize) -> E {
    x.iter()
        .enumerate()
        .map(|(i, &r)| if j >> i & 1 == 0 { E::ONE - r } else { r })
        .product()
}

// Use the original traversal in forward order. The caller supplies all
// four power words independently, including arithmetically invalid pages.
fn forward(q: &Query<E>, c: usize, j: usize, s: [F; 12], p: &Page) -> (E, [F; 12]) {
    let mut out = E::ZERO;
    let t = q.coins.theta;
    let t2 = t * t;
    let t3 = t * t2;
    let dest = tree::walk(s, |i, x| {
        let row = (c * SIZE + j) * 64 + i / 2;
        let eq = chi(&q.coins.address, 2 * row + i % 2);
        let [u, v, w, z] = p[i].map(E::from);
        let x = E::from(x);
        let a = eq * (t2 * x + t * u + v);
        let b = (t3 + t3) * x - t * v + w;
        let h = eq * ((t3 + t3) * t2 * u + (t2 + t2) * t2 * v + t3 * w + z);
        out += chi(&q.point, row) * (q.mix[i % 2] * a + q.u[i % 2] * b - h);
        p[i][3]
    });
    (out, dest)
}
#[test]
fn active_and_inactive_columns_are_disjoint() {
    let mut seen = [[false; 4]; BOXES];
    for i in 0..2 * CORE {
        let (b, j) = slot(i);
        assert!(!std::mem::replace(&mut seen[b][j], true));
    }
    for (i, row) in seen.iter().enumerate() {
        assert_eq!(*row, [true, true, true, i < LAST]);
    }
    assert_eq!(tree::TRACE_BYTES / 8 + 136 + 16, 60_095_986_448);
    assert_eq!(2 * tree::PERMUTATIONS + 46, 251_658_280);
    assert_eq!(1816 - RAW - COST, 552);
}

#[test]
fn raw_query_matches_every_forward_edge() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([37; 32]);
    let (q, f) = query(&mut rng);
    let row: [E; BITS_ROW] = from_fn(|_| E::sample(&mut rng));
    let read = Readout { row: &row, q: &f };
    let plan = Plan::new(&q, &read);
    let zero = [[F::ZERO; 4]; BOXES];
    let blank = [F::ZERO; 12];

    // Compute the public affine offset independently by summing weights
    // over rectangular blocks. This also covers all unused heap indices.
    let mut offset = E::ZERO;
    for c in 0..15 {
        let mut state = blank;
        if let Some(i) = [0, 5, 7].into_iter().position(|k| k == c) {
            state[8] = F::from_canonical_usize([41, 12, 34][i]);
        }
        let mut sum = [E::ZERO; 2];
        for (k, total) in sum.iter_mut().enumerate() {
            let a: E = plan.route.low.iter().map(|x| x[k]).sum();
            let b: E = plan.route.high[c * 2048..(c + 1) * 2048]
                .iter()
                .map(|x| x[k])
                .sum();
            *total = a * b;
            if c >= 12 {
                *total -= plan.route.weights(c, 0)[k];
            }
        }
        let mut dx = E::ZERO;
        tree::walk(state, |i, x| {
            let t = q.coins.theta;
            dx += scale(
                chi(&q.point[..6], i / 2)
                    * t
                    * t
                    * (sum[0] * chi(&q.coins.address[..7], i) * q.mix[i % 2]
                        + sum[1] * E::TWO * t * q.u[i % 2]),
                x,
            );
            F::ZERO
        });
        offset += dx;
    }
    assert_eq!(offset, plan.route.offset);
    let mut total = Acc::ZERO;
    let mut expected = E::ZERO;
    for c in 0..15 {
        let phase = if c < 5 {
            1
        } else if c < 7 {
            2
        } else {
            3
        };
        let len = WIDTHS[phase] + SALT;
        let start = (c - tree::CLASSES[phase - 1]) * 8;
        for j in [
            0,
            1,
            2,
            3,
            71,
            111,
            112,
            4095,
            4096,
            SIZE / 2 - 1,
            SIZE / 2,
            SIZE - 1,
        ] {
            if c >= 12 && j == 0 {
                continue;
            }
            let raw: [F; 40] = from_fn(|_| F::sample(&mut rng));
            let p: Page = from_fn(|_| from_fn(|_| F::sample(&mut rng)));
            let kernel = E::sample(&mut rng);
            let mut s = blank;
            let words = if c < 12 {
                let r = &raw[start..(start + 8).min(len)];
                s[..r.len()].copy_from_slice(r);
                let mut original = [F::ZERO; 40];
                original[start..start + r.len()].copy_from_slice(r);
                expected += q.mix[14] * read.eval(phase, j, &original, kernel);
                r
            } else {
                &[]
            };
            let (v, dest) = forward(&q, c, j, s, &p);
            let mut change = v - forward(&q, c, j, blank, &zero).0;
            if c >= 12 && j == 1 {
                change += inner(&q.mix[2 + 4 * (c - 12)..6 + 4 * (c - 12)], &dest[..4]);
            } else {
                let (next, pos, state) = if c < 12 && start + 8 < len {
                    let mut state = dest;
                    state[..(len - start - 8).min(8)].fill(F::ZERO);
                    (c + 1, j, state)
                } else {
                    let mut state = blank;
                    state[4 * (j % 2)..4 * (j % 2) + 4].copy_from_slice(&dest[..4]);
                    if c < 12 {
                        (11 + phase, (SIZE + j) / 2, state)
                    } else {
                        (c, j / 2, state)
                    }
                };
                change +=
                    forward(&q, next, pos, state, &zero).0 - forward(&q, next, pos, blank, &zero).0;
            }
            expected += change;
            let mut part = Acc::ZERO;
            plan.page(
                &mut part,
                &Index {
                    class: c,
                    j,
                    raw: words,
                    kernel,
                },
                &p,
            );
            total.merge(part);
            assert_eq!(total.diagonal(K), expected, "class={c} index={j}");
        }
    }
    Ok(())
}

#[test]
fn dense_replay_singles_out_each_mask_and_checks_all_rounds() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([84; 32]);
    let (mut q, f) = query(&mut rng);
    let read = Readout {
        row: &[E::ONE; BITS_ROW],
        q: &f,
    };
    let mut blind = Blind::fresh()?;
    let stored = blind.cross;
    let raw: [F; 8] = from_fn(|_| F::sample(&mut rng));
    let id = Index {
        class: 0,
        j: 122,
        raw: &raw,
        kernel: E::sample(&mut rng),
    };
    let page: Page = from_fn(|_| from_fn(|_| F::sample(&mut rng)));
    let plan = Plan::new(&q, &read);
    let mut matrix = Acc::ZERO;
    plan.extra(&mut matrix, &blind);
    let pad = scalar(&blind.pad, &q.mix[..2]) * q.point.into_iter().product::<E>();
    assert_eq!(matrix.diagonal(K), blind.mask_at(&q.point) + pad);
    plan.page(&mut matrix, &id, &page);
    let seal = blind.commit(&[0; 48]);
    let fs = Fs::new();
    let start = matrix.diagonal(K);
    let tape = matrix.messages(&fs, start)?;
    assert!(matrix.messages(&fs, start + E::ONE).is_err());
    let mut branch = fs.clone();
    begin(&mut branch, start);
    let mut product = E::ONE;
    for (i, &pair) in tape.as_chunks::<2>().0.iter().enumerate() {
        for j in 0..2 {
            blind.cross = stored;
            blind.cross[i][j] += E::ONE;
            assert_ne!(seal, blind.commit(&[0; 48]));
            let mut changed = Acc::ZERO;
            plan.extra(&mut changed, &blind);
            plan.page(&mut changed, &id, &page);
            let new = changed.messages(&fs, start)?;
            assert_eq!(&tape[..2 * i], &new[..2 * i]);
            assert_eq!(new[2 * i + j] - tape[2 * i + j], product);
            assert_eq!(new[2 * i + 1 - j], tape[2 * i + 1 - j]);
        }
        product *= transcript::challenge(&mut branch, pair);
    }
    blind.cross = stored;
    q.answer = start + plan.route.offset;
    let mut plan = Plan::new(&q, &read);
    let value = plan.fold(&fs, &matrix)?;
    let mut direct = Acc::ZERO;
    plan.page(&mut direct, &id, &page);
    plan.extra(&mut direct, &blind);
    assert_eq!(direct.single, value);
    assert_eq!(direct.rows, 48);
    for i in 0..SENT {
        let mut changed = tape;
        changed[i] += E::ONE;
        let got = reduce(&mut fs.clone(), start, &changed)?;
        assert_ne!(got.value, value);
    }
    Ok(())
}

#[test]
fn replay_on_both_parent_slots() -> Result<()> {
    let mut b = B::new(suite::config());
    let mut pw = PartialWitness::new();
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    let mut rng = ChaCha20Rng::from_seed([33; 32]);
    for len in [13, 17] {
        let mut native = Fs::new();
        let mut symbolic = Transcript::new(&mut b);
        let prefix = (0..len).map(|_| F::sample(&mut rng)).collect::<Vec<_>>();
        let pre = b.add_virtual_targets(len);
        pw.set_target_arr(&pre, &prefix)?;
        native.observe_elements(&prefix);
        symbolic.observe_elements(&pre);
        let tape: [E; SENT] = from_fn(|_| E::sample(&mut rng));
        let start = E::sample(&mut rng);
        assert!(reduce(&mut native.clone(), start, &tape[1..]).is_err());
        assert!(reduce(&mut native.clone(), start, &[E::ZERO; SENT + 1]).is_err());
        let n = reduce(&mut native, start, &tape)?;
        let words = b.add_virtual_extension_targets(SENT + 1);
        pw.set_extension_target(words[0], start)?;
        pw.set_extension_targets(&words[1..], &tape)?;
        let a = reduce(
            &mut linear::Recursive(&mut b, &mut symbolic),
            words[0],
            &words[1..],
        )?;
        actual.extend(a.left);
        actual.extend(a.right);
        actual.push(a.value);
        expected.extend(n.left);
        expected.extend(n.right);
        expected.push(n.value);
        actual.extend(symbolic.get_n_extension_challenges(&mut b, 4));
        expected.extend(native.get_n_extension_challenges::<2>(4));
    }
    let gates = b.num_gates();
    let data = b.build_with_options::<suite::Config>(false);
    let w = generate_partial_witness(pw, &data.prover_only, &data.common)?;
    assert_eq!(actual.len(), 74);
    assert_eq!(w.get_extension_targets(&actual), expected);
    eprintln!(
        "rank_arithmetic=ok slots=2 matched=74 gates={gates} includes_offset=false includes_authentication=false"
    );
    Ok(())
}
