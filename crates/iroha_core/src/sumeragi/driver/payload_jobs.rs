//! Retained availability work executed off the consensus loop.

use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_primitives::erasure::rs16::compact::{CodecAllocationError, Encoded, encode_funded};
use iroha_sumeragi::{
    availability::{
        AcquisitionError, AuthoredBody, AuthoringError, AvailabilityError, AvailabilitySource,
        AvailableBody, PayloadAcquisition, PayloadAuthoring, PayloadBytes, RowBytes,
        verify_manifest,
    },
    crypto::{Crypto, Signer},
    message::{BlockHeader, ByteAdmissionError, PayloadChunk, PayloadManifest},
    types::{HeightConfig, PublicKey},
};

/// An original author request, retaining every completed encoding/signing phase on refusal.
pub struct AuthorJob {
    /// Exact Core request; Core independently rejects obsolete completion.
    pub req: u64,
    config: HeightConfig,
    instance: iroha_sumeragi::types::Hash32,
    job: Option<PayloadAuthoring>,
}

impl AuthorJob {
    /// Retain the original Core statement and admitted application payload.
    pub fn new(req: u64, config: HeightConfig, header: BlockHeader, payload: PayloadBytes) -> Self {
        Self {
            req,
            config,
            instance: header.instance,
            job: Some(PayloadAuthoring::new(header, payload)),
        }
    }

    /// Borrow the original selection even after the signed stream leaves this job.
    pub(super) fn config(&self) -> &HeightConfig {
        &self.config
    }

    /// Complete only with the exact configured proposer signer and original pool.
    ///
    /// # Errors
    /// Refusal retains the same job. A consumed job cannot run a second time.
    pub fn poll(
        &mut self,
        budget: &AllocationBudget,
        crypto: &dyn Crypto,
        signer: &dyn Signer,
    ) -> Result<AuthoredBody, AuthoringError> {
        let job = self
            .job
            .take()
            .ok_or(AuthoringError::Invalid(AvailabilityError::Source))?;
        match job.complete(self.instance, &self.config, budget, crypto, signer) {
            Ok(body) => Ok(body),
            Err((job, error)) => {
                self.job = Some(job);
                Err(error)
            }
        }
    }

    /// Move the verified original table, payload and exact codeword into one stream.
    /// The worker retains this stream until Core releases dissemination after persistence.
    pub(super) fn poll_stream(
        &mut self,
        budget: &AllocationBudget,
        crypto: &dyn Crypto,
        signer: &dyn Signer,
    ) -> Result<PayloadDissemination, AuthoringError> {
        let authored = self.poll(budget, crypto, signer)?;
        Ok(PayloadDissemination {
            source: authored.body.source().clone(),
            body: authored.body,
            codeword: Some(authored.codeword),
            row: None,
            verified: true,
        })
    }
}

/// A bounded incoming acquisition with one retained refused original relay chunk.
pub struct NetworkAcquisition {
    job: Option<PayloadAcquisition>,
    pending: Option<(PublicKey, PayloadChunk)>,
    audit_id: u64,
    accepted_rows: u32,
}

impl NetworkAcquisition {
    /// An independently selected source and an untrusted exact manifest carrier.
    pub fn new(source: AvailabilitySource, manifest: PayloadManifest, audit_id: u64) -> Self {
        Self {
            job: Some(PayloadAcquisition::new(source, manifest)),
            pending: None,
            audit_id,
            accepted_rows: 0,
        }
    }

