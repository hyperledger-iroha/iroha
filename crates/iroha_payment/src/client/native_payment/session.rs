//! Shared original authenticated prefix for bounded native payment observation.

use super::*;
use std::{num::NonZeroUsize, sync::MutexGuard};

/// A bounded authenticated prefix shared by native payments on one selected Global root.
///
/// Clones share the exact original verifier; they do not clone its history or select a
/// new trust root. Each payment retains its own request, journal, fee authorization and
/// proof-read allowance. Concurrent proof walks are serialized and cancellation keeps
/// every successfully authenticated decision. No proof blobs are retained.
///
/// Old warm decisions retire under the explicit local capacity. Each operation's mandatory
/// caller-key custody independently retains its pending cursor and exact successful receipt
/// evidence, so shared-cache pruning cannot retire an unresolved payment obligation.
#[derive(Clone)]
pub struct NativePaymentSession {
    pub(super) owner: Arc<SessionOwner>,
}

pub(super) struct SessionOwner {
    pub(super) verifier: Mutex<SumeragiFinalityVerifier>,
    pub(super) catch_up: Arc<tokio::sync::Mutex<()>>,
    pub(super) retained_decisions: usize,
}

impl core::fmt::Debug for NativePaymentSession {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NativePaymentSession")
            .field("retained_decisions", &self.owner.retained_decisions)
            .finish_non_exhaustive()
    }
}

impl NativePaymentSession {
    /// Check the caller's separate storage key before opening any payment files.
    ///
    /// Callers must provision an independent random key. This check can detect
    /// direct reuse of the signing payload, but cannot verify key provenance.
    /// # Errors
    /// Rejects the wrong length, an all-zero key or the signing bytes themselves.
    pub fn check_finality_key<'a>(
        key: &'a [u8],
        signing_payload: &[u8],
    ) -> Result<&'a [u8; 32], NativePaymentError> {
        const INVALID: &str = "pending finality requires a dedicated nonzero 32-byte key";
        let key: &[u8; 32] = key
            .try_into()
            .map_err(|_| NativePaymentError::InvalidRequest(INVALID))?;
        if key.iter().all(|byte| *byte == 0) || key.as_slice() == signing_payload {
            return Err(NativePaymentError::InvalidRequest(INVALID));
        }
        Ok(key)
    }

    /// Decode the independently provisioned Norito JSON pins shared by payment clients.
    ///
    /// This only parses the caller's trust input. Authenticate the signed genesis
    /// against these pins before constructing a verifier.
    /// # Errors
    /// Rejects missing, malformed, oversized or ambiguous inputs. Preserves
    /// typed local resource failures so callers can distinguish a failed read.
    pub fn parse_genesis_pins(
        bytes: &[u8],
    ) -> Result<iroha_data_model::sumeragi_finality::SignedGenesisPinsV1, norito::json::Error> {
        use iroha_crypto::PublicKey;
        use iroha_data_model::{
            NetworkId, block::BlockHeader, parameter::system::ConsensusMode,
            sumeragi_finality::SignedGenesisPinsV1,
        };
        use iroha_model_base::peer::PeerId;

        #[derive(norito::derive::JsonDeserialize)]
        #[norito(deny_unknown_fields)]
        struct Pins {
            chain_id: String,
            network_id: NetworkId,
            genesis_hash: HashOf<BlockHeader>,
            signed_genesis_sha256: String,
            genesis_public_key: PublicKey,
            roster: Vec<PeerId>,
            mode: ConsensusMode,
        }

        if bytes.is_empty() || bytes.len() > 1024 * 1024 {
            return Err(norito::json::Error::Message(
                "payment genesis pins must fit in one MiB".into(),
            ));
        }
        let pins: Pins = norito::json::from_slice(bytes)?;
        let mut digest = [0; 32];
        if pins
            .signed_genesis_sha256
            .bytes()
            .any(|b| b.is_ascii_uppercase())
            || hex::decode_to_slice(&pins.signed_genesis_sha256, &mut digest).is_err()
        {
            return Err(norito::json::Error::Message(
                "signed genesis digest must contain 64 lowercase hexadecimal digits".into(),
            ));
        }
        Ok(SignedGenesisPinsV1 {
            chain_id: pins.chain_id,
            network_id: pins.network_id,
            genesis_hash: pins.genesis_hash,
            signed_genesis_sha256: digest,
            genesis_public_key: pins.genesis_public_key,
            roster: pins.roster,
            mode: pins.mode,
        })
    }

    /// Retain an independently selected verifier with a finite local history capacity.
    ///
    /// The capacity includes the tip and its witness parents. At least three decisions
    /// are required by the existing finality verifier; historical witness verification
    /// needs its retained decision and parent. This local bound is independent of each
    /// call's proof-read allowance and never changes ledger validity. Any already
    /// authenticated input history is reduced to this same capacity on construction.
    ///
    /// # Errors
    /// A non-Global trust root or a capacity below three decisions.
    pub fn new(
        mut verifier: SumeragiFinalityVerifier,
        retained_decisions: NonZeroUsize,
    ) -> Result<Self, NativePaymentError> {
        if verifier.root_scope() != SumeragiRootScope::Global {
            return Err(NativePaymentError::InvalidRequest(
                "native payment session requires an independently selected Global trust root",
            ));
        }
        if retained_decisions.get() < 3 {
            return Err(NativePaymentError::InvalidRequest(
                "native payment session requires at least three retained decisions",
            ));
        }
        verifier.retain_recent_decisions(retained_decisions.get());
        Ok(Self {
            owner: Arc::new(SessionOwner {
                verifier: Mutex::new(verifier),
                catch_up: Arc::new(tokio::sync::Mutex::new(())),
                retained_decisions: retained_decisions.get(),
            }),
        })
    }

    pub(super) fn verifier(
        &self,
    ) -> Result<MutexGuard<'_, SumeragiFinalityVerifier>, NativePaymentObservationError> {
        self.owner
            .verifier
            .lock()
            .map_err(|_| NativePaymentObservationError::Synchronization)
    }
}
