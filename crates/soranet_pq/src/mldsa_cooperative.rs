//! Low-latency verification of one ordinary, unprepared ML-DSA-87 key at a time.
use crate::{MlDsaError, MlDsaSuite::MlDsa87};

/// An opt-in ML-DSA-87 verifier with up to four helper threads.
///
/// By default, construction starts four helpers on Arm SHA3 with `simd`. Reuse the
/// verifier across calls, even when every public key differs. No verification
/// requires a prior call or a prepared key. Up to nine scratch buffers
/// can hold public verification data until reuse or drop. No previous
/// verification result is reused. Helpers briefly poll between
/// jobs, then sleep. Dropping the verifier joins them. Prefer
/// [`crate::verify_mldsa`] when CPU time or throughput matters more than
/// individual latency, or when other work already occupies the cores.
#[derive(Debug)]
#[cfg_attr(
    not(all(feature = "simd", target_arch = "aarch64")),
    allow(
        missing_copy_implementations,
        reason = "Keep ownership identical on CPUs without helpers"
    )
)]
pub struct MlDsa87Verifier {
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    workers: Vec<arm::Worker>,
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    scratch: arm::Scratch,
}

impl MlDsa87Verifier {
    /// Start the helpers, if supported. Other CPUs use the ordinary verifier.
    ///
    /// # Errors
    /// Returns the OS error if a helper cannot be started.
    pub fn new() -> std::io::Result<Self> {
        Self::with_helper_limit(4)
    }

    /// Start at most `limit` helpers, capped at four. Zero uses ordinary
    /// verification. This limits threads, without reserving or pinning cores.
    ///
    /// # Errors
    /// Returns the OS error if a requested helper cannot be started.
    pub fn with_helper_limit(limit: usize) -> std::io::Result<Self> {
        #[cfg(not(all(feature = "simd", target_arch = "aarch64")))]
        let _ = limit;
        #[cfg(all(feature = "simd", target_arch = "aarch64"))]
        let workers = if super::matrix_pair::has_sha3() {
            (0..limit.min(arm::PAIRS))
                .map(arm::Worker::spawn)
                .collect::<std::io::Result<_>>()?
        } else {
            Vec::new()
        };
        Ok(Self {
            #[cfg(all(feature = "simd", target_arch = "aarch64"))]
            workers,
            #[cfg(all(feature = "simd", target_arch = "aarch64"))]
            scratch: arm::Scratch::default(),
        })
    }

    /// Verify a detached signature with an encoded public key. The caller
    /// hashes the message and completes any rows unavailable from helpers.
    /// Context and message lengths totalling 70 bytes or more use the
    /// ordinary verifier.
    ///
    /// # Errors
    /// Returns the same errors as [`crate::verify_mldsa`] with ML-DSA-87.
    pub fn verify(
        &mut self,
        public_key: &[u8],
        context: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), MlDsaError> {
        #[cfg(all(feature = "simd", target_arch = "aarch64"))]
        if !self.workers.is_empty()
            && context.len().saturating_add(message.len()) < super::KEY_RATE - super::MESSAGE_PREFIX
        {
            MlDsa87.validate_public_key(public_key)?;
            MlDsa87.validate_signature(signature)?;
            return arm::verify(
                &mut self.scratch,
                &self.workers,
                public_key,
                context,
                message,
                signature,
            )
            .map_err(|_| MlDsaError::VerificationFailed);
        }
        crate::verify_mldsa(MlDsa87, public_key, context, message, signature)
    }
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
mod arm {
    use std::{
        sync::{
            Arc, OnceLock,
            atomic::{AtomicUsize, Ordering::Relaxed},
            mpsc,
        },
        thread,
    };

    use super::super::{
        Error, KEY_RATE, ManuallyDrop, N, Poly, PolyVec, RowScratch, T1_PACKED_BYTES,
        VerificationDot, check_commitment, hint_rows, matrix_pair, mldsa87::VERIFIER,
        verification_challenge, w1_packed_bytes,
    };

