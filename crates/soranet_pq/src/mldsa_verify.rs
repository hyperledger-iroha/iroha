//! FIPS 204 verification with streamed or caller-prepared public matrix entries.
//!
//! The polynomial scratch wrapped in `ManuallyDrop` is derived solely from
//! the public key and signature. It contains no secret key, signing mask or
//! message bytes. Skip the volatile wipe only for these local public values.
//! The same polynomial types still zeroize on drop in key generation and signing.
use super::{
    backend::{mldsa44, mldsa65, mldsa87, shake256_into},
    mldsa_primitives::{
        KEY_RATE, MIN_SQUEEZES, N, Poly, PolyVec, T1_PACKED_BYTES, VerificationDot,
        matrix_product_rows, pack_verified_w1, poly_challenge, unpack_z_into, vec_chknorm, vec_ntt,
        verification_challenge, verification_ntt, verification_product, verification_t1,
        w1_packed_bytes, z_packed_bytes,
    },
    prepared::PreparedKey,
};

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
use super::mldsa_primitives::matrix_pair;
use core::mem::ManuallyDrop;
use ml_dsa::Error;

#[path = "mldsa_cooperative.rs"]
mod cooperative;
pub use cooperative::MlDsa87Verifier;

const MAX_PACKED_W1: usize = 1024; // Eight rows of 128 bytes in ML-DSA-87.
const MESSAGE_PREFIX: usize = 64 + 2; // tr || pure ML-DSA || empty context.

#[cfg(all(feature = "simd", target_os = "macos", target_arch = "aarch64"))]
#[inline]
fn prefetch(data: &[u8]) {
    for line in data.chunks(128) {
        // SAFETY: every chunk is nonempty and belongs to the
        // borrowed input. PRFM is a read hint with no output.
        #[allow(unsafe_code)]
        unsafe {
            core::arch::asm!(
                "prfm pldl1keep, [{addr}]",
                addr = in(reg) line.as_ptr(),
                options(nostack, readonly, preserves_flags)
            );
        }
    }
}

/// Reuse a product polynomial for every row, also expanding t1 here for encoded keys.
/// Keep each 16-coefficient NEON group within a single 64-byte region,
/// even if this polynomial straddles a page boundary.
#[cfg_attr(
    all(feature = "simd", target_arch = "aarch64", target_feature = "neon"),
    repr(align(64))
)]
#[derive(Default)]
struct RowScratch {
    row: Poly,
}

impl RowScratch {
    #[inline]
    fn pack<const L: usize>(
        &mut self,
        t1: &[u8; T1_PACKED_BYTES],
        dot: VerificationDot<'_, L>,
        challenge: &Poly,
        hints: &[u8],
        gamma2: i32,
        output: &mut [u8],
    ) {
        verification_t1(t1, &mut self.row);
        verification_product(&mut self.row, dot, challenge, None);
        pack_verified_w1(output, &mut self.row, hints, gamma2);
    }

    fn pack_prepared<const K: usize, const L: usize>(
        &mut self,
        key: &PreparedKey<K, L>,
        z: &PolyVec<L>,
        challenge: &Poly,
        hints: &[&[u8]; K],
        gamma2: i32,
        output: &mut [u8],
    ) {
        let row_bytes = w1_packed_bytes(gamma2);
        for (i, out) in output.chunks_exact_mut(row_bytes).enumerate() {
            let row = key.matrix[i].polys.each_ref().map(|p| &p.coeffs);
            verification_product(
                &mut self.row,
                VerificationDot::Resident(row, z),
                challenge,
                Some(&key.t1_hat.polys[i]),
            );
            pack_verified_w1(out, &mut self.row, hints[i], gamma2);
        }
    }
}

pub(super) struct Parameters<const K: usize, const L: usize> {
    pub(super) tau: usize,
    pub(super) beta: i32,
    pub(super) gamma1: i32,
    pub(super) gamma2: i32,
    pub(super) omega: usize,
    pub(super) commitment_bytes: usize,
}

