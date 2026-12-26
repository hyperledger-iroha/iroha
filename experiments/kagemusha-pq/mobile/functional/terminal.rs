//! Single transposed functional at two points on the real packed Send.
//! An auxiliary measurement. It never authorizes money or replaces PLONK.
//! TODO: replace the per-query source and FRI openings. Establish adaptive
//! hiding and a knowledge argument before using this for any new relation.
use super::*;
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use std::sync::OnceLock;

const MESSAGES: usize = 15;
const TOTAL: usize = 2 * (MESSAGES + 7) + QUERIES * (GROUPS + 3 * SALT + 4 * BITS * 4) + fri::WORDS;
const LIMIT: usize = TOTAL * 8 + 256;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::FunctionalV1")]
struct Frame {
    version: u8,
    words: Vec<u8>,
}

static EXPORT: OnceLock<Vec<u8>> = OnceLock::new();
static IMPORT: OnceLock<Statement> = OnceLock::new();

pub(super) fn selected(pi: &[F]) -> bool {
    use crate::relation::{OP, SEND, SLOT};
    pi[SLOT] == F::ZERO && pi[OP] == F::from_canonical_u32(SEND) && pi[SLOT + 1] == F::TWO
}

#[derive(Clone)]
pub(super) struct Statement {
    roots: [Digest; 4],
    z: E,
    w: [E; 128],
    sum: E,
    fs: Fs,
    targets: [E; 10],
}

pub(super) fn statement(
    mut prefix: Fs,
    common: &Common,
    z: E,
    roots: [Digest; 4],
    y: &[E],
) -> Result<Statement> {
    // Obtain the public functional from the separately validated control.
    // The terminal verifier below never receives its private coefficients
    // or the list of raw claims. The control still transports the latter.
    let raw = FriOpenings {
        batches: vec![
            FriOpeningBatch {
                values: y[..126].to_vec(),
            },
            FriOpeningBatch {
                values: y[126..128].to_vec(),
            },
        ],
    };
    prefix.observe_extension_elements::<2>(y);
    let plan = tensor::bind(&mut prefix, common, z, &raw)?;
    let targets = plan.values();
    let mut fs = Fs::new();
    for &b in b"KP/SCALAR-RESIDUE/1" {
        fs.observe_element(F::from_canonical_u8(b));
    }
    for root in roots {
        fs.observe_hash::<H>(root);
    }
    fs.observe_extension_elements::<2>(&[z, shifted(z)]);
    for (i, v) in targets.iter().enumerate() {
        let (batch, start, row) = plan.functional(i);
        for n in [i, batch, start, row.len()] {
            fs.observe_element(F::from_canonical_usize(n));
        }
        fs.observe_extension_elements::<2>(row);
        fs.observe_extension_elements::<2>(&[*v]);
    }
    let (w, sum) = padding::seed(&mut fs, &plan)?;
    Ok(Statement {
        roots,
        z,
        w,
        sum,
        fs,
        targets,
    })
}

pub(super) fn register(stmt: Statement) -> Result<()> {
    let actual = IMPORT.get_or_init(|| stmt.clone());
    ensure!(
        actual.roots == stmt.roots
            && actual.z == stmt.z
            && actual.w == stmt.w
            && actual.sum == stmt.sum
            && actual.targets == stmt.targets,
        "different Send"
    );
    Ok(())
}

pub(crate) fn export() -> Result<&'static [u8]> {
    Ok(EXPORT.get().context("missing functional capture")?)
}

pub(crate) fn check(bytes: &[u8]) -> Result<()> {
    verify(IMPORT.get().context("missing verified first Send")?, bytes)
}

// S(X)=sum A_j(X)*B_j(X). Divide S directly, independent of the
// original prover's individual lane claims and quotient-polynomial array.
fn divide(mut p: Vec<E>, z: E) -> (Vec<E>, [E; 4]) {
    for i in (4..p.len()).rev() {
        let c = p[i];
        p[i - 4] += z * c;
    }
    let remainder = p[..4].try_into().unwrap();
    (p.split_off(4), remainder)
}

