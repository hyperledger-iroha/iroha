//! Source-bound producer progress in Kura's sole bounded artifact store.
//!
//! The immutable record at each complete statement position is the disk cursor.
//! There is no mutable high-water mark that can skip a missing or invalid artifact.
//! A file is only an advertisement: recovery authenticates the complete source and
//! verifies the exact artifact afresh before advancing the retained in-memory index.

use super::*;
use iroha_crypto::Hash;

#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::fastpq::ProducerPositionV1")]
struct Position {
    carrier: HashOf<BlockHeader>,
    result: [u8; 32],
    manifest: iroha_data_model::fastpq::FastpqOrdinarySourceStatementManifestV1,
    leaf: iroha_data_model::fastpq::FastpqOrdinarySourceStatementLeafV1,
}

/// Original producer refusal. Invalid source/proof/record failures remain terminal.
#[derive(Debug, thiserror::Error)]
pub(super) enum DurableError {
    #[error(transparent)]
    Source(#[from] source::SourceWorkError),
    #[error(transparent)]
    Storage(#[from] crate::kura::Error),
    #[error(transparent)]
    Codec(#[from] norito::Error),
    #[error(transparent)]
    Verification(#[from] offline_compact::VerificationError),
    #[error("FASTPQ producer record: {0}")]
    Identity(&'static str),
}

fn position(job: &FastpqWitnessJob) -> Result<Hash, DurableError> {
    let native = job.source.native().committed();
    let leaf = job
        .source
        .leaves()
        .get(job.next_statement)
        .ok_or(DurableError::Identity("cursor is outside complete source"))?;
    if usize::try_from(leaf.statement_index).ok() != Some(job.next_statement)
        || leaf.source != job.source.manifest().source
    {
        return Err(DurableError::Identity("original source position differs"));
    }
    let bytes = norito::encode_canonical(&Position {
        carrier: native.block_hash(),
        result: native.result().0,
        manifest: *job.source.manifest(),
        leaf: *leaf,
    })?;
    Ok(Hash::new(bytes))
}

impl FastpqCompletedEntry {
    /// Persist exact produced bytes at their source-position key atomically. Every failure
    /// returns the same source/artifact owner; queue delivery alone never advances it.
    #[expect(
        clippy::result_large_err,
        reason = "FASTPQ refusal returns original source custody and its paid work admission without allocating an error box"
    )]
    pub(super) fn persist(self, kura: &Kura) -> Result<FastpqWitnessJob, (Self, DurableError)> {
        let result = self.persist_ref(kura);
        match result {
            Ok(()) => {
                let mut job = self.job;
                job.next_statement += 1; // bounded by the original source leaf slice
                Ok(job)
            }
            Err(error) => Err((self, error)),
        }
    }

    fn persist_ref(&self, kura: &Kura) -> Result<(), DurableError> {
        let verified = self.verified().ok_or(DurableError::Identity(
            "component output is not a genuine verified producer artifact",
        ))?;
        let identity = verified.identity();
        if identity.artifact_bytes != self.bytes().len() as u64 {
            return Err(DurableError::Identity(
                "verified complete artifact length differs",
            ));
        }
        let key = position(&self.job)?;
        // Record and artifact are ONE immutable object. A crash or full store
        // cannot leave a cursor referring to an absent second file, nor consume
        // artifact quota while permanently losing space for its cursor metadata.
        // The source-bound key is derived from the complete authenticated position;
        // restart still verifies these raw bytes against independent expectations.
        let receipt = kura.persist_fastpq_producer_record(key, self.bytes())?;
        if !receipt.is_from(kura)
            || receipt.reference().digest() != *Hash::new(self.bytes()).as_ref()
            || receipt.reference().byte_len() != self.bytes().len() as u64
        {
            return Err(DurableError::Identity(
                "producer receipt differs from exact artifact",
            ));
        }
        Ok(())
    }
}

impl FastpqWitnessJob {
    /// Consume at most one advertised position. Absence leaves this same source/index
    /// ready for production; malformed or invalid evidence never becomes absence.
    pub(super) fn recover_next(
        &mut self,
        kura: &Kura,
        engine: &dyn FastpqProofEngine,
    ) -> Result<bool, DurableError> {
        if self.next_statement == self.source.leaves().len() {
            return Ok(false);
        }
        let key = position(self)?;
        let Some(artifact) = kura.read_fastpq_producer_record(key)? else {
            return Ok(false);
        };
        let (proving, verification) = engine.limits();
        let mut prepared = source::prepare_for_verification(
            &self.source,
            self.next_statement,
            proving,
            &verification,
        )?;
        let verified = engine.verify(
            &artifact,
            ExpectedExecutionEffects {
                source: prepared.original.leaf(),
                statement: prepared.expectations,
            },
            prepared.original.pool(),
            &mut prepared.reservation,
        )?;
        if verified.identity().artifact_bytes != artifact.len() as u64 {
            return Err(DurableError::Identity(
                "fresh verifier length differs from retained object",
            ));
        }
        self.next_statement += 1;
        Ok(true)
    }
}

/// Inspect the actual durable position without introducing a test-side encoder.
#[cfg(test)]
pub(super) fn position_for_test(job: &FastpqWitnessJob) -> Result<Hash, DurableError> {
    position(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_primitives::numeric::Quantity;
    use std::num::{NonZeroU64, NonZeroUsize};

    fn source() -> (
        crate::sumeragi::test_chain::CertifiedTestChain,
        FastpqWitnessJob,
    ) {
        let (chain, source) = crate::fastpq::finalized_source::test_fixture::original_source(
            Quantity::from(100_u32),
            &[3],
        );
        chain
            .state()
            .ivm_execution_budget()
            .set_limit_bytes(2 * 1024 * 1024 * 1024);
        let job = match FastpqWitnessJob::from_finalized(source) {
            Ok(job) => job,
            Err((_, error)) => panic!("genuine source refused: {error}"),
        };
        (chain, job)
    }
    fn store(maximum: usize) -> Arc<Kura> {
        Kura::blank_with_fastpq_artifact_policy_for_testing(
            iroha_config::parameters::actual::KuraFastpqArtifactPolicy {
                max_artifact_bytes: NonZeroUsize::new(maximum).unwrap(),
                max_artifacts: NonZeroUsize::new(4).unwrap(),
                max_total_bytes: NonZeroU64::new(maximum as u64 * 4).unwrap(),
            },
        )
    }

    #[test]
    fn retained_taira_genesis_entry_fits_without_changing_admission() {
        use iroha_config::parameters::defaults::taira::{
            FASTPQ_ARTIFACT_POLICY, FASTPQ_PROOF_SIDECAR_MAX_BYTES, RETAINED_FASTPQ_POLICY,
        };

        // Height 1, statement 3 on 2536F596. Every citizen was funded and bonded.
        let effects = 32;
        let capacity = FASTPQ_PROOF_SIDECAR_MAX_BYTES.get() as usize;
        for policy in [FASTPQ_ARTIFACT_POLICY, RETAINED_FASTPQ_POLICY] {
            assert!(capacity <= policy.max_artifact_bytes.get());
        }
        let (proving, verify) = producer_limits(capacity).unwrap();
        let plan = offline_compact::quantity_artifact_resources(effects, 0).unwrap();
        assert_eq!(FastpqSourcePolicyV1::bootstrap().intrinsic.max_deltas, 16);
        assert!(verify.public_statement.max_effects >= effects);
        assert!(proving.private_smt.max_updates >= effects * 2);
        assert!(proving.max_total_trace_cells >= plan.total_trace_cells);
        assert!(verify.bundle.max_segments >= effects);
        assert!(verify.bundle.max_total_queries >= plan.total_queries);
        assert!(verify.bundle.max_total_segment_bytes >= plan.maximum_total_segment_frame_bytes);
        assert!(verify.bundle.max_wire_bytes >= plan.maximum_bundle_frame_bytes);
        assert!(verify.transport.max_bundle_frame_bytes >= plan.maximum_bundle_frame_bytes);
        assert!(verify.transport.max_wire_bytes >= 15_581_375);
        let framed = plan.maximum_bundle_frame_bytes + verify.public_statement.max_public_bytes;
        assert!(framed + 4096 <= verify.transport.max_wire_bytes);
        assert!(
            verify.total_decode.max_total_elements()
                > framed + plan.maximum_total_segment_frame_bytes
        );
        let (_, limited) = producer_limits(8 * 1024 * 1024).unwrap();
        assert_eq!(limited.transport.max_wire_bytes, 8 * 1024 * 1024);
        assert!(limited.bundle.max_wire_bytes < plan.maximum_bundle_frame_bytes);
    }

    #[test]
    fn taira_entry_sizes_prepare_identically_for_production_and_recovery() {
        use crate::fastpq::finalized_source::test_fixture::original_source_with_batch_size;
        use iroha_config::parameters::defaults::taira::FASTPQ_PROOF_SIDECAR_MAX_BYTES;

        if crate::unit_test_support::run_in_isolated_harness(
            "fastpq::lane::durable::tests::taira_entry_sizes_prepare_identically_for_production_and_recovery",
        ) {
            return;
        }
        let (proving, verification) =
            producer_limits(FASTPQ_PROOF_SIDECAR_MAX_BYTES.get() as usize).unwrap();
        // Service funding, validator bootstrap and a full batch of citizens.
        // A single signed entry must retain all its effects under one source leaf.
        for count in [6, 14, 16] {
            let (chain, finalized) =
                original_source_with_batch_size(Quantity::from(100_u32), &[1; 16][..count], count);
            chain
                .state()
                .ivm_execution_budget()
                .set_limit_bytes(2 * 1024 * 1024 * 1024);
            let job = match FastpqWitnessJob::from_finalized(finalized) {
                Ok(job) => job,
                Err((_, error)) => panic!("genuine source refused: {error}"),
            };
            let owner = &job.source;
            assert_eq!(owner.leaves().len(), 1);
            assert_eq!(owner.leaves()[0].effect_count as usize, count);
            let mut prepared = source::prepare(owner, 0, proving, &verification).unwrap();
            let produced = prepared.expectations;
            let plan = offline_compact::quantity_artifact_resources(count, 0).unwrap();
            // Allow the complete carrier but deliberately leave no room for its
            // wrapper. Exercise the real preflight through its final byte check.
            let (limited, short) = producer_limits(plan.maximum_bundle_frame_bytes).unwrap();
            let result = offline_compact::prove_quantity_ordinary_artifact(
                &prepared.materialized.statement(),
                ExpectedExecutionEffects {
                    source: prepared.original.leaf(),
                    statement: produced,
                },
                limited,
                &short,
                prepared.original.pool(),
                &mut prepared.reservation,
            );
            match result {
                Err(ProvingError::Prove(fastpq_prover::Error::VerifierLimitExceeded {
                    limit: "max_compact_producer_artifact_bytes",
                    actual,
                    max,
                })) => {
                    assert_eq!(max, plan.maximum_bundle_frame_bytes);
                    assert!(actual <= verification.transport.max_wire_bytes);
                }
                Err(error) => panic!("unexpected producer refusal: {error}"),
                Ok(_) => panic!("producer ignored the configured artifact cap"),
            }
            drop(prepared);
            let recovered = source::prepare_for_verification(owner, 0, proving, &verification)
                .unwrap()
                .expectations;
            assert_eq!(produced, recovered);
            assert!(plan.total_trace_cells <= proving.max_total_trace_cells);
            assert!(plan.total_queries <= verification.bundle.max_total_queries);
            assert!(plan.maximum_bundle_frame_bytes <= verification.bundle.max_wire_bytes);
            assert!(
                plan.maximum_bundle_frame_bytes
                    + verification.bundle.segment.max_batch_bytes
                    + 4096
                    <= verification.transport.max_wire_bytes
            );
        }
    }

    #[test]
    fn raw_advertisement_never_advances_authenticated_statement_cursor() {
        let (_chain, mut job) = source();
        let original = std::ptr::from_ref(job.source.entry(0).unwrap().effects());
        let key = position(&job).unwrap();
        let kura = store(1024);
        assert!(
            !job.recover_next(&kura, &RealProofEngine::with_defaults())
                .unwrap()
        );
        assert_eq!(job.next_statement, 0);
        let bytes = b"not a verified proof";
        let receipt = kura.persist_fastpq_producer_record(key, bytes).unwrap();
        assert!(receipt.is_from(&kura));
        assert_eq!(receipt.reference().digest(), *Hash::new(bytes).as_ref());
        assert_eq!(receipt.reference().byte_len(), bytes.len() as u64);
        assert!(matches!(
            job.recover_next(&kura, &RealProofEngine::with_defaults()),
            Err(DurableError::Verification(_))
        ));
        assert_eq!(job.next_statement, 0);
        assert_eq!(
            std::ptr::from_ref(job.source.entry(0).unwrap().effects()),
            original
        );
    }

    #[test]
    fn actual_verified_producer_artifact_survives_refusal_and_fresh_cursor_recovery() {
        // The canonical prover admits one proof per process. Sibling real-proof
        // fixtures must not turn this exact success case into an unrelated Busy.
        if crate::unit_test_support::run_in_isolated_harness(
            "fastpq::lane::durable::tests::actual_verified_producer_artifact_survives_refusal_and_fresh_cursor_recovery",
        ) {
            return;
        }
        let (chain, job) = source();
        let (kura, source_hash, key) = persist_verified_artifact_after_refusal(job);
        recover_verified_artifact_from_fresh_cursor(&chain, &kura, source_hash, key);
    }

    // Keep proof/persistence and fresh-read temporaries out of native genesis
    // construction's stack frame. All phases still use the ordinary harness stack.
    #[inline(never)]
    fn persist_verified_artifact_after_refusal(
        job: FastpqWitnessJob,
    ) -> (Arc<Kura>, HashOf<BlockHeader>, Hash) {
        let source_hash = job.block_hash();
        let key = position(&job).unwrap();
        let original = std::ptr::from_ref(job.source.entry(0).unwrap().effects());
        let engine: Arc<dyn FastpqProofEngine> = Arc::new(RealProofEngine::with_defaults());
        let output = prove_entry(&engine, &job).expect("actual canonical full-effect producer");
        let completed = FastpqCompletedEntry {
            job,
            output,
            generation: 0,
        };
        assert!(completed.verified().is_some());
        let proof_hash = Hash::new(completed.bytes());
        let proof_len = completed.bytes().len();
        let short = store(proof_len - 1);
        let (completed, _) = completed
            .persist(&short)
            .expect_err("real immutable object limit");
        assert_eq!(completed.job.next_statement, 0);
        assert_eq!(
            std::ptr::from_ref(completed.job.source.entry(0).unwrap().effects()),
            original
        );
        assert_eq!(Hash::new(completed.bytes()), proof_hash);
        let kura = store(proof_len);
        let job = completed
            .persist(&kura)
            .unwrap_or_else(|(_, error)| panic!("exact durable barrier: {error}"));
        assert_eq!(job.next_statement, 1);
        assert_eq!(
            Hash::new(kura.read_fastpq_producer_record(key).unwrap().unwrap()),
            proof_hash
        );
        drop(job);
        (kura, source_hash, key)
    }

    #[inline(never)]
    fn recover_verified_artifact_from_fresh_cursor(
        chain: &crate::sumeragi::test_chain::CertifiedTestChain,
        kura: &Kura,
        source_hash: HashOf<BlockHeader>,
        key: Hash,
    ) {
        // Restart source identity comes from an independent authenticated native read,
        // not the old in-memory cursor, file presence, or the offered proof identity.
        let pool = AllocationBudget::new(2 * 1024 * 1024 * 1024);
        let native = crate::sumeragi::certified_chain::CertifiedChain::new(&chain.state().view())
            .unwrap()
            .authenticated_execution(2)
            .unwrap();
        let mut read =
            crate::query::native_context_archive::fastpq_source::NativeFastpqSourceRead::new(
                Arc::clone(chain.kura()),
                native,
                pool.clone(),
                crate::query::native_context_archive::fastpq_source::SourceReadLimits {
                    max_entries: 64,
                    max_statements: 64,
                    max_effects_per_statement: 128,
                },
            );
        let mut recovered = (0..256)
            .find_map(|_| read.poll().unwrap())
            .map(FastpqWitnessJob::from_recovered)
            .expect("finite genuine source read");
        assert_eq!(recovered.next_statement, 0);
        assert_eq!(recovered.block_hash(), source_hash);
        assert_eq!(position(&recovered).unwrap(), key);
        assert!(
            recovered
                .recover_next(kura, &RealProofEngine::with_defaults())
                .unwrap()
        );
        assert_eq!(recovered.next_statement, 1);
        assert!(
            !recovered
                .recover_next(kura, &RealProofEngine::with_defaults())
                .unwrap()
        );
    }
}