enum Key<'a, const K: usize, const L: usize> {
    Encoded {
        bytes: &'a [u8],
        rho: &'a [u8; 32],
        t1: &'a [[u8; T1_PACKED_BYTES]],
    },
    Prepared(&'a PreparedKey<K, L>),
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
enum PairKeys<'a, const K: usize, const L: usize> {
    Encoded([&'a [u8]; 2]),
    Prepared([&'a PreparedKey<K, L>; 2]),
}

/// Validate `HintBitUnpack` once, before the matrix expansion or any indexed access.
fn hint_rows<const K: usize>(encoded: &[u8], omega: usize) -> Option<[&[u8]; K]> {
    let (indices, ends) = encoded.split_at_checked(omega)?;
    let mut rows = [&[][..]; K];
    let mut start = 0;
    for (row, &end) in rows.iter_mut().zip(<&[u8; K]>::try_from(ends).ok()?) {
        let end = usize::from(end);
        *row = indices.get(start..end)?;
        if row.windows(2).any(|pair| pair[0] >= pair[1]) {
            return None;
        }
        start = end;
    }
    indices[start..]
        .iter()
        .all(|&byte| byte == 0)
        .then_some(rows)
}

impl super::MlDsaSuite {
    /// Estimated number of two-state Keccak calls saved by verifying two
    /// encoded keys together, given message lengths in bytes and empty contexts.
    ///
    /// This scheduling estimate assumes the Arm SHA3 kernel and no extra
    /// rejection squeezes. The estimate is independent of
    /// the local CPU and has no bearing on signature validity.
    #[must_use]
    pub fn verification_pair_savings(self, lengths: [usize; 2]) -> usize {
        match self {
            Self::MlDsa44 => mldsa44::VERIFIER.pair_savings(lengths),
            Self::MlDsa65 => mldsa65::VERIFIER.pair_savings(lengths),
            Self::MlDsa87 => mldsa87::VERIFIER.pair_savings(lengths),
        }
    }
}

impl<const K: usize, const L: usize> Parameters<K, L> {
    fn decode_response<'s>(
        &self,
        signature: &'s [u8],
        z: &mut PolyVec<L>,
        prepared: bool,
    ) -> Result<(&'s [u8], [&'s [u8]; K]), Error> {
        let (commitment, tail) = signature
            .split_at_checked(self.commitment_bytes)
            .ok_or_else(Error::new)?;
        let z_bytes = z_packed_bytes(self.gamma1);
        let (packed_z, hints) = tail.split_at_checked(L * z_bytes).ok_or_else(Error::new)?;
        let rows = hint_rows::<K>(hints, self.omega).ok_or_else(Error::new)?;
        for (poly, encoded) in z.polys.iter_mut().zip(packed_z.chunks_exact(z_bytes)) {
            unpack_z_into(encoded, self.gamma1, poly);
        }
        if vec_chknorm(z, self.gamma1 - self.beta) {
            return Err(Error::new());
        }
        // ẑ must use the same frequency order as the matrix it multiplies.
        if prepared {
            for poly in &mut z.polys {
                verification_ntt(poly);
            }
        } else {
            vec_ntt(z);
        }
        Ok((commitment, rows))
    }

    fn pair_savings(&self, lengths: [usize; 2]) -> usize {
        // Compare Keccak-f calls, including the one-shot verifier's
        // overlap with ExpandA. Each matrix entry normally takes five
        // squeezes and SampleInBall takes one. Rejections can add work
        // to either schedule but never change the verification equation.
        // Count the prefix and padding without overflowing on usize::MAX.
        let [a, b] = lengths.map(|n| n / KEY_RATE + (n % KEY_RATE + MESSAGE_PREFIX) / KEY_RATE + 1);
        let matrix_and_challenge = K * L * MIN_SQUEEZES + 1;
        let key = (32 + K * T1_PACKED_BYTES) / KEY_RATE + 1;
        let row = w1_packed_bytes(self.gamma2);
        let commitment = (64 + K * row) / KEY_RATE + 1;
        // These commitment blocks depend on the last matrix row and
        // cannot overlap any matrix squeeze in a one-shot verification.
        let suffix = commitment - (64 + (K - 1) * row) / KEY_RATE;
        let individual = |blocks: usize| {
            let chain = key + blocks + commitment;
            chain.max(suffix + (matrix_and_challenge + chain - suffix).div_ceil(2))
        };
        // The two independent challenge squeezes and both matrices
        // occupy otherwise idle lanes on the longer chain.
        let paired = key + commitment + a.max(b).max(matrix_and_challenge + (a + b).div_ceil(2));
        individual(a) + individual(b) - paired
    }

    pub(super) fn verify_prepared_pair(
        &self,
        keys: [&PreparedKey<K, L>; 2],
        messages: [&[u8]; 2],
        signatures: [&[u8]; 2],
    ) -> Result<(), Error> {
        // With resident matrices there are no ExpandA calls to overlap.
        // Every common commitment block saves one permutation call.
        #[cfg(all(feature = "simd", target_arch = "aarch64"))]
        if matrix_pair::has_sha3() {
            return self.verify_pair(PairKeys::Prepared(keys), messages, signatures);
        }
        for i in 0..2 {
            self.verify(Key::Prepared(keys[i]), signatures[i], messages[i], &[])?;
        }
        Ok(())
    }

    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    #[expect(
        clippy::inline_always,
        reason = "separate prepared and encoded stack frames"
    )]
    #[inline(always)]
    fn verify_pair(
        &self,
        keys: PairKeys<'_, K, L>,
        messages: [&[u8]; 2],
        signatures: [&[u8]; 2],
    ) -> Result<(), Error> {
        // The first 64 bytes stay zero. The paired sponges carry mu into
        // these positions after the independent matrix products are ready.
        let mut transcript = [[0; 64 + MAX_PACKED_W1]; 2];
        let mut z = ManuallyDrop::new(PolyVec::<L>::default());
        let mut scratch = ManuallyDrop::new(RowScratch::default());
        let row_bytes = w1_packed_bytes(self.gamma2);
        let end = 64 + K * row_bytes;
        let hashes = match keys {
            PairKeys::Encoded(encoded) => matrix_pair::KeyHashes::Encoded(encoded),
            PairKeys::Prepared(prepared) => {
                matrix_pair::KeyHashes::Prepared(prepared.map(|key| &key.tr))
            }
        };
        let mut buffers = [[0; KEY_RATE]; 4];
        let mut chains = matrix_pair::MessagePair::new(hashes, messages, &mut buffers);
        let mut challenges = ManuallyDrop::new(
            chains.challenges(signatures.map(|s| &s[..self.commitment_bytes]), self.tau),
        );
        for lane in 0..2 {
            let (_, hints) = self.decode_response(
                signatures[lane],
                &mut z,
                matches!(keys, PairKeys::Prepared(_)),
            )?;
            let challenge = &mut challenges[lane];
            verification_challenge(challenge);
            let out = &mut transcript[lane][64..end];
            match keys {
                PairKeys::Encoded(encoded) => {
                    let (rho, packed) = encoded[lane].split_first_chunk().ok_or_else(Error::new)?;
                    let (t1, _) = packed.as_chunks::<T1_PACKED_BYTES>();
                    chains.verification_rows::<K, L>(rho, |i, row| {
                        let start = i * row_bytes;
                        scratch.pack(
                            &t1[i],
                            VerificationDot::Resident(row.each_ref(), &z),
                            challenge,
                            hints[i],
                            self.gamma2,
                            &mut out[start..start + row_bytes],
                        );
                    });
                }
                PairKeys::Prepared(prepared) => {
                    scratch.pack_prepared(prepared[lane], &z, challenge, &hints, self.gamma2, out);
                }
            }
        }
        let expected = chains.finish(transcript.each_ref().map(|x| &x[..end]));
        for (sig, hash) in signatures.iter().zip(&expected) {
            check_commitment(&sig[..self.commitment_bytes], hash)?;
        }
        Ok(())
    }

    // Specialize the two callers so a prepared verification does not
    // reserve stack space for the encoded-key fallback.
    #[expect(
        clippy::inline_always,
        reason = "separate prepared and encoded stack frames"
    )]
    #[inline(always)]
    fn verify(
        &self,
        key: Key<'_, K, L>,
        signature: &[u8],
        message: &[u8],
        context: &[u8],
    ) -> Result<(), Error> {
        let context_len = u8::try_from(context.len()).map_err(|_| Error::new())?;
        // On Apple silicon, request one cache line at a time. Bound the
        // work to the fixed sizes of an encoded ML-DSA-87 verification.
        #[cfg(all(
            feature = "simd",
            target_os = "macos",
            target_arch = "aarch64",
            target_feature = "neon",
            target_endian = "little",
            target_pointer_width = "64",
            not(target_abi = "softfloat")
        ))]
        if K == 8
            && let Key::Encoded { bytes, .. } = &key
            && signature.len() == crate::MlDsaSuite::MlDsa87.signature_len()
        {
            prefetch(signature);
            prefetch(bytes);
        }
        let mut z = ManuallyDrop::new(PolyVec::<L>::default());
        let (commitment, rows) =
            self.decode_response(signature, &mut z, matches!(key, Key::Prepared(_)))?;
        let transform = |value: Poly| {
            let mut challenge = ManuallyDrop::new(value);
            verification_challenge(&mut challenge);
            challenge
        };

        let message_digest = |tr: &[u8; 64]| {
            let mut mu = [0; 64];
            shake256_into(&mut mu, &[tr, &[0, context_len], context, message]);
            mu
        };
        let row_bytes = w1_packed_bytes(self.gamma2);
        let expected = match key {
            Key::Encoded { bytes, rho, t1 } => {
                let mut scratch = ManuallyDrop::new(RowScratch::default());
                #[cfg(all(feature = "simd", target_arch = "aarch64"))]
                if matrix_pair::has_sha3() {
                    let early = K == 8
                        && context.len().saturating_add(message.len()) < KEY_RATE - MESSAGE_PREFIX;
                    let (key_hash, challenge) = matrix_pair::start_key_hash(
                        bytes,
                        commitment,
                        self.tau,
                        early.then_some(rho),
                    );
                    let challenge = transform(challenge);
                    let expected = matrix_pair::commitment::<K, L>(
                        rho,
                        key_hash,
                        row_bytes,
                        context,
                        message,
                        |_| false,
                        |i, row, output| {
                            let dot = VerificationDot::Resident(row.each_ref(), &z);
                            scratch.pack(&t1[i], dot, &challenge, rows[i], self.gamma2, output);
                        },
                    );
                    return check_commitment(commitment, &expected);
                }
                let challenge = transform(poly_challenge(self.tau, commitment));
                let mut tr = [0; 64];
                shake256_into(&mut tr, &[bytes]);
                let mu = message_digest(&tr);
                sequential_commitment::<K>(&mu, row_bytes, |out| {
                    matrix_product_rows::<K, L>(rho, &z, &mut [[0; N]; 2], |i, sum| {
                        let dot = VerificationDot::<0>::Streamed(sum);
                        scratch.pack(
                            &t1[i],
                            dot,
                            &challenge,
                            rows[i],
                            self.gamma2,
                            &mut out[i * row_bytes..(i + 1) * row_bytes],
                        );
                    });
                })
            }
            Key::Prepared(key) => {
                let sequential = || {
                    (
                        message_digest(&key.tr),
                        poly_challenge(self.tau, commitment),
                    )
                };
                #[cfg(all(feature = "simd", target_arch = "aarch64"))]
                let (mu, poly) = if matrix_pair::has_sha3() {
                    matrix_pair::prepared_message(&key.tr, context, message, commitment, self.tau)
                } else {
                    sequential()
                };
                #[cfg(not(all(feature = "simd", target_arch = "aarch64")))]
                let (mu, poly) = sequential();
                let challenge = transform(poly);
                let mut scratch = ManuallyDrop::new(RowScratch::default());
                sequential_commitment::<K>(&mu, row_bytes, |out| {
                    scratch.pack_prepared(key, &z, &challenge, &rows, self.gamma2, out);
                })
            }
        };
        check_commitment(commitment, &expected)
    }
}