fn weights(r: &[E; 8]) -> [[E; 4]; GROUPS + 1] {
    let mut beta = [E::ONE; 128];
    for (i, b) in beta.iter_mut().enumerate() {
        for (j, &s) in r[1..].iter().enumerate() {
            *b *= if i >> j & 1 == 0 { E::ONE - s } else { s };
        }
    }
    std::array::from_fn(|i| {
        let next = i == GROUPS;
        let group = if next { Z } else { i };
        std::array::from_fn(|k| {
            let lane = lanes(group)[3 - k];
            match slot(lane, next) {
                Some(n @ 0..128) => (E::ONE - r[0]) * beta[n],
                Some(n @ 128..164) => r[0] * beta[padding::index(n - 128)],
                _ => E::ZERO,
            }
        })
    })
}

fn polynomial(row: &[E], x: E) -> E {
    row.iter().rev().fold(E::ZERO, |v, &a| v * x + a)
}

fn challenge(fs: &mut Fs, rem: &[[E; 4]; 2]) -> Result<(Vec<E>, E)> {
    fs.observe_extension_elements::<2>(rem.as_flattened());
    let guard = fs.get_n_extension_challenges::<2>(GROUPS);
    let factor = fs.get_extension_challenge::<2>();
    let [a, b] = [guard[40].0, guard[41].0];
    ensure!(
        a[0] * b[1] != a[1] * b[0] && guard.iter().all(|&g| g != E::ZERO) && factor.0[1] != F::ZERO
    );
    Ok((guard, factor))
}

fn encode(words: &[F]) -> Result<Vec<u8>> {
    ensure!(words.len() == TOTAL);
    let words = words
        .iter()
        .flat_map(|x| x.to_canonical_u64().to_le_bytes())
        .collect();
    let bytes = norito::encode_canonical(&Frame { version: 1, words })?;
    ensure!(bytes.len() <= LIMIT);
    Ok(bytes)
}

pub(super) fn prove(stmt: Statement, panels: [&Panel; 4], y: &[E]) -> Result<()> {
    ensure!(panels.map(Panel::root) == stmt.roots);
    let mut fs = stmt.fs.clone();
    let mut transcript = fs.clone();
    let g = padding::messages(stmt.w, y[..128].try_into()?, &y[128..164], |_, s| {
        transcript.observe_extension_elements::<2>(s);
        transcript.get_extension_challenge::<2>()
    });
    let (r, value) = padding::terminal(&mut fs, stmt.w, stmt.sum, &g)?;
    let mult = weights(&r);
    let polys = panels
        .iter()
        .flat_map(|p| p.polynomials.iter())
        .collect::<Vec<_>>();
    let mut q = Vec::with_capacity(2);
    let mut rem = [[E::ZERO; 4]; 2];
    for (i, range) in [(0, 0..GROUPS), (1, GROUPS..GROUPS + 1)] {
        let mut p = vec![E::ZERO; D + 3];
        for j in range {
            let a = polys[if i == 0 { j } else { Z }];
            for (k, &v) in mult[j].iter().enumerate() {
                for (u, &b) in p[k..k + D].iter_mut().zip(a) {
                    *u += v * E::from(b);
                }
            }
        }
        let (quotient, low) = divide(p, if i == 0 { stmt.z } else { shifted(stmt.z) });
        q.push(quotient);
        rem[i] = low;
    }
    ensure!(rem[0][3] + rem[1][3] == value, "third coefficient");
    let (guard, factor) = challenge(&mut fs, &rem)?;
    let mut coeff = vec![E::ZERO; D];
    coeff.par_iter_mut().enumerate().for_each(|(i, v)| {
        for (a, &g) in polys.iter().zip(&guard) {
            *v += E::from(a[i]) * g;
        }
        if i < D - 1 {
            *v += q[0][i] + factor * q[1][i];
        }
    });
    let (tail, indices) = fri::prove(coeff, &mut fs)?;
    let mut out = Vec::with_capacity(TOTAL);
    for x in g.iter().chain(&rem.as_flattened()[..7]) {
        out.extend(x.0);
    }
    let all = indices
        .par_iter()
        .map(|&i| -> Result<Vec<F>> {
            let mut data = vec![];
            for p in panels {
                let leaf = p.open(i)?;
                data.extend(leaf.row);
                for d in leaf.siblings {
                    data.extend(d.elements);
                }
            }
            Ok(data)
        })
        .collect::<Result<Vec<_>>>()?;
    out.extend(all.into_iter().flatten());
    out.extend(tail.words().into_iter().map(F::from_canonical_u64));
    let bytes = encode(&out)?;
    verify(&stmt, &bytes)?;
    // Round, correction, leaf, path and final FRI word. Reframe canonically
    // so these are arithmetic and authentication checks, not just CRC checks.
    for index in [0, 14, 30, 42, 44, 44 + WIDTHS[0], TOTAL - 1] {
        out[index] += F::ONE;
        ensure!(
            verify(&stmt, &encode(&out)?).is_err(),
            "accepted altered functional opening"
        );
        out[index] -= F::ONE;
    }
    ensure!(verify(&stmt, &bytes[..bytes.len() - 1]).is_err());
    println!(
        "functional_opening={} messages=240 residues=112 changed_fields_rejected=7 truncated_rejected=true",
        bytes.len()
    );
    EXPORT
        .set(bytes)
        .map_err(|_| anyhow::anyhow!("repeated Send capture"))?;
    Ok(())
}

