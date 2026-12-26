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
    /// One wire of each native addition, which binds it to its own implementation. Those
    /// implementations give the marker its meaning, whichever predecessor the native code was
    /// composed against.
    owners: &'static [&'static str],
}

/// The private swap module.
const PRIVATE_SWAP: Recipe = Recipe {
    name: "runtime_private_swap_foundation_v1",
    modules: &[additions::PRIVATE_SWAP.module],
    owners: &[additions::PRIVATE_SWAP.instructions[0]],
};

/// The TON testnet light-client verifier that follows version one. It binds no instruction.
const SECOND_TON_TESTNET_VERIFIER: &str = "iroha.sccp.light_client.ton-testnet.v2";

/// Risk accounting, without which no route revision can activate, and the TON testnet
/// verifier that follows version one. Neither grants anyone authority over a route.
const SCCP: Recipe = Recipe {
    name: "runtime_sccp_foundation_v1",
    modules: &[additions::SCCP_RISK.module, SECOND_TON_TESTNET_VERIFIER],
    owners: &[additions::SCCP_RISK.instructions[0]],
};

/// The SoraFS reliability rules, which rebind existing instructions and add none.
const SORAFS_RELIABILITY: Recipe = Recipe {
    name: "runtime_sorafs_reliability_foundation_v1",
    modules: &[additions::SORAFS_RELIABILITY.module],
    owners: &[additions::SORAFS_RELIABILITY.rebinds[0]],
};

/// Public referenda that citizens create and vote in.
const CITIZEN_REFERENDA: Recipe = Recipe {
    name: "runtime_citizen_referenda_foundation_v1",
    modules: &[additions::CITIZEN_REFERENDA.module],
    owners: &[additions::CITIZEN_REFERENDA.instructions[0]],
};

/// The additions of [`SCCP`] followed by those of [`CITIZEN_REFERENDA`], for a network that a
/// bridge operator founds and whose citizens vote. A genesis can sign only one recipe, so the
/// combination has its own name.
const SCCP_CITIZEN_REFERENDA: Recipe = Recipe {
    name: "runtime_sccp_citizen_referenda_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        additions::CITIZEN_REFERENDA.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        additions::CITIZEN_REFERENDA.instructions[0],
    ],
};

/// Use nomination-weighted elections from the first draw on a newly founded root.
const NPOS_ELECTION: Recipe = Recipe {
    name: "runtime_npos_election_foundation_v1",
    modules: &[additions::NPOS_ELECTION.module],
    owners: &[additions::NPOS_ELECTION.rebinds[0]],
};

/// Permit commission-only delegation terms on new validator registrations from genesis.
const STAKING_COMMISSION: Recipe = Recipe {
    name: "runtime_commission_only_foundation_v1",
    modules: &[additions::STAKING_COMMISSION.module],
    owners: &[additions::STAKING_COMMISSION.rebinds[0]],
};

/// Every foundation of this release.
const RECIPES: [Recipe; 7] = [
    PRIVATE_SWAP,
    SCCP,
    SORAFS_RELIABILITY,
    CITIZEN_REFERENDA,
    SCCP_CITIZEN_REFERENDA,
    NPOS_ELECTION,
    STAKING_COMMISSION,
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
    RECIPES
        .iter()
        .any(|recipe| recipe.name == id.name().as_ref())
}

