//! The canonical terminal A payload that Load and Consuming share.
//!
//! The payload preserves the original proof bytes and the exact carried Pallas claim
//! of the terminal fold, which a fresh session cannot recreate. Its source context is
//! checked against the session; the owner's restoration then decides that claim in
//! full and completely reverifies the proof against the frame rederived from the
//! session's originals and that claim. Transported metadata never authorizes a proof.
//! The custody archive separately binds the released capsule, predecessor and
//! checkpoint ordinal. This component supplies neither Omega nor wallet-open authority.

use core::marker::PhantomData;

use iroha_pasta::Eq;
use iroha_plonk_recursion::ACCUMULATOR_BYTES;
use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};

use super::{
    super::{Error, artifact::KeyArtifact},
    counted_payload_bytes, decode_exact, encode_exact, installed_identity,
};

/// An installed prover with one terminal A stage that carries a Pallas claim.
pub(in crate::a_relation::native) trait TerminalOwner: Sized {
    /// Frame identity that keeps one owner's payloads out of every other owner.
    const FRAME: &'static str;

    /// Installed key of the terminal A stage.
    fn terminal_key(&self) -> &KeyArtifact<Eq>;

    /// Layout of the terminal stage.
    fn terminal_layout(&self) -> Result<TerminalLayout, Error> {
        let (descriptor_digest, verifying_key_digest, proof_bytes) =
            installed_identity(self.terminal_key())?;
        TerminalLayout::new::<Self>(descriptor_digest, verifying_key_digest, proof_bytes)
    }
}

/// Exact installed terminal A identity and canonical payload length.
///
/// Construction is private and derives from this Prover's installed key. The
/// native installation owner must still authenticate the whole PK/source catalog;
/// this metadata is not a signed artifact admission or a complete fold schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalLayout {
    descriptor_digest: [u8; 32],
    verifying_key_digest: [u8; 32],
    proof_bytes: usize,
    payload_bytes: usize,
}
impl TerminalLayout {
    /// Exact installed native descriptor identity.
    pub const fn descriptor_digest(&self) -> &[u8; 32] {
        &self.descriptor_digest
    }
    /// Complete descriptor-bound installed key identity in its native base field.
    pub const fn verifying_key_digest(&self) -> &[u8; 32] {
        &self.verifying_key_digest
    }
    /// Exact original proof length derived from the installed Protocol.
    pub const fn proof_bytes(&self) -> usize {
        self.proof_bytes
    }
    /// Exact canonical Norito payload length, including the carried claim.
    pub const fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }

    fn new<O: TerminalOwner>(
        descriptor_digest: [u8; 32],
        verifying_key_digest: [u8; 32],
        proof_bytes: usize,
    ) -> Result<Self, Error> {
        let payload_bytes = counted_payload_bytes(proof_bytes, |proof| Payload::<O> {
            version: 1,
            descriptor_digest,
            verifying_key_digest,
            source_context: [0; 32],
            proof,
            accumulator: [0; ACCUMULATOR_BYTES],
            owner: PhantomData,
        })?;
        Ok(Self {
            descriptor_digest,
            verifying_key_digest,
            proof_bytes,
            payload_bytes,
        })
    }
}

/// Transported original bytes of the terminal stage; never authority over a proof.
#[derive(NoritoSerialize, NoritoDeserialize)]
pub(in crate::a_relation::native) struct Payload<O> {
    version: u16,
    descriptor_digest: [u8; 32],
    verifying_key_digest: [u8; 32],
    source_context: [u8; 32],
    /// Exact original proof bytes.
    pub(in crate::a_relation::native) proof: Vec<u8>,
    /// Canonical Pallas claim the terminal fold carries.
    pub(in crate::a_relation::native) accumulator: [u8; ACCUMULATOR_BYTES],
    #[norito(skip)]
    owner: PhantomData<O>,
}
impl<O: TerminalOwner> NoritoSchema for Payload<O> {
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
impl<O: TerminalOwner> Payload<O> {
    fn check(&self, layout: &TerminalLayout, source_context: [u8; 32]) -> Result<(), Error> {
        if self.version != 1
            || self.descriptor_digest != layout.descriptor_digest
            || self.verifying_key_digest != layout.verifying_key_digest
            || self.source_context != source_context
            || self.proof.len() != layout.proof_bytes
        {
            return Err(Error::Input);
        }
        Ok(())
    }
    /// Decode the exact payload of `layout` retained from the source `source_context`.
    pub(in crate::a_relation::native) fn decode(
        bytes: &[u8],
        layout: &TerminalLayout,
        source_context: [u8; 32],
    ) -> Result<Self, Error> {
        let payload: Self = decode_exact(bytes, layout.payload_bytes)?;
        payload.check(layout, source_context)?;
        Ok(payload)
    }
    /// Encode the genuine terminal proof and claim under `layout`.
    pub(in crate::a_relation::native) fn encode(
        layout: &TerminalLayout,
        source_context: [u8; 32],
        proof: Vec<u8>,
        accumulator: [u8; ACCUMULATOR_BYTES],
    ) -> Result<Vec<u8>, Error> {
        if proof.len() != layout.proof_bytes {
            return Err(Error::Input);
        }
        let payload = Self {
            version: 1,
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
