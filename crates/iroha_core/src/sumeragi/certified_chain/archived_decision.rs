//! Read-back of one archived decision of the original Taira network in its original bytes.
//!
//! The strict startup audit verified a staged proof for every archived height, contiguously from
//! the pinned genesis, and kept a digest of each. Kura still holds the frame that this node
//! committed, with the commit certificate it observed. The predecessor release served that frame
//! together with the committee, so those are the bytes existing clients verify.
//!
//! A read returns the original frame only after all of these hold:
//! - the staged proof is still the one the audit verified,
//! - the frame carries the same proposal, execution, result, header and availability, and
//! - the frame's own certificate has the exact quorum of the committee that the audit verified.
//!
//! The predecessor encoded an aggregate signature with a compact length. That one difference is
//! decoded here into the current certificate type, and nowhere else.

use super::{super::finality::ProofError, taira_prefix::TairaRoot, *};
use iroha_allocation::AllocationBudget;
use iroha_data_model::sumeragi_finality::{
    CertifiedResultScope, FinalityValidator, SumeragiFinalityProof,
    taira_history::same_archived_execution,
};
use iroha_sumeragi::types::{AggregateSignature, Bitmap, SIGNATURE_LEN};
use norito::core as codec;

/// One archived decision whose original frame and certificate were verified by this read.
///
/// It carries no current-format body and grants no execution authority. It has no public
/// constructor. Obtain it from [`CertifiedChain::archived`].
#[derive(Clone, Debug)]
pub struct TairaArchivedDecisionV1 {
    proof: SumeragiFinalityProof,
    commitment: ExecutionResultCommitment,
}

impl TairaArchivedDecisionV1 {
    /// Join a checked original frame to its own certified committee.
    pub(super) fn of(
        header: IrohaHeader,
        wire: &[u8],
        commitment: ExecutionResultCommitment,
    ) -> Self {
        Self {
            proof: SumeragiFinalityProof {
                block_header: header,
                block_wire: wire.to_vec(),
                committee: commitment
                    .schedule
                    .current
                    .committee
                    .iter()
                    .map(|member| FinalityValidator {
                        public_key: member.validator.public_key().clone(),
                        proof_of_possession: member.proof_of_possession.clone(),
                    })
                    .collect(),
            },
            commitment,
        }
    }

    /// One-based archived height.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.commitment.height
    }

    /// Original ledger header.
    #[must_use]
    pub fn header(&self) -> IrohaHeader {
        self.proof.block_header
    }

    /// Certified execution and complete epoch schedule of this height.
    #[must_use]
    pub fn commitment(&self) -> &ExecutionResultCommitment {
        &self.commitment
    }

    /// The frame this node committed, in the predecessor encoding.
    #[must_use]
    pub fn block_wire(&self) -> &[u8] {
        &self.proof.block_wire
    }

    /// The finality proof exactly as the predecessor release serves it from this store.
    #[must_use]
    pub fn into_proof(self) -> SumeragiFinalityProof {
        self.proof
    }
}

/// The predecessor's commit certificate. Every field but the last has the current encoding.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::Qc")]
#[norito(decode_fields, decode_from_slice)]
struct PredecessorQc {
    kind: VoteKind,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    block_hash: Hash32,
    result: Hash32,
    signers: Bitmap,
    agg_sig: PredecessorAggregate,
}

#[derive(norito::Encode, norito::Decode)]
#[norito(decode_fields)]
struct PredecessorAggregate([u8; SIGNATURE_LEN]);

impl From<PredecessorQc> for Qc {
    fn from(qc: PredecessorQc) -> Self {
        Self {
            kind: qc.kind,
            instance: qc.instance,
            epoch: qc.epoch,
            height: qc.height,
            view: qc.view,
            block_hash: qc.block_hash,
            result: qc.result,
            signers: qc.signers,
            agg_sig: AggregateSignature(qc.agg_sig.0),
        }
    }
}

fn malformed(
    height: u64,
    reason: impl core::fmt::Display,
) -> ExecutionAttemptError<ChainReadError> {
    ChainReadError::Malformed {
        height,
        reason: format!("archived Taira frame: {reason}"),
    }
    .into()
}

fn decode_failure(
    height: u64,
    error: codec::DecodeAttemptError,
) -> ExecutionAttemptError<ChainReadError> {
    crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
        ChainReadError::Malformed {
            height,
            reason: format!("archived Taira frame: {error}"),
        }
    })
}