    pub(super) const PAIRS: usize = 4;
    // Tickets 0..4 are primary helpers. If none arrived, open two
    // suffix tickets in reverse order after publishing the response.
    const CLOSED: usize = PAIRS + 2;
    const KEY_BYTES: usize = 32 + 8 * T1_PACKED_BYTES;
    const HINT_BYTES: usize = VERIFIER.omega + 8;
    const ROW: usize = w1_packed_bytes(VERIFIER.gamma2);
    // These are iteration limits, independent of the verification result.
    // The caller waits only for the work left after hashing tr and mu.
    const RESPONSE_SPINS: usize = 310;
    const GATHER_SPINS: usize = 460;
    const BETWEEN_JOB_POLLS: usize = 4096;
    type Packed = [u8; 2 * ROW];

    // Decode and transform in place, then publish the box. This transfers
    // ownership without copying 8 KiB of polynomials through OnceLock.
    #[derive(Default)]
    #[repr(align(128))]
    struct Transforms {
        z: ManuallyDrop<PolyVec<7>>,
        c: ManuallyDrop<Poly>,
        helpers: usize,
    }

    // Each request owns all public data the workers can touch. Late writes
    // can only reach this job, even after the caller starts another key.
    struct Job {
        key: [u8; KEY_BYTES],
        hint: [u8; HINT_BYTES],
        response: OnceLock<Box<Transforms>>,
        next: AtomicUsize,
        pairs: [Slot; PAIRS],
        // Helpers may supply some of row 1 in adjacent column pairs.
        // With two helpers each can also produce one final row.
        columns: [OnceLock<[[i32; N]; 2]>; 3],
        tail: [OnceLock<[u8; ROW]>; 2],
    }

    // Keep writes from adjacent helpers on separate Apple silicon cache lines.
    #[derive(Default)]
    #[repr(align(128))]
    struct Slot {
        result: OnceLock<Packed>,
    }

    #[derive(Default)]
    pub(super) struct Scratch(Vec<Arc<Job>>);

    impl std::fmt::Debug for Scratch {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Scratch")
                .field("buffers", &self.0.len())
                .finish()
        }
    }

    impl Scratch {
        fn acquire(
            &mut self,
            key: &[u8; KEY_BYTES],
            hint: &[u8; HINT_BYTES],
        ) -> (&Arc<Job>, Box<Transforms>) {
            for (i, slot) in self.0.iter_mut().enumerate() {
                // A worker may still be reading or publishing a previous
                // result. Only exclusive ownership allows recycling the slot.
                if let Some(job) = Arc::get_mut(slot) {
                    // Each of the seven polynomials is fully overwritten by
                    // decode_response before the box can be published again.
                    let response = job.response.take().unwrap_or_default();
                    job.key.copy_from_slice(key);
                    job.hint.copy_from_slice(hint);

                    *job.next.get_mut() = 0;
                    for slot in &mut job.pairs {
                        *slot = Slot::default();
                    }
                    for columns in &mut job.columns {
                        *columns = OnceLock::new();
                    }
                    for row in &mut job.tail {
                        *row = OnceLock::new();
                    }
                    return (&self.0[i], response);
                }
            }
            // Each worker can hold one active and one queued reference.
            // At most eight old jobs can be unavailable to the sole caller.
            debug_assert!(self.0.len() <= 2 * PAIRS);
            self.0.push(Arc::new(Job {
                key: *key,
                hint: *hint,
                response: OnceLock::new(),
                next: AtomicUsize::new(0),
                pairs: Default::default(),
                columns: Default::default(),
                tail: Default::default(),
            }));
            (self.0.last().expect("just pushed a job"), Box::default())
        }
    }

    impl Job {
        fn packer(&self) -> Option<impl FnMut(usize, [&[i32; N]; 7], &mut [u8]) + '_> {
            let response = self.response.get()?;
            let t1 = self.key[32..].as_chunks::<T1_PACKED_BYTES>().0;
            let hints = hint_rows::<8>(&self.hint, VERIFIER.omega)?;
            let mut scratch = ManuallyDrop::new(RowScratch::default());
            Some(move |i: usize, entries: [&[i32; N]; 7], out: &mut [u8]| {
                let dot = VerificationDot::Resident(entries, &response.z);
                scratch.pack(&t1[i], dot, &response.c, hints[i], VERIFIER.gamma2, out);
            })
        }