fn check_commitment(commitment: &[u8], expected: &[u8; 64]) -> Result<(), Error> {
    if &expected[..commitment.len()] == commitment {
        Ok(())
    } else {
        Err(Error::new())
    }
}

/// Retain the encoded high bits while reusing a single product polynomial across rows.
fn sequential_commitment<const K: usize>(
    mu: &[u8; 64],
    row_bytes: usize,
    pack: impl FnOnce(&mut [u8]),
) -> [u8; 64] {
    let mut storage = [0; 64 + MAX_PACKED_W1];
    let transcript = &mut storage[..64 + K * row_bytes];
    transcript[..64].copy_from_slice(mu);
    pack(&mut transcript[64..]);
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    {
        matrix_pair::finish_commitment([0; 25], transcript)
    }
    #[cfg(not(all(feature = "simd", target_arch = "aarch64")))]
    {
        let mut expected = [0; 64];
        shake256_into(&mut expected, &[transcript]);
        expected
    }
}

macro_rules! verifier {
    ($verify:ident, $prepared:ident, $pair:ident, $params:ident, $k:literal, $l:literal) => {
        pub(super) fn $verify(
            signature: &[u8],
            message: &[u8],
            context: &[u8],
            public_key: &[u8],
        ) -> Result<(), Error> {
            let (rho, packed) = public_key.split_first_chunk().ok_or_else(Error::new)?;
            let (t1, tail) = packed.as_chunks::<T1_PACKED_BYTES>();
            if !tail.is_empty() || t1.len() != $k {
                return Err(Error::new());
            }
            $params::VERIFIER.verify(
                Key::Encoded {
                    bytes: public_key,
                    rho,
                    t1,
                },
                signature,
                message,
                context,
            )
        }
        fn $pair(
            keys: [&[u8]; 2],
            messages: [&[u8]; 2],
            signatures: [&[u8]; 2],
        ) -> Result<(), Error> {
            #[cfg(all(feature = "simd", target_arch = "aarch64"))]
            if matrix_pair::has_sha3() {
                return $params::VERIFIER.verify_pair(
                    PairKeys::Encoded(keys),
                    messages,
                    signatures,
                );
            }
            for i in 0..2 {
                $verify(signatures[i], messages[i], &[], keys[i])?;
            }
            Ok(())
        }
        pub(super) fn $prepared(
            key: &PreparedKey<$k, $l>,
            signature: &[u8],
            message: &[u8],
            context: &[u8],
        ) -> Result<(), Error> {
            $params::VERIFIER.verify(Key::Prepared(key), signature, message, context)
        }
    };
}
verifier!(
    verify44_ctx,
    verify44_prepared,
    verify44_pair,
    mldsa44,
    4,
    4
);
verifier!(
    verify65_ctx,
    verify65_prepared,
    verify65_pair,
    mldsa65,
    6,
    5
);
verifier!(
    verify87_ctx,
    verify87_prepared,
    verify87_pair,
    mldsa87,
    8,
    7
);