/// One compiled selection a fresh global genesis may commit to.
#[derive(Clone, Debug)]
pub(crate) struct GlobalFoundation {
    /// The implementation of each native addition. Only original publication of a foundation
    /// that contains the addition, or a governed change set, can publish one.
    pub(crate) implementations: BTreeSet<DefinitionId>,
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
            let implementations = recipe
                .owners
                .iter()
                .map(|owner| {
                    selection
                        .bindings
                        .iter()
                        .find(|binding| binding.wire_id == *owner)
                        .map(|binding| binding.implementation)
                        .filter(|id| !self.baseline_definitions.contains(id))
                        .ok_or_else(|| {
                            failure(
                                recipe.name,
                                "a global foundation must bind its own implementations",
                            )
                        })
                })
                .collect::<Result<_, _>>()?;
            let identity = selection.id()?;
            let parameter = CustomParameter::new(
                recipe.name.parse().expect("static foundation name"),
                Json::try_new(hex::encode(identity.0))
                    .map_err(|e| CatalogError::Parameters(e.to_string()))?,
            );
            self.global_foundations.push(GlobalFoundation {
                implementations,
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

    /// Whether the selection installed before genesis execution provisions the SCCP
    /// route inventory, with or without citizen referenda.
    pub(crate) fn is_sccp_foundation(
        &self,
        selection: &RootSelectionV1,
    ) -> Result<bool, CatalogError> {
        Ok(selection == &self.sccp_foundation()?.selection
            || selection == &self.compiled_recipe(&SCCP_CITIZEN_REFERENDA)?.selection)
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

/// Canonical parameter for signing into an original global genesis to select the baseline
/// plus citizen referenda. Omit it for the default baseline. It cannot activate or change a
/// running network, which adopts the same addition through a governed change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn citizen_referenda_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&CITIZEN_REFERENDA)
}

/// Canonical parameter for signing into an original global genesis to select the baseline
/// plus everything that [`sccp_genesis_parameter_v1`] selects and citizen referenda. It is an
/// alternative to those two parameters, because a genesis can sign only one recipe. A network
/// founded on either of them adopts the other additions through governed change sets.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_citizen_referenda_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_CITIZEN_REFERENDA)
}

/// Sign this parameter into an original global genesis to select nomination-weighted
/// Phragmén elections. A running network requires a governed runtime change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn npos_election_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&NPOS_ELECTION)
}

/// Sign this parameter into an original global genesis to allow new validators
/// to accept nominations by specifying a commission alone. This leaves the
/// election rule unchanged. A running network requires a governed change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn commission_only_genesis_parameter() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&STAKING_COMMISSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seven genesis commitments derived from the pinned foundation catalog.
    ///
    /// A founded network checks the recomputed selection against its signed parameter
    /// on every start. Each new composition needs its own recipe.
    #[test]
    fn a_published_recipe_keeps_its_signed_bytes() {
        let recipes: [(fn() -> Result<CustomParameter, CatalogError>, &str, &str); 7] = [
            (
                private_swap_genesis_parameter_v1,
                "runtime_private_swap_foundation_v1",
                "39f226352d2ee44de2214508a277e2268a60479153abb0d778edce29c060f0c5",
            ),
            (
                sccp_genesis_parameter_v1,
                "runtime_sccp_foundation_v1",
                "1378fc6cab17d65f34cc431e6bf585820c0058881fcebc69e48002a923666539",
            ),
            (
                sorafs_reliability_genesis_parameter_v1,
                "runtime_sorafs_reliability_foundation_v1",
                "26072aedd87c0faf08dedaad228f1d5195069767a3ed85c922a04de8eac943cd",
            ),
            (
                citizen_referenda_genesis_parameter_v1,
                "runtime_citizen_referenda_foundation_v1",
                "44a815137b1dad8f0f16d4b6464761abd4c9ad17ca50a89c45e7dd4919d659b7",
            ),
            (
                sccp_citizen_referenda_genesis_parameter_v1,
                "runtime_sccp_citizen_referenda_foundation_v1",
                "a4039daa02247fa81f99f2ea83c0433a88667ef07626aebee4433ad7cee8e1f7",
            ),
            (
                npos_election_genesis_parameter_v1,
                "runtime_npos_election_foundation_v1",
                "58d0567649d90c9d7c5343cc3f257b739705ac9d1d12babde0cae85241e6170f",
            ),
            (
                commission_only_genesis_parameter,
                "runtime_commission_only_foundation_v1",
                "4927902b1e7f997ae9328677c333a4c6531235e8d25e2e96729c14a87968a323",
            ),
        ];
        assert_eq!(recipes.len(), RECIPES.len());
        let signed = recipes.map(|(parameter, _, _)| {
            let parameter = parameter().expect("compiled recipe");
            (
                parameter.id().to_string(),
                parameter.payload().get().clone(),
            )
        });
        let pinned =
            recipes.map(|(_, name, selection)| (name.to_owned(), format!("\"{selection}\"")));
        assert_eq!(signed, pinned);
    }

