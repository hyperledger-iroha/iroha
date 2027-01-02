//! The closed set of optional universal foundations for a newly signed global network.
//!
//! A custom parameter is only a commitment to one exact compiled selection. Installation
//! additionally requires the original authenticated global genesis and its pristine overlay.
//! Each foundation selects its required State profile and published additions. The same
//! selection is reachable by adopting the profile and additions through governance.
//!
//! Every replay of a founded network recompiles its selection, so a published recipe is
//! frozen. A later composition is another recipe under its own name.

use super::*;
use crate::runtime::vault_deposit_query;
use iroha_data_model::{
    parameter::{CustomParameter, CustomParameterId},
    runtime::axt_source_receipts,
};
use iroha_primitives::json::Json;

/// One closed recipe with exactly these additions, in order.
struct Recipe {
    /// Original-genesis parameter name. Its ownership depends on the publication history.
    name: &'static str,
    modules: &'static [&'static str],
    /// One wire of each native addition, which binds it to its own implementation. Those
    /// implementations give the marker its meaning, whichever predecessor the native code was
    /// composed against. An addition that binds no wire is named by its verifier module.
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

/// The first verifier of Solana, whose events Taira's own validators attest. It binds no
/// instruction, and no network has it from the baseline.
const SOLANA_VERIFIER: &str = "iroha.sccp.light_client.solana-mainnet.v1";

/// The additions of [`SCCP`] and the verifier of Solana. The verifier is what tells the two
/// apart, so it marks this recipe.
const SCCP_SOLANA: Recipe = Recipe {
    name: "runtime_sccp_solana_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_VERIFIER,
    ],
    owners: &[additions::SCCP_RISK.instructions[0], SOLANA_VERIFIER],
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

/// The additions of [`SCCP_SOLANA`] followed by those of [`CITIZEN_REFERENDA`].
const SCCP_SOLANA_CITIZEN_REFERENDA: Recipe = Recipe {
    name: "runtime_sccp_solana_citizen_referenda_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_VERIFIER,
        additions::CITIZEN_REFERENDA.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_VERIFIER,
        additions::CITIZEN_REFERENDA.instructions[0],
    ],
};