        fn project(&self, pair: usize, helper: bool) -> Option<Packed> {
            let rho = self.key.first_chunk()?;
            let mut rows = [[[0; N]; 7]; 2];
            // This expansion depends only on the encoded key. The caller
            // usually publishes the transforms while it is in progress.
            matrix_pair::expand_pair_87(rho, pair, &mut rows);
            // A fast helper can finish before a slower caller has decoded
            // z. Give publication a bounded chance to catch up. A rejected
            // signature never publishes and must not strand the worker.
            if helper && self.response.get().is_none() {
                for _ in 0..RESPONSE_SPINS {
                    std::hint::spin_loop();
                    if self.response.get().is_some() {
                        break;
                    }
                }
            }
            // Publish the columns before packing when they are on the
            // caller's critical path. A lone helper expands 14 + 6 + 14
            // streams, leaving 22 streams and all hashing on the caller.
            if helper {
                match self.response.get()?.helpers {
                    1 => {
                        self.publish_columns(0, rho);
                        self.publish_columns(1, rho);
                        self.publish_columns(2, rho);
                    }
                    3 => self.publish_columns(pair - 1, rho),
                    _ => {}
                }
            }
            let mut pack = self.packer()?;
            let mut output = [0; 2 * ROW];
            for (lane, out) in output.chunks_exact_mut(ROW).enumerate() {
                pack(2 * pair + lane, rows[lane].each_ref(), out);
            }
            Some(output)
        }

        fn project_row(&self, row: usize) -> Option<[u8; ROW]> {
            let mut entries = [[0; N]; 7];
            matrix_pair::expand_row_87(self.key.first_chunk()?, row, &mut entries);
            let mut out = [0; ROW];
            self.packer()?(row, entries.each_ref(), &mut out);
            Some(out)
        }

        fn publish_columns(&self, lane: usize, rho: &[u8; 32]) {
            let _ = self.columns[lane].set(matrix_pair::row_one_columns_87(rho, lane));
        }

        fn run(&self) {
            // Assign work by arrival, independent of which mailboxes were
            // full. Reserve the first two rows for the last arrival. All
            // atomics are scheduling hints, only OnceLock publishes data.
            let ticket = self.next.fetch_add(1, Relaxed);
            if ticket < PAIRS {
                self.run_pair((ticket + 1) % PAIRS);
            } else if ticket < CLOSED {
                // Work from the back towards the caller. If a second
                // helper has not claimed rows 4–5 by the time rows 6–7
                // finish, the first can claim them before the cutoff.
                let pair = PAIRS - 1 - (ticket - PAIRS);
                if let Some(rows) = self.project(pair, false) {
                    let _ = self.pairs[pair].result.set(rows);
                }
                if ticket == PAIRS
                    && self
                        .next
                        .compare_exchange(PAIRS + 1, CLOSED, Relaxed, Relaxed)
                        .is_ok()
                    && let Some(rows) = self.project(2, false)
                {
                    let _ = self.pairs[2].result.set(rows);
                }
            }
        }

        /// Called before row 4 and, if needed, before row 6. Never wait
        /// for a late worker or accept a partially published suffix.
        fn take_suffix(&self, out: &mut [u8]) -> bool {
            self.next.store(CLOSED, Relaxed);
            let Some(last) = self.pairs[3].result.get() else {
                return false;
            };
            let (first, end) = out.split_at_mut(out.len() - last.len());
            if !first.is_empty() {
                let Some(rows) = self.pairs[2].result.get() else {
                    return false;
                };
                first.copy_from_slice(rows);
            }
            end.copy_from_slice(last);
            true
        }

        fn run_pair(&self, pair: usize) {
            let Some(rows) = self.project(pair, true) else {
                return;
            };
            let _ = self.pairs[pair].result.set(rows);
            let helpers = self.response.get().expect("completed projection").helpers;
            if helpers == 1 {
                if let Some(last) = self.project(3, false) {
                    let _ = self.pairs[3].result.set(last);
                }
            } else if helpers == 2 {
                // Publish the primary pair before the additional streams.
                let lane = pair - 1;
                self.publish_columns(lane, self.key.first_chunk().expect("fixed public key"));
                if let Some(row) = self.project_row(6 + lane) {
                    let _ = self.tail[lane].set(row);
                }
            }
        }