    /// Duplicate requests must keep this original job rather than reset received rows.
    pub fn matches(&self, source: &AvailabilitySource, manifest: &PayloadManifest) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.source() == source && job.manifest() == manifest)
    }

    /// The exact carrier is used only when a failure disproves its original authorization.
    pub fn manifest(&self) -> Option<&PayloadManifest> {
        self.job.as_ref().map(PayloadAcquisition::manifest)
    }

    /// Accept one actual row. If the retained retry slot is occupied, return the incoming
    /// original owner to the bounded caller; never replace the refused owner.
    ///
    /// # Errors
    /// Returns the incoming chunk unchanged while a previous chunk is pending or the
    /// acquisition has already completed.
    #[allow(
        clippy::result_large_err,
        reason = "return exact incoming relay owner under backpressure"
    )]
    ///
    /// # Errors
    ///
    /// Returns the incoming chunk unchanged if the retry slot is occupied or
    /// the acquisition job is no longer present.
    pub fn receive(&mut self, from: PublicKey, chunk: PayloadChunk) -> Result<(), PayloadChunk> {
        if self.pending.is_some() || self.job.is_none() {
            return Err(chunk);
        }
        self.pending = Some((from, chunk));
        Ok(())
    }

    /// Process-local acquisition identity and count of actually admitted distinct rows.
    pub fn audit(&self) -> (u64, u32) {
        (self.audit_id, self.accepted_rows)
    }

    /// Progress actual row admission and reconstruction, preserving every original phase.
    ///
    /// # Errors
    /// Incomplete and invalid relay rows are not manifest faults. Only
    /// `AcquisitionError::rejects_manifest` permits the Core rejection event.
    pub fn poll(
        &mut self,
        budget: &AllocationBudget,
        crypto: &dyn Crypto,
    ) -> Result<AvailableBody, AcquisitionError> {
        let job = self.job.as_mut().ok_or(AcquisitionError::Incomplete)?;
        if let Some((from, chunk)) = self.pending.take() {
            let index = chunk.index;
            match job.push(chunk, budget, crypto) {
                Ok(true) => {
                    self.accepted_rows += 1;
                    iroha_logger::info!(
                        process_id = std::process::id(),
                        acquisition = self.audit_id,
                        instance = %job.source().instance(),
                        height = job.source().height(),
                        block = %job.source().block_hash(),
                        availability_digest = %job.manifest().header.availability_digest,
                        index,
                        from = %super::audit::Hex(from.as_bytes()),
                        "sumeragi payload row admitted"
                    );
                }
                Ok(false) => {}
                Err((chunk, error)) => {
                    if error.is_local_refusal() {
                        self.pending = Some((from, chunk));
                    }
                    return Err(error);
                }
            }
        }
        let job = self.job.take().expect("original acquisition");
        match job.complete(budget, crypto) {
            Ok(body) => Ok(body),
            Err((job, error)) => {
                self.job = Some(job);
                Err(error)
            }
        }
    }
}

/// A source-bound outgoing stream. Exact original signatures are never regenerated.
pub struct PayloadDissemination {
    source: AvailabilitySource,
    body: AvailableBody,
    codeword: Option<Encoded>,
    row: Option<(usize, ChargedBuffer<u8>)>,
    verified: bool,
}

/// Outgoing resource refusal versus a source/codeword defect.
#[derive(Debug)]
pub enum DisseminationError {
    /// Immutable source, payload or codeword does not match the original authorization.
    Invalid(AvailabilityError),
    /// Original-pool RS16 encoding refusal.
    Codec(CodecAllocationError),
    /// Original-pool row backing or shared-control refusal.
    Bytes(ByteAdmissionError),
}

impl DisseminationError {
    /// Whether the same outgoing stream can resume when resources return.
    pub fn is_local_refusal(&self) -> bool {
        match self {
            Self::Bytes(error) => error.is_local_refusal(),
            Self::Codec(
                CodecAllocationError::Admission(_) | CodecAllocationError::Allocation(_),
            ) => true,
            _ => false,
        }
    }
}

impl PayloadDissemination {
    /// Use the author's original funded codeword when held, or derive it once from restored
    /// custody. Authority always comes from the preserved complete original signature table.
    pub fn new(source: AvailabilitySource, body: AvailableBody, codeword: Option<Encoded>) -> Self {
        Self {
            source,
            body,
            codeword,
            row: None,
            verified: false,
        }
    }

    pub(in crate::sumeragi) fn body(&self) -> &AvailableBody {
        &self.body
    }

    /// The durable barrier returns a clone sharing these exact immutable allocations.
    /// Independently supplied owners must go through the regular verification path.
    pub(super) fn owns_body(&self, body: &AvailableBody) -> bool {
        self.source == *body.source()
            && self.body.header() == body.header()
            && std::ptr::eq(
                self.body.availability().as_slice(),
                body.availability().as_slice(),
            )
            && std::ptr::eq(self.body.payload().as_slice(), body.payload().as_slice())
    }

    /// Exact mandatory manifest; publishing it alone supplies no reconstructed custody.
    pub fn manifest(&self) -> PayloadManifest {
        PayloadManifest {
            header: self.body.header().clone(),
            availability: self.body.availability().clone(),
        }
    }

