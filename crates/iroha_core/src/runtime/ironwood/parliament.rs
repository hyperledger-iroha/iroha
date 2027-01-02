//! Ordinary governed proposal for the Parliament and signing-key selection.
//!
//! The predecessor is the baseline with Parliament activated at 2291 and account
//! signing keys at 3720, optionally followed by separately governed restricted-read
//! delegation, keyless citizen referenda and application polls. On Taira 2536 the
//! certified SoraFS repair follows keyless referenda before delegation or polls. Its two timed-OVN
//! interfaces closed at 2291.
//! Ironwood replaces both event grammars. The new interfaces must therefore be
//! closed at the same boundary that first installs them. The repair certificate
//! grants no authority for this proposal.

use super::*;
use crate::runtime::catalog::{
    additions::{
        ACCOUNT_SIGNING_KEYS, APPLICATION_POLLS, Addition, CITIZEN_REFERENDA_KEYLESS,
        MLDSA_APPLICATION_POLLS, MLDSA_THRESHOLD_POLLS, PARLIAMENT_ANONYMOUS,
        RESTRICTED_DATASPACE_READ, SORAFS_REPAIR,
    },
    parliament_runtime_enactment::{TIMED_OVN_ADMISSION_WIRE_IDS, require_production_support},
};
use crate::runtime::sorafs_repair::NETWORK_2536;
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

/// Replay only the reviewed optional additions, never an arbitrary set of active modules.
/// They commute and preserve restriction heights. The identity check below compares
/// the whole root, including every storage owner, service, restriction and binding.
#[derive(Clone, Copy)]
pub(super) struct Additions {
    reads: bool,
    referenda: bool,
    // Rebuild the same owner in the successor services profile. A boolean would
    // lose the distinction between the two policies on the same metadata wire.
    polls: Option<Addition>,
}

impl Additions {
    fn iter(self) -> impl Iterator<Item = Addition> {
        self.reads
            .then_some(RESTRICTED_DATASPACE_READ)
            .into_iter()
            .chain(self.referenda.then_some(CITIZEN_REFERENDA_KEYLESS))
            .chain(self.polls)
    }
}

/// Resolve a release-owned composition in memory. Only the eventual difference from the
/// authenticated predecessor is published by the proposal.
fn compose(
    base: &ReleaseCatalog,
    network: NetworkId,
    qualification: [u8; 32],
    mut selection: RootSelectionV1,
    steps: impl IntoIterator<Item = (Addition, u64)>,
) -> Result<RootSelectionV1, CatalogError> {
    for (addition, height) in steps {
        selection = base
            .activation(
                addition.module,
                &selection,
                &base.definitions,
                network,
                height,
                qualification,
            )?
            .apply(&selection, &base.definitions)
            .map_err(|error| invalid(&error.to_string()))?
            .selection;
    }
    Ok(selection)
}

