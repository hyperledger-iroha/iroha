//! Refresh's frame identity and session checks for the shared stage checkpoint codec.
//!
//! Decoding supplies original bytes only: restoration invokes the genuine session
//! verifier, rederives public frames from the prior opaque checkpoint and checks
//! complete claims.

use ff::PrimeField;
use iroha_pasta::{Ep, Eq, msm::MemoryBudget};

use super::{
    ACheckpoint, BASIC_A_STAGE_COUNT, Error, Prover, QUOTA_A_STAGE_COUNT, Session, WCheckpoint,
    context_digest,
};
use crate::a_relation::native::{
    artifact::KeyArtifact,
    checkpoint::{self, CheckpointKind, CheckpointLayout, StagedOwner},
};

type Payload = checkpoint::Payload<Prover>;

impl StagedOwner for Prover {
    const FRAME: &'static str = "iroha.kagemusha.native.refresh.checkpoint.v1";
    const A_STAGES: &'static [usize] = &[BASIC_A_STAGE_COUNT, QUOTA_A_STAGE_COUNT];

    fn a_keys(&self) -> &[KeyArtifact<Eq>] {
        &self.a
    }
    fn w_keys(&self) -> &[KeyArtifact<Ep>] {
        &self.w
    }
}

impl Prover {
    /// Derive every exact A/W custody payload layout in actual execution order.
    /// Final A remains a source for separately installed Omega, never a wallet verdict.
    ///
    /// # Errors
    /// An installed descriptor/key cannot define the fixed canonical payload.
    pub fn checkpoint_layouts(&self) -> Result<Vec<CheckpointLayout>, Error> {
        self.staged_layouts()
    }
}

impl Session<'_> {
    /// Retain a genuine A checkpoint after its exact native proof/full claims verify.
    ///
    /// # Errors
    /// Another source/stage/key, changed public/context or failed proof/decide.
    pub fn encode_a_checkpoint(
        &self,
        source: &ACheckpoint,
        budget: MemoryBudget,
    ) -> Result<Vec<u8>, Error> {
        self.encode_a_checkpoint_cancellable(source, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn encode_a_checkpoint_cancellable(
        &self,
        source: &ACheckpoint,
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Vec<u8>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        self.verify_a_cancellable(source, budget, cancellation)?;
        let layout = self
            .prover
            .checkpoint_layout(CheckpointKind::A, source.stage)?;
        Payload::encode(
            &layout,
            context_digest(&source.first)?.to_repr(),
            source.proof.clone(),
            source.pallas.to_bytes(),
        )
    }

    /// Restore A1 from one bounded original and this session's retained exact sources.
    ///
    /// # Errors
    /// Wrong fixed layout/context, noncanonical claim or failed full native verification.
    pub fn restore_first_checkpoint(
        &self,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint, Error> {
        self.restore_first_checkpoint_cancellable(original, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn restore_first_checkpoint_cancellable(
        &self,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<ACheckpoint, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let layout = self.prover.checkpoint_layout(CheckpointKind::A, 0)?;
        let payload = Payload::decode(original, &layout)?;
        let checked = self.restore_first_cancellable(
            payload.proof,
            &payload.accumulator,
            budget,
            cancellation,
        )?;
        if context_digest(&checked.first)?.to_repr() != payload.source_context {
            return Err(Error::Input);
        }
        Ok(checked)
    }

    /// Restore the exact next A from its verified prior W and bounded original.
    /// No caller provides public frames, result bits or artifact selection.
    ///
    /// # Errors
    /// Wrong source/order/layout/context, noncanonical claim or failed complete verification.
    pub fn restore_a_checkpoint(
        &self,
        prior: &WCheckpoint,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint, Error> {
        self.restore_a_checkpoint_cancellable(prior, original, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn restore_a_checkpoint_cancellable(
        &self,
        prior: &WCheckpoint,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<ACheckpoint, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        self.require_source(&prior.source)?;
        let next = prior.source.stage.checked_add(1).ok_or(Error::Input)?;
        let layout = self.prover.checkpoint_layout(CheckpointKind::A, next)?;
        let payload = Payload::decode(original, &layout)?;
        if context_digest(&prior.source.first)?.to_repr() != payload.source_context {
            return Err(Error::Input);
        }
        self.restore_a_cancellable(
            prior,
            payload.proof,
            &payload.accumulator,
            budget,
            cancellation,
        )
    }

    /// Retain the original W proof/full deciding claim after its real native restore.
    ///
    /// # Errors
    /// Wrong source/order/layout or failed complete native verification.
    pub fn encode_wrapper_checkpoint(
        &self,
        source: &WCheckpoint,
        budget: MemoryBudget,
    ) -> Result<Vec<u8>, Error> {
        self.encode_wrapper_checkpoint_cancellable(source, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn encode_wrapper_checkpoint_cancellable(
        &self,
        source: &WCheckpoint,
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<Vec<u8>, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        let checked = self.restore_wrapper_cancellable(
            &source.source,
            source.proof.clone(),
            &source.vesta.to_bytes(),
            budget,
            cancellation,
        )?;
        let layout = self
            .prover
            .checkpoint_layout(CheckpointKind::W, checked.source.stage)?;
        Payload::encode(
            &layout,
            context_digest(&checked.source.first)?.to_repr(),
            checked.proof,
            checked.vesta.to_bytes(),
        )
    }

    /// Restore a bounded original W only from its exact native source A capability.
    ///
    /// # Errors
    /// Wrong source/order/layout/context, canonical claim or failed native proof/decide.
    pub fn restore_wrapper_checkpoint(
        &self,
        prior: &ACheckpoint,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<WCheckpoint, Error> {
        self.restore_wrapper_checkpoint_cancellable(prior, original, budget, None)
    }
    /// Execute the same native check with an explicit operation signal.
    /// # Errors
    /// As the ordinary entry point, or cancellation without a partial verdict.
    pub fn restore_wrapper_checkpoint_cancellable(
        &self,
        prior: &ACheckpoint,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&iroha_pasta::CancellationToken>,
    ) -> Result<WCheckpoint, Error> {
        iroha_pasta::CancellationToken::checkpoint(cancellation)?;
        self.require_source(prior)?;
        let layout = self
            .prover
            .checkpoint_layout(CheckpointKind::W, prior.stage)?;
        let payload = Payload::decode(original, &layout)?;
        if context_digest(&prior.first)?.to_repr() != payload.source_context {
            return Err(Error::Input);
        }
        self.restore_wrapper_cancellable(
            prior,
            payload.proof,
            &payload.accumulator,
            budget,
            cancellation,
        )
    }
}
