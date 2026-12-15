//! CPU experiment for w + 1 distinct keys on w workers. Project the last
//! block of the direct sum of verification equations onto disjoint row
//! sets or add independently transformed column products. Every leaf
//! checks one whole key and contributes one projection.
//! A one-key run gives the individual control exactly the same partition.

use super::*;
use crate::{
    MlDsaError, MlDsaSuite, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
    verify_mldsa,
};
use matrix_pair::fractional::{column_product, fractional_rows, merge};
use std::{
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

#[derive(Clone, Copy)]
enum Axis {
    Rows,
    Columns,
}
use Axis::{Columns, Rows};

#[derive(Clone, Copy)]
struct Batch<'a> {
    suite: MlDsaSuite,
    keys: &'a [&'a [u8]],
    messages: &'a [&'a [u8]],
    signatures: &'a [&'a [u8]],
}

#[derive(Default)]
struct Cost {
    work: u64,
    span: u64,
}

// Measure separate serial replays on one thread. No clock reads or
// synchronization for collecting costs in the elapsed-time trials.
fn cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the caller supplies writable storage for the timespec.
    #[allow(unsafe_code)]
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut ts) };
    assert_eq!(status, 0);
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

impl Batch<'_> {
    fn individual(self, i: usize) -> Result<(), MlDsaError> {
        verify_mldsa(
            self.suite,
            self.keys[i],
            &[],
            self.messages[i],
            self.signatures[i],
        )
    }

    fn one(self, i: usize) -> Self {
        Self {
            suite: self.suite,
            keys: &self.keys[i..=i],
            messages: &self.messages[i..=i],
            signatures: &self.signatures[i..=i],
        }
    }

    fn split(self) -> Result<(), MlDsaError> {
        verify_mldsa_batch_split(self.suite, self.keys, self.messages, self.signatures)
    }

    fn project<const PROFILE: bool>(self, axis: Axis) -> Result<Cost, MlDsaError> {
        let n = self.keys.len();
        let width = rayon::current_num_threads();
        if !(2..=4).contains(&width)
            || (n != width + 1 && n != 1)
            || self.messages.len() != n
            || self.signatures.len() != n
            || !matrix_pair::has_sha3()
            || self
                .messages
                .iter()
                .any(|m| m.len() >= KEY_RATE - MESSAGE_PREFIX)
        {
            return self.split().map(|()| Cost::default());
        }
        match self.suite {
            MlDsaSuite::MlDsa44 => mldsa44::VERIFIER.project::<PROFILE>(self, width, axis),
            MlDsaSuite::MlDsa65 => mldsa65::VERIFIER.project::<PROFILE>(self, width, axis),
            MlDsaSuite::MlDsa87 => mldsa87::VERIFIER.project::<PROFILE>(self, width, axis),
        }
    }
}

type Partial = Result<([u8; 64], Cost), MlDsaError>;

