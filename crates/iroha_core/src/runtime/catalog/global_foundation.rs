//! The closed set of optional universal foundations for a newly signed global network.
//!
//! A custom parameter is only a commitment to one exact compiled selection. Installation
//! additionally requires the original authenticated global genesis and its pristine overlay.
//! Each foundation is the baseline plus published additions, so a founded root holds the
//! same definitions as one that activated the additions through governance.
//!
//! Every replay of a founded network recompiles its selection, so a published recipe is
//! frozen. A later composition is another recipe under its own name.

use super::*;
use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
use iroha_primitives::json::Json;

/// One closed recipe: the baseline followed by exactly these additions, in order.
struct Recipe {
    /// Original-genesis parameter name. Its ownership depends on the publication history.
    name: &'static str,
    modules: &'static [&'static str],
    /// A wire that the first addition binds to its own implementation. That implementation
    /// gives the marker its meaning, whichever predecessor the native code was composed against.
    owner: &'static str,
}

/// The private swap module.
const PRIVATE_SWAP: Recipe = Recipe {
    name: "runtime_private_swap_foundation_v1",
    modules: &[additions::PRIVATE_SWAP.module],
    owner: additions::PRIVATE_SWAP.instructions[0],
};

/// Risk accounting, without which no route revision can activate, and the TON testnet
/// verifier that follows version one. Neither grants anyone authority over a route.
const SCCP: Recipe = Recipe {
    name: "runtime_sccp_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        "iroha.sccp.light_client.ton-testnet.v2",
    ],
    owner: additions::SCCP_RISK.instructions[0],
};

/// The SoraFS reliability rules, which rebind existing instructions and add none.
const SORAFS_RELIABILITY: Recipe = Recipe {
    name: "runtime_sorafs_reliability_foundation_v1",
    modules: &[additions::SORAFS_RELIABILITY.module],
    owner: additions::SORAFS_RELIABILITY.rebinds[0],
};

/// Use nomination-weighted elections from the first draw on a newly founded root.
const NPOS_ELECTION: Recipe = Recipe {
    name: "runtime_npos_election_foundation_v1",
    modules: &[additions::NPOS_ELECTION.module],
    owner: additions::NPOS_ELECTION.rebinds[0],
};

/// Every foundation of this release.
const RECIPES: [Recipe; 4] = [PRIVATE_SWAP, SCCP, SORAFS_RELIABILITY, NPOS_ELECTION];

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
    RECIPES
        .iter()
        .any(|recipe| recipe.name == id.name().as_ref())
}

/// One compiled selection a fresh global genesis may commit to.
#[derive(Clone, Debug)]
pub(crate) struct GlobalFoundation {
    /// The implementation of the first addition, which only original publication of this
    /// foundation or a governed change set can publish.
    pub(crate) implementation: DefinitionId,
    pub(crate) selection: RootSelectionV1,
    pub(crate) identity: SelectionId,
    pub(crate) definitions: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    pub(crate) parameter: CustomParameter,
    #[cfg(test)]
    pub(crate) modules: &'static [&'static str],
}

fn failure(module: &str, reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compile the recipes whose every addition belongs to this release.
    pub(super) fn compile_global_foundations(&mut self) -> Result<(), CatalogError> {
        for recipe in RECIPES {
            let compiled = |module: &str| {
                self.additions.iter().any(|entry| entry.module == module)
                    || self.sccp_verifiers().any(|(name, _, _)| name == module)
            };
            if !recipe.modules.iter().all(|module| compiled(module)) {
                continue;
            }
            let (selection, definitions) = self.build_foundation(recipe.modules)?;
            let implementation = selection
                .bindings
                .iter()
                .find(|binding| binding.wire_id == recipe.owner)
                .map(|binding| binding.implementation)
                .filter(|id| !self.baseline_definitions.contains(id))
                .ok_or_else(|| {
                    failure(
                        recipe.modules[0],
                        "a global foundation must bind its own implementation",
                    )
                })?;
            let identity = selection.id()?;
            let parameter = CustomParameter::new(
                recipe.name.parse().expect("static foundation name"),
                Json::try_new(hex::encode(identity.0))
                    .map_err(|e| CatalogError::Parameters(e.to_string()))?,
            );
            self.global_foundations.push(GlobalFoundation {
                implementation,
                selection,
                identity,
                definitions,
                parameter,
                #[cfg(test)]
                modules: recipe.modules,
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

    /// The founding selection that a bridge operator's network signs.
    ///
    /// # Errors
    /// This release does not compile the recipe.
    pub(crate) fn sccp_foundation(&self) -> Result<&GlobalFoundation, CatalogError> {
        self.compiled_recipe(&SCCP)
    }

    fn compiled_recipe(&self, recipe: &Recipe) -> Result<&GlobalFoundation, CatalogError> {
        self.global_foundation(&recipe.name.parse().expect("static foundation name"))
    }
}

fn genesis_parameter(recipe: &Recipe) -> Result<CustomParameter, CatalogError> {
    Ok(release_catalog()?
        .compiled_recipe(recipe)?
        .parameter
        .clone())
}

/// Canonical parameter for signing into an original global genesis to select the
/// baseline plus the isolated private swap module. Omit it for the default baseline.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn private_swap_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&PRIVATE_SWAP)
}

/// Canonical parameter for signing into an original global genesis to select the baseline
/// plus SCCP risk accounting and the second TON testnet verifier. A network founded
/// without it needs a governed runtime change set before any bridge route can activate.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP)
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
    genesis_parameter(&SORAFS_RELIABILITY)
}

/// Sign this parameter into an original global genesis to select nomination-weighted
/// Phragmén elections. A running network requires a governed runtime change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn npos_election_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&NPOS_ELECTION)
}
