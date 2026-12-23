//! Canonical checkpoint codecs of the native owners.
//!
//! Send, Receive, Refresh and Archive share the staged A/W codec below: only their
//! frame identities and stage counts differ. Load and Consuming share the single
//! stage [`terminal`] codec, and Bootstrap, whose payload carries no claim, uses the
//! same exact-extent functions. Metadata and exact sizes derive from
//! installed native keys. Decoding supplies original bytes only: the owner's
//! session invokes its genuine verifier, rederives public frames from the prior
//! opaque checkpoint and checks complete claims. This module does not
//! authenticate a proving catalog or produce final Omega.

use core::marker::PhantomData;

use ff::PrimeField;
use iroha_pasta::{Ep, Eq, PastaCurve};
use iroha_plonk::Protocol;
use iroha_plonk_recursion::ACCUMULATOR_BYTES;
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};

use super::{Error, artifact::KeyArtifact};

pub(super) mod terminal;

/// Descriptor digest, verifying-key digest and proof length of one installed key.
pub(super) fn installed_identity<C: PastaCurve>(
    artifact: &KeyArtifact<C>,
) -> Result<([u8; 32], [u8; 32], usize), Error> {
    Ok((
        *artifact.binding().digest(),
        artifact
            .key()
            .kagemusha_digest(artifact.binding())
            .map_err(|_| Error::Artifact)?
            .to_repr(),
        Protocol::new(artifact.binding().descriptor())
            .map_err(|_| Error::Artifact)?
            .proof_length(),
    ))
}

/// Exact canonical length of the payload `specimen` builds around a proof of
/// `proof_bytes`.
///
/// The specimen's zero bytes are only counted: they are never parsed as a proof,
/// imported, decided or returned as an admitted checkpoint. Canonical frame length
/// depends on the fixed field and sequence lengths, not their contents.
pub(super) fn counted_payload_bytes<P: NoritoSerialize>(
    proof_bytes: usize,
    specimen: impl FnOnce(Vec<u8>) -> P,
) -> Result<usize, Error> {
    if proof_bytes == 0 || u32::try_from(proof_bytes).is_err() {
        return Err(Error::Artifact);
    }
    let mut proof = Vec::new();
    proof
        .try_reserve_exact(proof_bytes)
        .map_err(|_| Error::Artifact)?;
    proof.resize(proof_bytes, 0);
    let payload_bytes =
        norito::canonical_frame_len(&specimen(proof)).map_err(|_| Error::Artifact)?;
    if u32::try_from(payload_bytes).is_err() {
        return Err(Error::Artifact);
    }
    Ok(payload_bytes)
}

/// Decode one canonical payload of exactly `payload_bytes`; its metadata is unchecked.
pub(super) fn decode_exact<P>(bytes: &[u8], payload_bytes: usize) -> Result<P, Error>
where
    P: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
{
    // Bound the complete frame before any owned Norito sequence allocation.
    if bytes.len() != payload_bytes {
        return Err(Error::Input);
    }
    Ok(norito::decode_canonical_for_admission(
        bytes,
        norito::canonical_decode_limits(payload_bytes),
    )?)
}

/// Encode one checked payload and refuse any other extent than `payload_bytes`.
pub(super) fn encode_exact<P: NoritoSerialize>(
    payload: &P,
    payload_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let bytes = norito::encode_canonical(payload).map_err(|_| Error::Input)?;
    if bytes.len() != payload_bytes {
        return Err(Error::Input);
    }
    Ok(bytes)
}

/// An installed prover whose stages alternate between A proofs and W continuations.
pub(super) trait StagedOwner: Sized {
    /// Frame identity that keeps one owner's payloads out of every other owner.
    const FRAME: &'static str;
    /// Every A stage count this owner's compiled schedules can have.
    const A_STAGES: &'static [usize];

    /// Installed A stage keys in execution order.
    fn a_keys(&self) -> &[KeyArtifact<Eq>];
    /// Installed W stage keys in execution order.
    fn w_keys(&self) -> &[KeyArtifact<Ep>];

    /// Layout of one installed stage.
    fn checkpoint_layout(
        &self,
        kind: CheckpointKind,
        stage: usize,
    ) -> Result<CheckpointLayout, Error> {
        let a_stages = self.a_keys().len();
        match kind {
            CheckpointKind::A => {
                CheckpointLayout::installed::<Self, _>(kind, stage, a_stages, self.a_keys())
            }
            CheckpointKind::W => {
                CheckpointLayout::installed::<Self, _>(kind, stage, a_stages, self.w_keys())
            }
        }
    }

    /// Every A/W layout in execution order.
    fn staged_layouts(&self) -> Result<Vec<CheckpointLayout>, Error> {
        let (a_stages, w_stages) = (self.a_keys().len(), self.w_keys().len());
        let mut layouts = Vec::with_capacity(a_stages + w_stages);
        for stage in 0..a_stages {
            layouts.push(self.checkpoint_layout(CheckpointKind::A, stage)?);
            if stage < w_stages {
                layouts.push(self.checkpoint_layout(CheckpointKind::W, stage)?);
            }
        }
        Ok(layouts)
    }
}

/// Fixed native stage kind; no transported kind selects a circuit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointKind {
    /// One of the installed original A proof stages.
    A,
    /// One of the installed W continuations between two A stages.
    W,
}
impl CheckpointKind {
    const fn tag(self) -> u8 {
        match self {
            Self::A => 0,
            Self::W => 1,
        }
    }
}