fn bounded<T>(
    height: u64,
    bytes: usize,
    read: impl FnOnce() -> Result<T, codec::Error>,
) -> Result<T, ExecutionAttemptError<ChainReadError>> {
    let result = codec::classify_decode_attempt(|| {
        codec::with_decode_limits_scope(norito::canonical_decode_limits(bytes), read)
    });
    codec::reset_decode_state();
    result.map_err(|error| decode_failure(height, error))
}

// The caller has already compared this complete frame to the audited staged proof. Only the
// trailing certificate is projected; no predecessor transaction body is decoded.
fn original_certificate(
    height: u64,
    wire: &[u8],
) -> Result<CommitCertificate, ExecutionAttemptError<ChainReadError>> {
    bounded(height, wire.len(), || {
        let framed = wire.get(1..).ok_or(codec::Error::LengthMismatch)?;
        codec::from_bytes_view(framed)?;
        let mut rest = framed
            .get(codec::Header::SIZE..)
            .ok_or(codec::Error::LengthMismatch)?;
        let _layout = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
        // Signatures, payload and result precede the certificate.
        for _ in 0..3 {
            field(&mut rest)?;
        }
        let bytes = field(&mut rest)?;
        let (certificate, used) =
            codec::decode_field_canonical::<Option<CommitCertificate>>(bytes)?;
        if !rest.is_empty() || used != bytes.len() {
            return Err(codec::Error::LengthMismatch);
        }
        certificate.ok_or(codec::Error::LengthMismatch)
    })
}

fn field<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], codec::Error> {
    let (length, prefix) = codec::inspect_len_from_slice(rest)?;
    let (value, tail) = rest
        .get(prefix..)
        .and_then(|bytes| bytes.split_at_checked(length))
        .ok_or(codec::Error::LengthMismatch)?;
    *rest = tail;
    Ok(value)
}

/// Verify one original frame against the staged proof that the archive audit verified.
///
/// The caller authenticates `audited`. `wire` is untrusted.
pub(super) fn check_original_frame(
    instance: Hash32,
    audited: &SumeragiFinalityProof,
    wire: &[u8],
) -> Result<ExecutionResultCommitment, ExecutionAttemptError<ChainReadError>> {
    let height = audited.height();
    same_archived_execution(audited, wire).map_err(|error| match ProofError::from(error) {
        ProofError::Deferred(local) => ExecutionAttemptError::Deferred(local),
        _ => ChainReadError::ExecutionMismatch { height }.into(),
    })?;
    let certificate = original_certificate(height, wire)?;
    let preimage = certificate.result_preimage();
    let mut validation = EpochValidationScope::new();
    let commitment = CertifiedResultV1::decode_with_validation(
        preimage,
        CertifiedResultScope::TairaGlobal,
        &mut validation,
    )
    .map_err(|error| frame_result_error(height, error))?
    .into_parts()
    .1;
    if commitment.height != height {
        return Err(ChainReadError::ResultMismatch { height }.into());
    }
    let committee = &commitment.schedule.current.committee;
    if committee.len() != audited.committee.len()
        || !committee
            .iter()
            .zip(&audited.committee)
            .all(|(member, served)| {
                member.validator.public_key() == &served.public_key
                    && member.proof_of_possession == served.proof_of_possession
            })
    {
        return Err(malformed(
            height,
            "committee differs from the audited proof",
        ));
    }
    if height == GENESIS_HEIGHT {
        // Signed genesis has no certificate. The comparison above required byte equality with
        // the audited genesis and authenticated its pinned signature and result again.
        return Ok(commitment);
    }
    let header: BlockHeader = canonical(height, certificate.consensus_header())?;
    let qc: PredecessorQc = canonical(height, certificate.commit_qc())?;
    let result = result_of_preimage(preimage).ok_or(ChainReadError::ResultMismatch { height })?;
    if header.height != height {
        return Err(ChainReadError::HeaderMismatch { height }.into());
    }
    let authority =
        VerifiedAuthority::new(commitment.schedule.current.clone(), height, &mut validation)?;
    PrefixVerifierContext {
        instance,
        root_scope: SumeragiRootScope::Global,
    }
    .verify_commit_qc_identity(
        height,
        &header,
        // Hashing only: the chain hash needs no admitted key.
        header.hash(&BlsCrypto::new()),
        result,
        authority.projection(),
        &qc.into(),
    )?;
    Ok(commitment)
}

fn canonical<T>(height: u64, bytes: &[u8]) -> Result<T, ExecutionAttemptError<ChainReadError>>
where
    T: norito::NoritoSchema + norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    norito::decode_canonical_for_admission(bytes, norito::canonical_decode_limits(bytes.len()))
        .map_err(|error| decode_failure(height, error))
}

