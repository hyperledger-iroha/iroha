//! Ordinary governed proposal for the Parliament and signing-key selection.
//!
//! The predecessor is the baseline with Parliament activated at 2291 and account
//! signing keys at 3720. Its two timed-OVN interfaces have been closed since 2291.
//! Ironwood replaces both event grammars. The new interfaces must therefore be
//! closed at the same boundary that first installs them. No certificate is used.

use super::*;
use crate::runtime::catalog::{
    additions::{ACCOUNT_SIGNING_KEYS, PARLIAMENT_ANONYMOUS},
    parliament_runtime_enactment::{TIMED_OVN_ADMISSION_WIRE_IDS, require_production_support},
};
use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
use std::collections::BTreeSet;

pub(super) const PREDECESSOR: &str =
    "4ad0cef21e53e815a762b340c13f6e2ad123f6d79e6ffba80876334de1da077f";

fn invalid(reason: &str) -> CatalogError {
    CatalogError::Parameters(reason.into())
}

/// Check the complete restriction set, by interface as well as by wire.
fn check_closures(selection: &RootSelectionV1, height: u64) -> Result<(), CatalogError> {
    if selection.restrictions.len() != TIMED_OVN_ADMISSION_WIRE_IDS.len()
        || !TIMED_OVN_ADMISSION_WIRE_IDS.iter().all(|wire| {
            selection.bindings.iter().any(|binding| {
                binding.wire_id == *wire
                    && selection.restrictions.contains(&RestrictionEntryV1 {
                        definition: binding.interface,
                        restriction: RestrictionV1::AdmissionClosed(height),
                    })
            })
        })
    {
        return Err(invalid("unexpected timed-OVN admission policy"));
    }
    Ok(())
}

/// Compute the target from release-owned compositions. Intermediate selections
/// are never scheduled and the compiled inventory is never treated as published State.
fn target(
    base: &ReleaseCatalog,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
    ironwood: &IronwoodCatalog,
) -> Result<RootSelectionV1, CatalogError> {
    let mut next = base.clone().lifecycle_successor(&ironwood.selection)?;
    for addition in [PARLIAMENT_ANONYMOUS, ACCOUNT_SIGNING_KEYS] {
        next = base
            .activation(
                addition.module,
                &next,
                &base.definitions,
                network,
                height,
                qualification,
            )?
            .apply(&next, &base.definitions)
            .map_err(|error| invalid(&error.to_string()))?
            .selection;
    }
    if base.unsupported(&next).is_some() || !base.supports_lifecycle_bindings(&next) {
        return Err(invalid(
            "uncompiled Parliament, signing-key and lifecycle composition",
        ));
    }
    require_production_support(&next).map_err(CatalogError::Parameters)?;
    check_closures(&next, height)?;
    Ok(next)
}

pub(super) fn draft(
    base: &ReleaseCatalog,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
    previous: &RootSelectionV1,
    published: &BTreeMap<DefinitionId, Descriptor>,
) -> Result<ChangeSetV1, CatalogError> {
    if previous.id()?.to_string() != PREDECESSOR || height <= 3720 {
        return Err(invalid(
            "expected the active Parliament and signing-key predecessor",
        ));
    }
    previous.check_closure(published)?;
    check_closures(previous, 2291)?;
    if let Some(id) = base.unsupported(previous) {
        return Err(CatalogError::UnsupportedServices(id));
    }
    for (id, descriptor) in published {
        if descriptor.id()? != *id {
            return Err(invalid("inconsistent published definition inventory"));
        }
    }
    let ironwood = base
        .ironwood
        .as_ref()
        .ok_or_else(|| invalid("missing Ironwood catalog"))?;
    let next = target(base, network, height, qualification, ironwood)?;
    let needed: BTreeSet<_> = next
        .active
        .iter()
        .chain(&next.installed_storage)
        .copied()
        .chain([next.services_profile, ironwood.migration])
        .collect();
    let publish = needed
        .into_iter()
        .filter(|id| !published.contains_key(id))
        .map(|id| {
            base.definitions
                .get(&id)
                .cloned()
                .ok_or_else(|| invalid("missing compiled definition"))
        })
        .collect::<Result<_, _>>()?;
    let mut change =
        selection_change_set(network, height, qualification, previous, &next, publish)?;
    // Deactivation consumes the old definitions' restrictions. Close each new
    // interface within this same atomic change set, with no intermediate opening.
    for entry in &next.restrictions {
        change.transitions.push(SelectionTransitionV1::Restrict {
            definition: entry.definition,
            restriction: RestrictionKindV1::AdmissionClosed,
        });
    }
    let applied = change
        .apply(previous, published)
        .map_err(|error| invalid(&error.to_string()))?;
    if applied.selection != next
        || !supports_identity_cutover(previous, &next, published, &applied.published)
    {
        return Err(invalid(
            "the proposed transition is not the exact Ironwood identity cutover",
        ));
    }
    Ok(change)
}
