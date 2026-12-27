//! Durable checkpoint entry points of a staged session.
//!
//! Decoding supplies original bytes only: restoration verifies the genuine proof,
//! rederives its public frame from the prior opaque checkpoint and decides every claim.

use ff::PrimeField;
use iroha_pasta::{CancellationToken, msm::MemoryBudget};

use super::{ACheckpoint, Prover, Session, StagedRelation, WCheckpoint};
use crate::a_relation::native::{
    Error,
    checkpoint::{CheckpointKind, CheckpointLayout, Payload},
};

impl<R: StagedRelation> Prover<R> {
    /// Exact custody layout of every A and W payload, in execution order.
    ///
    /// # Errors
    /// An installed key cannot define the fixed canonical payload.
    pub fn checkpoint_layouts(&self) -> Result<Vec<CheckpointLayout>, Error> {
        let mut layouts = Vec::with_capacity(self.a.len() + self.w.len());
        for stage in 0..self.a.len() {
            layouts.push(self.layout(CheckpointKind::A, stage)?);
            if stage < self.w.len() {
                layouts.push(self.layout(CheckpointKind::W, stage)?);
            }
        }
        Ok(layouts)
    }

    fn layout(&self, kind: CheckpointKind, stage: usize) -> Result<CheckpointLayout, Error> {
        let count = self.a.len();
        match kind {
            CheckpointKind::A => CheckpointLayout::installed::<R, _>(kind, stage, count, &self.a),
            CheckpointKind::W => CheckpointLayout::installed::<R, _>(kind, stage, count, &self.w),
        }
    }
}

impl<R: StagedRelation> Session<'_, R> {
    fn encode(
        &self,
        kind: CheckpointKind,
        stage: usize,
        proof: Vec<u8>,
        claim: [u8; 544],
    ) -> Result<Vec<u8>, Error> {
        Payload::<R>::encode(
            &self.prover.layout(kind, stage)?,
            self.prepared.context_digest()?.to_repr(),
            proof,
            claim,
        )
    }

    /// Decode one payload of this stage and require this session's source context.
    fn decode(
        &self,
        kind: CheckpointKind,
        stage: usize,
        original: &[u8],
    ) -> Result<Payload<R>, Error> {
        let payload = Payload::<R>::decode(original, &self.prover.layout(kind, stage)?)?;
        if self.prepared.context_digest()?.to_repr() != payload.source_context {
            return Err(Error::Input);
        }
        Ok(payload)
    }

    /// Encode an A checkpoint after its proof and every claim verify again.
    ///
    /// # Errors
    /// A foreign checkpoint, or a failed proof or decision.
    pub fn encode_a_checkpoint(
        &self,
        source: &ACheckpoint<R>,
        budget: MemoryBudget,
    ) -> Result<Vec<u8>, Error> {
        self.encode_a_checkpoint_cancellable(source, budget, None)
    }

    /// [`Self::encode_a_checkpoint`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::encode_a_checkpoint`], or cancellation without a partial verdict.
    pub fn encode_a_checkpoint_cancellable(
        &self,
        source: &ACheckpoint<R>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Vec<u8>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.verify_a(source, budget, cancellation)?;
        self.encode(
            CheckpointKind::A,
            source.stage(),
            source.proof.clone(),
            source.pallas_bytes(),
        )
    }

    /// Restore A1 from its bounded original and this session's retained originals.
    ///
    /// # Errors
    /// A wrong layout or context, a noncanonical claim, or a failed verification.
    pub fn restore_first_checkpoint(
        &self,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint<R>, Error> {
        self.restore_first_checkpoint_cancellable(original, budget, None)
    }

    /// [`Self::restore_first_checkpoint`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::restore_first_checkpoint`], or cancellation without a partial verdict.
    pub fn restore_first_checkpoint_cancellable(
        &self,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let payload = self.decode(CheckpointKind::A, 0, original)?;
        self.restore_first_cancellable(payload.proof, &payload.accumulator, budget, cancellation)
    }

    /// Restore the A that follows a verified W from its bounded original. The caller
    /// supplies no public frame, result bit or artifact selection.
    ///
    /// # Errors
    /// A foreign checkpoint, a wrong order, layout or context, a noncanonical claim, or
    /// a failed verification.
    pub fn restore_a_checkpoint(
        &self,
        prior: &WCheckpoint<R>,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<ACheckpoint<R>, Error> {
        self.restore_a_checkpoint_cancellable(prior, original, budget, None)
    }

    /// [`Self::restore_a_checkpoint`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::restore_a_checkpoint`], or cancellation without a partial verdict.
    pub fn restore_a_checkpoint_cancellable(
        &self,
        prior: &WCheckpoint<R>,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<ACheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.require_source(&prior.source)?;
        let payload = self.decode(CheckpointKind::A, prior.stage() + 1, original)?;
        self.restore_a_cancellable(
            prior,
            payload.proof,
            &payload.accumulator,
            budget,
            cancellation,
        )
    }

    /// Encode a W checkpoint after its proof and claims verify again.
    ///
    /// # Errors
    /// A foreign checkpoint, or a failed proof or decision.
    pub fn encode_wrapper_checkpoint(
        &self,
        source: &WCheckpoint<R>,
        budget: MemoryBudget,
    ) -> Result<Vec<u8>, Error> {
        self.encode_wrapper_checkpoint_cancellable(source, budget, None)
    }

    /// [`Self::encode_wrapper_checkpoint`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::encode_wrapper_checkpoint`], or cancellation without a partial verdict.
    pub fn encode_wrapper_checkpoint_cancellable(
        &self,
        source: &WCheckpoint<R>,
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Vec<u8>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        let checked = self.verified_wrapper(source, budget, cancellation)?;
        self.encode(
            CheckpointKind::W,
            checked.stage(),
            checked.proof,
            checked.vesta.to_bytes(),
        )
    }

    /// Restore a W from its bounded original for the exact preceding A checkpoint.
    ///
    /// # Errors
    /// A foreign checkpoint, a wrong order, layout or context, a noncanonical claim, or
    /// a failed verification.
    pub fn restore_wrapper_checkpoint(
        &self,
        prior: &ACheckpoint<R>,
        original: &[u8],
        budget: MemoryBudget,
    ) -> Result<WCheckpoint<R>, Error> {
        self.restore_wrapper_checkpoint_cancellable(prior, original, budget, None)
    }

    /// [`Self::restore_wrapper_checkpoint`] with an explicit operation signal.
    ///
    /// # Errors
    /// As [`Self::restore_wrapper_checkpoint`], or cancellation without a partial verdict.
    pub fn restore_wrapper_checkpoint_cancellable(
        &self,
        prior: &ACheckpoint<R>,
        original: &[u8],
        budget: MemoryBudget,
        cancellation: Option<&CancellationToken>,
    ) -> Result<WCheckpoint<R>, Error> {
        CancellationToken::checkpoint(cancellation)?;
        self.require_source(prior)?;
        let payload = self.decode(CheckpointKind::W, prior.stage(), original)?;
        self.restore_wrapper_cancellable(
            prior,
            payload.proof,
            &payload.accumulator,
            budget,
            cancellation,
        )
    }
}