fn verify(stmt: &Statement, bytes: &[u8]) -> Result<()> {
    ensure!((TOTAL * 8..=LIMIT).contains(&bytes.len()));
    let frame: Frame = norito::decode_canonical_with_limits(
        bytes,
        DecodeLimits::new(LIMIT, LIMIT, LIMIT, 4 * LIMIT, 6),
    )?;
    ensure!(frame.version == 1 && frame.words.len() == 8 * TOTAL);
    let words = frame
        .words
        .as_chunks::<8>()
        .0
        .iter()
        .copied()
        .map(u64::from_le_bytes)
        .collect::<Vec<_>>();
    ensure!(words.iter().all(|&x| x < F::ORDER));
    ensure!(norito::encode_canonical(&frame)? == bytes);
    let mut it = words[..TOTAL - fri::WORDS]
        .iter()
        .copied()
        .map(F::from_canonical_u64);
    let mut read = || QuadraticExtension([it.next().unwrap(), it.next().unwrap()]);
    let g = std::array::from_fn(|_| read());
    let mut fs = stmt.fs.clone();
    let (r, value) = padding::terminal(&mut fs, stmt.w, stmt.sum, &g)?;
    let mult = weights(&r);
    let mut rem = [[E::ZERO; 4]; 2];
    for x in &mut rem.as_flattened_mut()[..7] {
        *x = read();
    }
    rem[1][3] = value - rem[0][3];
    let (guard, factor) = challenge(&mut fs, &rem)?;
    let tail = fri::Tail::read(&words[TOTAL - fri::WORDS..])?;
    let expected = fri::verify(&tail, &mut fs)?;
    ensure!(expected.len() == QUERIES);
    for (i, want) in expected {
        let mut row = Vec::with_capacity(GROUPS);
        for (j, &root) in stmt.roots.iter().enumerate() {
            let count = WIDTHS[j] + if j == 0 { 0 } else { SALT };
            let data = it.by_ref().take(count).collect::<Vec<_>>();
            ensure!(data.len() == count);
            row.extend(data[..WIDTHS[j]].iter().copied().map(E::from));
            let siblings = (0..BITS)
                .map(|_| Digest {
                    elements: std::array::from_fn(|_| it.next().unwrap()),
                })
                .collect();
            verify_merkle_proof::<F, H>(data, i, root, &MerkleProof { siblings })?;
        }
        let x = E::from(point(i));
        let t = x.exp_power_of_2(2);
        let linear: E = row.iter().zip(&guard).map(|(&a, &b)| a * b).sum();
        let local: E = row
            .iter()
            .zip(&mult)
            .map(|(&a, p)| a * polynomial(p, x))
            .sum();
        let next = row[Z] * polynomial(&mult[GROUPS], x);
        let u = (local - polynomial(&rem[0], x)) / (t - stmt.z);
        let v = (next - polynomial(&rem[1], x)) / (t - shifted(stmt.z));
        ensure!(
            linear + u + factor * v == want,
            "transposed residue mismatch"
        );
    }
    ensure!(it.len() == 0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(i: usize) -> E {
        QuadraticExtension([
            F::from_canonical_usize(i + 1),
            F::from_canonical_usize(17 * i + 1),
        ])
    }
    #[test]
    fn lane_weights_agree_with_direct_multilinear_evaluation() {
        let r = std::array::from_fn(|i| data(i + 2));
        let multipliers = weights(&r);
        let mut y = [E::ZERO; 165];
        for (k, item) in y.iter_mut().enumerate() {
            *item = data(37 * k);
        }
        let mut expected = y[..128].to_vec();
        for v in &mut expected {
            *v *= E::ONE - r[0];
        }
        for j in 0..36 {
            expected[padding::index(j)] += r[0] * y[128 + j];
        }
        for &v in &r[1..] {
            expected = expected
                .chunks_exact(2)
                .map(|t| t[0] + v * (t[1] - t[0]))
                .collect();
        }
        let mut actual = E::ZERO;
        for (j, row) in multipliers.iter().enumerate() {
            let shifted = j == GROUPS;
            for (k, l) in lanes(if shifted { Z } else { j }).into_iter().enumerate() {
                if let Some(index) = slot(l, shifted) {
                    actual += row[3 - k] * y[index];
                }
            }
        }
        assert_eq!(&expected, [actual].as_slice());
    }
    #[test]
    fn product_remainder_and_division_cover_the_top_power() {
        let z = data(4);
        let b = [data(5), data(3), data(7), data(9)];
        let a = (0..D).map(data).collect::<Vec<_>>();
        let mut p = vec![E::ZERO; D + 3];
        for (i, &v) in a.iter().enumerate() {
            for j in 0..4 {
                p[i + 3 - j] += v * b[j];
            }
        }
        let (q, low) = divide(p, z);
        assert_eq!(q.len(), D - 1);
        assert_eq!(q[D - 2], a[D - 1] * b[0]);
        let direct = a.chunks_exact(4).rev().fold(E::ZERO, |acc, row| {
            acc * z + row.iter().zip(b).map(|(&x, y)| x * y).sum::<E>()
        });
        assert_eq!(low[3], direct);
        for x in [E::ZERO, E::ONE, data(31)] {
            let value = polynomial(&a, x) * polynomial(&[b[3], b[2], b[1], b[0]], x);
            assert_eq!(
                value,
                polynomial(&low, x) + (x.exp_power_of_2(2) - z) * polynomial(&q, x)
            );
        }
    }
    #[test]
    fn framing_is_exact_and_marker_selects_only_first_outbound() -> Result<()> {
        let mut state = [F::ZERO; crate::relation::WIDTH];
        use crate::relation::{OP, SEND, SLOT};
        assert!(!selected(&state));
        state[SLOT + 1] = F::TWO;
        state[OP] = F::from_canonical_u32(SEND);
        assert!(selected(&state));
        state[SLOT + 1] += F::ONE;
        assert!(!selected(&state));
        assert!(encode(&[F::ONE]).is_err());
        assert_eq!(TOTAL, 15477);
        Ok(())
    }
}