    /// Index whose original backing awaits shared-control admission, if any.
    pub fn pending_index(&self) -> Option<usize> {
        self.row.as_ref().map(|(index, _)| *index)
    }

    /// Advance only after admission. Interleave stripes within each systematic
    /// and repair column, retaining the signed index and one-past-end sentinel.
    pub(in crate::sumeragi) fn next_row_index(&self, index: usize) -> usize {
        let shape = self
            .codeword
            .as_ref()
            .expect("admitted original row")
            .shape();
        shape
            .next_interleaved_chunk(index)
            .unwrap_or_else(|| shape.chunk_count())
    }

    /// Materialize an indexed original signed row from the single retained funded codeword.
    /// A refused row keeps its exact backing and index until that same index is retried.
    ///
    /// # Errors
    /// Source/codeword defects remain distinct from temporary local memory refusal.
    pub fn chunk(
        &mut self,
        index: usize,
        budget: &AllocationBudget,
        crypto: &dyn Crypto,
    ) -> Result<Option<PayloadChunk>, DisseminationError> {
        let invalid = DisseminationError::Invalid;
        if self.body.source() != &self.source {
            return Err(invalid(AvailabilityError::Source));
        }
        if !self.body.admitted_to(budget) {
            return Err(invalid(AvailabilityError::ForeignBudget));
        }
        let header = self.body.header();
        if !self.verified
            && (header.instance != self.source.instance()
                || header.height != self.source.height()
                || header.hash(crypto) != self.source.block_hash())
        {
            return Err(invalid(AvailabilityError::Source));
        }
        let shape = self
            .source
            .config()
            .epoch
            .da_layout
            .shape(u64::from(header.payload_len))
            .map_err(|_| invalid(AvailabilityError::Shape))?;
        if self.codeword.is_none() {
            self.codeword = Some(
                encode_funded(shape, self.body.payload().as_slice(), budget)
                    .map_err(DisseminationError::Codec)?,
            );
        }
        let codeword = self.codeword.as_ref().expect("retained funded codeword");
        if codeword.shape() != shape || !codeword.belongs_to(budget) {
            return Err(invalid(AvailabilityError::Source));
        }
        if !self.verified {
            let verified = verify_manifest(
                self.source.instance(),
                self.source.config(),
                header,
                self.body.availability(),
                budget,
                crypto,
            )
            .map_err(invalid)?;
            // No row, even a valid prefix, may leave before the complete
            // funded codeword matches this body's authenticated manifest.
            verified
                .check_dissemination_rows(codeword.codeword(), crypto)
                .map_err(invalid)?;
            self.verified = true;
        }
        if index >= shape.chunk_count() {
            return Ok(None);
        }
        if self.pending_index().is_some_and(|pending| pending != index) {
            return Err(invalid(AvailabilityError::Source));
        }
        if self.row.is_none() {
            let range = shape.chunk_range(index).expect("bounded outgoing row");
            let mut row = ChargedBuffer::new(range.len(), budget)
                .map_err(|e| DisseminationError::Bytes(ByteAdmissionError::Buffer(e)))?;
            row.append(&codeword.codeword()[range])
                .expect("exact funded row capacity");
            self.row = Some((index, row));
        }
        let (_, row) = self.row.take().expect("retained row backing");
        match RowBytes::from_charged(row, budget) {
            Ok(bytes) => {
                let chunk = PayloadChunk {
                    instance: self.source.instance(),
                    height: self.source.height(),
                    block_hash: self.source.block_hash(),
                    index: u32::try_from(index).map_err(|_| invalid(AvailabilityError::Source))?,
                    bytes,
                };
                Ok(Some(chunk))
            }
            Err((row, error)) => {
                self.row = Some((index, row));
                Err(DisseminationError::Bytes(error))
            }
        }
    }
}

#[cfg(test)]
mod indexed_tests {
    use super::*;
    use crate::sumeragi::{crypto::BlsCrypto, driver::payload_worker_tests::Fixture};
    use iroha_sumeragi::{
        crypto::AggregationError,
        types::{AggregateSignature, Hash32, Signature},
    };
    use std::cell::Cell;

