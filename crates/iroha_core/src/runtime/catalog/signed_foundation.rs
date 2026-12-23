//! The optional universal foundations for a newly signed global network.
//!
//! A custom parameter is only a commitment to the exact compiled selection. Installation
//! additionally requires the original authenticated global genesis and its pristine overlay.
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
    /// A wire that only this recipe's first addition binds. Its implementation gives the
    /// marker its meaning, whichever predecessor the native code was composed against.
    owner: &'static str,
}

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

const RECIPES: [Recipe; 2] = [PRIVATE_SWAP, SCCP];

#[derive(Clone, Debug)]
pub(crate) struct SignedFoundation {
    pub(crate) implementation: DefinitionId,
    pub(crate) selection: RootSelectionV1,
    pub(crate) identity: SelectionId,
    pub(crate) definitions: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    pub(crate) parameter: CustomParameter,
    #[cfg(test)]
    pub(crate) modules: &'static [&'static str],
}

/// Whether a parameter has the name of a founding recipe. On a root that was not founded
/// with that recipe the same name is an ordinary custom parameter.
pub(crate) fn is_signed_foundation_id(id: &CustomParameterId) -> bool {
    RECIPES
        .iter()
        .any(|recipe| id.name().as_ref() == recipe.name)
}

impl ReleaseCatalog {
    /// Compile the recipes whose every addition belongs to this release.
    pub(super) fn compile_signed_foundations(&mut self) -> Result<(), CatalogError> {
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
                .ok_or_else(|| CatalogError::Addition {
                    module: recipe.modules[0].into(),
                    reason: "the foundation does not bind its own instruction".into(),
                })?
                .implementation;
            let identity = selection.id()?;
            let parameter = CustomParameter::new(
                recipe.name.parse().expect("static foundation name"),
                Json::try_new(hex::encode(identity.0))
                    .map_err(|e| CatalogError::Parameters(e.to_string()))?,
            );
            self.signed_foundations.push(SignedFoundation {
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

    /// The compiled foundation whose marker has this name.
    pub(crate) fn signed_foundation(&self, id: &CustomParameterId) -> Option<&SignedFoundation> {
        self.signed_foundations
            .iter()
            .find(|found| found.parameter.id() == id)
    }

    /// The founding selection that a bridge operator's network signs.
    ///
    /// # Errors
    /// This release does not compile the recipe.
    pub(crate) fn sccp_foundation(&self) -> Result<&SignedFoundation, CatalogError> {
        self.compiled_recipe(&SCCP)
    }

    fn compiled_recipe(&self, recipe: &Recipe) -> Result<&SignedFoundation, CatalogError> {
        self.signed_foundations
            .iter()
            .find(|found| found.parameter.id().name().as_ref() == recipe.name)
            .ok_or_else(|| CatalogError::Addition {
                module: recipe.modules[0].into(),
                reason: "no compiled signed foundation".into(),
            })
    }

    /// Every founding selection this release can execute.
    pub(crate) fn signed_foundations(&self) -> &[SignedFoundation] {
        &self.signed_foundations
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
