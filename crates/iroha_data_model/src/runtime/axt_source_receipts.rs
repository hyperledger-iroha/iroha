//! Immutable selection of per-execution AXT source receipts on keyed State.

use super::definition::{
    DefinitionDescriptorV1, DefinitionLookup, RootSelectionV1, ServicesProfileDescriptorV1,
};

/// Governed service module. A root acquires it only through a new services profile.
pub const MODULE: &str = "iroha.runtime.axt.source_receipts.v1";
/// Identity within the root's ordered service entries.
pub const SERVICE: &str = MODULE;
/// The reference closure includes the original execution position, State and effects,
/// and the block-closing removal of expired spend guards with their budget families.
pub const SERVICE_CLOSURE: &[u8] =
    b"iroha:runtime:axt:source-receipts:v1:keyed-state-ordered-effects-ordinary-write-expired-family-pruning";

/// Determine receipt ownership from an authenticated selection and its immutable definitions.
/// No local catalog, witness store, feature flag or mutable configuration is consulted.
///
/// # Errors
/// A missing services profile, an unknown closure or an incompatible commitment is invalid.
pub fn selected(
    selection: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
) -> Result<bool, &'static str> {
    let Some(DefinitionDescriptorV1::ServicesProfile(profile)) =
        definitions.definition(&selection.services_profile)
    else {
        return Err("AXT source receipts require a published services profile");
    };
    selected_in(selection, profile)
}

pub(super) fn selected_in(
    selection: &RootSelectionV1,
    profile: &ServicesProfileDescriptorV1,
) -> Result<bool, &'static str> {
    let Ok(index) = profile
        .services
        .binary_search_by(|entry| entry.name.as_str().cmp(SERVICE))
    else {
        return Ok(false);
    };
    static CLOSURE: std::sync::LazyLock<[u8; 32]> =
        std::sync::LazyLock::new(|| iroha_crypto::Hash::new(SERVICE_CLOSURE).into());
    if profile.services[index].reference_closure != *CLOSURE {
        return Err("unknown AXT source receipt service closure");
    }
    if selection.commitment_profile != super::keyed_state::profile_id()
        && selection.commitment_profile != super::carrier::keyed::profile_id()
    {
        return Err("AXT source receipts require keyed State");
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::definition::{DefinitionId, ServiceEntryV1};
    use std::collections::BTreeMap;

    #[test]
    fn receipt_selection_requires_the_published_closure_and_keyed_commitment() {
        let mut selection = RootSelectionV1 {
            kernel: DefinitionId([1; 32]),
            commitment_profile: super::super::keyed_state::profile_id(),
            services_profile: DefinitionId([3; 32]),
            installed_storage: vec![],
            active: vec![],
            bindings: vec![],
            restrictions: vec![],
            completion_closures: vec![],
        };
        let mut definitions = BTreeMap::new();
        assert!(selected(&selection, &definitions).is_err());
        for (name, closure, expected) in [
            ("existing", &[1_u8][..], Ok(false)),
            (
                SERVICE,
                &[2_u8][..],
                Err("unknown AXT source receipt service closure"),
            ),
            (SERVICE, SERVICE_CLOSURE, Ok(true)),
        ] {
            let profile = DefinitionDescriptorV1::ServicesProfile(ServicesProfileDescriptorV1 {
                services: vec![ServiceEntryV1 {
                    name: name.into(),
                    reference_closure: iroha_crypto::Hash::new(closure).into(),
                }],
            });
            selection.services_profile = profile.id().unwrap();
            definitions.insert(selection.services_profile, profile);
            assert_eq!(selected(&selection, &definitions), expected);
        }
        selection.commitment_profile = super::super::carrier::keyed::profile_id();
        assert_eq!(selected(&selection, &definitions), Ok(true));
        selection.commitment_profile = DefinitionId([4; 32]);
        assert!(selected(&selection, &definitions).is_err());
    }
}