/// Verify an empty-context batch of encoded keys using the caller's Rayon pool.
///
/// With Arm SHA3 and `simd`, short messages (at most 69 bytes each)
/// split by signature. While one worker owns the batch, adjacent leaves
/// can finish their commitment hashes together. Once another worker takes
/// a signature, finish whole checks independently. A one-item call can
/// instead split its matrix rows. Outside a multi-worker pool or on
/// unsupported inputs the caller runs individual checks. No pool starts.
///
/// # Errors
/// Returns a verification error for empty or inconsistent batches, malformed
/// encodings or failed signatures. Errors follow input order even when
/// several workers fail.
#[cfg(feature = "rayon")]
pub fn verify_mldsa_batch_split(
    suite: super::MlDsaSuite,
    keys: &[&[u8]],
    messages: &[&[u8]],
    signatures: &[&[u8]],
) -> Result<(), super::MlDsaError> {
    use super::{MlDsaError, verify_mldsa};
    let n = keys.len();
    if n == 0 || messages.len() != n || signatures.len() != n {
        return Err(MlDsaError::VerificationFailed);
    }
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matrix_pair::has_sha3()
        && let Some(owner) = rayon::current_thread_index()
        && rayon::current_num_threads() > 1
        && messages.iter().all(|m| m.len() < KEY_RATE - MESSAGE_PREFIX)
    {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

        // Keep one level of parallelism. Nested row joins can stall the
        // workers that already have separate keys. A relaxed observation
        // only changes where a digest finishes, never the bytes checked.
        let shared = AtomicBool::new(false);
        let check = |i: usize| {
            let (key, message, signature) = (keys[i], messages[i], signatures[i]);
            if rayon::current_thread_index() != Some(owner) {
                shared.store(true, Relaxed);
            }
            if shared.load(Relaxed) {
                return verify_mldsa(suite, key, &[], message, signature).map(|()| None);
            }
            suite.validate_public_key(key)?;
            suite.validate_signature(signature)?;
            match suite {
                super::MlDsaSuite::MlDsa44 => {
                    mldsa44::VERIFIER.split(key, message, signature, &shared, n == 1)
                }
                super::MlDsaSuite::MlDsa65 => {
                    mldsa65::VERIFIER.split(key, message, signature, &shared, n == 1)
                }
                super::MlDsaSuite::MlDsa87 => {
                    mldsa87::VERIFIER.split(key, message, signature, &shared, n == 1)
                }
            }
            .map_err(|_| MlDsaError::VerificationFailed)
        };
        return split_blocks(0..n, &check);
    }
    (0..n).try_for_each(|i| verify_mldsa(suite, keys[i], &[], messages[i], signatures[i]))
}