    #[test]
    fn election_foundation_owns_only_the_rebound_candidate_registration() {
        let catalog = release_catalog().unwrap();
        let election = catalog.compiled_recipe(&NPOS_ELECTION).unwrap();
        let candidate = election
            .selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == "iroha.staking.register_public_lane_candidate")
            .expect("candidate registration");
        assert_eq!(
            election.implementations,
            BTreeSet::from([candidate.implementation])
        );
        assert!(
            !catalog
                .baseline_definitions
                .contains(&candidate.implementation)
        );
        assert!(!catalog.is_sccp_foundation(&election.selection).unwrap());
    }

    #[test]
    fn sccp_foundation_requires_exact_selections_and_every_consulted_recipe() {
        let catalog = release_catalog().unwrap();
        let sccp = catalog.sccp_foundation().unwrap();
        let combined = catalog.compiled_recipe(&SCCP_CITIZEN_REFERENDA).unwrap();
        assert!(catalog.is_sccp_foundation(&sccp.selection).unwrap());
        assert!(catalog.is_sccp_foundation(&combined.selection).unwrap());
        let mut changed = sccp.selection.clone();
        changed.bindings.pop().unwrap();
        assert!(!catalog.is_sccp_foundation(&changed).unwrap());

        // The short circuit can skip the combined recipe only on an exact first match.
        let mut partial = (*catalog).clone();
        partial
            .global_foundations
            .retain(|entry| entry.parameter.id() != combined.parameter.id());
        assert!(partial.is_sccp_foundation(&sccp.selection).unwrap());
        assert!(partial.is_sccp_foundation(&catalog.baseline).is_err());
        partial.global_foundations.push(combined.clone());
        partial
            .global_foundations
            .retain(|entry| entry.parameter.id() != sccp.parameter.id());
        assert!(partial.is_sccp_foundation(&combined.selection).is_err());
    }

    /// The combined recipe is what an SCCP network becomes when it adopts citizen referenda, so
    /// every rule that holds for that governed path holds for a network founded on the recipe.
    #[test]
    fn the_combined_recipe_is_an_sccp_foundation_that_adopted_citizen_referenda() {
        use crate::runtime::citizen_referenda_enabled;

        let catalog = release_catalog().expect("release catalog");
        let found = catalog
            .compiled_recipe(&SCCP_CITIZEN_REFERENDA)
            .expect("compiled recipe");
        let sccp = catalog.sccp_foundation().expect("compiled recipe");
        let referenda = catalog
            .compiled_recipe(&CITIZEN_REFERENDA)
            .expect("compiled recipe");
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0; 32]),
        ));
        let adopted = catalog
            .activation(
                CITIZEN_REFERENDA.modules[0],
                &sccp.selection,
                &sccp.definitions,
                network,
                2,
                [0x51; 32],
            )
            .expect("an SCCP network can adopt the addition")
            .apply(&sccp.selection, &sccp.definitions)
            .expect("the change set applies");
        assert_eq!(adopted.selection, found.selection);
        let mut published = sccp.definitions.clone();
        published.extend(adopted.published);
        assert_eq!(published, found.definitions);

        let baseline = &catalog.baseline;
        assert_eq!(found.selection.bindings.len(), baseline.bindings.len() + 3);
        assert_eq!(
            found.selection.installed_storage.len(),
            baseline.installed_storage.len() + 4
        );
        assert!(crate::smartcontracts::isi::sccp::risk::selected(
            &found.selection
        ));
        assert!(citizen_referenda_enabled(&found.selection).expect("a complete selection"));
        assert!(
            catalog
                .selected_sccp_verifiers(&found.selection)
                .eq(catalog.selected_sccp_verifiers(&sccp.selection))
        );
        assert_eq!(catalog.unsupported(&found.selection), None);
        // Each addition keeps the implementation that its own recipe publishes.
        assert_eq!(sccp.implementations.len(), 1);
        assert_eq!(referenda.implementations.len(), 1);
        assert_eq!(
            found.implementations,
            &sccp.implementations | &referenda.implementations
        );
    }
}