    #[test]
    fn pooled_availability_matches_serial_signatures_restoration_and_refusals() {
        use iroha_crypto::{Algorithm, KeyPair, bls_normal_pop_prove};
        use iroha_sumeragi::availability::{BodyRestoration, verify_availability};
        use iroha_sumeragi::types::SIGNATURE_LEN;
        use std::sync::Arc;

        // Five complete stripes plus a compact, padded terminal stripe cross the
        // 32-row window. Use the same real BLS proposer and original payload twice.
        let f = Fixture::with_payload_size(5 * 4 * 16_384 + 21);
        let mut config = f.source.config().clone();
        config.epoch.da_layout.chunk_size_bytes = 16_384;
        config.epoch.da_layout.max_payload_size_bytes = 1 << 20;
        let pool = Arc::new(
            rayon::ThreadPoolBuilder::new()
                .num_threads(3)
                .build()
                .unwrap(),
        );
        let serial = BlsCrypto::with_availability_pool(None);
        let parallel = BlsCrypto::with_availability_pool(Some(pool.clone()));
        for seed in 1..=4 {
            let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
            parallel
                .admit(
                    pair.public_key(),
                    &bls_normal_pop_prove(pair.private_key()).unwrap(),
                )
                .unwrap();
        }
        assert!(serial.availability_workers().is_none());
        let workers = parallel.availability_workers().expect("caller can submit");
        workers.for_each_row(6, &|_| {
            assert!(pool.current_thread_index().is_some());
            assert!(
                parallel.availability_workers().is_none(),
                "no nested submission"
            );
        });
        let payload = f.body.payload();
        let before = f.budget.reserved_bytes();
        {
            let author = |crypto: &dyn Crypto| {
                let mut header = f.body.header().clone();
                header.availability_digest = Hash32::ZERO;
                AuthorJob::new(1, config.clone(), header, payload.clone())
                    .poll(&f.budget, crypto, &*f.signers[0])
                    .unwrap()
            };
            let reference = author(&serial);
            let pooled = author(&parallel);
            assert_eq!(reference.body, pooled.body);
            assert_eq!(reference.codeword.codeword(), pooled.codeword.codeword());
            assert_eq!(pooled.codeword.shape().chunk_count(), 36);
            assert!(pooled.codeword.belongs_to(&f.budget));
            assert_eq!(
                pooled.body.payload().as_slice().as_ptr(),
                payload.as_slice().as_ptr()
            );

            let header = pooled.body.header();
            let frame = pooled.body.availability();
            // Outgoing re-dissemination uses the same signed table. A
            // corrupt final parity row must still prevent sending row zero.
            let mut bad = pooled.codeword.codeword().to_vec();
            *bad.last_mut().unwrap() ^= 1;
            for crypto in [&serial, &parallel] {
                let manifest =
                    verify_manifest(header.instance, &config, header, frame, &f.budget, crypto)
                        .unwrap();
                assert_eq!(
                    manifest.check_dissemination_rows(pooled.codeword.codeword(), crypto),
                    Ok(())
                );
                assert_eq!(
                    manifest.check_dissemination_rows(&bad, crypto),
                    Err(AvailabilityError::Digest)
                );
                let mut outgoing = PayloadDissemination::new(
                    pooled.body.source().clone(),
                    pooled.body.clone(),
                    None,
                );
                let row = outgoing.chunk(0, &f.budget, crypto).unwrap().unwrap();
                let range = pooled.codeword.shape().chunk_range(0).unwrap();
                assert_eq!(row.bytes.as_slice(), &pooled.codeword.codeword()[range]);
                assert!(outgoing.verified);
            }
            let restored = BodyRestoration::new(
                pooled.body.source().clone(),
                header.clone(),
                frame.clone(),
                payload.clone(),
            )
            .complete(&f.budget, &parallel)
            .unwrap_or_else(|(_, err)| panic!("restore: {err:?}"));
            assert_eq!(restored, pooled.body);
            assert!(restored.admitted_to(&f.budget));
            assert!(matches!(
                verify_manifest(
                    header.instance,
                    &config,
                    header,
                    frame,
                    &AllocationBudget::new(1 << 25),
                    &parallel
                ),
                Err(AvailabilityError::ForeignBudget)
            ));

            // Manifest, first row, either side of the window and final parity row.
            for position in [0, 1, 32, 33, 36] {
                let mut corrupted = frame.as_slice().to_vec();
                corrupted[4 + 36 * 32 + position * SIGNATURE_LEN] ^= 1;
                for crypto in [&serial, &parallel] {
                    assert!(matches!(
                        verify_availability(header.instance, &config, header, &corrupted, crypto),
                        Err(AvailabilityError::Signature)
                    ));
                }
            }
        }
        assert_eq!(f.budget.reserved_bytes(), before);
    }