#[cfg(all(feature = "rayon", feature = "simd", target_arch = "aarch64"))]
fn split_blocks<'a>(
    range: core::ops::Range<usize>,
    check: &(
         impl Fn(usize) -> Result<Option<matrix_pair::CommitmentTail<'a>>, super::MlDsaError> + Sync
     ),
) -> Result<(), super::MlDsaError> {
    use matrix_pair::CommitmentTail;

    // None means this leaf already verified the commitment.
    let finish = |item: Option<CommitmentTail<'_>>| {
        if let Some(one) = item {
            check_commitment(one.expected, &CommitmentTail::finish([&one])[0])
                .map_err(|_| super::MlDsaError::VerificationFailed)?;
        }
        Ok(())
    };
    if range.len() == 1 {
        return finish(check(range.start)?);
    }
    if range.len() == 2 {
        let (first, second) = rayon::join(|| check(range.start), || check(range.start + 1));
        return match (first?, second) {
            (Some(a), Ok(Some(b))) => {
                let [x, y] = CommitmentTail::finish([&a, &b]);
                check_commitment(a.expected, &x)
                    .and_then(|()| check_commitment(b.expected, &y))
                    .map_err(|_| super::MlDsaError::VerificationFailed)
            }
            // Finish an earlier pending digest even if decoding the next
            // input failed. The first error must agree with a serial scan.
            (left, right) => {
                finish(left)?;
                finish(right?)
            }
        };
    }
    let mid = range.start + range.len() / 2;
    let (left, right) = rayon::join(
        || split_blocks(range.start..mid, check),
        || split_blocks(mid..range.end, check),
    );
    left.and(right)
}

#[cfg(all(feature = "rayon", feature = "simd", target_arch = "aarch64"))]
impl<const K: usize, const L: usize> Parameters<K, L> {
    fn split<'a>(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &'a [u8],
        shared: &std::sync::atomic::AtomicBool,
        split_rows: bool,
    ) -> Result<Option<matrix_pair::CommitmentTail<'a>>, Error> {
        let (rho, packed) = key.split_first_chunk().ok_or_else(Error::new)?;
        let t1 = packed.as_chunks::<T1_PACKED_BYTES>().0;
        let mut z = ManuallyDrop::new(PolyVec::<L>::default());
        let (commitment, hints) = self.decode_response(signature, &mut z, false)?;
        let early = K == 8 && !split_rows;
        let (hash, sampled) =
            matrix_pair::start_key_hash(key, commitment, self.tau, early.then_some(rho));
        let mut challenge = ManuallyDrop::new(sampled);
        verification_challenge(&mut challenge);

        if !split_rows {
            let mut scratch = ManuallyDrop::new(RowScratch::default());
            let tail = matrix_pair::CommitmentTail::new::<K, L>(
                commitment,
                rho,
                hash,
                w1_packed_bytes(self.gamma2),
                message,
                |i, row, out| {
                    scratch.pack(
                        &t1[i],
                        VerificationDot::Resident(row.each_ref(), &z),
                        &challenge,
                        hints[i],
                        self.gamma2,
                        out,
                    );
                },
            );
            // A second worker may have started during matrix expansion.
            // Finish locally in that case so its join need not wait for
            // the other worker before absorbing our last blocks.
            if shared.load(std::sync::atomic::Ordering::Relaxed) {
                check_commitment(commitment, &matrix_pair::CommitmentTail::finish([&tail])[0])?;
                return Ok(None);
            }
            return Ok(Some(tail));
        }

        // A row projection commutes with the inverse NTT, UseHint and
        // packing. Share the response and challenge transforms, then concatenate
        // packed rows in FIPS order before the single commitment hash.
        let bytes = w1_packed_bytes(self.gamma2);
        let mut transcript = [0; 64 + MAX_PACKED_W1];
        let tr = &mut transcript[..64 + K * bytes];
        let (mu, rows) = tr.split_at_mut(64);
        let mid = K / 4 * 2;
        let (first, last) = rows.split_at_mut(mid * bytes);
        let band = |start: usize, out: &mut [u8], job| {
            let mut scratch = ManuallyDrop::new(RowScratch::default());
            matrix_pair::row_block::<K, L>(rho, start..start + out.len() / bytes, job, |i, row| {
                let offset = (i - start) * bytes;
                scratch.pack(
                    &t1[i],
                    VerificationDot::Resident(row.each_ref(), &z),
                    &challenge,
                    hints[i],
                    self.gamma2,
                    &mut out[offset..offset + bytes],
                );
            })
        };
        let (digest, _) = rayon::join(
            || band(0, first, Some((hash, message))),
            || {
                // Six rows admit three complete row pairs. Keep the
                // hash with the first pair and offer each other pair separately.
                if K == 6 {
                    let (a, b) = last.split_at_mut(2 * bytes);
                    rayon::join(|| band(mid, a, None), || band(mid + 2, b, None));
                } else {
                    band(mid, last, None);
                }
            },
        );
        mu.copy_from_slice(&digest);
        check_commitment(commitment, &matrix_pair::finish_commitment([0; 25], tr))?;
        Ok(None)
    }
}