/// The public Taira selection. Bridge governance roles are separate genesis parameters.
const TAIRA_PUBLIC: Recipe = Recipe {
    name: "runtime_taira_public_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_VERIFIER,
        additions::CITIZEN_REFERENDA.module,
        additions::SCCP_TOKEN_REGISTRATION.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_VERIFIER,
        additions::CITIZEN_REFERENDA.instructions[0],
        additions::SCCP_TOKEN_REGISTRATION.instructions[0],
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

/// The keyed State schema, native decision and settlement custody, and source receipts.
/// The final profile rebinds both native owners even though receipts add no instruction.
const AXT_SOURCE_RECEIPTS: Recipe = Recipe {
    name: "runtime_axt_source_receipts_foundation_v1",
    modules: &[
        additions::RUNTIME_LIFECYCLE.module,
        additions::NATIVE_AMX_CAPTURE.module,
        axt_source_receipts::MODULE,
    ],
    owners: &[
        additions::RUNTIME_LIFECYCLE.instructions[0],
        additions::NATIVE_AMX_CAPTURE.rebinds[0],
    ],
};

/// Reserved signed recipe name for the disposable network generator.
pub const LOCAL_TIME_IRONWOOD_PARAMETER: &str = "runtime_local_time_ironwood_foundation_v1";

/// Disposable global root with the published Ironwood and trigger lifecycle bundle.
/// Its three Ironwood instructions share one bound implementation.
const LOCAL_TIME_IRONWOOD: Recipe = Recipe {
    name: LOCAL_TIME_IRONWOOD_PARAMETER,
    modules: &["iroha.ironwood.v1", "trigger_lifecycle"],
    owners: &[iroha_data_model::isi::privacy::BootstrapPrivacyIronwoodPoolV1::WIRE_ID],
};

/// Every foundation of this release.
const RECIPES: [Recipe; 12] = [
    PRIVATE_SWAP,
    SCCP,
    SCCP_SOLANA,
    SORAFS_RELIABILITY,
    CITIZEN_REFERENDA,
    SCCP_CITIZEN_REFERENDA,
    SCCP_SOLANA_CITIZEN_REFERENDA,
    TAIRA_PUBLIC,
    NPOS_ELECTION,
    STAKING_COMMISSION,
    AXT_SOURCE_RECEIPTS,
    LOCAL_TIME_IRONWOOD,
];

/// Whether `id` has the form reserved for foundation recipes, global or child, also when this
/// release publishes no such foundation. A genesis that signs one must be understood in full:
/// as an ordinary parameter, a recipe from another release or with a spelling mistake would
/// start the network on the default baseline without a word.
pub fn has_foundation_form(id: &CustomParameterId) -> bool {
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

impl GlobalFoundation {
    /// This recipe is confined to the zero UUID used for disposable networks.
    pub(crate) fn local_time_ironwood(&self) -> bool {
        self.parameter.id().name().as_ref() == LOCAL_TIME_IRONWOOD.name
    }
}

fn failure(module: &str, reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: module.into(),
        reason: reason.into(),
    }
}

/// Check the concrete implementation IDs behind the ownership model. A genesis publishes
/// every intermediate definition too. Publishing another recipe's owner without declaring it
/// would make that marker look original to `originally_published`. Only strict subsets of the
/// signed owner set can be disambiguated by `globally_founded`.
fn validate_foundation_ownership(foundations: &[GlobalFoundation]) -> Result<(), CatalogError> {
    let owners: BTreeSet<_> = foundations
        .iter()
        .flat_map(|found| found.implementations.iter().copied())
        .collect();
    for (index, found) in foundations.iter().enumerate() {
        let name = found.parameter.id().name().as_ref();
        if found.implementations.is_empty()
            || owners
                .iter()
                .any(|id| found.definitions.contains_key(id) != found.implementations.contains(id))
        {
            return Err(failure(name, "inconsistent global foundation ownership"));
        }
        if foundations[..index].iter().any(|prior| {
            prior.parameter.id() == found.parameter.id()
                || prior.identity == found.identity
                || prior.implementations == found.implementations
        }) {
            return Err(failure(name, "ambiguous global foundation ownership"));
        }
    }
    Ok(())
}

impl ReleaseCatalog {
    /// Compose only existing release owners. Start with the complete Ironwood
    /// publication, then select lifecycle and the two keyed State adoption steps.
    /// No live rows need migrating on a pristine original genesis.
    fn build_local_time_ironwood(
        &mut self,
    ) -> Result<
        (
            RootSelectionV1,
            BTreeMap<DefinitionId, DefinitionDescriptorV1>,
        ),
        CatalogError,
    > {
        let ironwood = self.ironwood.as_ref().ok_or_else(|| {
            failure(
                LOCAL_TIME_IRONWOOD.name,
                "missing compiled Ironwood selection",
            )
        })?;
        let current = ironwood.selection.clone();
        let mut published = self
            .baseline_definitions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        published.extend(ironwood.definitions.iter().copied());
        let mut selection = self.lifecycle_successor(&current)?;
        selection.kernel =
            iroha_data_model::runtime::keyed_state::adoption_kernel(&self.keyed_storage).id()?;
        super::super::keyed_state::select_genesis_owners(
            &mut selection,
            self.keyed_genesis_foundation()?
                .selection
                .commitment_profile,
            super::super::state_row_permission::descriptor().id()?,
            &self.keyed_storage,
        );
        published.extend([
            selection.kernel,
            selection.services_profile,
            selection.commitment_profile,
        ]);
        published.extend(selection.installed_storage.iter().copied());
        published.extend(selection.active.iter().copied());
        let definitions: BTreeMap<_, _> = published
            .into_iter()
            .map(|id| (id, self.definitions[&id].clone()))
            .collect();
        selection.check_closure(&definitions)?;
        if let Some(id) = self.unsupported(&selection) {
            return Err(CatalogError::UnsupportedServices(id));
        }
        Ok((selection, definitions))
    }

    /// Compile the recipes whose every addition belongs to this release.
    pub(super) fn compile_global_foundations(&mut self) -> Result<(), CatalogError> {
        for recipe in RECIPES {
            let compiled = |module: &str| {
                self.additions.iter().any(|entry| entry.module == module)
                    || self.sccp_verifiers().any(|(name, _, _)| name == module)
                    || (module == vault_deposit_query::MODULE
                        && !self.vault_deposit_queries.is_empty())
                    || (module == axt_source_receipts::MODULE
                        && !self.axt_receipt_compositions.is_empty())
            };
            let (selection, definitions) = if recipe.name == LOCAL_TIME_IRONWOOD.name {
                self.build_local_time_ironwood()?
            } else if recipe.modules.iter().all(|module| compiled(module)) {
                self.build_foundation(recipe.modules)?
            } else {
                continue;
            };
            let implementations = recipe
                .owners
                .iter()
                .map(|owner| {
                    selection
                        .bindings
                        .iter()
                        .find(|binding| binding.wire_id == *owner)
                        .map(|binding| binding.implementation)
                        .or_else(|| {
                            if *owner == vault_deposit_query::MODULE {
                                return self
                                    .vault_deposit_queries
                                    .get(&selection.services_profile)
                                    .copied()
                                    .filter(|id| selection.active.binary_search(id).is_ok());
                            }
                            None
                        })
                        .or_else(|| {
                            self.sccp_verifiers()
                                .find(|(module, services, _)| {
                                    module == owner && *services == selection.services_profile
                                })
                                .map(|(_, _, id)| id)
                        })
                        .filter(|id| !self.baseline_definitions.contains(id))
                        .ok_or_else(|| {
                            failure(
                                recipe.name,
                                "a global foundation must bind its own implementations",
                            )
                        })
                })
                .collect::<Result<BTreeSet<_>, _>>()?;
            if implementations.len() != recipe.owners.len() {
                return Err(failure(
                    recipe.name,
                    "global foundation owners must be distinct",
                ));
            }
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
        validate_foundation_ownership(&self.global_foundations)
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
    /// route inventory, with or without Solana's verifier and citizen referenda.
    pub(crate) fn is_sccp_foundation(
        &self,
        selection: &RootSelectionV1,
    ) -> Result<bool, CatalogError> {
        for recipe in [
            &SCCP,
            &SCCP_CITIZEN_REFERENDA,
            &SCCP_SOLANA,
            &SCCP_SOLANA_CITIZEN_REFERENDA,
            &TAIRA_PUBLIC,
        ] {
            if selection == &self.compiled_recipe(recipe)?.selection {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn compiled_recipe(&self, recipe: &Recipe) -> Result<&GlobalFoundation, CatalogError> {
        self.global_foundation(&recipe.name.parse().expect("static foundation name"))
    }
}

/// Exact signed parameter and State schema selection for a disposable local root.
/// Existing roots must use the governed activation sequence.
///
/// # Errors
/// The release lacks the complete compiled recipe.
pub fn local_time_ironwood_genesis_v1()
-> Result<(CustomParameter, &'static RootSelectionV1), CatalogError> {
    let found = release_catalog()?.compiled_recipe(&LOCAL_TIME_IRONWOOD)?;
    Ok((found.parameter.clone(), &found.selection))
}

fn genesis_parameter(recipe: &Recipe) -> Result<CustomParameter, CatalogError> {
    Ok(release_catalog()?
        .compiled_recipe(recipe)?
        .parameter
        .clone())
}

/// Commit a new universal root to keyed State, native AMX custody and AXT source receipts.
/// Only an original signed global genesis can install this foundation. Existing roots
/// require governed activation of the corresponding definitions.
///
/// # Errors
/// The catalog cannot compile the complete keyed foundation.
pub fn axt_source_receipts_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&AXT_SOURCE_RECEIPTS)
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

/// Canonical parameter for signing into an original global genesis to select everything that
/// [`sccp_genesis_parameter_v1`] selects and the verifier of Solana. The verifier stays dormant
/// until governance enacts Solana's first profile. It cannot activate or change a running
/// network, which adopts the verifier through a governed change set.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_solana_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_SOLANA)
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

/// Canonical parameter for signing into an original global genesis to select everything that
/// [`sccp_solana_genesis_parameter_v1`] selects and citizen referenda. It cannot activate or
/// change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_solana_citizen_referenda_genesis_parameter_v1() -> Result<CustomParameter, CatalogError>
{
    genesis_parameter(&SCCP_SOLANA_CITIZEN_REFERENDA)
}

/// Sign the public Taira selection into an original global genesis. It includes SCCP
/// accounting, the TON and Solana verifiers, citizen referenda and paid permissionless
/// SCCP token registration. A running root adopts additions through governance.
///
/// # Errors
/// The release cannot compile the complete Taira selection.
pub fn taira_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&TAIRA_PUBLIC)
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

    #[test]
    fn signed_deposits_and_direct_poll_registration_share_the_anonymous_services_profile() {
        // Compile the shared prerequisites without declaring a second public recipe.
        let catalog = release_catalog().unwrap();
        let (selection, definitions) = catalog
            .build_foundation(&[
                additions::PARLIAMENT_ANONYMOUS.module,
                additions::ACCOUNT_SIGNING_KEYS.module,
                additions::MLDSA_THRESHOLD_POLLS.module,
                vault_deposit_query::MODULE,
            ])
            .unwrap();
        selection.check_closure(&definitions).unwrap();
        let query = catalog.vault_deposit_queries[&selection.services_profile];
        assert!(definitions.contains_key(&query));
        assert!(selection.active.binary_search(&query).is_ok());
        assert!(single_rebind::threshold_poll_owner(&selection).unwrap());
        assert!(crate::runtime::application_polls_enabled(&selection).unwrap());
        assert_eq!(
            vault_deposit_query::access(&selection, 1),
            vault_deposit_query::Access::Enabled
        );
        assert_eq!(
            vault_deposit_query::access(&catalog.baseline, 1),
            vault_deposit_query::Access::Legacy
        );
        assert!(!vault_deposit_query::preserves_reservation(
            catalog,
            &selection,
            &catalog.baseline
        ));
    }

    /// The genesis commitments derived from the pinned foundation catalog.
    ///
    /// A founded network checks the recomputed selection against its signed parameter
    /// on every start. Each new composition needs its own recipe.
    #[test]
    fn a_published_recipe_keeps_its_signed_bytes() {
        let recipes: [(fn() -> Result<CustomParameter, CatalogError>, &str, &str); 10] = [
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
                sccp_solana_genesis_parameter_v1,
                "runtime_sccp_solana_foundation_v1",
                "52b4dd2a557c739f8c25ea2032947146a2b34c9427d568a10c37f7113ee580af",
            ),
            (
                sccp_solana_citizen_referenda_genesis_parameter_v1,
                "runtime_sccp_solana_citizen_referenda_foundation_v1",
                "eb41937ea5c7c8730f23db9d1f45531c5a68857aaa0f6222d7c915b8288317a7",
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
            (
                axt_source_receipts_genesis_parameter_v1,
                "runtime_axt_source_receipts_foundation_v1",
                "9d1e75a1e63b2a76cfa365d40ea1ff54734b1d7103974bad92db683c8d45e727",
            ),
        ];
        // The local Ironwood and public Taira markers are checked against their
        // respective independently reconstructed selections.
        assert_eq!(recipes.len() + 2, RECIPES.len());
        let (marker, selection) = local_time_ironwood_genesis_v1().unwrap();
        let catalog = release_catalog().unwrap();
        let combined = catalog
            .clone()
            .lifecycle_successor(&catalog.ironwood.as_ref().unwrap().selection)
            .unwrap();
        assert_eq!(selection.services_profile, combined.services_profile);
        assert_eq!(selection.bindings, combined.bindings);
        assert!(catalog.supports_lifecycle_bindings(selection));
        assert_eq!(marker.id().name().as_ref(), LOCAL_TIME_IRONWOOD_PARAMETER);
        assert_eq!(
            marker.payload().get(),
            &format!("\"{}\"", hex::encode(selection.id().unwrap().0))
        );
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
    fn public_taira_is_the_frozen_combined_selection_plus_paid_token_registration() {
        let catalog = release_catalog().unwrap();
        let prior = catalog
            .compiled_recipe(&SCCP_SOLANA_CITIZEN_REFERENDA)
            .unwrap();
        let marker = taira_genesis_parameter_v1().unwrap();
        assert_eq!(
            marker.id().name().as_ref(),
            "runtime_taira_public_foundation_v1"
        );
        let public = catalog.global_foundation(marker.id()).unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0; 32]),
        ));
        let tokens = additions::SCCP_TOKEN_REGISTRATION;
        let adopted = catalog
            .activation(
                tokens.module,
                &prior.selection,
                &prior.definitions,
                network,
                2,
                [0x51; 32],
            )
            .unwrap()
            .apply(&prior.selection, &prior.definitions)
            .unwrap();
        assert_eq!(adopted.selection, public.selection);
        let mut published = prior.definitions.clone();
        published.extend(adopted.published);
        assert_eq!(published, public.definitions);
        assert_eq!(
            marker.payload().get(),
            &format!("\"{}\"", hex::encode(adopted.selection.id().unwrap().0))
        );
        let registration = public
            .selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == tokens.instructions[0])
            .unwrap();
        assert_eq!(
            catalog.native_module(&registration.implementation),
            Some(tokens.module)
        );
        assert_eq!(
            public.implementations,
            &prior.implementations | &BTreeSet::from([registration.implementation])
        );
        assert_eq!(
            public.selection.installed_storage.len(),
            prior.selection.installed_storage.len() + 1
        );
        assert!(catalog.is_sccp_foundation(&public.selection).unwrap());
        assert!(crate::runtime::citizen_referenda_enabled(&public.selection).unwrap());
        assert_eq!(catalog.unsupported(&public.selection), None);
    }

    #[test]
    fn foundation_ownership_requires_exact_and_distinct_original_publications() {
        let catalog = release_catalog().unwrap();
        let sccp = catalog.sccp_foundation().unwrap();
        let combined = catalog.compiled_recipe(&SCCP_CITIZEN_REFERENDA).unwrap();
        let mut pair = [sccp.clone(), combined.clone()];
        validate_foundation_ownership(&pair).unwrap();
        pair[0].identity = combined.identity;
        assert!(validate_foundation_ownership(&pair).is_err());
        pair[0].identity = sccp.identity;
        pair[0].parameter = combined.parameter.clone();
        assert!(validate_foundation_ownership(&pair).is_err());
        pair[0].parameter = sccp.parameter.clone();

        // An intermediate definition in the smaller recipe would claim both markers.
        let extra = *combined
            .implementations
            .difference(&sccp.implementations)
            .next()
            .unwrap();
        pair[0]
            .definitions
            .insert(extra, combined.definitions[&extra].clone());
        assert!(validate_foundation_ownership(&pair).is_err());
        pair[0].implementations.insert(extra);
        assert!(validate_foundation_ownership(&pair).is_err());

        pair[0] = sccp.clone();
        pair[0]
            .definitions
            .remove(sccp.implementations.first().unwrap());
        assert!(validate_foundation_ownership(&pair).is_err());
        pair[0].implementations.clear();
        assert!(validate_foundation_ownership(&pair).is_err());
    }

    #[test]
    fn receipt_foundation_owns_both_projected_native_implementations() {
        let catalog = release_catalog().unwrap();
        let found = catalog.compiled_recipe(&AXT_SOURCE_RECEIPTS).unwrap();
        let expected = AXT_SOURCE_RECEIPTS
            .owners
            .iter()
            .map(|wire| {
                found
                    .selection
                    .bindings
                    .iter()
                    .find(|binding| binding.wire_id == *wire)
                    .unwrap()
                    .implementation
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(expected.len(), 2);
        assert_eq!(found.implementations, expected);
        assert!(
            catalog
                .axt_source_receipts_enabled(&found.selection)
                .unwrap()
        );
        assert!(!catalog.is_sccp_foundation(&found.selection).unwrap());
        assert_eq!(catalog.unsupported(&found.selection), None);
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

    /// A network founded with Solana's verifier runs what a network founded without it runs
    /// after it adopted the verifier. Only the verifier tells the two foundings apart.
    #[test]
    fn a_solana_recipe_is_an_sccp_foundation_that_adopted_the_verifier() {
        let catalog = release_catalog().expect("release catalog");
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0; 32]),
        ));
        for (without, with) in [
            (&SCCP, &SCCP_SOLANA),
            (&SCCP_CITIZEN_REFERENDA, &SCCP_SOLANA_CITIZEN_REFERENDA),
        ] {
            let founded = catalog.compiled_recipe(without).expect("compiled recipe");
            let found = catalog.compiled_recipe(with).expect("compiled recipe");
            let adopted = catalog
                .activation(
                    SOLANA_VERIFIER,
                    &founded.selection,
                    &founded.definitions,
                    network,
                    2,
                    [0x51; 32],
                )
                .expect("an SCCP network can adopt the verifier")
                .apply(&founded.selection, &founded.definitions)
                .expect("the change set applies");
            assert_eq!(adopted.selection, found.selection);
            let markers: Vec<_> = found
                .implementations
                .difference(&founded.implementations)
                .collect();
            assert_eq!(markers.len(), 1);
            assert!(!founded.definitions.contains_key(markers[0]));
            assert!(founded.implementations.is_subset(&found.implementations));
            assert!(catalog.is_sccp_foundation(&found.selection).unwrap());
            assert_eq!(catalog.unsupported(&found.selection), None);
        }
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
