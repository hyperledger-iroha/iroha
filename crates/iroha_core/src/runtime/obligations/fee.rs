//! Exact retained fee authority that a services transition must preserve.
//!
//! Closed wallets and terminal receipts are still historical authority. Their presence is not
//! evidence of an outstanding monetary amount, but it is evidence that deleting or rebinding
//! their original verification/maintenance services requires an explicit supported transfer.

use iroha_crypto::Hash;
use iroha_data_model::validation_fee::ValidationFeePolicyRegistryV1;
use mv::storage::StorageReadOnly as _;

use crate::state::{WorldReadOnly, WorldTransaction};

/// Bounded-memory inventory of original protected fee rows and pricing registry.
///
/// This is an execution-local check of the actual committed parent, not a wire proof or caller
/// assertion. The certified selection transition binds the cut at which it is evaluated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FeeObligationInventory {
    /// Every protected retail, reward and conversion row, including terminal history.
    pub(super) protected_rows: usize,
    /// Presence of the original governed pricing/history registry.
    pub(super) pricing_registry: bool,
    /// Exact original row bytes and pricing parameter bytes in native key order.
    pub(super) originals_hash: Option<Hash>,
    /// A transient fee effect cannot be transferred at a block boundary.
    pub(super) pending_effects: usize,
}

impl FeeObligationInventory {
    pub(super) fn of(world: &WorldTransaction<'_, '_>) -> Self {
        let mut inventory = Self::capture(world);
        inventory.pending_effects = world.retail_fee_pending_credits.len()
            + world.retail_fee_pending_transcripts.len()
            + world.retail_fee_observed_payments.len()
            + world.retail_fee_exempt_payments.len()
            + usize::from(world.retail_fee_assessment.is_some())
            + usize::from(world.retail_fee_assessment_marker_pending);
        inventory
    }

    /// Stream exact existing bytes without decoding, rewriting, or collecting a second copy.
    /// Authentic native State and restore already enforce the original semantic invariants.
    /// Transfer preserves these exact bytes and delegates their unchanged native algorithms.
    pub(super) fn capture(world: &impl WorldReadOnly) -> Self {
        let registry_id = ValidationFeePolicyRegistryV1::parameter_id();
        let registry = world.parameters().custom().get(&registry_id);
        let mut count = 0;
        let hash = Hash::new_from_writer(|writer| {
            writer.write_all(b"iroha:runtime:fee-obligation-inventory:v1\0")?;
            writer.write_all(&[u8::from(registry.is_some())])?;
            if let Some(registry) = registry {
                let bytes = registry.payload().get().as_bytes();
                writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
                writer.write_all(bytes)?;
            }
            for (key, bytes) in world.smart_contract_state().iter().filter(|(key, _)| {
                crate::retail_fee::is_reserved_state_key(key)
                    || crate::validation_fee_rewards::is_reserved_state_key(key)
            }) {
                count += 1;
                let key = key.as_ref().as_bytes();
                writer.write_all(&(key.len() as u64).to_le_bytes())?;
                writer.write_all(key)?;
                writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
                writer.write_all(bytes)?;
            }
            Ok(())
        })
        .expect("writing existing slices to the native hash has no fallible I/O");
        Self {
            protected_rows: count,
            pricing_registry: registry.is_some(),
            originals_hash: (count != 0 || registry.is_some()).then_some(hash),
            pending_effects: 0,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.protected_rows == 0 && !self.pricing_registry && self.pending_effects == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;

    #[test]
    fn retained_terminal_history_is_not_an_empty_obligation_inventory() {
        let world = World::new();
        let mut block = world.block();
        let mut tx = block
            .try_transaction(
                #[cfg(feature = "telemetry")]
                None,
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            )
            .expect("native World admits the test transaction checkpoint");
        let path = "retail_fee_receipts_v1/fixture/terminal".parse().unwrap();
        tx.smart_contract_state.insert(path, vec![1, 2, 3]);
        let original = FeeObligationInventory::of(&tx);
        assert_eq!(original.protected_rows, 1);
        assert!(!original.is_empty());
        assert_eq!(original, FeeObligationInventory::of(&tx));
        // Capture does not pretend these opaque test bytes are a valid receipt. The point is
        // that even unknown/malformed retained authority cannot be mistaken for no obligation.
        tx.smart_contract_state.insert(
            "retail_fee_receipts_v1/fixture/terminal".parse().unwrap(),
            vec![1, 2, 4],
        );
        assert_ne!(
            original.originals_hash,
            FeeObligationInventory::of(&tx).originals_hash
        );
    }

    #[test]
    fn ordinary_contract_state_does_not_masquerade_as_fee_authority() {
        let world = World::new();
        let mut block = world.block();
        let mut tx = block
            .try_transaction(
                #[cfg(feature = "telemetry")]
                None,
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            )
            .expect("native World admits the test transaction checkpoint");
        tx.smart_contract_state
            .insert("ordinary/example".parse().unwrap(), vec![1]);
        assert!(FeeObligationInventory::of(&tx).is_empty());
        tx.retail_fee_assessment_marker_pending = true;
        assert_eq!(FeeObligationInventory::of(&tx).pending_effects, 1);
        assert!(!FeeObligationInventory::of(&tx).is_empty());
    }
}