/// Reproduce the single permitted repair from the keyless referendum selection.
/// Use only its selected definitions here. The full catalog already contains the
/// repair kernel, whose publication must be part of the repair itself.
fn repaired_predecessor(
    base: &ReleaseCatalog,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
    anchor: RootSelectionV1,
) -> Result<RootSelectionV1, CatalogError> {
    let before = compose(
        base,
        network,
        qualification,
        anchor,
        [(CITIZEN_REFERENDA_KEYLESS, height)],
    )?;
    let published = before
        .active
        .iter()
        .chain(&before.installed_storage)
        .copied()
        .chain([
            before.kernel,
            before.services_profile,
            before.commitment_profile,
        ])
        .map(|id| {
            base.definitions
                .get(&id)
                .cloned()
                .map(|definition| (id, definition))
                .ok_or_else(|| invalid("missing compiled SoraFS predecessor definition"))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let repaired =
        base.sorafs_repair_activation(&before, &published, network, height, qualification)?;
    Ok(repaired
        .apply(&before, &published)
        .map_err(|error| invalid(&error.to_string()))?
        .selection)
}

/// Preserve the existing exact predecessor pin. For extensions, reconstruct the pinned
/// predecessor first and admit only the complete successor of the corresponding operations.
/// Wire and kernel lookups select a candidate for comparison and never establish eligibility.
pub(super) fn additions(
    base: &ReleaseCatalog,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
    previous: &RootSelectionV1,
) -> Result<Option<Additions>, CatalogError> {
    if previous.id()?.to_string() == PREDECESSOR {
        return Ok(Some(Additions {
            reads: false,
            referenda: false,
            polls: None,
        }));
    }
    let owns = |wire: &str, module: &str| {
        previous.bindings.iter().any(|binding| {
            binding.wire_id == wire && base.native_module(&binding.implementation) == Some(module)
        })
    };
    let additions = Additions {
        reads: owns("iroha.grant", RESTRICTED_DATASPACE_READ.module),
        polls: [
            APPLICATION_POLLS,
            MLDSA_APPLICATION_POLLS,
            MLDSA_THRESHOLD_POLLS,
        ]
        .into_iter()
        .find(|addition| owns(addition.rebinds[0], addition.module)),
        referenda: owns(
            "iroha.governance.citizen_referendum.create.v1",
            CITIZEN_REFERENDA_KEYLESS.module,
        ),
    };
    let repaired = previous.kernel != base.baseline.kernel;
    if repaired
        && (network.as_bytes() != &NETWORK_2536
            || !additions.referenda
            || !owns(SORAFS_REPAIR.instructions[0], SORAFS_REPAIR.module))
    {
        return Ok(None);
    }
    if (!additions.reads && !additions.referenda && additions.polls.is_none())
        || !owns(
            "iroha.account.signing_key.set.v1",
            ACCOUNT_SIGNING_KEYS.module,
        )
        || !previous
            .bindings
            .iter()
            .any(|b| base.native_module(&b.implementation) == Some(PARLIAMENT_ANONYMOUS.module))
    {
        return Ok(None);
    }
    let anchor = compose(
        base,
        network,
        qualification,
        base.baseline.clone(),
        [(PARLIAMENT_ANONYMOUS, 2291), (ACCOUNT_SIGNING_KEYS, 3720)],
    )?;
    if anchor.id()?.to_string() != PREDECESSOR {
        return Err(invalid("Parliament and signing-key anchor changed"));
    }
    let expected = if repaired {
        let repaired = repaired_predecessor(base, network, height, qualification, anchor)?;
        compose(
            base,
            network,
            qualification,
            repaired,
            additions
                .reads
                .then_some((RESTRICTED_DATASPACE_READ, height))
                .into_iter()
                .chain(additions.polls.map(|poll| (poll, height))),
        )?
    } else {
        compose(
            base,
            network,
            qualification,
            anchor,
            additions.iter().map(|addition| (addition, height)),
        )?
    };
    Ok((expected == *previous).then_some(additions))
}

/// Compute the target from release-owned compositions. Intermediate selections
/// are never scheduled and the compiled inventory is never treated as published State.
fn target(
    base: &ReleaseCatalog,
    network: NetworkId,
    height: u64,
    qualification: [u8; 32],
    ironwood: &IronwoodCatalog,
    additions: Additions,
    kernel: DefinitionId,
) -> Result<RootSelectionV1, CatalogError> {
    let time = base.clone().lifecycle_successor(&ironwood.selection)?;
    let steps = [PARLIAMENT_ANONYMOUS, ACCOUNT_SIGNING_KEYS]
        .into_iter()
        .chain(additions.iter())
        .map(|addition| (addition, height));
    let mut next = compose(base, network, qualification, time, steps)?;
    // The complete predecessor comparison pinned this kernel. As in the original
    // Time and Ironwood cutover, retire the spent repair wire and keep the kernel.
    next.kernel = kernel;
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
    additions: Additions,
) -> Result<ChangeSetV1, CatalogError> {
    if height <= 3720 {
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
    let next = target(
        base,
        network,
        height,
        qualification,
        ironwood,
        additions,
        previous.kernel,
    )?;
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