// Each child borrows disjoint space for packed rows or frequency sums.
// Only one leaf owns the message hash. Row jobs pass it the unfinished
// key hash, column jobs start it there.
fn distribute<'a, const PROFILE: bool, T: Send>(
    workers: std::ops::Range<usize>,
    cuts: &[usize],
    bytes: usize,
    out: &mut [T],
    owner: usize,
    hash: Option<matrix_pair::KeyHash<'a>>,
    check: &(impl Fn(usize, &mut [T], Option<matrix_pair::KeyHash<'a>>) -> Partial + Sync),
) -> Partial {
    if workers.len() == 1 {
        return check(workers.start, out, hash);
    }
    let mid = workers.start + workers.len() / 2;
    let (left_out, right_out) = out.split_at_mut((cuts[mid] - cuts[workers.start]) * bytes);
    let (left_hash, right_hash) = if owner < mid {
        (hash, None)
    } else {
        (None, hash)
    };
    let left = || {
        distribute::<PROFILE, _>(
            workers.start..mid,
            cuts,
            bytes,
            left_out,
            owner,
            left_hash,
            check,
        )
    };
    let right = || {
        distribute::<PROFILE, _>(
            mid..workers.end,
            cuts,
            bytes,
            right_out,
            owner,
            right_hash,
            check,
        )
    };
    let (x, y) = if PROFILE {
        (left(), right())
    } else {
        rayon::join(left, right)
    };
    let (mu_l, x) = x?;
    let (mu_r, y) = y?;
    Ok((
        if owner < mid { mu_l } else { mu_r },
        Cost {
            work: x.work + y.work,
            span: x.span.max(y.span),
        },
    ))
}

impl<const K: usize, const L: usize> Parameters<K, L> {
    fn project<const PROFILE: bool>(
        &self,
        batch: Batch<'_>,
        width: usize,
        axis: Axis,
    ) -> Result<Cost, MlDsaError> {
        if matches!(axis, Columns) {
            let tail = batch.keys.len() - 1;
            // A response-norm failure can occur on any worker. Resolve
            // any earlier key errors in input order before returning it.
            return self.columns::<PROFILE>(batch, width).or_else(|error| {
                (0..tail).try_for_each(|i| batch.individual(i))?;
                Err(error)
            });
        }

        let now = || if PROFILE { cpu_ns() } else { 0 };
        let start = now();
        let tail = batch.keys.len() - 1;
        let key = batch.keys[tail];
        let message = batch.messages[tail];
        let signature = batch.signatures[tail];
        let mut z = ManuallyDrop::new(PolyVec::<L>::default());
        let mut prepare = || {
            batch.suite.validate_public_key(key)?;
            batch.suite.validate_signature(signature)?;
            self.decode_response(signature, &mut z, false)
                .map_err(|_| MlDsaError::VerificationFailed)
        };
        let (commitment, hints) = match prepare() {
            Ok(values) => values,
            Err(e) => {
                // A failure in the shared block must not mask earlier errors.
                (0..tail).try_for_each(|i| batch.individual(i))?;
                return Err(e);
            }
        };
        let (rho, packed) = key.split_first_chunk().expect("validated key");
        let t1 = packed.as_chunks::<T1_PACKED_BYTES>().0;
        let (hash, sampled) = matrix_pair::start_key_hash(key, commitment, self.tau, None);
        let mut c = ManuallyDrop::new(sampled);
        verification_challenge(&mut c);
        // Keep triples of rows together where the trailing matrix
        // columns fill triples. With six rows on four workers the last
        // worker does the hash alone, keeping three complete row pairs.
        let cuts: &[usize] = match (K, width) {
            (_, 2) => &[0, K / 2, K],
            (4, 3) => &[0, 1, 2, 4],
            (6, 3) => &[0, 2, 4, 6],
            (8, 3) => &[0, 2, 5, 8],
            (4, 4) => &[0, 1, 2, 3, 4],
            (6, 4) => &[0, 2, 4, 6, 6],
            (8, 4) => &[0, 2, 4, 6, 8],
            _ => unreachable!(),
        };
        let owner = if (K, width) == (6, 4) { 3 } else { 0 };
        let bytes = w1_packed_bytes(self.gamma2);
        let mut storage = [0; 64 + MAX_PACKED_W1];
        let transcript = &mut storage[..64 + K * bytes];
        let (digest, rows) = transcript.split_at_mut(64);
        let check = |i: usize, out: &mut [u8], hash: Option<matrix_pair::KeyHash<'_>>| {
            let start = now();
            if tail != 0 {
                batch.individual(i)?;
            }
            let mut scratch = ManuallyDrop::new(RowScratch::default());
            let mu = if out.is_empty() {
                matrix_pair::short_mu(hash.expect("hash worker"), &[], message)
            } else {
                fractional_rows::<K, L>(
                    rho,
                    cuts[i]..cuts[i + 1],
                    hash.map(|h| (h, message)),
                    |r, row| {
                        let pos = (r - cuts[i]) * bytes;
                        scratch.pack(
                            &t1[r],
                            VerificationDot::Resident(row.each_ref(), &z),
                            &c,
                            hints[r],
                            self.gamma2,
                            &mut out[pos..pos + bytes],
                        );
                    },
                )
            };
            let work = now() - start;
            Ok((mu, Cost { work, span: work }))
        };
        let setup = now() - start;
        let (mu, mut cost) =
            distribute::<PROFILE, _>(0..width, cuts, bytes, rows, owner, Some(hash), &check)?;
        let finish = now();
        digest.copy_from_slice(&mu);
        check_commitment(
            commitment,
            &matrix_pair::finish_commitment([0; 25], transcript),
        )
        .map_err(|_| MlDsaError::VerificationFailed)?;
        let serial = setup + (now() - finish);
        cost.work += serial;
        cost.span += serial;
        Ok(cost)
    }

    // [A | -t] [z ; c] = sum_j A_j z_j - t c. One stripe also
    // handles the correction, challenge and message hash. Workers
    // need no shared transforms before starting their own columns.
    fn columns<const PROFILE: bool>(
        &self,
        batch: Batch<'_>,
        width: usize,
    ) -> Result<Cost, MlDsaError> {
        let now = || if PROFILE { cpu_ns() } else { 0 };
        let start = now();
        let tail = batch.keys.len() - 1;
        let key = batch.keys[tail];
        let signature = batch.signatures[tail];
        batch.suite.validate_public_key(key)?;
        batch.suite.validate_signature(signature)?;
        let (rho, packed) = key.split_first_chunk().expect("validated key");
        let t1 = packed.as_chunks::<T1_PACKED_BYTES>().0;
        let (commitment, rest) = signature.split_at(self.commitment_bytes);
        let bytes = z_packed_bytes(self.gamma1);
        let (z, encoded_hints) = rest.split_at(L * bytes);
        let hints =
            hint_rows::<K>(encoded_hints, self.omega).ok_or(MlDsaError::VerificationFailed)?;
        let cuts: &[usize] = match (L, width) {
            (4, 2) => &[0, 2, 4],
            (5, 2) => &[0, 2, 5],
            (7, 2) => &[0, 3, 7],
            (4, 3) => &[0, 1, 2, 4],
            (5, 3) => &[0, 1, 3, 5],
            (7, 3) => &[0, 1, 4, 7],
            (4, 4) => &[0, 1, 2, 3, 4],
            (5, 4) => &[0, 1, 2, 3, 5],
            (7, 4) => &[0, 1, 3, 5, 7],
            _ => unreachable!(),
        };
        let check = |i: usize, out: &mut [[[i32; N]; K]], _: Option<matrix_pair::KeyHash<'_>>| {
            let start = now();
            if tail != 0 {
                batch.individual(i)?;
            }
            let mut challenge;
            let correction = if i == 0 {
                let (hash, sampled) = matrix_pair::start_key_hash(key, commitment, self.tau, None);
                challenge = ManuallyDrop::new(sampled);
                verification_challenge(&mut challenge);
                Some((t1, &*challenge, hash, batch.messages[tail]))
            } else {
                None
            };
            let values = &z[bytes * cuts[i]..bytes * cuts[i + 1]];
            macro_rules! stripe {
                ($d:literal) => {{
                    let mut v = ManuallyDrop::new(PolyVec::<$d>::default());
                    for (poly, input) in v.polys.iter_mut().zip(values.chunks_exact(bytes)) {
                        unpack_z_into(input, self.gamma1, poly);
                    }
                    if vec_chknorm(&v, self.gamma1 - self.beta) {
                        return Err(MlDsaError::VerificationFailed);
                    }
                    vec_ntt(&mut v);
                    column_product(rho, cuts[i], &v, correction, &mut out[0])
                }};
            }
            let mu = match cuts[i + 1] - cuts[i] {
                1 => stripe!(1),
                2 => stripe!(2),
                3 => stripe!(3),
                4 => stripe!(4),
                _ => unreachable!(),
            };
            let work = now() - start;
            Ok((mu, Cost { work, span: work }))
        };
        let mut sums = [[[0; N]; K]; 4];
        let setup = now() - start;
        let (mu, mut cost) = distribute::<PROFILE, _>(
            0..width,
            &[0, 1, 2, 3, 4],
            1,
            &mut sums[..width],
            0,
            None,
            &check,
        )?;
        let end = now();
        let row_bytes = w1_packed_bytes(self.gamma2);
        let expected = sequential_commitment::<K>(&mu, row_bytes, |out| {
            let mut row = ManuallyDrop::new(Poly::default());
            for (r, packed) in out.chunks_exact_mut(row_bytes).enumerate() {
                merge(&mut row, &sums[..width], r);
                pack_verified_w1(packed, &mut row, hints[r], self.gamma2);
            }
        });
        check_commitment(commitment, &expected).map_err(|_| MlDsaError::VerificationFailed)?;
        let serial = setup + (now() - end);
        cost.work += serial;
        cost.span += serial;
        Ok(cost)
    }
}

