//! Exact retained institutional originals and their known cancellation capability.
//!
//! Terminal records retain storage/verification identity, not an outstanding payment. Pending
//! records additionally keep exact cancellation callable. A changed selection does not renew
//! the original payment expectation or grant approval under a replacement runtime.

use iroha_crypto::Hash;
use iroha_data_model::{
    institutional_fee::InstitutionalFeeProposalStatusV1,
    runtime::definition::{DefinitionLookup, RootSelectionV1},
};
use mv::storage::StorageReadOnly as _;
use norito::codec::Encode as _;

use crate::state::WorldReadOnly;

/// Bounded-memory comparison of original typed custody at the activation boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Inventory {
    pub(super) rows: usize,
    pub(super) pending: usize,
    originals_hash: Option<Hash>,
}

impl Inventory {
    pub(super) fn capture(world: &impl WorldReadOnly) -> Self {
        let mut rows = 0;
        let mut pending = 0;
        let hash = Hash::new_from_writer(|writer| {
            writer.write_all(b"iroha:runtime:institutional-originals:v1\0")?;
            for (key, proposal) in world.institutional_fee_proposals_v1().iter() {
                rows += 1;
                pending +=
                    usize::from(proposal.status == InstitutionalFeeProposalStatusV1::Pending);
                let key = key.encode();
                let bytes = proposal.encode();
                writer.write_all(&[1])?;
                writer.write_all(&(key.len() as u64).to_le_bytes())?;
                writer.write_all(&key)?;
                writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
                writer.write_all(&bytes)?;
            }
            for (key, receipt) in world.institutional_fee_receipts_v1().iter() {
                rows += 1;
                let key = key.encode();
                let bytes = receipt.encode();
                writer.write_all(&[2])?;
                writer.write_all(&(key.len() as u64).to_le_bytes())?;
                writer.write_all(&key)?;
                writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
                writer.write_all(&bytes)?;
            }
            for (key, head) in world.institutional_fee_heads_v1().iter() {
                rows += 1;
                let key = key.encode();
                let bytes = head.encode();
                writer.write_all(&[3])?;
                writer.write_all(&(key.len() as u64).to_le_bytes())?;
                writer.write_all(&key)?;
                writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
                writer.write_all(&bytes)?;
            }
            Ok(())
        })
        .expect("writing native encoded slices to the hash has no fallible I/O");
        Self {
            rows,
            pending,
            originals_hash: (rows != 0).then_some(hash),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows == 0
    }
}

/// Preserve only the exact source-qualified cancellation/storage identity. This is not a
/// generic exemption from dependency closure checks: the known cancel handler reads and marks
/// one retained original, invokes no instruction and performs no collection or monetary effect.
pub(super) fn retention_gap(
    predecessor: &RootSelectionV1,
    successor: &RootSelectionV1,
    published: &impl DefinitionLookup,
    originals: &Inventory,
) -> Option<String> {
    if originals.is_empty() {
        return None;
    }
    let check = || -> Result<(), String> {
        let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
        let protocol = catalog
            .institutional_protocol
            .as_ref()
            .ok_or("retained institutional originals lack their compiled protocol")?;
        if predecessor.services_profile != protocol.new_services
            || successor.services_profile != protocol.new_services
            || predecessor.kernel != successor.kernel
            || predecessor.commitment_profile != successor.commitment_profile
        {
            return Err("institutional originals have no qualified service/kernel transfer".into());
        }
        for id in [
            predecessor.kernel,
            predecessor.commitment_profile,
            protocol.new_services,
            protocol.protocol_definition_id,
            protocol.selector_definition_id,
        ]
        .into_iter()
        .chain(catalog.institutional_payment.storage.values().copied())
        {
            if published.definition(&id) != catalog.definitions.get(&id)
                || !catalog.definitions.contains_key(&id)
                || !super::executes(predecessor, id)
                || !super::executes(successor, id)
            {
                return Err(format!(
                    "institutional originals require exact retained definition {id}"
                ));
            }
        }
        // All three identities remain structurally selected because native cancellation resolves
        // the complete known service. Propose/Approve may be contained without granting payment.
        for (wire, interface) in &catalog.institutional_payment.interfaces {
            let original = super::binding(predecessor, wire)
                .ok_or("institutional original interface is missing")?;
            if original.interface != *interface
                || original.implementation != protocol.implementation
                || super::binding(successor, wire) != Some(original)
                || !successor.active.contains(interface)
                || published.definition(interface) != catalog.definitions.get(interface)
            {
                return Err(
                    "institutional original instruction identity was removed or rebound".into(),
                );
            }
        }
        if !successor.active.contains(&protocol.implementation)
            || published.definition(&protocol.implementation)
                != catalog.definitions.get(&protocol.implementation)
        {
            return Err("institutional original implementation identity was removed".into());
        }
        if originals.pending != 0 {
            let cancel = catalog.institutional_payment.interfaces["iroha.institutional_fee.cancel_payment.v1"];
            if !super::executes(predecessor, cancel)
                || !super::executes(successor, cancel)
                || !super::executes(predecessor, protocol.implementation)
                || !super::executes(successor, protocol.implementation)
            {
                return Err(
                    "pending institutional originals require exact enabled cancellation".into(),
                );
            }
        }
        Ok(())
    };
    check().err().map(|error| {
        format!(
            "retained institutional authority ({} rows, {} pending): {error}",
            originals.rows, originals.pending
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{change_set::PublishedDefinitions, obligations::LiveObligations};
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};

    #[test]
    fn institutional_terminal_history_is_retained_without_claiming_live_payment() {
        crate::institutional_fee::with_executed_original(|stx, original| {
            let inventory = Inventory::capture(&stx.world);
            assert_eq!(inventory.rows, 3);
            assert_eq!(inventory.pending, 0);
            assert!(!inventory.is_empty());
            let live = LiveObligations::of(&stx.world);
            assert!(live.fee_originals_unchanged(&stx.world));
            let key = (
                original.terms.account_id.clone(),
                original.proposal_id.into(),
            );
            let mut changed = original.clone();
            changed.original_multisig_spec.push(0);
            stx.world
                .institutional_fee_proposals_v1
                .insert(key.into(), changed);
            assert!(!live.fee_originals_unchanged(&stx.world));
        });
    }

    #[test]
    fn institutional_retention_keeps_exact_cancel_and_allows_propose_containment() {
        crate::institutional_fee::with_executed_original(|stx, _| {
            let catalog = crate::runtime::release_catalog().unwrap();
            let protocol = catalog.institutional_protocol.as_ref().unwrap();
            let original = stx.world.runtime_selection.get().clone();
            let published = PublishedDefinitions(&stx.world.runtime_definitions);
            let mut inventory = Inventory::capture(&stx.world);
            // The matrix tests the known pending completion capability without claiming the
            // executed fixture is pending or synthesizing any execution/finality evidence.
            inventory.pending = 1;
            assert_eq!(
                retention_gap(&original, &original, &published, &inventory),
                None
            );
            let mut contained = original.clone();
            let propose = catalog.institutional_payment.interfaces["iroha.institutional_fee.propose_payment.v1"];
            contained.restrictions.push(RestrictionEntryV1 {
                definition: propose,
                restriction: RestrictionV1::Disabled(10),
            });
            contained.restrictions.sort_unstable();
            assert_eq!(
                retention_gap(&original, &contained, &published, &inventory),
                None
            );
            let mut canceled = contained.clone();
            canceled.restrictions.push(RestrictionEntryV1 {
                definition: catalog.institutional_payment.interfaces
                    ["iroha.institutional_fee.cancel_payment.v1"],
                restriction: RestrictionV1::Disabled(10),
            });
            canceled.restrictions.sort_unstable();
            assert!(
                retention_gap(&original, &canceled, &published, &inventory)
                    .unwrap()
                    .contains("enabled cancellation")
            );
            let mut removed = original.clone();
            removed.installed_storage.retain(|id| {
                id != catalog
                    .institutional_payment
                    .storage
                    .get("world.institutional_fee_receipts_v1")
                    .unwrap()
            });
            assert!(retention_gap(&original, &removed, &published, &inventory).is_some());
            let mut disabled = original.clone();
            disabled.restrictions.push(RestrictionEntryV1 {
                definition: protocol.implementation,
                restriction: RestrictionV1::Disabled(10),
            });
            disabled.restrictions.sort_unstable();
            assert!(retention_gap(&original, &disabled, &published, &inventory).is_some());
            inventory.pending = 0;
            assert_eq!(
                retention_gap(&original, &disabled, &published, &inventory),
                None
            );
            let mut rebound = original.clone();
            rebound
                .bindings
                .iter_mut()
                .find(|binding| binding.wire_id == "iroha.institutional_fee.cancel_payment.v1")
                .unwrap()
                .implementation = original.bindings[0].implementation;
            assert!(retention_gap(&original, &rebound, &published, &inventory).is_some());
        });
    }
}