        /// Pack the first two rows. With one helper, also compute rows
        /// 4–5 and report whether the caller has finished rows 6–7.
        fn head(
            &self,
            hash: matrix_pair::KeyHash<'_>,
            context: &[u8],
            message: &[u8],
            rows: &mut [u8],
            single: bool,
        ) -> Result<([u8; 64], bool), Error> {
            let rho = self.key.first_chunk().ok_or_else(Error::new)?;
            let mut entries = [[0; N]; 8];
            let mut pack = self.packer().ok_or_else(Error::new)?;
            let mu = if single {
                // Complete the independent middle rows before checking
                // which columns of row one the helper has published.
                let mut middle = [[[0; N]; 7]; 2];
                let mu = matrix_pair::short_mu_with_rows_87(
                    hash,
                    context,
                    message,
                    rho,
                    &mut entries,
                    Some(&mut middle),
                );
                for (i, row) in middle.iter().enumerate() {
                    pack(
                        4 + i,
                        row.each_ref(),
                        &mut rows[(4 + i) * ROW..(5 + i) * ROW],
                    );
                }
                mu
            } else {
                matrix_pair::short_mu_with_head_87(hash, context, message, rho, &mut entries)
            };
            let (first, last) = entries.split_first_chunk_mut::<7>().expect("eight entries");
            pack(0, first.each_ref(), &mut rows[..ROW]);
            // A delayed primary pair is a signal to start the last two
            // rows locally while the helper catches up.
            let mut last_local = false;
            if single {
                if self.pairs[1].result.get().is_none() {
                    rows[6 * ROW..]
                        .copy_from_slice(&self.project(3, false).ok_or_else(Error::new)?);
                    last_local = true;
                }
            }
            // Reuse row 0's storage for any columns the helpers have
            // not yet published. With two helpers start at columns 4–5.
            for (i, cols) in first.as_chunks_mut::<2>().0.iter_mut().enumerate().rev() {
                if self.columns[i].get().is_none() {
                    *cols = matrix_pair::row_one_columns_87(rho, i);
                }
            }
            let row = core::array::from_fn(|col| {
                if col == 6 {
                    &last[0]
                } else {
                    self.columns[col / 2]
                        .get()
                        .map_or(&first[col], |cols| &cols[col % 2])
                }
            });
            pack(1, row, &mut rows[ROW..2 * ROW]);
            Ok((mu, last_local))
        }

        fn commitment(
            &self,
            hash: matrix_pair::KeyHash<'_>,
            context: &[u8],
            message: &[u8],
        ) -> Result<[u8; 64], Error> {
            let mut transcript = [0; 64 + 8 * ROW];
            let (mu, rows) = transcript.split_at_mut(64);
            let helpers = self.response.get().ok_or_else(Error::new)?.helpers;
            let local = helpers < PAIRS;
            let (digest, last_local) = if local {
                self.head(hash, context, message, rows, helpers == 1)?
            } else {
                (matrix_pair::short_mu(hash, context, message), false)
            };
            mu.copy_from_slice(&digest);
            let mut spins = GATHER_SPINS;
            for (i, out) in rows
                .chunks_exact_mut(2 * ROW)
                .enumerate()
                .take(if helpers == 1 { 2 } else { 3 })
                .skip(usize::from(local))
            {
                self.gather(i, out, &mut spins)?;
            }

            if last_local {
                return Ok(matrix_pair::finish_commitment([0; 25], &transcript));
            }

            // Six packed rows make 832 bytes including mu. Absorb the six
            // complete SHAKE256 blocks while the last rows finish. The 16
            // unabsorbed bytes stay in the transcript ahead of those rows.
            const END: usize = 64 + 6 * ROW;
            const READY: usize = END / KEY_RATE * KEY_RATE;
            let (state, offset) = if self.pairs[3].result.get().is_none() {
                (matrix_pair::start_commitment(&transcript[..READY]), READY)
            } else {
                ([0; 25], 0)
            };
            self.gather(3, &mut transcript[END..], &mut spins)?;
            Ok(matrix_pair::finish_commitment(state, &transcript[offset..]))
        }

