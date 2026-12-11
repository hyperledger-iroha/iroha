//! The STARK prover.

use rayon::prelude::*;

use crate::air::{BetaPowers, CompiledAir, quotient_log_blowup};
use crate::circuit::{Circuit, Lin, Var};
use crate::field::{Fp, Fp4, GENERATOR, batch_inverse_ext};
use crate::fri::FriCommitment;
use crate::hash::{DIGEST_BYTES, FramedHash, hash};
use crate::merkle::{Digest, MerkleTree};
use crate::ntt::{CosetTransforms, Domain, IntervalExtension, evaluate_with_weights};
use crate::params::Params;
use crate::proof::{Proof, Statement};
use crate::trace::{self, TraceError};
use crate::transcript::Transcript;

/// Proving failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProveError {
    /// Witness generation failed.
    #[error(transparent)]
    Trace(#[from] TraceError),
    /// The statement does not match the supplied states.
    #[error("statement boundary does not match the supplied states")]
    Boundary,
    /// The witness does not satisfy the circuit (a circuit bug).
    #[error("constraint system is not satisfied by the witness")]
    Unsatisfied,
    /// The parameters cannot be used with this circuit.
    #[error(transparent)]
    Parameters(#[from] crate::params::ParamsError),
    /// A field challenge hit a lookup pole or the out-of-domain point hit an evaluation domain.
    #[error("invalid field sample")]
    BadSample,
}

/// Per-call wall and CPU phase timing report on stderr.
struct Phases {
    enabled: bool,
    start: std::time::Instant,
    last: std::time::Instant,
    last_cpu: Option<f64>,
}

#[cfg(unix)]
#[allow(clippy::cast_precision_loss)] // diagnostics only; seconds and nanoseconds are small
fn process_cpu_seconds() -> Option<f64> {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Some((t.tv_nsec as f64).mul_add(1e-9, t.tv_sec as f64))
}

#[cfg(windows)]
#[allow(
    unsafe_code,
    reason = "read the current process CPU counters from Win32"
)]
#[allow(
    clippy::cast_precision_loss,
    reason = "CPU seconds are rounded for display"
)]
fn process_cpu_seconds() -> Option<f64> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };

    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: GetCurrentProcess returns a borrowed pseudo-handle. Each output
    // points to distinct, initialized FILETIME storage for the entire call.
    if unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    } == 0
    {
        return None;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some((ticks(kernel) as f64 + ticks(user) as f64) * 1e-7)
}

impl Phases {
    fn new(enabled: bool) -> Self {
        let now = std::time::Instant::now();
        Self {
            enabled,
            start: now,
            last: now,
            last_cpu: if enabled { process_cpu_seconds() } else { None },
        }
    }

    fn mark(&mut self, phase: &str) {
        if self.enabled {
            let now = std::time::Instant::now();
            let cpu = process_cpu_seconds();
            let elapsed_cpu = cpu.zip(self.last_cpu).map_or_else(
                || "unavailable".to_owned(),
                |(end, start)| format!("{:>7.3} s", end - start),
            );
            eprintln!(
                "  {phase:<28} wall {:>7.3} s  cpu {elapsed_cpu}   (total wall {:>7.3} s)",
                (now - self.last).as_secs_f64(),
                (now - self.start).as_secs_f64()
            );
            self.last = now;
            self.last_cpu = cpu;
        }
    }
}

/// Rows per parallel task when evaluating constraints.
const EVAL_BLOCK: usize = 32;

/// Rows per parallel task when walking a matrix by rows.
const ROW_BLOCK: usize = 64;

/// A committed matrix: low-degree extensions (coset-major per column) and its row tree.
struct Committed {
    /// Execution backend reported by the optional phase timer.
    backend: &'static str,
    /// Each coefficient polynomial is extended once. The map retains the circuit's column order.
    lde: Vec<Vec<Fp>>,
    column_indices: Vec<usize>,
    tree: MerkleTree,
}

/// Pack a tile of canonical field bytes in logical row order. Eight columns at a time
/// write 64 contiguous bytes per row while retaining one contiguous read stream per column.
fn pack_commitment_rows(
    lde: &[Vec<Fp>],
    indices: &[usize],
    base: usize,
    rows: usize,
    tile: &mut [u8],
) {
    let width = indices.len();
    let first_scalar = if rows == ROW_BLOCK && width >= 8 {
        let (groups, _) = indices.as_chunks::<8>();
        for (g, group) in groups.iter().enumerate() {
            let columns: [&[Fp; ROW_BLOCK]; 8] = group.map(|i| {
                lde[i][base..base + ROW_BLOCK]
                    .try_into()
                    .expect("full row tile")
            });
            let start = g * 64;
            for (r, row) in (0..ROW_BLOCK).zip(tile.chunks_exact_mut(width * 8)) {
                let (words, _) = row[start..start + 64].as_chunks_mut::<8>();
                for lane in 0..8 {
                    words[lane] = columns[lane][r].to_le_bytes();
                }
            }
        }
        groups.len() * 8
    } else {
        0
    };
    // Also handles short tiles, narrow matrices and an empty logical row.
    for (c, &index) in indices.iter().enumerate().skip(first_scalar) {
        for (r, value) in lde[index][base..base + rows].iter().enumerate() {
            let offset = (r * width + c) * 8;
            tile[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        }
    }
}

/// Transposes consecutive rows of one quotient coset and appends the successor of the last row.
/// The final block wraps to row zero. Groups of eight columns write adjacent row entries.
fn pack_quotient_rows(columns: &[&[Fp]], start: usize, rows: usize, n: usize, tile: &mut [Fp]) {
    let width = columns.len();
    if width == 0 {
        return;
    }
    let (body, next) = tile.split_at_mut(rows * width);
    let next_row = (start + rows) % n;
    let (groups, remaining) = columns.as_chunks::<8>();
    for (g, group) in groups.iter().enumerate() {
        let offset = 8 * g;
        let sources = group.map(|column| &column[start..start + rows]);
        for (r, row) in body.chunks_exact_mut(width).enumerate() {
            let dest = &mut row[offset..offset + 8];
            for (value, column) in dest.iter_mut().zip(sources.iter()) {
                *value = column[r];
            }
        }
        for (value, column) in next[offset..offset + 8].iter_mut().zip(group) {
            *value = column[next_row];
        }
    }
    for (c, &column) in remaining.iter().enumerate() {
        let offset = groups.len() * 8 + c;
        for (row, &value) in body
            .chunks_exact_mut(width)
            .zip(&column[start..start + rows])
        {
            row[offset] = value;
        }
        next[offset] = column[next_row];
    }
}

/// Find exact duplicates in either evaluation or coefficient form and retain the logical order.
fn distinct_columns(columns: &[Vec<Fp>]) -> (Vec<usize>, Vec<usize>) {
    // Sample four positions to partition candidates, then confirm equality on the full slice.
    let mut unique: Vec<usize> = Vec::new();
    let mut by_sample = std::collections::HashMap::new();
    let mut collisions = std::collections::HashMap::new();
    let column_indices: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let n = column.len();
            let sample = (column[0], column[n / 3], column[2 * (n / 3)], column[n - 1]);
            let first = by_sample.entry(sample).or_insert(unique.len());
            if *first == unique.len() {
                unique.push(index);
                *first
            } else if columns[unique[*first]] == *column {
                *first
            } else {
                *collisions.entry(column.as_slice()).or_insert_with(|| {
                    unique.push(index);
                    unique.len() - 1
                })
            }
        })
        .collect();
    (unique, column_indices)
}

fn commit_columns(
    coefficients: &[Vec<Fp>],
    domain: &Domain,
    cosets: &CosetTransforms,
) -> Committed {
    let (unique, indices) = distinct_columns(coefficients);
    let distinct: Vec<_> = unique.iter().map(|&i| coefficients[i].as_slice()).collect();
    commit_distinct(&distinct, indices, domain, cosets, None)
}

