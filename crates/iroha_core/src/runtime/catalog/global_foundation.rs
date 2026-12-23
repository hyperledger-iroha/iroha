//! The closed set of optional universal foundations for a newly signed global network.
//!
//! A custom parameter is only a commitment to one exact compiled selection. Installation
//! additionally requires the original authenticated global genesis and its pristine overlay.
//! Each foundation is the baseline plus one published addition, so a founded root holds the
//! same definitions as one that activated the addition through governance.

use super::*;
use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
use iroha_primitives::json::Json;

/// Original-genesis parameter selecting the private swap module.
const PRIVATE_SWAP: &str = "runtime_private_swap_foundation_v1";
/// Original-genesis parameter selecting the SoraFS reliability rules.
const SORAFS_RELIABILITY: &str = "runtime_sorafs_reliability_foundation_v1";

/// Every foundation of this release, by its parameter name and the addition it selects.
const FOUNDATIONS: &[(&str, &str)] = &[
    (PRIVATE_SWAP, additions::PRIVATE_SWAP.module),
    (SORAFS_RELIABILITY, additions::SORAFS_RELIABILITY.module),
];

/// Whether `id` has the form reserved for foundation recipes, global or child, also when this
/// release publishes no such foundation. A genesis that signs one must be understood in full:
/// as an ordinary parameter, a recipe from another release or with a spelling mistake would
/// start the network on the default baseline without a word.
pub(crate) fn has_foundation_form(id: &CustomParameterId) -> bool {
    id.name()
        .as_ref()
        .strip_prefix("runtime_")
        .and_then(|name| name.rsplit_once("_foundation_v"))
        .is_some_and(|(_, version)| {
            !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// Whether `id` names a foundation recipe. Its ownership depends on the publication history
/// (`lifecycle_activation::owns_global_foundation`).
pub(crate) fn names_global_foundation(id: &CustomParameterId) -> bool {
    FOUNDATIONS
        .iter()
        .any(|(name, _)| *name == id.name().as_ref())
}

/// One compiled selection a fresh global genesis may commit to.
#[derive(Clone, Debug)]
pub(crate) struct GlobalFoundation {
    /// The one implementation this foundation publishes beyond the baseline.
    pub(crate) implementation: DefinitionId,
    pub(crate) selection: RootSelectionV1,
    pub(crate) identity: SelectionId,
    pub(crate) definitions: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    pub(crate) parameter: CustomParameter,
}

fn failure(module: &str, reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    pub(super) fn compile_global_foundations(&mut self) -> Result<(), CatalogError> {
        for &(name, module) in FOUNDATIONS {
            if !self.additions.iter().any(|entry| entry.module == module) {
                continue;
            }
            let (selection, definitions) = self.build_foundation(&[module])?;
            let mut published = definitions.iter().filter_map(|(id, descriptor)| {
                (matches!(descriptor, DefinitionDescriptorV1::Implementation(_))
                    && !self.baseline_definitions.contains(id))
                .then_some(*id)
            });
            let (Some(implementation), None) = (published.next(), published.next()) else {
                return Err(failure(
                    module,
                    "a global foundation must publish exactly one implementation",
                ));
            };
            let identity = selection.id()?;
            let parameter = CustomParameter::new(
                name.parse().expect("static foundation name"),
                Json::try_new(hex::encode(identity.0))
                    .map_err(|e| CatalogError::Parameters(e.to_string()))?,
            );
            self.global_foundations.push(GlobalFoundation {
                implementation,
                selection,
                identity,
                definitions,
                parameter,
            });
        }
        Ok(())
    }

    /// Every compiled global foundation.
    pub(crate) fn global_foundations(&self) -> &[GlobalFoundation] {
        &self.global_foundations
    }

    /// The compiled foundation whose recipe has this parameter identity.
    pub(crate) fn global_foundation(
        &self,
        id: &CustomParameterId,
    ) -> Result<&GlobalFoundation, CatalogError> {
        self.global_foundations
            .iter()
            .find(|foundation| foundation.parameter.id() == id)
            .ok_or_else(|| failure(id.name().as_ref(), "no compiled global foundation"))
    }
}

fn parameter(name: &str) -> Result<CustomParameter, CatalogError> {
    let id: CustomParameterId = name.parse().expect("static foundation name");
    Ok(release_catalog()?.global_foundation(&id)?.parameter.clone())
}

/// Canonical parameter for signing into an original global genesis to select the
/// baseline plus the isolated private swap module. Omit it for the default baseline.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn private_swap_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    parameter(PRIVATE_SWAP)
}

/// Canonical parameter for signing into an original global genesis to select the
/// baseline plus the complete SoraFS reliability bundle: payload-priced pins, independent
/// placement, metered delivery and authorized replacement of lost copies. Omit it for the
/// default baseline. It cannot activate or change a running network, which adopts the same
/// bundle through a governed change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sorafs_reliability_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    parameter(SORAFS_RELIABILITY)
}