/// One verified archived frame, still owned by the pool that funded its read.
pub(crate) struct TairaArchivedFrame {
    pub(crate) wire: crate::kura::NativeFrameBytes,
    pub(crate) header: IrohaHeader,
    pub(crate) commitment: ExecutionResultCommitment,
}

fn read_archived(
    kura: &Kura,
    root: &TairaRoot,
    height: u64,
    expected: HashOf<IrohaHeader>,
    budget: &AllocationBudget,
) -> Result<TairaArchivedFrame, ExecutionAttemptError<ChainReadError>> {
    let (wire, audited) = kura
        .taira_audited_slot(height, budget)
        .map_err(|error| error.map_rejection(|_| ChainReadError::NotInView { height }))?;
    if audited.block_header.hash() != expected {
        return Err(ChainReadError::NotInView { height }.into());
    }
    let commitment = check_original_frame(root.instance(), &audited, wire.as_slice())?;
    Ok(TairaArchivedFrame {
        wire,
        header: audited.block_header,
        commitment,
    })
}

impl<V: StateReadOnly + ?Sized> CertifiedChain<'_, V> {
    /// Read one height of the original Taira archive in its original encoding.
    ///
    /// Use this for heights below [`Self::first_current_height`]. The returned proof is the one
    /// that the predecessor release serves from the same store.
    ///
    /// # Errors
    /// [`ChainReadError::NotCommitted`] outside the archive or on any other network. An absent,
    /// changed or unaudited staged proof, a changed Kura frame and a certificate without the
    /// exact quorum are refused. A local resource refusal keeps its cause.
    pub fn archived(
        &self,
        height: u64,
    ) -> Result<TairaArchivedDecisionV1, ExecutionAttemptError<ChainReadError>> {
        let absent = || ChainReadError::NotCommitted { height };
        let root = self.taira_root().ok_or_else(absent)?;
        if height == 0 || height > root.last_archived() {
            return Err(absent().into());
        }
        let ChainSource::State(view) = &self.source else {
            return Err(ChainReadError::NotInView { height }.into());
        };
        let expected = usize::try_from(height - 1)
            .ok()
            .and_then(|index| view.block_hashes().get(index))
            .copied()
            .ok_or_else(absent)?;
        let frame = read_archived(
            view.kura(),
            root,
            height,
            expected,
            &view.execution_budget(),
        )?;
        Ok(TairaArchivedDecisionV1::of(
            frame.header,
            frame.wire.as_slice(),
            frame.commitment,
        ))
    }
}

impl QueryCertifiedChain<'_> {
    /// Read one archived height for a finite proof interval. `None` is a current height.
    ///
    /// # Errors
    /// As [`CertifiedChain::archived`], and a frame over the request's own wire bound.
    pub(crate) fn archived_frame(
        &self,
        height: u64,
    ) -> Result<Option<TairaArchivedFrame>, ExecutionAttemptError<ChainReadError>> {
        let Some(root) = self
            .taira_root()
            .filter(|root| height != 0 && height <= root.last_archived())
        else {
            return Ok(None);
        };
        let ChainSource::Pinned {
            hashes,
            kura,
            budget,
            maximum_wire_bytes,
            ..
        } = &self.source
        else {
            return Err(ChainReadError::NotInView { height }.into());
        };
        let expected = usize::try_from(height - 1)
            .ok()
            .and_then(|index| hashes.get(index))
            .copied()
            .ok_or(ChainReadError::NotCommitted { height })?;
        let frame = read_archived(kura, root, height, expected, budget)?;
        if frame.wire.len() > *maximum_wire_bytes {
            return Err(ChainReadError::NotInView { height }.into());
        }
        Ok(Some(frame))
    }
}