fn commit_main(
    trace: &[Vec<Fp>],
    domain: &Domain,
    cosets: &CosetTransforms,
) -> (Committed, Vec<Vec<Fp>>) {
    // Interpolation is bijective, so equal evaluation vectors share all coefficients and openings.
    let (unique, indices) = distinct_columns(trace);
    let rows: Vec<_> = unique.iter().map(|&i| trace[i].as_slice()).collect();
    let interpolate = || -> Vec<_> {
        rows.par_iter()
            .map(|values| {
                let mut column = values.to_vec();
                domain.inverse(&mut column);
                column
            })
            .collect()
    };
    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    let coefficients = if crate::metal::eligible(domain.size(), rows.len(), indices.len()) {
        rayon::join(interpolate, crate::metal::prepare).0
    } else {
        interpolate()
    };
    #[cfg(not(all(feature = "metal", target_os = "macos", target_arch = "aarch64")))]
    let coefficients = interpolate();
    let distinct: Vec<_> = coefficients.iter().map(Vec::as_slice).collect();
    (
        commit_distinct(&distinct, indices, domain, cosets, Some(&rows)),
        coefficients,
    )
}

fn commit_distinct(
    coefficients: &[&[Fp]],
    column_indices: Vec<usize>,
    domain: &Domain,
    cosets: &CosetTransforms,
    trace: Option<&[&[Fp]]>,
) -> Committed {
    let n = domain.size();
    let blowup = cosets.blowup();
    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    if let Some((lde, leaves)) = crate::metal::commit(coefficients, &column_indices, n, cosets) {
        return Committed {
            backend: "metal",
            lde,
            column_indices,
            tree: MerkleTree::new(leaves),
        };
    }
    let intervals = IntervalExtension::new(domain, cosets);
    let lde: Vec<Vec<Fp>> = coefficients
        .par_iter()
        .enumerate()
        .map(|(index, coeffs)| {
            let mut flat = vec![Fp::ZERO; n * blowup];
            if !trace.is_some_and(|rows| intervals.try_extend(rows[index], &mut flat)) {
                cosets.extend_into(coeffs, &mut flat);
            }
            flat
        })
        .collect();
    drop(intervals);
    let width = column_indices.len();
    let row_bytes = width * size_of::<u64>();
    let mut constant = vec![None; coefficients.len()];
    let prefix: Vec<_> = column_indices
        .iter()
        .map_while(|&i| {
            *constant[i].get_or_insert_with(|| {
                let polynomial = coefficients[i];
                polynomial[1..]
                    .iter()
                    .all(|v| v.is_zero())
                    .then_some(polynomial[0])
            })
        })
        .collect();
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    let leaf_pairs = crate::hash::LeafPairs::new(row_bytes).with_constant_prefix(&prefix);
    // RustCrypto buffers the last block, including when the entire row is constant.
    let scalar_prefix = crate::hash::LeafPrefix::new(row_bytes, prefix.iter().copied());
    let suffix = &column_indices[prefix.len()..];
    let suffix_bytes = suffix.len() * size_of::<u64>();
    let mut digests = vec![[0u8; DIGEST_BYTES]; n * blowup];
    // Output index j + blowup*k is position k in coset j. Each worker owns all cosets for a
    // block of positions. The portable path reuses one row-byte buffer per task.
    digests
        .par_chunks_mut(ROW_BLOCK * blowup)
        .enumerate()
        .for_each_init(Vec::new, |tile, (block, output)| {
            let rows = output.len() / blowup;
            for j in 0..blowup {
                let base = j * n + block * ROW_BLOCK;
                #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                if rows == ROW_BLOCK {
                    let mut leaves = [[0u8; DIGEST_BYTES]; ROW_BLOCK];
                    leaf_pairs.hash_tile(&lde, &column_indices, base, &mut leaves);
                    for (row, leaf) in output.chunks_exact_mut(blowup).zip(leaves) {
                        row[j] = leaf;
                    }
                    continue;
                }
                tile.resize(rows * suffix_bytes, 0);
                pack_commitment_rows(&lde, suffix, base, rows, tile);
                for (r, row) in output.chunks_exact_mut(blowup).enumerate() {
                    row[j] = scalar_prefix.finish(&tile[r * suffix_bytes..(r + 1) * suffix_bytes]);
                }
            }
        });
    Committed {
        backend: "cpu",
        lde,
        column_indices,
        tree: MerkleTree::new(digests),
    }
}

impl Committed {
    fn column(&self, c: usize) -> &[Fp] {
        &self.lde[self.column_indices[c]]
    }

    fn row(&self, index: usize, n: usize, blowup: usize) -> Vec<Fp> {
        let offset = (index % blowup) * n + index / blowup;
        self.column_indices
            .iter()
            .map(|&c| self.lde[c][offset])
            .collect()
    }
}

fn interpolate_columns(columns: &mut [Vec<Fp>], domain: &Domain) {
    columns
        .par_iter_mut()
        .for_each(|column| domain.inverse(column));
}

/// Monomial weights for evaluating all coefficient columns at the same extension point.
fn coefficient_powers(point: Fp4, count: usize) -> Vec<Fp4> {
    std::iter::successors(Some(Fp4::ONE), |power| Some(*power * point))
        .take(count)
        .collect()
}

/// Combines polynomials in coefficient form after the transcript fixes their weights.
fn combine_coefficients(n: usize, mut terms: Vec<(&[Fp], Fp4)>) -> Vec<Fp4> {
    let mut constant = Fp4::ZERO;
    terms.retain(|&(coefficients, weight)| {
        if weight.is_zero() {
            return false;
        }
        if coefficients[1..].iter().all(|v| v.is_zero()) {
            constant += weight.mul_base(coefficients[0]);
            return false;
        }
        true
    });
    const TILE: usize = 128;
    let mut result = vec![Fp4::ZERO; n];
    if !terms.is_empty() {
        result
            .par_chunks_mut(TILE)
            .enumerate()
            .for_each(|(i, chunk)| {
                Fp4::weighted_column_tile::<TILE>(&terms, i * TILE, chunk);
            });
    }
    result[0] += constant;
    result
}

/// Divides a coefficient polynomial by `X - point` in place, returning its remainder.
/// The top coefficient of the result is zero, retaining the trace-domain length for the LDE.
fn divide_by_linear(coefficients: &mut [Fp4], point: Fp4) -> Fp4 {
    let mut carry = Fp4::ZERO;
    for coefficient in coefficients.iter_mut().rev() {
        let next = *coefficient + point * carry;
        *coefficient = carry;
        carry = next;
    }
    carry
}

/// Canonical bytes of the table multiplicities (range values, then fixed-table rows), absorbed before
/// the LogUp challenges.
pub fn encode_multiplicities(multiplicities: &[u64]) -> Vec<u8> {
    multiplicities
        .iter()
        .flat_map(|m| m.to_le_bytes())
        .collect()
}

/// `1/(beta - v)` for every table value `v < 2^bits`.
pub fn table_inverses(beta: Fp4, bits: u32) -> Vec<Fp4> {
    let mut out: Vec<Fp4> = (0..1u64 << bits)
        .map(|v| beta - Fp4::from_base(Fp::new(v)))
        .collect();
    out.par_chunks_mut(1024).for_each(batch_inverse_ext);
    out
}

/// `1/(beta_tables - t)` for every packed fixed-table row `t`, in multiplicity order.
pub fn fixed_table_inverses(beta_tables: Fp4, circuit: &Circuit) -> Vec<Fp4> {
    let mut out: Vec<Fp4> = circuit
        .fixed_table_values()
        .into_iter()
        .map(|t| beta_tables - Fp4::from_base(Fp::new(t)))
        .collect();
    out.par_chunks_mut(1024).for_each(batch_inverse_ext);
    out
}