        fn gather(&self, i: usize, out: &mut [u8], spins: &mut usize) -> Result<(), Error> {
            let slot = &self.pairs[i];
            let helpers = self.response.get().ok_or_else(Error::new)?.helpers;
            let split = i == 3 && helpers == 2;
            // One shared budget for all rows. Either a whole pair or two
            // individual rows can finish the transcript.
            while *spins > 0
                && slot.result.get().is_none()
                && !(split && self.tail.iter().all(|row| row.get().is_some()))
            {
                std::hint::spin_loop();
                *spins -= 1;
            }
            if let Some(ready) = slot.result.get() {
                out.copy_from_slice(ready);
            } else if i == 3 && self.tail.iter().any(|r| r.get().is_some()) {
                for (lane, dst) in out.chunks_exact_mut(ROW).enumerate() {
                    if let Some(row) = self.tail[lane].get() {
                        dst.copy_from_slice(row);
                    } else {
                        dst.copy_from_slice(&self.project_row(6 + lane).ok_or_else(Error::new)?);
                    }
                }
            } else {
                out.copy_from_slice(&self.project(i, false).ok_or_else(Error::new)?);
            }
            Ok(())
        }
    }

    #[derive(Debug)]
    pub(super) struct Worker {
        sender: Option<mpsc::SyncSender<Arc<Job>>>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl Worker {
        pub(super) fn spawn(pair: usize) -> std::io::Result<Self> {
            let (sender, receiver) = mpsc::sync_channel::<Arc<Job>>(1);
            let handle = thread::Builder::new()
                .name(format!("mldsa87-{pair}"))
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        job.run();
                        drop(job);
                        // Poll across the gap between successive calls in a
                        // burst. Unlike the caller, helpers can afford to
                        // poll longer without extending verification latency.
                        'active: loop {
                            for _ in 0..BETWEEN_JOB_POLLS {
                                std::hint::spin_loop();
                                match receiver.try_recv() {
                                    Ok(job) => {
                                        job.run();
                                        continue 'active;
                                    }
                                    Err(mpsc::TryRecvError::Empty) => {}
                                    Err(mpsc::TryRecvError::Disconnected) => return,
                                }
                            }
                            break;
                        }
                    }
                })?;
            Ok(Self {
                sender: Some(sender),
                handle: Some(handle),
            })
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            self.sender.take();
            if let Some(thread) = self.handle.take() {
                let _ = thread.join();
            }
        }
    }

    pub(super) fn verify(
        scratch: &mut Scratch,
        workers: &[Worker],
        key: &[u8],
        context: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        super::super::prefetch(signature);
        let (job, mut response) = scratch.acquire(
            key.try_into().map_err(|_| Error::new())?,
            signature.last_chunk().ok_or_else(Error::new)?,
        );
        for worker in workers {
            if let Some(sender) = &worker.sender {
                let _ = sender.try_send(Arc::clone(job));
            }
        }

        // ExpandA depends only on rho and the coordinates. Overlap all
        // fourteen streams per worker with validation and the eight forward NTTs.
        let (commitment, hints) = VERIFIER
            .decode_response(signature, &mut response.z, false)
            .inspect_err(|_| job.next.store(CLOSED, Relaxed))?;
        // If a helper has started, it will participate in the primary
        // schedule and the caller will not need a head start on row 6.
        let early =
            (job.next.load(Relaxed) == 0).then(|| job.key.first_chunk().expect("fixed public key"));
        let (hash, sampled) = matrix_pair::start_key_hash(key, commitment, VERIFIER.tau, early);
        response.c = ManuallyDrop::new(sampled);
        verification_challenge(&mut response.c);
        // Close primary admission in the same operation that counts it.
        response.helpers = job.next.swap(CLOSED, Relaxed);
        let helpers = response.helpers;
        job.response.set(response).map_err(|_| Error::new())?;
        if helpers == 0 {
            // Run the ordinary schedule. Until row 4 a delayed worker
            // can still help with the suffix, without extending a wait.
            job.next.store(PAIRS, Relaxed);
            let response = job.response.get().ok_or_else(Error::new)?;
            let (rho, packed) = job.key.split_first_chunk().ok_or_else(Error::new)?;
            let t1 = packed.as_chunks::<T1_PACKED_BYTES>().0;
            let mut scratch = ManuallyDrop::new(RowScratch::default());
            let expected = matrix_pair::commitment::<8, 7>(
                rho,
                hash,
                ROW,
                context,
                message,
                |out| job.take_suffix(out),
                |i, entries, out| {
                    let dot = VerificationDot::Resident(entries.each_ref(), &response.z);
                    scratch.pack(&t1[i], dot, &response.c, hints[i], VERIFIER.gamma2, out);
                },
            );
            return check_commitment(commitment, &expected);
        }
        let expected = job.commitment(hash, context, message)?;
        check_commitment(commitment, &expected)
    }

    #[test]
    fn a_delayed_worker_cannot_publish_into_a_new_job() {
        use crate::{
            MlDsaSuite::MlDsa87, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
        };
        // No thread consumes the mailbox until both calls have returned.
        // The second call will find it full and must still check its own key.
        let (sender, receiver) = mpsc::sync_channel(1);
        let workers = [Worker {
            sender: Some(sender),
            handle: None,
        }];
        let mut scratch = Scratch::default();
        for seed in [1, 2] {
            let key = generate_mldsa_keypair_from_fips_seed(MlDsa87, &[seed; 32]).unwrap();
            let msg = [seed; 32];
            let sig = sign_mldsa_deterministic(MlDsa87, key.secret_key(), &[], &msg).unwrap();
            verify(
                &mut scratch,
                &workers,
                key.public_key(),
                &[],
                &msg,
                sig.as_bytes(),
            )
            .unwrap();
            assert!(
                verify(
                    &mut scratch,
                    &workers,
                    key.public_key(),
                    &[],
                    b"wrong",
                    sig.as_bytes()
                )
                .is_err()
            );
        }
        assert_eq!(scratch.0.len(), 2);
        let late = receiver.try_recv().unwrap();
        late.run();
        assert_eq!(late.response.get().unwrap().helpers, 0);
        assert!(late.pairs.iter().all(|p| p.result.get().is_none()));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn rejected_response_closes_queued_work() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let workers = [Worker {
            sender: Some(sender),
            handle: None,
        }];
        let mut scratch = Scratch::default();
        let mut sig = vec![0; crate::MlDsaSuite::MlDsa87.signature_len()];
        for bad_end in [0, u8::MAX] {
            // Zero packed z violates the norm bound. An excessive final
            // hint count fails even earlier, before the unpack.
            *sig.last_mut().unwrap() = bad_end;
            assert!(verify(&mut scratch, &workers, &[1; KEY_BYTES], &[], &[], &sig).is_err());
            let late = receiver.try_recv().unwrap();
            assert_eq!(late.next.load(Relaxed), CLOSED);
            late.run();
            assert!(late.response.get().is_none());
            assert!(late.pairs.iter().all(|p| p.result.get().is_none()));
        }
    }

    #[test]
    fn reuse_waits_for_the_last_worker_and_discards_all_publications() {
        let mut scratch = Scratch::default();
        let (first, mut response) = scratch.acquire(&[1; KEY_BYTES], &[0; HINT_BYTES]);
        let first = Arc::clone(first);
        let address = Arc::as_ptr(&first);
        let storage = core::ptr::from_ref(&*response);
        response.helpers = PAIRS;
        assert!(first.response.set(response).is_ok());
        for i in 0..PAIRS {
            first.run();
            assert!(first.pairs[(i + 1) % PAIRS].result.get().is_some());
        }
        for cols in &first.columns {
            cols.set([[42; N]; 2]).unwrap();
        }
        for row in &first.tail {
            row.set([1; ROW]).unwrap();
        }
        let mut active = vec![first];
        for i in 1..2 * PAIRS {
            active.push(Arc::clone(
                scratch.acquire(&[i as u8; KEY_BYTES], &[0; HINT_BYTES]).0,
            ));
        }
        let (current, _) = scratch.acquire(&[7; KEY_BYTES], &[1; HINT_BYTES]);
        assert!(active.iter().all(|old| !Arc::ptr_eq(old, current)));
        assert_eq!(scratch.0.len(), 2 * PAIRS + 1);
        drop(active.remove(0));
        let (fresh, storage2) = scratch.acquire(&[17; KEY_BYTES], &[2; HINT_BYTES]);
        assert_eq!(Arc::as_ptr(fresh), address);
        assert_eq!(core::ptr::from_ref(&*storage2), storage);
        assert_eq!(fresh.key, [17; KEY_BYTES]);
        assert_eq!(fresh.hint, [2; HINT_BYTES]);
        assert!(fresh.response.get().is_none());
        assert_eq!(fresh.next.load(Relaxed), 0);
        assert!(fresh.columns.iter().all(|c| c.get().is_none()));
        assert!(fresh.tail.iter().all(|row| row.get().is_none()));
        assert!(fresh.pairs.iter().all(|slot| slot.result.get().is_none()));
    }

    #[test]
    fn late_suffix_is_optional_and_never_changes_the_transcript() {
        use crate::{
            MlDsaSuite::MlDsa87, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
        };
        let keys = generate_mldsa_keypair_from_fips_seed(MlDsa87, &[0x49; 32]).unwrap();
        let pk = keys.public_key();
        let msg = &[0x42; 32];
        let signature = sign_mldsa_deterministic(MlDsa87, keys.secret_key(), &[], msg).unwrap();
        let sig = signature.as_bytes();
        let rho = pk.first_chunk().unwrap();
        let mut scratch = Scratch::default();
        for mask in 0..4 {
            let (job, mut response) =
                scratch.acquire(pk.try_into().unwrap(), sig.last_chunk().unwrap());
            let (commitment, _) = VERIFIER
                .decode_response(sig, &mut response.z, false)
                .unwrap();
            let (hash, sampled) =
                matrix_pair::start_key_hash(pk, commitment, VERIFIER.tau, Some(rho));
            response.c = ManuallyDrop::new(sampled);
            verification_challenge(&mut response.c);
            response.helpers = 0;
            assert!(job.response.set(response).is_ok());
            job.next.store(PAIRS, Relaxed);
            match mask {
                // Only rows 4–5. Simulate the first worker holding its ticket.
                1 => {
                    assert_eq!(job.next.fetch_add(1, Relaxed), PAIRS);
                    job.run();
                }
                // Only rows 6–7. A second worker holds the other ticket.
                2 => {
                    let last = job.project(3, false).unwrap();
                    job.pairs[3].result.set(last).unwrap();
                }
                // A single worker claims and completes both pairs.
                3 => job.run(),
                _ => {}
            }
            let mut packed = 0;
            let mut pack = job.packer().unwrap();
            let actual = matrix_pair::commitment::<8, 7>(
                rho,
                hash,
                ROW,
                &[],
                msg,
                |out| job.take_suffix(out),
                |i, entries, out| {
                    assert_eq!(i, packed);
                    packed += 1;
                    pack(i, entries.each_ref(), out);
                },
            );
            assert_eq!(packed, [8, 8, 6, 4][mask]);
            check_commitment(commitment, &actual).unwrap();
            assert!(job.next.load(Relaxed) >= CLOSED);
            job.run();
            assert_eq!(job.pairs[2].result.get().is_some(), mask & 1 != 0);
            assert_eq!(job.pairs[3].result.get().is_some(), mask & 2 != 0);
        }
    }

    #[test]
    fn every_subset_of_helper_results_gives_the_same_commitment() {
        use crate::{
            MlDsaSuite::MlDsa87, generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic,
        };
        let key = generate_mldsa_keypair_from_fips_seed(MlDsa87, &[0xb9; 32]).unwrap();
        let context = b"domain";
        let msg = &[0x76; 63];
        let sig = sign_mldsa_deterministic(MlDsa87, key.secret_key(), context, msg).unwrap();
        let pk = key.public_key();
        let sig = sig.as_bytes();
        verify(&mut Scratch::default(), &[], pk, context, msg, sig).unwrap();
        let mut scratch = Scratch::default();
        // Force each admission count and all subsets of workers that
        // finish in time. No scheduler assumptions enter this test.
        for helpers in 1..=PAIRS {
            for mask in 0..1 << helpers {
                let (job, mut response) =
                    scratch.acquire(pk.try_into().unwrap(), sig.last_chunk().unwrap());
                let (commitment, _) = VERIFIER
                    .decode_response(sig, &mut response.z, false)
                    .unwrap();
                let (hash, sampled) =
                    matrix_pair::start_key_hash(pk, commitment, VERIFIER.tau, None);
                response.c = ManuallyDrop::new(sampled);
                verification_challenge(&mut response.c);
                response.helpers = helpers;
                // Expansion can also beat publication and return nothing.
                job.run_pair(1);
                assert!(job.pairs[1].result.get().is_none());
                assert!(job.response.set(response).is_ok());
                for ticket in 0..helpers {
                    if mask & (1 << ticket) != 0 {
                        let pair = (ticket + 1) % PAIRS;
                        job.run_pair(pair);
                        assert!(job.pairs[pair].result.get().is_some());
                        if helpers < PAIRS {
                            assert!(job.columns[ticket].get().is_some());
                        }
                        if helpers == 2 {
                            assert!(job.tail[ticket].get().is_some());
                        } else if helpers == 1 {
                            assert!(job.columns[1].get().is_some());
                            assert!(job.columns[2].get().is_some());
                            assert!(job.pairs[3].result.get().is_some());
                        }
                    }
                }
                let expected = job.commitment(hash, context, msg).unwrap();
                check_commitment(commitment, &expected).unwrap();
                if helpers == 1 {
                    // Leave the primary pair available without the last
                    // pair. The ordinary gather must supply that suffix.
                    let job = Arc::get_mut(&mut scratch.0[0]).unwrap();
                    job.pairs[3].result.take();
                    job.columns[2].take();
                    let (hash, _) = matrix_pair::start_key_hash(pk, commitment, VERIFIER.tau, None);
                    assert_eq!(job.commitment(hash, context, msg).unwrap(), expected);
                }
                // Columns can be visible before a primary pair, or a
                // final row can arrive after its primary result is read.
                let job = Arc::get_mut(&mut scratch.0[0]).unwrap();
                for pair in &mut job.pairs {
                    pair.result.take();
                }
                job.tail[0].take();
                let (hash, _) = matrix_pair::start_key_hash(pk, commitment, VERIFIER.tau, None);
                let partial = job.commitment(hash, context, msg).unwrap();
                assert_eq!(partial, expected);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_mldsa_keypair_from_fips_seed, sign_mldsa_deterministic, verify_mldsa};

    #[test]
    fn helper_limits_preserve_verification() {
        let key = generate_mldsa_keypair_from_fips_seed(MlDsa87, &[0x89; 32]).unwrap();
        let msg = &[0x13; 32];
        let sig = sign_mldsa_deterministic(MlDsa87, key.secret_key(), &[], msg).unwrap();
        for limit in [0, 1, 2, 3, 4, usize::MAX] {
            let mut verifier = MlDsa87Verifier::with_helper_limit(limit).unwrap();
            #[cfg(all(feature = "simd", target_arch = "aarch64"))]
            assert_eq!(
                verifier.workers.len(),
                if super::super::matrix_pair::has_sha3() {
                    limit.min(4)
                } else {
                    0
                }
            );
            for _ in 0..8 {
                verifier
                    .verify(key.public_key(), &[], msg, sig.as_bytes())
                    .unwrap();
                assert!(
                    verifier
                        .verify(key.public_key(), &[], b"changed", sig.as_bytes())
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn fresh_keys_rejections_and_short_message_boundary_match_individual_checks() {
        let mut verifier = MlDsa87Verifier::new().unwrap();
        for (seed, (prefix, bytes)) in [
            (0, 0),
            (0, 32),
            (0, 69),
            (69, 0),
            (5, 64),
            (6, 64),
            (0, 70),
            (255, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let key =
                generate_mldsa_keypair_from_fips_seed(MlDsa87, &[1 + seed as u8; 32]).unwrap();
            let pk = key.public_key();
            let context = vec![0x44; prefix];
            let msg = vec![0x5b; bytes];
            let sig = sign_mldsa_deterministic(MlDsa87, key.secret_key(), &context, &msg).unwrap();
            let sig = sig.as_bytes();
            let mut check = |pk: &[u8], ctx: &[u8], msg: &[u8], sig: &[u8], valid| {
                let expected = verify_mldsa(MlDsa87, pk, ctx, msg, sig);
                assert_eq!(expected.is_ok(), valid);
                let actual = verifier.verify(pk, ctx, msg, sig);
                assert_eq!(
                    actual.map_err(|e| e.to_string()),
                    expected.map_err(|e| e.to_string())
                );
            };
            check(pk, &context, &msg, sig, true);
            check(pk, &context, b"changed", sig, false);
            check(pk, &[0; 256], &msg, sig, false);
            check(&pk[1..], &context, &msg, sig, false);
            check(&vec![0; pk.len()], &context, &msg, sig, false);
            check(pk, &context, &msg, &sig[1..], false);
            check(pk, &context, &msg, &vec![0; sig.len()], false);
            for i in [0, 64, sig.len() - 1] {
                let mut altered = sig.to_vec();
                if i == 64 {
                    altered[i..i + 4].fill(0);
                } else {
                    altered[i] ^= 0x80;
                }
                check(pk, &context, &msg, &altered, false);
            }
            for offset in (32..pk.len()).step_by(super::super::T1_PACKED_BYTES) {
                let mut wrong = pk.to_vec();
                wrong[offset] ^= 1;
                check(&wrong, &context, &msg, sig, false);
            }
            check(pk, &context, &msg, sig, true);
        }
    }
}