/// Predecessor containers of the staged public originals, for tests only.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub(crate) mod fixture {
    use super::*;

    /// The frame that a predecessor node stored for `proof`.
    pub(crate) fn original_frame(proof: &SumeragiFinalityProof) -> Vec<u8> {
        original(proof, |_| {})
    }

    /// Restore the predecessor's signature length in a staged frame. The signature bytes are
    /// the real ones of the public block; only the container is rebuilt.
    pub(super) fn original(
        proof: &SumeragiFinalityProof,
        change: impl FnOnce(&mut PredecessorQc),
    ) -> Vec<u8> {
        let height = proof.height();
        if height == GENESIS_HEIGHT {
            // Genesis has no quorum certificate, so both containers are the same bytes.
            return proof.block_wire.clone();
        }
        let certificate = original_certificate(height, &proof.block_wire).unwrap();
        let qc: Qc = canonical(height, certificate.commit_qc()).unwrap();
        let mut old = PredecessorQc {
            kind: qc.kind,
            instance: qc.instance,
            epoch: qc.epoch,
            height: qc.height,
            view: qc.view,
            block_hash: qc.block_hash,
            result: qc.result,
            signers: qc.signers,
            agg_sig: PredecessorAggregate(*qc.agg_sig.bls().unwrap()),
        };
        change(&mut old);
        let old = norito::encode_canonical(&old).unwrap();
        assert_eq!(old.len() + 7, certificate.commit_qc().len());
        let replaced = CommitCertificate::from_untrusted_parts(
            certificate.consensus_header().to_vec(),
            old,
            certificate.result_preimage().to_vec(),
            certificate.availability().to_vec(),
        );
        rebuild(&proof.block_wire, &replaced)
    }

    fn rebuild(wire: &[u8], certificate: &CommitCertificate) -> Vec<u8> {
        reframe(wire, 3, || {
            vec![norito::codec::encode_adaptive(&Some(certificate.clone()))]
        })
    }

    /// The canonical frame of the first `kept` fields of `wire` and of the fields `tail`.
    ///
    /// The fields of a block are signatures, payload, result and certificate. `tail` runs under
    /// the layout flags of the frame.
    pub(in crate::sumeragi::certified_chain) fn reframe(
        wire: &[u8],
        kept: usize,
        tail: impl FnOnce() -> Vec<Vec<u8>>,
    ) -> Vec<u8> {
        let framed = &wire[1..];
        let payload = &framed[codec::Header::SIZE..];
        let _layout = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
        let mut rest = payload;
        for _ in 0..kept {
            field(&mut rest).unwrap();
        }
        let mut body = payload[..payload.len() - rest.len()].to_vec();
        for field in tail() {
            codec::write_len(&mut body, field.len() as u64).unwrap();
            body.extend(field);
        }
        let mut header = framed[..codec::Header::SIZE].to_vec();
        header[23..31].copy_from_slice(&(body.len() as u64).to_le_bytes());
        header[31..39].copy_from_slice(&codec::hardware_crc64(&body).to_le_bytes());
        [&wire[..1], &header, &body].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::{fixture::original, *};

    fn staged(height: u64) -> SumeragiFinalityProof {
        let bytes: &[u8] = match height {
            1 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/1.norito"),
            2 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/2.norito"),
            3 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/3.norito"),
            _ => panic!("no public fixture at {height}"),
        };
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    }

    fn instance() -> Hash32 {
        iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1::authenticate(&staged(1))
            .unwrap()
            .instance()
    }

    #[test]
    fn original_frames_are_seven_bytes_shorter_and_verify_their_own_quorum() {
        for height in [2, 3] {
            let proof = staged(height);
            let wire = original(&proof, |_| {});
            assert_eq!(wire.len() + 7, proof.block_wire.len());
            let commitment = check_original_frame(instance(), &proof, &wire).unwrap();
            assert_eq!(commitment.height, height);
        }
        let genesis = staged(1);
        assert_eq!(
            check_original_frame(instance(), &genesis, &genesis.block_wire)
                .unwrap()
                .height,
            1
        );
    }

    #[test]
    fn a_changed_certificate_never_becomes_an_original_frame() {
        let proof = staged(3);
        let check = |wire: &[u8]| check_original_frame(instance(), &proof, wire).map(drop);
        let rejected = |wire: &[u8]| {
            let error = check(wire).unwrap_err();
            assert!(
                matches!(error, ExecutionAttemptError::Rejected(_)),
                "{error:?}"
            );
        };
        // The signature, the view that it signs, its signer set and its target are all bound.
        rejected(&original(&proof, |qc| qc.agg_sig.0[95] ^= 1));
        rejected(&original(&proof, |qc| qc.view += 1));
        rejected(&original(&proof, |qc| qc.result.0[0] ^= 1));
        rejected(&original(&proof, |qc| qc.block_hash.0[0] ^= 1));
        rejected(&original(&proof, |qc| qc.instance.0[0] ^= 1));
        rejected(&original(&proof, |qc| {
            let signers = qc.signers.ones().take(2).collect::<Vec<_>>();
            qc.signers = Bitmap::from_indices(4, signers).unwrap();
        }));
        // The staged container is not what this node committed.
        rejected(&proof.block_wire);
        // Another height, a foreign instance and a substituted committee.
        rejected(&original(&staged(2), |_| {}));
        let wire = original(&proof, |_| {});
        assert!(check_original_frame(Hash32([7; 32]), &proof, &wire).is_err());
        let mut swapped = proof.clone();
        swapped.committee.swap(0, 1);
        assert!(check_original_frame(instance(), &swapped, &wire).is_err());
        check(&wire).unwrap();
    }
}