/// The LogUp challenges: `beta` for the range argument and, only when the circuit has table lookups,
/// `beta_tables` for the table argument (zero otherwise, so table-free transcripts are unchanged).
pub(crate) fn logup_challenges(
    transcript: &mut Transcript,
    circuit: &Circuit,
) -> Option<(Fp4, Fp4)> {
    let beta = transcript.challenge_fp4(b"logup-beta");
    let beta_tables = if circuit.table_lookups.is_empty() {
        Fp4::ZERO
    } else {
        transcript.challenge_fp4(b"logup-beta-tables")
    };
    checked_logup_challenges(circuit, beta, beta_tables)
}

/// Reject poles across the full tables before either dense or sparse inversion.
/// Multiplicity zero does not remove a table entry from the sampling domain.
pub(crate) fn checked_logup_challenges(
    circuit: &Circuit,
    beta: Fp4,
    beta_tables: Fp4,
) -> Option<(Fp4, Fp4)> {
    let base_value = |point: Fp4| {
        let base = point.0[0];
        (point == Fp4::from_base(base)).then_some(base.as_u64())
    };
    let range_len = 1u64 << circuit.range_bits;
    if base_value(beta).is_some_and(|value| value < range_len)
        || base_value(beta_tables).is_some_and(|value| circuit.fixed_row_index(value).is_some())
    {
        return None;
    }
    Some((beta, beta_tables))
}

/// `1/(challenge - t)` for every table entry in multiplicity order: the range values against `beta`,
/// then the fixed-table rows against `beta_tables`.
pub fn all_table_inverses(beta: Fp4, beta_tables: Fp4, circuit: &Circuit) -> Vec<Fp4> {
    let mut out = table_inverses(beta, circuit.range_bits);
    out.extend(fixed_table_inverses(beta_tables, circuit));
    out
}

/// The table side of the LogUp identity: `sum_v m_v / (beta - v)` over the range values plus
/// `sum_t m_t / (beta_tables - t)` over the fixed-table rows, given [`all_table_inverses`].
pub fn table_sum(multiplicities: &[u64], inverses: &[Fp4]) -> Fp4 {
    multiplicities
        .par_iter()
        .zip(inverses)
        .map(|(m, inv)| inv.mul_base(Fp::new(*m)))
        .reduce(|| Fp4::ZERO, |a, b| a + b)
}

/// Linear lookup bound to its original trace columns for a contiguous walk down the rows.
struct WitnessLookup<'a> {
    constant: Fp,
    terms: Vec<(&'a [Fp], Fp)>,
}

impl<'a> WitnessLookup<'a> {
    fn bind(lin: &Lin, main: &'a [Vec<Fp>], public: &'a [Vec<Fp>]) -> Self {
        let terms = lin
            .terms
            .iter()
            .filter_map(|&(var, weight)| {
                let column = match var {
                    Var::Main(i) => main[i as usize].as_slice(),
                    Var::Public(i) => public[i as usize].as_slice(),
                    // Honest lookups only read the current row. The old witness row buffer
                    // assigned zero to every next-row slot.
                    Var::Next(_) => return None,
                };
                Some((column, Fp::from_i64(weight)))
            })
            .collect();
        Self {
            constant: Fp::from_i64(lin.constant),
            terms,
        }
    }

    fn values<'b>(&'b self, start: usize, scratch: &'b mut [Fp]) -> &'b [Fp] {
        let end = start + scratch.len();
        if let [(column, weight)] = self.terms.as_slice()
            && self.constant.is_zero()
            && *weight == Fp::ONE
        {
            return &column[start..end];
        }
        scratch.fill(self.constant);
        for &(column, weight) in &self.terms {
            let items = scratch.iter_mut().zip(&column[start..end]);
            if weight == Fp::ONE {
                for (value, x) in items {
                    *value += *x;
                }
            } else if weight == -Fp::ONE {
                for (value, x) in items {
                    *value -= *x;
                }
            } else {
                for (value, x) in items {
                    *value += *x * weight;
                }
            }
        }
        scratch
    }
}

/// Computes each helper down its own four columns, then sums their row deltas and scans each
/// coordinate of the cyclic accumulator. Range and fixed-table helper groups remain independent.
fn lookup_witness_columns(
    circuit: &Circuit,
    main: &[Vec<Fp>],
    public: &[Vec<Fp>],
    table_inverses: &[Fp4],
    table_per_row: Fp4,
) -> Result<Vec<Vec<Fp>>, ProveError> {
    if !circuit.has_lookups() {
        return Ok(Vec::new());
    }
    let bind = |lookups: &[Lin]| {
        lookups
            .iter()
            .map(|lin| WitnessLookup::bind(lin, main, public))
            .collect::<Vec<_>>()
    };
    let range = bind(&circuit.lookups);
    let fixed = bind(&circuit.table_lookups);
    let per = circuit.lookups_per_helper;
    let groups = range
        .par_chunks(per)
        .map(|forms| (forms, false))
        .chain(fixed.par_chunks(per).map(|forms| (forms, true)));
    let helpers = groups.len();
    let n = circuit.rows();
    let range_size = 1usize << circuit.range_bits;
    let mut columns = vec![vec![Fp::ZERO; n]; 4 * (helpers + 1)];
    let (helper_columns, accumulator) = columns.split_at_mut(4 * helpers);
    helper_columns
        .par_chunks_exact_mut(4)
        .zip(groups)
        .for_each(|(outputs, (forms, is_fixed))| {
            let mut sums = [Fp4::ZERO; ROW_BLOCK];
            let mut values = [Fp::ZERO; ROW_BLOCK];
            for start in (0..n).step_by(ROW_BLOCK) {
                let count = ROW_BLOCK.min(n - start);
                let sums = &mut sums[..count];
                sums.fill(Fp4::ZERO);
                for form in forms {
                    let values = form.values(start, &mut values[..count]);
                    if is_fixed {
                        for (sum, value) in sums.iter_mut().zip(values) {
                            let index = circuit
                                .fixed_row_index(value.as_u64())
                                .expect("table lookup in table");
                            *sum += table_inverses[range_size + index];
                        }
                    } else {
                        for (sum, value) in sums.iter_mut().zip(values) {
                            let index =
                                usize::try_from(value.as_u64()).expect("range lookup in table");
                            *sum += table_inverses[index];
                        }
                    }
                }
                for (c, output) in outputs.iter_mut().enumerate() {
                    for (out, value) in output[start..start + count].iter_mut().zip(sums.iter()) {
                        *out = value.0[c];
                    }
                }
            }
        });
    let closed = accumulator.par_iter_mut().enumerate().all(|(c, output)| {
        output.fill(-table_per_row.0[c]);
        for helper in helper_columns.chunks_exact(4) {
            for (delta, value) in output.iter_mut().zip(&helper[c]) {
                *delta += *value;
            }
        }
        let mut running = Fp::ZERO;
        for cell in output {
            let delta = *cell;
            *cell = running;
            running += delta;
        }
        running.is_zero()
    });
    if !closed {
        return Err(ProveError::Unsatisfied);
    }
    Ok(columns)
}

/// Digest of the public columns, bound into the transcript.
pub fn public_digest(public: &[Vec<i64>]) -> Digest {
    let mut hasher = FramedHash::new(b"public columns");
    hasher.update(&(public.len() as u64).to_le_bytes());
    for column in public {
        hasher.update(&(column.len() as u64).to_le_bytes());
        for value in column {
            hasher.update(&value.to_le_bytes());
        }
    }
    hasher.finalize()
}