const SUITES: [MlDsaSuite; 3] = [
    MlDsaSuite::MlDsa44,
    MlDsaSuite::MlDsa65,
    MlDsaSuite::MlDsa87,
];
const CORPUS: usize = 67;
const METHODS: usize = 12;

struct Case {
    key: Vec<u8>,
    message: Vec<u8>,
    signature: Vec<u8>,
}

fn corpus(suite: MlDsaSuite, run: usize, mixed: bool) -> [Case; CORPUS] {
    let cases: [_; CORPUS] = std::array::from_fn(|i| {
        let mut seed = [0x6b; 32];
        seed[..8].copy_from_slice(&(i as u64).to_le_bytes());
        seed[8..16].copy_from_slice(&(run as u64).to_le_bytes());
        seed[16] = suite.suite_id();
        seed[17] = u8::from(mixed);
        let len = if mixed {
            [0, 1, 31, 32, 48, 64, 69][i % 7]
        } else {
            32
        };
        let pair = generate_mldsa_keypair_from_fips_seed(suite, &seed).unwrap();
        let message: Vec<_> = seed.into_iter().cycle().take(len).collect();
        let signature = sign_mldsa_deterministic(suite, pair.secret_key(), &[], &message).unwrap();
        Case {
            key: pair.public_key().to_vec(),
            message,
            signature: signature.as_bytes().to_vec(),
        }
    });
    for (i, input) in cases.iter().enumerate() {
        assert!(cases[..i].iter().all(|x| x.key[..32] != input.key[..32]));
    }
    cases
}