    #[test]
    fn local_author_stream_reuses_only_its_original_verified_body_and_codeword() {
        struct VerifyCount(BlsCrypto, Cell<usize>);
        impl Crypto for VerifyCount {
            fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
                self.0.hash_chunks(chunks)
            }
            fn verify(&self, key: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
                self.1.set(self.1.get() + 1);
                self.0.verify(key, msg, sig)
            }
            fn aggregate(
                &self,
                sigs: &[Signature],
            ) -> Result<AggregateSignature, AggregationError> {
                self.0.aggregate(sigs)
            }
            fn verify_aggregate(
                &self,
                keys: &[&PublicKey],
                msg: &[u8],
                sig: &AggregateSignature,
            ) -> bool {
                self.0.verify_aggregate(keys, msg, sig)
            }
            fn verify_aggregate_multi(
                &self,
                groups: &[(Vec<&PublicKey>, Vec<u8>)],
                sig: &AggregateSignature,
            ) -> bool {
                self.0.verify_aggregate_multi(groups, sig)
            }
        }
        let f = Fixture::new();
        let crypto = VerifyCount(BlsCrypto::new(), Cell::new(0));
        let mut header = f.body.header().clone();
        header.availability_digest = Hash32::ZERO;
        let config = f.source.config().clone();
        let original_epoch = std::ptr::from_ref(config.epoch.as_ref());
        let mut job = AuthorJob::new(1, config, header, f.body.payload().clone());
        let mut stream = job.poll_stream(&f.budget, &crypto, &*f.signers[0]).unwrap();
        assert!(std::ptr::eq(original_epoch, job.config().epoch.as_ref()));
        assert_eq!(job.config(), stream.body().source().config());
        let released = stream.body().clone();
        assert!(stream.owns_body(&released));
        assert_eq!(released, f.body);
        assert!(
            !stream.owns_body(&f.body),
            "independently signed table has a different owner"
        );
        let count = stream.codeword.as_ref().unwrap().shape().chunk_count();
        assert_eq!(stream.next_row_index(count - 1), count);
        assert_eq!(crypto.1.get(), 1 + count);
        let mut original_rows = Vec::new();
        for index in 0..count {
            original_rows.push(stream.chunk(index, &f.budget, &crypto).unwrap().unwrap());
        }
        assert_eq!(
            crypto.1.get(),
            1 + count,
            "same author never repeats table pairings"
        );
        let mut restored = PayloadDissemination::new(f.source.clone(), f.body.clone(), None);
        for (index, original) in original_rows.into_iter().enumerate() {
            assert_eq!(
                restored.chunk(index, &f.budget, &crypto).unwrap(),
                Some(original)
            );
        }
        assert_eq!(
            crypto.1.get(),
            2 * (1 + count),
            "restored stream verifies its complete table"
        );
    }

    #[test]
    fn refused_indexed_row_retains_exact_backing_until_same_index_retry() {
        let f = Fixture::new();
        let crypto = BlsCrypto::new();
        let mut stream = PayloadDissemination::new(f.source.clone(), f.body.clone(), None);
        let first = stream.chunk(0, &f.budget, &crypto).unwrap().unwrap();
        let width = first.bytes.as_slice().len();
        drop(first);
        let hold = f
            .budget
            .try_reserve_bytes((1 << 25) - f.budget.reserved_bytes() - width)
            .unwrap();
        let error = stream.chunk(1, &f.budget, &crypto).unwrap_err();
        assert!(error.is_local_refusal());
        assert_eq!(stream.pending_index(), Some(1));
        let pointer = stream.row.as_ref().unwrap().1.as_slice().as_ptr();
        let reserved_bytes = f.budget.reserved_bytes();
        assert!(matches!(
            stream.chunk(2, &f.budget, &crypto),
            Err(DisseminationError::Invalid(AvailabilityError::Source))
        ));
        assert_eq!(stream.pending_index(), Some(1));
        assert_eq!(f.budget.reserved_bytes(), reserved_bytes);
        drop(hold);
        let retried = stream.chunk(1, &f.budget, &crypto).unwrap().unwrap();
        assert_eq!(retried.index, 1);
        assert_eq!(retried.bytes.as_slice().as_ptr(), pointer);
        assert_eq!(stream.pending_index(), None);
    }
}