/// Exact immutable layout derived from this installed native stage's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointLayout {
    kind: CheckpointKind,
    stage: u32,
    descriptor_digest: [u8; 32],
    verifying_key_digest: [u8; 32],
    proof_bytes: usize,
    payload_bytes: usize,
}
impl CheckpointLayout {
    /// Fixed native A or W role.
    pub const fn kind(&self) -> CheckpointKind {
        self.kind
    }
    /// Native zero-based ordinal within the fixed role.
    pub const fn stage(&self) -> u32 {
        self.stage
    }
    /// Exact installed native descriptor identity.
    pub const fn descriptor_digest(&self) -> &[u8; 32] {
        &self.descriptor_digest
    }
    /// Complete descriptor-bound installed native key identity.
    pub const fn verifying_key_digest(&self) -> &[u8; 32] {
        &self.verifying_key_digest
    }
    /// Exact original proof length from the installed protocol.
    pub const fn proof_bytes(&self) -> usize {
        self.proof_bytes
    }
    /// Exact canonical Norito payload length, including the carried claim.
    pub const fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }

    fn installed<O: StagedOwner, C: PastaCurve>(
        kind: CheckpointKind,
        stage: usize,
        a_stages: usize,
        keys: &[KeyArtifact<C>],
    ) -> Result<Self, Error> {
        let (descriptor_digest, verifying_key_digest, proof_bytes) =
            installed_identity(keys.get(stage).ok_or(Error::Artifact)?)?;
        Self::new::<O>(
            kind,
            stage,
            a_stages,
            descriptor_digest,
            verifying_key_digest,
            proof_bytes,
        )
    }

    fn new<O: StagedOwner>(
        kind: CheckpointKind,
        stage: usize,
        a_stages: usize,
        descriptor_digest: [u8; 32],
        verifying_key_digest: [u8; 32],
        proof_bytes: usize,
    ) -> Result<Self, Error> {
        if !O::A_STAGES.contains(&a_stages) {
            return Err(Error::Artifact);
        }
        let limit = match kind {
            CheckpointKind::A => a_stages,
            CheckpointKind::W => a_stages - 1,
        };
        if stage >= limit {
            return Err(Error::Artifact);
        }
        let stage = u32::try_from(stage).map_err(|_| Error::Artifact)?;
        let payload_bytes = counted_payload_bytes(proof_bytes, |proof| Payload::<O> {
            version: 1,
            kind: kind.tag(),
            stage,
            descriptor_digest,
            verifying_key_digest,
            source_context: [0; 32],
            proof,
            accumulator: [0; ACCUMULATOR_BYTES],
            owner: PhantomData,
        })?;
        Ok(Self {
            kind,
            stage,
            descriptor_digest,
            verifying_key_digest,
            proof_bytes,
            payload_bytes,
        })
    }
}

/// Transported original bytes of one stage; never authority over a proof.
#[derive(NoritoSerialize, NoritoDeserialize)]
pub(super) struct Payload<O> {
    version: u16,
    kind: u8,
    stage: u32,
    descriptor_digest: [u8; 32],
    verifying_key_digest: [u8; 32],
    /// Digest of the immutable source this stage's session was prepared from.
    pub(super) source_context: [u8; 32],
    /// Exact original proof bytes.
    pub(super) proof: Vec<u8>,
    /// Canonical obligation the stage carries to the next one.
    pub(super) accumulator: [u8; ACCUMULATOR_BYTES],
    #[norito(skip)]
    owner: PhantomData<O>,
}
impl<O: StagedOwner> NoritoSchema for Payload<O> {
    fn nominal_name() -> String {
        O::FRAME.to_owned()
    }
    fn static_nominal_name() -> Option<&'static str> {
        Some(O::FRAME)
    }
    fn static_frame_name() -> Option<&'static str> {
        Some(O::FRAME)
    }
}
impl<O: StagedOwner> Payload<O> {
    fn check(&self, layout: &CheckpointLayout) -> Result<(), Error> {
        if self.version != 1
            || self.kind != layout.kind.tag()
            || self.stage != layout.stage
            || self.descriptor_digest != layout.descriptor_digest
            || self.verifying_key_digest != layout.verifying_key_digest
            || self.proof.len() != layout.proof_bytes
        {
            return Err(Error::Input);
        }
        Ok(())
    }
    /// Decode the exact payload of `layout`; its source context is unchecked.
    pub(super) fn decode(bytes: &[u8], layout: &CheckpointLayout) -> Result<Self, Error> {
        let payload: Self = decode_exact(bytes, layout.payload_bytes)?;
        payload.check(layout)?;
        Ok(payload)
    }
    /// Encode the genuine proof and carried obligation of the stage `layout` describes.
    pub(super) fn encode(
        layout: &CheckpointLayout,
        source_context: [u8; 32],
        proof: Vec<u8>,
        accumulator: [u8; ACCUMULATOR_BYTES],
    ) -> Result<Vec<u8>, Error> {
        if proof.len() != layout.proof_bytes {
            return Err(Error::Input);
        }
        let payload = Self {
            version: 1,
            kind: layout.kind.tag(),
            stage: layout.stage,
            descriptor_digest: layout.descriptor_digest,
            verifying_key_digest: layout.verifying_key_digest,
            source_context,
            proof,
            accumulator,
            owner: PhantomData,
        };
        encode_exact(&payload, layout.payload_bytes)
    }
}

#[cfg(test)]
mod tests;