// These controls use either a binary tree of joins or a dynamic queue
// with tickets covering one or two complete individual verifications.
fn tree(start: usize, end: usize, check: &(impl Fn(usize) + Sync)) {
    if end - start == 1 {
        check(start);
        return;
    }
    let mid = start + (end - start) / 2;
    rayon::join(|| tree(start, mid, check), || tree(mid, end, check));
}

fn tickets(n: usize, step: usize, check: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let drain = || loop {
        let index = next.fetch_add(step, Relaxed);
        if index >= n {
            break;
        }
        for i in index..n.min(index + step) {
            check(i);
        }
    };
    rayon::in_place_scope(|scope| {
        for _ in 1..rayon::current_num_threads() {
            scope.spawn(|_| drain());
        }
        drain();
    });
}

fn with_batch<T>(
    suite: MlDsaSuite,
    cases: &[Case; CORPUS],
    start: usize,
    n: usize,
    f: impl FnOnce(Batch<'_>) -> T,
) -> T {
    let rows: [_; 5] = std::array::from_fn(|i| &cases[(start + i) % CORPUS]);
    let keys = rows.map(|x| x.key.as_slice());
    let messages = rows.map(|x| x.message.as_slice());
    let signatures = rows.map(|x| x.signature.as_slice());
    f(Batch {
        suite,
        keys: &keys[..n],
        messages: &messages[..n],
        signatures: &signatures[..n],
    })
}

#[test]
fn projections_preserve_checks_and_error_order() {
    if !matrix_pair::has_sha3() {
        return;
    }
    for suite in SUITES {
        let cases = corpus(suite, 0, true);
        for w in 2..=4 {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(w)
                .build()
                .unwrap();
            pool.install(|| {
                for start in 0..7 {
                    with_batch(suite, &cases, start, w + 1, |batch| {
                        for axis in [Rows, Columns] {
                            batch.project::<false>(axis).unwrap();
                            batch.one(w).project::<false>(axis).unwrap();
                            assert!(batch.project::<true>(axis).unwrap().span > 0);
                            for i in 0..=w {
                                let mut signatures = batch.signatures.to_vec();
                                signatures[i] = batch.signatures[(i + 1) % (w + 1)];
                                let wrong = Batch {
                                    signatures: &signatures,
                                    ..batch
                                };
                                assert!(matches!(
                                    wrong.project::<false>(axis),
                                    Err(MlDsaError::VerificationFailed)
                                ));
                            }
                            let mut messages = batch.messages.to_vec();
                            messages[0] = b"wrong";
                            let mut signatures = batch.signatures.to_vec();
                            signatures[w] = &[];
                            let bad = Batch {
                                messages: &messages,
                                signatures: &signatures,
                                ..batch
                            };
                            assert!(matches!(
                                bad.project::<false>(axis),
                                Err(MlDsaError::VerificationFailed)
                            ));
                            assert!(matches!(
                                bad.one(w).project::<false>(axis),
                                Err(MlDsaError::BadEncoding(_))
                            ));
                            signatures[0] = &[];
                            assert!(matches!(
                                Batch {
                                    signatures: &signatures,
                                    ..batch
                                }
                                .project::<false>(axis),
                                Err(MlDsaError::BadEncoding(_))
                            ));
                            messages[w] = &[1; 70];
                            assert!(
                                Batch {
                                    messages: &messages,
                                    ..batch
                                }
                                .project::<false>(axis)
                                .is_err()
                            );
                            let mut malformed = batch.signatures[w].to_vec();
                            let commitment = match suite {
                                MlDsaSuite::MlDsa44 => 32,
                                MlDsaSuite::MlDsa65 => 48,
                                MlDsaSuite::MlDsa87 => 64,
                            };
                            for pos in [commitment, malformed.len() - 1] {
                                malformed.copy_from_slice(batch.signatures[w]);
                                if pos == commitment {
                                    malformed[pos..pos + 3].fill(0);
                                } else {
                                    malformed[pos] = 255;
                                }
                                let mut corrupted = batch.signatures.to_vec();
                                corrupted[w] = &malformed;
                                let invalid = Batch {
                                    signatures: &corrupted,
                                    ..batch
                                };
                                assert!(matches!(
                                    invalid.project::<false>(axis),
                                    Err(MlDsaError::VerificationFailed)
                                ));
                            }
                        }
                    });
                }
            });
        }
    }
}

struct Sample {
    times: [u64; METHODS],
    probe_cpu: usize,
    probe_wall: u64,
    threads: u32,
    individual: Cost,
    projected: Cost,
    split_span: u64,
    columns: Cost,
    column_split_span: u64,
}

fn trial(batch: Batch<'_>, first: usize) -> Sample {
    let n = batch.keys.len();
    let w = n - 1;
    let mut times = [0; METHODS];
    // Rotate a Williams design and its reverse. Every method occupies
    // each position equally often. Save the sum of the two elapsed times.
    let order = [0, 1, 11, 2, 10, 3, 9, 4, 8, 5, 7, 6]
        .into_iter()
        .map(|i| (first + i) % METHODS);
    for task in order.clone().chain(order.rev()) {
        let clock = Instant::now();
        let b = black_box(batch);
        let whole = |i| b.individual(i).unwrap();
        let split = |i| b.one(i).split().unwrap();
        let project_last = |i| {
            if i == w {
                b.one(i).project::<false>(Rows).unwrap();
            } else {
                whole(i);
            }
        };
        match task {
            0 => tree(0, n, &whole),
            1 => tickets(n, 1, whole),
            2 => tickets(n, 2, whole),
            3 => tree(0, n, &split),
            4 => {
                tree(0, w, &whole);
                split(w);
            }
            5 => {
                tree(0, w, &whole);
                project_last(w);
            }
            6 => tickets(n, 1, project_last),
            7 => tree(0, w, &|i| {
                whole(i);
                if i == 0 {
                    whole(w);
                }
            }),
            8 => b.split().unwrap(),
            9 => {
                b.project::<false>(Rows).unwrap();
            }
            10 => {
                tree(0, w, &whole);
                b.one(w).project::<false>(Columns).unwrap();
            }
            _ => {
                b.project::<false>(Columns).unwrap();
            }
        }
        times[task] += u64::try_from(clock.elapsed().as_nanos()).unwrap();
    }

    // Probe concurrency separately. A scheduled thread may never execute
    // a check. CPU time inside the w calls / probe elapsed time measures
    // useful occupancy, including the effect of time spent waiting.
    let cpu = AtomicUsize::new(0);
    let workers = AtomicUsize::new(0);
    let clock = Instant::now();
    tree(0, w, &|i| {
        let start = cpu_ns();
        batch.individual(i).unwrap();
        cpu.fetch_add((cpu_ns() - start) as usize, Relaxed);
        workers.fetch_or(1 << rayon::current_thread_index().unwrap(), Relaxed);
    });
    let probe_wall = u64::try_from(clock.elapsed().as_nanos()).unwrap();

    // Replay on a single thread. With w+1 indivisible jobs the optimal
    // makespan is max(longest job, sum of the two shortest jobs).
    let singles = || {
        let mut jobs = [0; 5];
        for (i, job) in jobs[..n].iter_mut().enumerate() {
            let start = cpu_ns();
            batch.individual(i).unwrap();
            *job = cpu_ns() - start;
        }
        let prefix = *jobs[..w].iter().max().unwrap();
        jobs[..n].sort_unstable();
        (
            Cost {
                work: jobs.iter().sum(),
                span: jobs[w].max(jobs[0] + jobs[1]),
            },
            prefix,
        )
    };
    let rows = || batch.project::<true>(Rows).unwrap();
    let cols = || batch.project::<true>(Columns).unwrap();
    let ((individual, prefix), projected, columns) = match first % 3 {
        0 => (singles(), rows(), cols()),
        1 => {
            let r = rows();
            let c = cols();
            (singles(), r, c)
        }
        _ => {
            let c = cols();
            (singles(), rows(), c)
        }
    };
    let split_span = prefix + batch.one(w).project::<true>(Rows).unwrap().span;
    let column_split_span = prefix + batch.one(w).project::<true>(Columns).unwrap().span;
    Sample {
        times,
        probe_cpu: cpu.into_inner(),
        probe_wall,
        threads: workers.into_inner().count_ones(),
        individual,
        projected,
        split_span,
        columns,
        column_split_span,
    }
}

fn study(runs: usize, count: usize, active: bool) {
    assert!(matrix_pair::has_sha3());
    assert!(count.is_multiple_of(METHODS));
    for run in 0..runs {
        for si in 0..3 {
            let suite = SUITES[(run + si) % 3];
            for mixed in [false, true] {
                let cases = corpus(suite, run, mixed);
                for pi in 0..3 {
                    let width = [2, 3, 4][(pi + run + si) % 3];
                    let pool = rayon::ThreadPoolBuilder::new()
                        .num_threads(width)
                        .build()
                        .unwrap();
                    let mut samples = Vec::with_capacity(count);
                    let measure = |i| {
                        with_batch(
                            suite,
                            &cases,
                            (17 * i + 7 * run + pi) % CORPUS,
                            width + 1,
                            |b| trial(b, i + run + pi + si),
                        )
                    };
                    if active {
                        // Keep every pool thread looking for work through
                        // a mirrored trial. Rotate the initiating thread.
                        let gate = std::sync::Barrier::new(width);
                        for i in 0..count + METHODS {
                            let done = std::sync::atomic::AtomicBool::new(false);
                            let result = pool.broadcast(|ctx| {
                                gate.wait();
                                if ctx.index() != (i + run) % width {
                                    let until = Instant::now() + std::time::Duration::from_secs(2);
                                    while !done.load(Relaxed) && Instant::now() < until {
                                        rayon::yield_now();
                                    }
                                    return None;
                                }
                                let row = measure(i);
                                done.store(true, Relaxed);
                                Some(row)
                            });
                            if i >= METHODS {
                                samples.push(result.into_iter().flatten().next().unwrap());
                            }
                        }
                    } else {
                        pool.install(|| {
                            for i in 0..count + METHODS {
                                let row = measure(i);
                                if i >= METHODS {
                                    samples.push(row);
                                }
                            }
                        });
                    }
                    for (i, s) in samples.into_iter().enumerate() {
                        print!(
                            "fractional,{active},{run},{suite:?},{mixed},{width},{i},{},{},{},{},{},{},{},{},{},{},{}",
                            s.probe_cpu,
                            s.probe_wall,
                            s.threads,
                            s.individual.work,
                            s.individual.span,
                            s.projected.work,
                            s.projected.span,
                            s.split_span,
                            s.columns.work,
                            s.columns.span,
                            s.column_split_span
                        );
                        for t in s.times {
                            print!(",{t}");
                        }
                        println!();
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "release CPU benchmark for Apple silicon"]
fn elapsed() {
    study(9, 48, false);
}

#[test]
#[ignore = "release CPU benchmark with polling workers"]
fn polling() {
    study(5, 24, true);
}

#[test]
fn matched_methods_verify_the_same_batch() {
    if !matrix_pair::has_sha3() {
        return;
    }
    let suite = MlDsaSuite::MlDsa65;
    let cases = corpus(suite, 1, true);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    pool.install(|| {
        with_batch(suite, &cases, 0, 3, |batch| {
            let s = trial(batch, 0);
            assert!(s.individual.work >= s.individual.span);
            assert!(s.projected.work >= s.projected.span);
            assert!(s.columns.work >= s.columns.span);
            assert!((1..=2).contains(&s.threads));
        })
    });
}