/// Circuit identity: framed BLAKE2b-384 of the circuit's canonical description.
pub fn circuit_id(circuit: &Circuit) -> Digest {
    hash(b"circuit id", &[&circuit.canonical_bytes()])
}

/// Starts the transcript shared by prover and verifier.
pub fn initial_transcript(
    circuit: &Circuit,
    params: &Params,
    statement: &Statement,
    public: &[Vec<i64>],
) -> Transcript {
    let mut transcript = Transcript::new(b"iroha_execution_stark blake2b-384 v1");
    transcript.absorb_digest(b"circuit", &circuit_id(circuit));
    let mut p = Vec::new();
    for v in [
        u64::from(params.log_blowup),
        params.queries as u64,
        u64::from(params.fri_log_arity),
        u64::from(params.fri_log_final_degree),
        u64::from(params.grinding_bits),
    ] {
        p.extend_from_slice(&v.to_le_bytes());
    }
    transcript.absorb(b"params", &p);
    transcript.absorb(b"steps", &(statement.steps as u64).to_le_bytes());
    let encode = |values: &[i64]| {
        values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    transcript.absorb(b"initial", &encode(&statement.initial));
    transcript.absorb(b"final", &encode(&statement.final_state));
    transcript.absorb(b"checkpoint", &statement.checkpoint_bytes());
    transcript.absorb(b"binding", &statement.binding);
    transcript.absorb_digest(b"public", &public_digest(public));
    transcript
}

/// The DEEP combination order: main columns, aux base columns, quotient base columns at `z`, then
/// next-referenced main columns and the accumulator's base columns at `w*z`.
pub(crate) struct DeepLayout {
    pub(crate) main: usize,
    pub(crate) aux_ext: usize,
    pub(crate) quotient_ext: usize,
    pub(crate) next_main: Vec<u32>,
    pub(crate) next_aux: bool,
}

impl DeepLayout {
    /// Coefficients for items at `z` (one per extension-valued item) and at `w*z`.
    pub(crate) fn coefficients(&self, gamma: Fp4) -> (Vec<Fp4>, Vec<Fp4>) {
        let at_z = self.main + self.aux_ext + self.quotient_ext;
        let at_wz = self.next_main.len() + usize::from(self.next_aux);
        let mut powers = Vec::with_capacity(at_z + at_wz);
        let mut acc = Fp4::ONE;
        for _ in 0..at_z + at_wz {
            powers.push(acc);
            acc *= gamma;
        }
        let wz = powers.split_off(at_z);
        (powers, wz)
    }
}

/// Basis element `X^c` of the extension.
pub(crate) fn basis(component: usize) -> Fp4 {
    let mut out = Fp4::ZERO;
    out.0[component] = Fp::ONE;
    out
}

/// Recombines four base coordinates into an extension element.
pub(crate) fn from_components(components: &[Fp]) -> Fp4 {
    Fp4([components[0], components[1], components[2], components[3]])
}

/// Proves a statement.
///
/// `public_inputs[c][row]` are the application's public columns for every row; `states[row]` is the register
/// vector before step `row`, for `row in 0..=steps`.
///
/// # Errors
/// Fails on malformed inputs, simulation divergence or an unsatisfied circuit.
pub fn prove(
    circuit: &Circuit,
    params: &Params,
    statement: &Statement,
    public_inputs: &[Vec<i64>],
    states: &[Vec<i64>],
) -> Result<Proof, ProveError> {
    prove_inner(circuit, params, statement, public_inputs, states, false)
}

/// Proves a statement and reports wall and CPU times for its phases to stderr.
///
/// The timing report applies only to this call. Its proof uses the same protocol as [`prove`].
///
/// # Errors
/// Returns the same input and proving errors as [`prove`].
pub fn prove_with_phase_timings(
    circuit: &Circuit,
    params: &Params,
    statement: &Statement,
    public_inputs: &[Vec<i64>],
    states: &[Vec<i64>],
) -> Result<Proof, ProveError> {
    prove_inner(circuit, params, statement, public_inputs, states, true)
}

/// The single-letter names follow the protocol notation: `n` rows, OOD point `z`, `v` the LDE
/// generator, `q` quotient-domain blowups, `j`/`k` coset and position.
#[allow(clippy::many_single_char_names)]
fn prove_inner(
    circuit: &Circuit,
    params: &Params,
    statement: &Statement,
    public_inputs: &[Vec<i64>],
    states: &[Vec<i64>],
    phase_timings: bool,
) -> Result<Proof, ProveError> {
    params.check(circuit)?;
    if states.first() != Some(&statement.initial)
        || states.get(statement.steps) != Some(&statement.final_state)
    {
        return Err(ProveError::Boundary);
    }
    let mut phases = Phases::new(phase_timings);
    if let Some(checkpoint) = &statement.checkpoint
        && states.get(checkpoint.step) != Some(&checkpoint.registers)
    {
        return Err(ProveError::Boundary);
    }
    let public = trace::public_columns(
        circuit,
        statement.steps,
        statement.checkpoint_step(),
        public_inputs,
    )?;
    let main_trace = trace::generate(circuit, &public, statement.steps, states)?;
    let air = CompiledAir::new(
        circuit,
        &statement.initial,
        &statement.final_state,
        &statement.checkpoint_registers(circuit.registers.len()),
    );
    phases.mark("witness");

    let log_n = circuit.log_rows;
    let n = circuit.rows();
    let blowup = 1usize << params.log_blowup;
    let shift = Fp::new(GENERATOR);
    let domain = Domain::new(log_n);
    let cosets = CosetTransforms::new(&domain, blowup, shift);
    let mut transcript = initial_transcript(circuit, params, statement, &public);

    // Main trace.
    // The lookup helpers still need the original evaluations after the main commitment.
    let (main, main_coefficients) = commit_main(&main_trace.columns, &domain, &cosets);
    if phase_timings {
        eprintln!("commitment backend main={}", main.backend);
    }
    transcript.absorb_digest(b"main-root", &main.tree.root());
    phases.mark("main commit (LDE+Merkle)");

    // LogUp: multiplicities are absorbed before the challenges; the verifier sums the table side.
    let has_lookups = circuit.has_lookups();
    if has_lookups {
        transcript.absorb(
            b"multiplicities",
            &encode_multiplicities(&main_trace.multiplicities),
        );
    }
    let mut public_columns: Vec<Vec<Fp>> = public
        .into_iter()
        .map(|column| column.into_iter().map(Fp::from_i64).collect())
        .collect();
    let n_inverse = Fp::new(n as u64).inverse().expect("n != 0");
    let aux_width = air.aux_columns();
    let (beta, beta_tables, table_per_row, mut aux_coefficients) = if has_lookups {
        let (beta, beta_tables) =
            logup_challenges(&mut transcript, circuit).ok_or(ProveError::BadSample)?;
        let table_inverses = all_table_inverses(beta, beta_tables, circuit);
        let table_per_row =
            table_sum(&main_trace.multiplicities, &table_inverses).mul_base(n_inverse);
        let columns = lookup_witness_columns(
            circuit,
            &main_trace.columns,
            &public_columns,
            &table_inverses,
            table_per_row,
        )?;
        (beta, beta_tables, table_per_row, columns)
    } else {
        (Fp4::ZERO, Fp4::ZERO, Fp4::ZERO, Vec::new())
    };
    drop(main_trace.columns);
    debug_assert_eq!(aux_coefficients.len(), 4 * aux_width);
    interpolate_columns(&mut aux_coefficients, &domain);
    phases.mark("logup columns");
    let aux = has_lookups.then(|| commit_columns(&aux_coefficients, &domain, &cosets));
    if let Some(aux) = &aux {
        if phase_timings {
            eprintln!("commitment backend logup={}", aux.backend);
        }
        transcript.absorb_digest(b"aux-root", &aux.tree.root());
    }
    phases.mark("logup commit (LDE+Merkle)");

    // Composition quotients: the low group on a 2n-sized coset domain, LogUp helpers on their own.
    let alpha = transcript.challenge_fp4(b"composition-alpha");
    let mut alphas = Vec::with_capacity(air.total_constraints);
    let mut acc = Fp4::ONE;
    for _ in 0..air.total_constraints {
        alphas.push(acc);
        acc *= alpha;
    }
    let low_plan = air.low_plan(&alphas, table_per_row);
    let shape = air.shape();
    let beta_powers = BetaPowers::new(beta);
    let beta_tables_powers = BetaPowers::new(beta_tables);
    let helper_plan = air.base_helper_plan(&beta_powers, &beta_tables_powers, &alphas);
    let (low_chunks, high_chunks) = (shape.low_chunks(), shape.high_chunks());
    let q_low_log = quotient_log_blowup(shape.low_degree);
    let q_high_log = if high_chunks > 0 {
        quotient_log_blowup(shape.high_degree)
    } else {
        0
    };
    let q_max_log = q_low_log.max(q_high_log);
    let compact_rows = (q_high_log > q_low_log).then(|| helper_plan.compact_rows());
    debug_assert!(1usize << q_max_log <= blowup, "checked by Params::check");
    let v = Fp::two_adic_generator(log_n + params.log_blowup);
    interpolate_columns(&mut public_columns, &domain);
    let public_coefficients = public_columns;
    let last_point = domain.element(n - 1);
    let mut low_values = vec![Fp4::ZERO; n << q_low_log];
    let mut high_values = vec![Fp4::ZERO; if high_chunks > 0 { n << q_high_log } else { 0 }];
    let low_stride = blowup >> q_low_log;
    let high_stride = blowup >> q_high_log;
    for u in 0..1usize << q_max_log {
        let j = u * (blowup >> q_max_log);
        let in_low = j % low_stride == 0;
        let in_high = high_chunks > 0 && j % high_stride == 0;
        let compact = compact_rows.as_ref().filter(|_| !in_low);
        let coset_shift = shift * v.pow(j as u64);
        let public_coset: Vec<Vec<Fp>> = public_coefficients
            .par_iter()
            .enumerate()
            .map(|(index, coeffs)| {
                if compact.is_some_and(|plan| !plan.public_used[index]) {
                    return Vec::new();
                }
                let mut values = vec![Fp::ZERO; n];
                cosets.evaluate_coset_into(j, coeffs, &mut values);
                values
            })
            .collect();
        // x^n - 1 is constant on the coset.
        let zerofier_inverse = (coset_shift.pow(n as u64) - Fp::ONE)
            .inverse()
            .ok_or(ProveError::BadSample)?;
        let full_columns: Vec<&[Fp]> = main
            .column_indices
            .iter()
            .map(|&index| &main.lde[index][j * n..(j + 1) * n])
            .chain(public_coset.iter().map(Vec::as_slice))
            .collect();
        let columns = if let Some(plan) = compact {
            plan.columns.iter().map(|&c| full_columns[c]).collect()
        } else {
            full_columns
        };
        let row_width = columns.len();
        let block_values: Vec<(usize, Vec<Fp4>, Vec<Fp4>)> = (0..n)
            .step_by(EVAL_BLOCK)
            .collect::<Vec<_>>()
            .par_iter()
            .map(|&k0| {
                let rows = EVAL_BLOCK.min(n - k0);
                // Row-major tile of rows k0..=k0+rows (the last one is the "next" of the block's end).
                let mut tile = vec![Fp::ZERO; (rows + 1) * row_width];
                pack_quotient_rows(&columns, k0, rows, n, &mut tile);
                let mut aux_tile = vec![Fp4::ZERO; (rows + 1) * aux_width];
                if let Some(aux) = &aux {
                    for a in 0..aux_width {
                        let parts: [&[Fp]; 4] =
                            std::array::from_fn(|c| &aux.column(4 * a + c)[j * n..(j + 1) * n]);
                        for r in 0..=rows {
                            let k = (k0 + r) & (n - 1);
                            aux_tile[r * aux_width + a] =
                                Fp4([parts[0][k], parts[1][k], parts[2][k], parts[3][k]]);
                        }
                    }
                }
                let mut low = Vec::with_capacity(if in_low { rows } else { 0 });
                let mut high = Vec::with_capacity(if in_high { rows } else { 0 });
                for r in 0..rows {
                    let k = k0 + r;
                    let row = &tile[r * row_width..(r + 2) * row_width];
                    let aux_row = &aux_tile[r * aux_width..(r + 1) * aux_width];
                    if in_low {
                        let accumulator_next = if aux_width > 0 {
                            aux_tile[(r + 1) * aux_width + aux_width - 1]
                        } else {
                            Fp4::ZERO
                        };
                        let (every, transition) = low_plan.evaluate(row, aux_row, accumulator_next);
                        let x = coset_shift * domain.element(k);
                        let numerator = every + transition.mul_base(x - last_point);
                        low.push(numerator.mul_base(zerofier_inverse));
                    }
                    if in_high {
                        let value = if let Some(plan) = compact {
                            helper_plan.evaluate_compact(plan, row, aux_row)
                        } else {
                            helper_plan.evaluate(row, aux_row)
                        };
                        high.push(value.mul_base(zerofier_inverse));
                    }
                }
                (k0, low, high)
            })
            .collect();
        let (q_low, q_high) = (1usize << q_low_log, 1usize << q_high_log);
        for (k0, low, high) in block_values {
            for (r, value) in low.into_iter().enumerate() {
                low_values[j / low_stride + q_low * (k0 + r)] = value;
            }
            for (r, value) in high.into_iter().enumerate() {
                high_values[j / high_stride + q_high * (k0 + r)] = value;
            }
        }
    }
    drop(public_coefficients);
    phases.mark("constraint evaluation");
    // Interpolate each group on shift * <w_{qn}> and split into chunks of degree < n.
    let mut quotient_polys: Vec<Vec<Fp>> = Vec::new();
    for (values, q_log, chunks) in [
        (low_values, q_low_log, low_chunks),
        (high_values, q_high_log, high_chunks),
    ] {
        if chunks == 0 {
            continue;
        }
        let q_domain = Domain::new(log_n + q_log);
        let coefficients: Vec<Vec<Fp>> = (0..4)
            .into_par_iter()
            .map(|c| {
                let mut column: Vec<Fp> = values.iter().map(|v| v.0[c]).collect();
                q_domain.inverse_on_coset(&mut column, shift);
                column
            })
            .collect();
        if coefficients
            .iter()
            .any(|column| column[chunks * n..].iter().any(|v| !v.is_zero()))
        {
            return Err(ProveError::Unsatisfied);
        }
        for chunk in 0..chunks {
            for column in &coefficients {
                quotient_polys.push(column[chunk * n..(chunk + 1) * n].to_vec());
            }
        }
    }
    let chunks = low_chunks + high_chunks;
    debug_assert!(quotient_polys.iter().all(|column| column.len() == n));
    let quotient = commit_columns(&quotient_polys, &domain, &cosets);
    transcript.absorb_digest(b"quotient-root", &quotient.tree.root());
    phases.mark("quotient commit");

    // Out-of-domain evaluations.
    let z = transcript.challenge_fp4(b"ood-z");
    let omega = domain.generator();
    let wz = z.mul_base(omega);
    let lde_size = (n * blowup) as u64;
    if (z.pow(n as u64) - Fp4::ONE).is_zero()
        || (z.pow(lde_size) - Fp4::from_base(shift.pow(lde_size))).is_zero()
        || (wz.pow(lde_size) - Fp4::from_base(shift.pow(lde_size))).is_zero()
    {
        return Err(ProveError::BadSample);
    }
    let powers_z = coefficient_powers(z, n);
    let powers_wz = coefficient_powers(wz, n);
    let distinct_ood: Vec<Fp4> = main_coefficients
        .par_iter()
        .map(|column| evaluate_with_weights(column, &powers_z))
        .collect();
    let ood_main: Vec<_> = main
        .column_indices
        .iter()
        .map(|&i| distinct_ood[i])
        .collect();
    let next_columns = circuit.next_columns();
    let ood_main_next: Vec<Fp4> = next_columns
        .iter()
        .map(|c| {
            evaluate_with_weights(
                &main_coefficients[main.column_indices[*c as usize]],
                &powers_wz,
            )
        })
        .collect();
    let ext_eval = |base: &[Vec<Fp>], weights: &[Fp4], index: usize| -> Fp4 {
        (0..4).fold(Fp4::ZERO, |acc, c| {
            acc + basis(c) * evaluate_with_weights(&base[4 * index + c], weights)
        })
    };
    let ood_aux: Vec<Fp4> = (0..aux_width)
        .into_par_iter()
        .map(|a| ext_eval(&aux_coefficients, &powers_z, a))
        .collect();
    let ood_aux_next: Vec<Fp4> = if has_lookups {
        vec![ext_eval(&aux_coefficients, &powers_wz, aux_width - 1)]
    } else {
        Vec::new()
    };
    let ood_quotient: Vec<Fp4> = (0..chunks)
        .map(|chunk| ext_eval(&quotient_polys, &powers_z, chunk))
        .collect();
    for (label, values) in [
        (&b"ood-main"[..], &ood_main),
        (b"ood-main-next", &ood_main_next),
        (b"ood-aux", &ood_aux),
        (b"ood-aux-next", &ood_aux_next),
        (b"ood-quotient", &ood_quotient),
    ] {
        transcript.absorb_fp4s(label, values);
    }

    phases.mark("out-of-domain evaluations");
    // DEEP composition polynomial F, built in coefficient form then evaluated on the LDE domain.
    let gamma = transcript.challenge_fp4(b"deep-gamma");
    let deep = DeepLayout {
        main: main.column_indices.len(),
        aux_ext: aux_width,
        quotient_ext: chunks,
        next_main: next_columns.clone(),
        next_aux: has_lookups,
    };
    let (gamma_z, gamma_wz) = deep.coefficients(gamma);
    // The commitment established exact equality of columns with the same index. Combine
    // their assigned powers of gamma before reading their coefficients.
    let mut main_weights = vec![Fp4::ZERO; main_coefficients.len()];
    for (&index, &weight) in main.column_indices.iter().zip(&gamma_z) {
        main_weights[index] += weight;
    }
    let mut z_terms: Vec<_> = main_coefficients
        .iter()
        .map(Vec::as_slice)
        .zip(main_weights)
        .collect();
    for a in 0..aux_width {
        for c in 0..4 {
            z_terms.push((
                &aux_coefficients[4 * a + c],
                gamma_z[deep.main + a] * basis(c),
            ));
        }
    }
    for chunk in 0..chunks {
        for c in 0..4 {
            z_terms.push((
                &quotient_polys[4 * chunk + c],
                gamma_z[deep.main + deep.aux_ext + chunk] * basis(c),
            ));
        }
    }
    let mut wz_terms: Vec<(&[Fp], Fp4)> = Vec::new();
    for (i, c) in next_columns.iter().enumerate() {
        wz_terms.push((
            &main_coefficients[main.column_indices[*c as usize]],
            gamma_wz[i],
        ));
    }
    if has_lookups {
        let last = aux_width - 1;
        for c in 0..4 {
            wz_terms.push((
                &aux_coefficients[4 * last + c],
                gamma_wz[next_columns.len()] * basis(c),
            ));
        }
    }
    let mut g_z = combine_coefficients(n, z_terms);
    let mut g_wz = combine_coefficients(n, wz_terms);
    drop((main_coefficients, aux_coefficients, quotient_polys));
    let claim_z = ood_main
        .iter()
        .chain(&ood_aux)
        .chain(&ood_quotient)
        .zip(&gamma_z)
        .fold(Fp4::ZERO, |acc, (v, g)| acc + *v * *g);
    let claim_wz = ood_main_next
        .iter()
        .chain(&ood_aux_next)
        .zip(&gamma_wz)
        .fold(Fp4::ZERO, |acc, (v, g)| acc + *v * *g);
    // Divide before extending. The remainders are the openings bound into the transcript, so
    // Q_z + Q_wz evaluates to the verifier's two pointwise DEEP quotients everywhere on the LDE.
    let (remainder_z, remainder_wz) = rayon::join(
        || divide_by_linear(&mut g_z, z),
        || divide_by_linear(&mut g_wz, wz),
    );
    if remainder_z != claim_z || remainder_wz != claim_wz {
        return Err(ProveError::Unsatisfied);
    }
    for (q_z, q_wz) in g_z.iter_mut().zip(g_wz) {
        *q_z += q_wz;
    }
    let components: Vec<Vec<Fp>> = (0..4)
        .into_par_iter()
        .map(|c| {
            let coeffs: Vec<Fp> = g_z.iter().map(|value| value.0[c]).collect();
            let mut column = vec![Fp::ZERO; n * blowup];
            cosets.extend_into(&coeffs, &mut column);
            column
        })
        .collect();
    let deep_values: Vec<Fp4> = (0..n * blowup)
        .into_par_iter()
        .map(|i| {
            let offset = (i % blowup) * n + i / blowup;
            Fp4(std::array::from_fn(|c| components[c][offset]))
        })
        .collect();
    drop(components);

    phases.mark("DEEP composition");
    let fri = FriCommitment::commit(deep_values, shift, log_n, params, &mut transcript);
    phases.mark("FRI commit");
    let pow_nonce = transcript.grind(params.grinding_bits);
    phases.mark("grinding");
    let queries =
        transcript.challenge_unique_indices(b"queries", params.queries, log_n + params.log_blowup);
    let mut sorted = queries.clone();
    sorted.sort_unstable();
    let fri_proof = fri.open(&queries);
    let main_rows = sorted.iter().map(|&i| main.row(i, n, blowup)).collect();
    let (aux_rows, aux_siblings) = match &aux {
        Some(aux) => (
            sorted.iter().map(|&i| aux.row(i, n, blowup)).collect(),
            aux.tree.open_batch(&sorted),
        ),
        None => (Vec::new(), Vec::new()),
    };
    phases.mark("openings");
    Ok(Proof {
        main_root: main.tree.root(),
        multiplicities: main_trace.multiplicities,
        aux_root: aux.as_ref().map(|a| a.tree.root()),
        quotient_root: quotient.tree.root(),
        ood_main,
        ood_main_next,
        ood_aux,
        ood_aux_next,
        ood_quotient,
        fri: fri_proof,
        pow_nonce,
        main_rows,
        main_siblings: main.tree.open_batch(&sorted),
        aux_rows,
        aux_siblings,
        quotient_rows: sorted.iter().map(|&i| quotient.row(i, n, blowup)).collect(),
        quotient_siblings: quotient.tree.open_batch(&sorted),
    })
}

/// Checks every identity on every row of an honest trace (diagnostics; returns the first failure).
///
/// # Errors
/// Returns the label and row of the first violated circuit identity.
pub fn check_trace(
    circuit: &Circuit,
    statement: &Statement,
    public_inputs: &[Vec<i64>],
    states: &[Vec<i64>],
) -> Result<(), String> {
    let public = trace::public_columns(
        circuit,
        statement.steps,
        statement.checkpoint_step(),
        public_inputs,
    )
    .map_err(|e| e.to_string())?;
    let main =
        trace::generate(circuit, &public, statement.steps, states).map_err(|e| e.to_string())?;
    check_main_trace(circuit, statement, &public, &main)
}

/// Checks every circuit and boundary identity of a main trace, returning the first failure.
pub(crate) fn check_main_trace(
    circuit: &Circuit,
    statement: &Statement,
    public: &[Vec<i64>],
    main: &trace::MainTrace,
) -> Result<(), String> {
    let air = CompiledAir::new(
        circuit,
        &statement.initial,
        &statement.final_state,
        &statement.checkpoint_registers(circuit.registers.len()),
    );
    let n = circuit.rows();
    let layout = air.layout();
    for k in 0..n {
        let mut row = vec![Fp::ZERO; layout.width()];
        for (c, column) in main.columns.iter().enumerate() {
            row[c] = column[k];
            row[layout.row() + c] = column[(k + 1) % n];
        }
        for (p, column) in public.iter().enumerate() {
            row[layout.main + p] = Fp::from_i64(column[k]);
            row[layout.row() + layout.main + p] = Fp::from_i64(column[(k + 1) % n]);
        }
        for index in 0..air.base_constraint_count() {
            if air.is_transition(index) && k == n - 1 {
                continue;
            }
            if !air.eval_constraint(index, &row).is_zero() {
                let label = circuit
                    .constraints
                    .get(index)
                    .map_or_else(|| format!("boundary identity {index}"), |c| c.label.clone());
                return Err(format!("row {k}: {label}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn process_cpu_clock_advances_with_work() {
    use std::time::{Duration, Instant};

    assert!(Phases::new(false).last_cpu.is_none());
    let start = Phases::new(true).last_cpu.expect("process CPU clock");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for i in 0..50_000_u64 {
            std::hint::black_box(i.wrapping_mul(31));
        }
        let current = process_cpu_seconds().expect("process CPU clock");
        assert!(current >= start);
        if current > start {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "process CPU clock did not advance"
        );
    }
}

#[cfg(test)]
mod hash_binding_tests {
    use super::*;
    use crate::merkle::hash_leaf;

    #[test]
    fn column_lookup_witness_matches_row_helpers_and_cyclic_accumulator() {
        use crate::circuit::{Builder, Lin, Var};

        let mut builder = Builder::new("lookup witness", 8);
        builder.set_range_bits(8);
        let register = builder.register("witness", 0, 7);
        builder.set_next(&register, &register);
        builder.fixed_table("first", &[5, 7]);
        builder.fixed_table("second", &[-12, -3]);
        let mut circuit = builder.finish();
        let rows = circuit.rows();
        let main = vec![
            (0..rows)
                .map(|k| Fp::new((k % 8) as u64))
                .collect::<Vec<_>>(),
        ];
        let mut public = vec![vec![Fp::ZERO; rows]; circuit.public.len()];
        for (row, x) in public[0].iter_mut().enumerate() {
            *x = Fp::new((row % 2) as u64);
        }

        let range = vec![
            Lin::var(Var::Main(0)),
            Lin::constant(34),
            Lin {
                constant: 9,
                terms: vec![(Var::Main(0), -1), (Var::Public(0), 3)],
            },
            Lin::var(Var::Public(0)),
            Lin::var(Var::Main(0)),
        ];
        let fixed = (0..2)
            .map(|idx| {
                let a = i64::try_from(circuit.fixed_table_entry(idx, 0)).unwrap();
                let b = i64::try_from(circuit.fixed_table_entry(idx, 1)).unwrap();
                Lin {
                    constant: a,
                    terms: vec![(Var::Public(0), b - a)],
                }
            })
            .collect::<Vec<_>>();
        for (use_range, use_fixed) in [(false, false), (true, false), (false, true), (true, true)] {
            circuit.lookups = if use_range { range.clone() } else { Vec::new() };
            circuit.table_lookups = if use_fixed { fixed.clone() } else { Vec::new() };
            if !circuit.has_lookups() {
                assert!(
                    lookup_witness_columns(&circuit, &main, &public, &[], Fp4::ZERO)
                        .unwrap()
                        .is_empty()
                );
                continue;
            }
            let inverses = all_table_inverses(
                Fp4([3, 5, 7, 11].map(Fp::new)),
                Fp4([17, 19, 23, 29].map(Fp::new)),
                &circuit,
            );
            for per in 1..=4 {
                circuit.lookups_per_helper = per;
                let air = CompiledAir::new(&circuit, &[0], &[0], &[0]);
                let mut counts = vec![0; inverses.len()];
                let mut helper_rows = Vec::new();
                for k in 0..rows {
                    let mut row = vec![Fp::ZERO; air.layout().width()];
                    row[0] = main[0][k];
                    row[air.layout().main] = public[0][k];
                    let mut values = Vec::new();
                    air.lookup_values(&row, &mut values);
                    let terms = values
                        .iter()
                        .enumerate()
                        .map(|(i, x)| {
                            let index = if i < air.range_lookups() {
                                x.as_u64() as usize
                            } else {
                                (1 << circuit.range_bits)
                                    + circuit.fixed_row_index(x.as_u64()).unwrap()
                            };
                            counts[index] += 1;
                            inverses[index]
                        })
                        .collect::<Vec<_>>();
                    let mut sums = Vec::new();
                    air.helper_values(&terms, &mut sums);
                    helper_rows.push(sums);
                }
                let per_row =
                    table_sum(&counts, &inverses).mul_base(Fp::new(rows as u64).inverse().unwrap());
                let witness =
                    lookup_witness_columns(&circuit, &main, &public, &inverses, per_row).unwrap();
                let mut running = Fp4::ZERO;
                for (k, sums) in helper_rows.iter().enumerate() {
                    for (coords, value) in
                        witness.chunks_exact(4).zip(sums.iter().chain([&running]))
                    {
                        for (column, expected) in coords.iter().zip(value.0) {
                            assert_eq!(column[k], expected);
                        }
                    }
                    running += sums.iter().fold(-per_row, |s, value| s + *value);
                }
                assert_eq!(running, Fp4::ZERO);
                assert_eq!(
                    lookup_witness_columns(&circuit, &main, &public, &inverses, per_row + Fp4::ONE),
                    Err(ProveError::Unsatisfied)
                );
            }
        }
    }

    #[test]
    fn quotient_tiles_include_the_successor_at_the_domain_boundary() {
        for n in [4, 64] {
            for width in [0, 2, 8, 19] {
                let columns: Vec<Vec<_>> = (0..width)
                    .map(|c| (0..n).map(|r| Fp::new((c * n + r + 1) as u64)).collect())
                    .collect();
                let slices: Vec<_> = columns.iter().map(Vec::as_slice).collect();
                for start in (0..n).step_by(EVAL_BLOCK) {
                    let rows = EVAL_BLOCK.min(n - start);
                    let mut tile = vec![Fp::ZERO; (rows + 1) * width];
                    pack_quotient_rows(&slices, start, rows, n, &mut tile);
                    for r in 0..=rows {
                        for c in 0..width {
                            assert_eq!(tile[r * width + c], columns[c][(start + r) % n]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn committed_rows_match_direct_evaluation_in_leaf_order() {
        for (log_n, blowup) in [(2, 1usize), (4, 4), (7, 2)] {
            let domain = Domain::new(log_n);
            let n = domain.size();
            let shift = Fp::new(GENERATOR);
            let root = Fp::two_adic_generator(log_n + blowup.trailing_zeros());
            let cosets = CosetTransforms::new(&domain, blowup, shift);
            let dense: Vec<_> = (0..n).map(|i| Fp::new((i * i + 11) as u64)).collect();
            let mut other = dense.clone();
            other[n / 2] += Fp::ONE;
            let mut constant = vec![Fp::ZERO; n];
            constant[0] = Fp::new(17);
            // Nonadjacent duplicates and distinct polynomials with the same endpoint coefficients.
            let mut columns = vec![
                dense.clone(),
                constant.clone(),
                other.clone(),
                dense,
                other,
                constant,
            ];
            // Nineteen columns exercise two full groups and a remainder in a full row tile.
            for c in 6..19 {
                let mut column = columns[c % 3].clone();
                column[1] = Fp::new(c as u64);
                columns.push(column);
            }
            let matrix = commit_columns(&columns, &domain, &cosets);
            let mut x = shift;
            let mut expected_leaves = Vec::new();
            for i in 0..n * blowup {
                let row: Vec<Fp> = columns
                    .iter()
                    .map(|column| column.iter().rev().fold(Fp::ZERO, |acc, &c| acc * x + c))
                    .collect();
                assert_eq!(matrix.row(i, n, blowup), row);
                let bytes: Vec<_> = row.iter().flat_map(|v| v.to_le_bytes()).collect();
                expected_leaves.push(hash_leaf(&bytes));
                x *= root;
            }
            assert_eq!(matrix.tree.root(), MerkleTree::new(expected_leaves).root());
            let empty = commit_columns(&[], &domain, &cosets);
            assert!(empty.row(0, n, blowup).is_empty());
            assert_eq!(
                empty.tree.root(),
                MerkleTree::new(vec![hash_leaf(&[]); n * blowup]).root()
            );
        }
    }

    #[test]
    fn distinct_columns_preserve_order_when_all_sample_positions_collide() {
        let a = vec![Fp::ZERO; 12];
        let mut b = a.clone();
        b[1] = Fp::ONE;
        let mut c = a.clone();
        c[9] = -Fp::ONE;
        let columns = vec![a.clone(), b.clone(), c.clone(), b, a, c];
        assert_eq!(
            distinct_columns(&columns),
            (vec![0, 1, 2], vec![0, 1, 2, 1, 0, 2])
        );
    }

    #[test]
    fn interval_and_dense_trace_columns_commit_in_logical_order() {
        let domain = Domain::new(6);
        let n = domain.size();
        let cosets = CosetTransforms::new(&domain, 4, Fp::new(7));
        let mut pulse = vec![Fp::new(3); n];
        pulse[6..42].fill(-Fp::ONE);
        let dense = (0..n as u64).map(|i| Fp::new(i * i)).collect();
        let trace = vec![pulse.clone(), dense, vec![Fp::ONE; n], pulse];
        let mut coefficients = trace.clone();
        interpolate_columns(&mut coefficients, &domain);
        let standard = commit_columns(&coefficients, &domain, &cosets);
        let (optimized, distinct) = commit_main(&trace, &domain, &cosets);
        assert_eq!(distinct.len(), 3);
        for (logical, &i) in optimized.column_indices.iter().enumerate() {
            assert_eq!(distinct[i], coefficients[logical]);
        }
        assert_eq!(standard.tree.root(), optimized.tree.root());
        assert_eq!(standard.column_indices, optimized.column_indices);
        assert_eq!(standard.lde, optimized.lde);
    }

    #[test]
    fn deep_combinations_match_termwise_sums_across_tile_boundaries() {
        for n in [1, 17, 128, 129, 257] {
            let dense: Vec<_> = (0..n).map(|i| -Fp::new((i * i + 23) as u64)).collect();
            let mut constant = vec![Fp::ZERO; n];
            constant[0] = -Fp::ONE;
            let zeros = vec![Fp::ZERO; n];
            let weight = Fp4([Fp::ONE, -Fp::ONE, Fp::TWO, -Fp::new(17)]);
            let terms = vec![
                (dense.as_slice(), weight),
                (constant.as_slice(), weight),
                (dense.as_slice(), Fp4::ONE),
                (zeros.as_slice(), Fp4::ONE),
                (dense.as_slice(), Fp4::ZERO),
            ];
            for count in 0..=terms.len() {
                let chosen = &terms[..count];
                let expected: Vec<_> = (0..n)
                    .map(|i| {
                        chosen
                            .iter()
                            .fold(Fp4::ZERO, |s, (c, w)| s + w.mul_base(c[i]))
                    })
                    .collect();
                assert_eq!(combine_coefficients(n, chosen.to_vec()), expected);
            }
        }
    }

    #[test]
    fn coefficient_powers_match_barycentric_evaluation_at_both_openings() {
        use crate::ntt::barycentric_weights;

        let domain = Domain::new(5);
        let evaluations: Vec<Fp> = (0..32).map(|i| Fp::new(i * i + 11 * i + 1)).collect();
        let mut columns = vec![evaluations.clone()];
        interpolate_columns(&mut columns, &domain);
        for coords in [[3, 1, 4, 1], [5, 9, 2, 6]] {
            let z = Fp4(coords.map(Fp::new));
            for point in [z, z.mul_base(domain.generator())] {
                assert_eq!(
                    evaluate_with_weights(&columns[0], &coefficient_powers(point, domain.size())),
                    evaluate_with_weights(&evaluations, &barycentric_weights(&domain, point)),
                );
            }
        }
    }

    #[test]
    fn synthetic_division_matches_pointwise_deep_quotients() {
        let z = Fp4([3, 1, 4, 1].map(Fp::new));
        for log_n in [1, 3, 5] {
            let domain = Domain::new(log_n);
            let n = domain.size();
            let wz = z.mul_base(domain.generator());
            let input = |i: u64| Fp4([i + 2, i * i, i + 5, 3 * i].map(Fp::new));
            let evaluate =
                |coeffs: &[Fp4], x| coeffs.iter().rev().fold(Fp4::ZERO, |acc, c| acc * x + *c);
            for degree in [0, 1, n - 1] {
                let poly: Vec<_> = (0..n)
                    .map(|i| {
                        if i <= degree {
                            input(i as u64)
                        } else {
                            Fp4::ZERO
                        }
                    })
                    .collect();
                for point in [z, wz, Fp4::ZERO] {
                    let mut quotient = poly.clone();
                    let remainder = divide_by_linear(&mut quotient, point);
                    assert_eq!(remainder, evaluate(&poly, point));
                    assert_eq!(quotient.last(), Some(&Fp4::ZERO));
                    for k in 0..n {
                        let x = Fp4::from_base(Fp::new(GENERATOR) * domain.element(k));
                        let expected = (evaluate(&poly, x) - remainder)
                            * (x - point).inverse().expect("distinct evaluation points");
                        assert_eq!(evaluate(&quotient, x), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn public_digest_binds_values_and_column_boundaries() {
        let public = vec![vec![1, 2], vec![3, 4]];
        let digest = public_digest(&public);
        assert_eq!(digest.len(), DIGEST_BYTES);
        for changed in [
            vec![vec![1, 2], vec![3, 5]],
            vec![vec![1], vec![2, 3, 4]],
            vec![vec![3, 4], vec![1, 2]],
            vec![vec![1, 2], vec![3, 4], vec![]],
        ] {
            assert_ne!(public_digest(&changed), digest);
        }
    }

    #[test]
    fn circuit_digest_binds_name_and_register_bounds() {
        let mut builder = crate::Builder::new("hash binding", 8);
        let value = builder.register("value", 0, 9);
        builder.set_next(&value, &value);
        let circuit = builder.finish();
        let digest = circuit_id(&circuit);
        assert_eq!(digest.len(), DIGEST_BYTES);
        let mut named = circuit.clone();
        named.name.push('x');
        assert_ne!(circuit_id(&named), digest);
        let mut bounded = circuit;
        bounded.registers[0].hi += 1;
        assert_ne!(circuit_id(&bounded), digest);
    }
}