/// Verify two independent detached signatures with an empty context.
/// Each index binds its own key, message and signature. Both envelopes are
/// validated before either equation. On Arm with SHA3, unequal messages can
/// overlap the longer input with independent public matrix expansion.
///
/// # Errors
/// Returns a verification error if either envelope or signature is invalid.
pub fn verify_mldsa_pair(
    suite: super::MlDsaSuite,
    keys: [&[u8]; 2],
    messages: [&[u8]; 2],
    signatures: [&[u8]; 2],
) -> Result<(), super::MlDsaError> {
    for i in 0..2 {
        suite.validate_public_key(keys[i])?;
        suite.validate_signature(signatures[i])?;
    }
    let verify = match suite {
        super::MlDsaSuite::MlDsa44 => verify44_pair,
        super::MlDsaSuite::MlDsa65 => verify65_pair,
        super::MlDsaSuite::MlDsa87 => verify87_pair,
    };
    verify(keys, messages, signatures).map_err(|_| super::MlDsaError::VerificationFailed)
}

/// Verify a borrowed FIPS 204 ML-DSA-65 signature with an empty context.
///
/// # Errors
/// Returns a fixed verification error for malformed encodings or an invalid signature.
pub fn verify_mldsa65_detached(
    signature: &[u8],
    message: &[u8],
    public_key: &[u8],
) -> Result<(), Error> {
    verify65_ctx(signature, message, &[], public_key)
}

#[cfg(all(
    test,
    feature = "rayon",
    feature = "simd",
    target_arch = "aarch64",
    target_os = "macos",
    target_endian = "little",
    target_feature = "neon",
    target_pointer_width = "64",
    not(target_abi = "softfloat")
))]
#[path = "mldsa_fractional.rs"]
mod fractional;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HedgedRngSeed, MlDsaSuite, deterministic_chacha20_rng,
        generate_mldsa_keypair_from_fips_seed, sign_mldsa,
    };

    #[cfg(feature = "rayon")]
    #[test]
    fn split_odd_batch_binds_each_input_and_returns_the_first_error() {
        use crate::{MlDsaError, MlDsaSignature, sign_mldsa_deterministic};

        let suite = MlDsaSuite::MlDsa65;
        let pairs =
            [1, 2, 3].map(|i| generate_mldsa_keypair_from_fips_seed(suite, &[i; 32]).unwrap());
        let keys = pairs.each_ref().map(|pair| pair.public_key());
        let messages: [&[u8]; 3] = [&[], &[5; 32], &[7; 69]];
        let signed = [0, 1, 2].map(|i| {
            sign_mldsa_deterministic(suite, pairs[i].secret_key(), &[], messages[i]).unwrap()
        });
        let signatures = signed.each_ref().map(MlDsaSignature::as_bytes);
        let check = || {
            let verify =
                |k: &[&[u8]], m: &[&[u8]], s: &[&[u8]]| verify_mldsa_batch_split(suite, k, m, s);
            verify(&keys, &messages, &signatures).unwrap();
            assert!(verify(&keys, &messages, &signatures[..2]).is_err());
            for i in 0..3 {
                let mut wrong_keys = keys;
                let mut wrong_messages = messages;
                let j = (i + 1) % 3;
                wrong_keys[i] = keys[j];
                wrong_messages[i] = messages[j];
                assert!(verify(&wrong_keys, &messages, &signatures).is_err());
                assert!(verify(&keys, &wrong_messages, &signatures).is_err());
            }
            let mut wrong = signatures;
            wrong[2] = &wrong[2][1..];
            assert!(matches!(
                verify(&keys, &messages, &wrong),
                Err(MlDsaError::BadEncoding(_))
            ));
            wrong[0] = signatures[1];
            assert!(matches!(
                verify(&keys, &messages, &wrong),
                Err(MlDsaError::VerificationFailed)
            ));
            // A pending digest must still take precedence over the next
            // signature's length error, even if it finishes at the join.
            let truncated = &signatures[1][1..];
            assert!(matches!(
                verify(&keys[..2], &messages[..2], &[signatures[1], truncated]),
                Err(MlDsaError::VerificationFailed)
            ));
            assert!(matches!(
                verify(&keys[..2], &messages[..2], &[signatures[0], truncated]),
                Err(MlDsaError::BadEncoding(_))
            ));
            assert!(matches!(
                verify(&keys[..2], &messages[..2], &[truncated, signatures[0]]),
                Err(MlDsaError::BadEncoding(_))
            ));
        };
        check();
        for width in [2, 4] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(width)
                .build()
                .unwrap()
                .install(check);
        }
    }

    #[cfg(all(feature = "rayon", feature = "simd", target_arch = "aarch64"))]
    #[test]
    fn a_worker_taking_a_key_changes_only_where_the_digest_finishes() {
        use std::sync::atomic::AtomicBool;

        use crate::{MlDsaError, sign_mldsa_deterministic};

        if !matrix_pair::has_sha3() {
            return;
        }
        let suite = MlDsaSuite::MlDsa65;
        let pair = generate_mldsa_keypair_from_fips_seed(suite, &[41; 32]).unwrap();
        let sig = sign_mldsa_deterministic(suite, pair.secret_key(), &[], b"abc").unwrap();
        for shared in [false, true] {
            let flag = AtomicBool::new(shared);
            let check = |message: &[u8]| {
                mldsa65::VERIFIER
                    .split(pair.public_key(), message, sig.as_bytes(), &flag, false)
                    .map_err(|_| MlDsaError::VerificationFailed)
            };
            assert_eq!(check(b"abc").unwrap().is_none(), shared);
            // Force the state observed after the matrix work, independent
            // of whether Rayon happens to steal either job on this host.
            for valid in [false, true] {
                let result = split_blocks(0..2, &|i| {
                    if i == 0 {
                        check(if valid { b"abc" } else { b"abd" })
                    } else {
                        suite.validate_signature(&sig.as_bytes()[1..])?;
                        unreachable!("truncated signature")
                    }
                });
                if valid {
                    assert!(matches!(result, Err(MlDsaError::BadEncoding(_))));
                } else {
                    assert!(matches!(result, Err(MlDsaError::VerificationFailed)));
                }
            }
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn split_rows_bind_every_matrix_row_and_preserve_envelope_checks() {
        use crate::{sign_mldsa_deterministic, verify_mldsa};
        let pools = [1, 4].map(|width| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(width)
                .build()
                .unwrap()
        });
        for (suite, commitment) in [
            (MlDsaSuite::MlDsa44, 32),
            (MlDsaSuite::MlDsa65, 48),
            (MlDsaSuite::MlDsa87, 64),
        ] {
            let pair = generate_mldsa_keypair_from_fips_seed(suite, &[0x6d; 32]).unwrap();
            let key = pair.public_key();
            assert!(verify_mldsa_batch_split(suite, &[], &[], &[]).is_err());
            assert!(verify_mldsa_batch_split(suite, &[key], &[], &[]).is_err());
            for len in [0, 32, 69, 70, 206] {
                let message = vec![0x42; len];
                let sig =
                    sign_mldsa_deterministic(suite, pair.secret_key(), &[], &message).unwrap();
                let sig = sig.as_bytes();
                let compare = |pk: &[u8], s: &[u8], valid| {
                    let expected = verify_mldsa(suite, pk, &[], &message, s);
                    assert_eq!(expected.is_ok(), valid);
                    let expected = expected.map_err(|err| core::mem::discriminant(&err));
                    let check = || {
                        verify_mldsa_batch_split(suite, &[pk], &[&message], &[s])
                            .map_err(|err| core::mem::discriminant(&err))
                    };
                    assert_eq!(check(), expected);
                    for pool in &pools {
                        assert_eq!(pool.install(check), expected);
                    }
                };
                compare(key, sig, true);
                compare(&key[1..], sig, false);
                compare(key, &sig[1..], false);
                for row in (32..key.len()).step_by(T1_PACKED_BYTES) {
                    let mut wrong = key.to_vec();
                    wrong[row] ^= 1;
                    compare(&wrong, sig, false);
                }
                for index in [0, commitment, sig.len() - 1] {
                    let mut wrong = sig.to_vec();
                    if index == commitment {
                        // A zero field decodes to gamma1 and fails the norm bound.
                        wrong[index..index + 4].fill(0);
                    } else {
                        wrong[index] ^= 0x80;
                    }
                    compare(key, &wrong, false);
                }
            }
        }
    }

    #[test]
    #[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
    fn row_scratch_aligns_every_sixteen_coefficients() {
        assert!(core::mem::align_of::<RowScratch>() >= 64);
        let scratch = RowScratch::default();
        for group in scratch.row.coeffs.as_chunks::<16>().0 {
            assert!(group.as_ptr().addr().is_multiple_of(64));
        }
    }

    #[test]
    fn pair_savings_count_padding_and_overlap_with_matrix_expansion() {
        for (suite, matrix, key, commitment, suffix) in [
            (MlDsaSuite::MlDsa44, 80, 10, 7, 3),
            (MlDsaSuite::MlDsa65, 150, 15, 7, 2),
            (MlDsaSuite::MlDsa87, 280, 20, 9, 2),
        ] {
            // An extra message block may still have a partner in the matrix.
            // The last row of w1 always leaves an unpaired commitment suffix.
            let single = |n: usize| {
                let chain = key + (66 + n) / 136 + 1 + commitment;
                let overlap = (matrix + 1).min(chain - suffix);
                chain + (matrix + 1 - overlap).div_ceil(2)
            };
            for a in [0usize, 69, 70, 205, 206, 4096, 65536] {
                for b in [32, 69, 70, 16384, 65536] {
                    let [x, y] = [a, b].map(|n| (66 + n) / 136 + 1);
                    let overlap = (x.abs_diff(y) / 2).min(matrix + 1);
                    let pair = matrix + 1 + key + x.max(y) + commitment - overlap;
                    assert_eq!(
                        suite.verification_pair_savings([a, b]),
                        (single(a) + single(b)).saturating_sub(pair)
                    );
                }
            }
            assert_eq!(
                suite.verification_pair_savings([32, usize::MAX]),
                single(32)
            );
            assert_eq!(
                suite.verification_pair_savings([usize::MAX, 32]),
                single(32)
            );
        }
    }

    #[test]
    fn canonical_sparse_hints_reject_ambiguous_rows_and_padding() {
        assert_eq!(
            hint_rows::<2>(&[0, 255, 0, 2, 3], 3),
            Some([&[0, 255][..], &[0][..]])
        );
        for invalid in [
            [2, 2, 0, 2, 2],
            [2, 1, 0, 2, 2],
            [0, 0, 0, 2, 1],
            [0, 0, 0, 0, 4],
            [0, 0, 1, 0, 0],
        ] {
            assert!(hint_rows::<2>(&invalid, 3).is_none());
        }
    }

    macro_rules! parity_test {
        ($name:ident, $suite:ident, $verify:ident) => {
            #[test]
            fn $name() {
                let suite = MlDsaSuite::$suite;
                let keypair = generate_mldsa_keypair_from_fips_seed(suite, &[0x51; 32]).unwrap();
                let other = generate_mldsa_keypair_from_fips_seed(suite, &[0x91; 32]).unwrap();
                assert_ne!(keypair.public_key(), other.public_key());
                let message = b"ML-DSA CPU dispatch parity";
                for context in [vec![], vec![0x43], vec![0x44; 255]] {
                    let mut rng = deterministic_chacha20_rng(
                        HedgedRngSeed::from_entropy([0x72; 32]),
                        b"soranet-pq:verification-dispatch-parity",
                    );
                    let signed =
                        sign_mldsa(suite, keypair.secret_key(), &context, message, &mut rng)
                            .unwrap();
                    assert!(
                        $verify(signed.as_bytes(), message, &context, keypair.public_key()).is_ok()
                    );
                    let altered_context = if context.is_empty() { &[0x43][..] } else { &[] };
                    for (input, ctx) in [
                        (&b"changed message"[..], context.as_slice()),
                        (&message[..], altered_context),
                        (&message[..], &[0x45; 256][..]),
                    ] {
                        assert!(
                            $verify(signed.as_bytes(), input, ctx, keypair.public_key()).is_err()
                        );
                    }
                    let mut corrupted = signed.as_bytes().to_vec();
                    corrupted[0] ^= 1;
                    let mut malformed_hint = signed.as_bytes().to_vec();
                    *malformed_hint.last_mut().unwrap() = u8::MAX;
                    for invalid in [
                        corrupted,
                        malformed_hint,
                        signed.as_bytes()[..signed.as_bytes().len() - 1].to_vec(),
                        vec![],
                        vec![0; suite.signature_len()],
                    ] {
                        assert!(
                            $verify(&invalid, message, &context, keypair.public_key()).is_err()
                        );
                    }
                    assert!(
                        $verify(signed.as_bytes(), message, &context, other.public_key()).is_err()
                    );
                    assert!(
                        $verify(
                            signed.as_bytes(),
                            message,
                            &context,
                            &vec![0; suite.public_key_len()]
                        )
                        .is_err()
                    );
                }
            }
        };
    }
    parity_test!(
        native_verification_binds_context_and_inputs_44,
        MlDsa44,
        verify44_ctx
    );
    parity_test!(
        native_verification_binds_context_and_inputs_65,
        MlDsa65,
        verify65_ctx
    );
    parity_test!(
        native_verification_binds_context_and_inputs_87,
        MlDsa87,
        verify87_ctx
    );
    #[test]
    fn empty_context_api_preserves_verdicts() {
        let suite = MlDsaSuite::MlDsa65;
        let keypair = generate_mldsa_keypair_from_fips_seed(suite, &[0x52; 32]).unwrap();
        let mut rng = deterministic_chacha20_rng(
            HedgedRngSeed::from_entropy([0x73; 32]),
            b"soranet-pq:typed-verifier",
        );
        let signed = sign_mldsa(suite, keypair.secret_key(), &[], b"", &mut rng).unwrap();
        assert!(verify_mldsa65_detached(signed.as_bytes(), b"", keypair.public_key()).is_ok());
        assert!(
            verify_mldsa65_detached(signed.as_bytes(), b"changed", keypair.public_key()).is_err()
        );
        assert!(verify_mldsa65_detached(&[], b"", keypair.public_key()).is_err());
    }
}
