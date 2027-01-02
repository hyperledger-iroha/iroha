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
use crate::runtime::{ironwood, vault_deposit_query};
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
    /// composed against. A light-client verifier binds no wire, so its module stands for it.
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

/// The Solana testnet light-client verifier. It binds no instruction.
const SOLANA_TESTNET_VERIFIER: &str = "iroha.sccp.light_client.solana-testnet.v1";

/// The Ethereum Sepolia light-client verifier. It binds no instruction.
const ETHEREUM_SEPOLIA_VERIFIER: &str = "iroha.sccp.light_client.ethereum-sepolia.v1";

/// The Ethereum mainnet light-client verifier that follows version one and reads the headers of
/// the Gloas upgrade. It binds no instruction.
const SECOND_ETHEREUM_MAINNET_VERIFIER: &str = "iroha.sccp.light_client.ethereum-mainnet.v2";

/// The later testnet verifiers, which prove nothing until an action of the operator names one.
/// A genesis that selects them prolongs its light clients without a runtime change.
const SLEEPING_VERIFIERS: [&str; 5] = [
    "iroha.sccp.light_client.ton-testnet.v3",
    "iroha.sccp.light_client.ethereum-sepolia.v2",
    "iroha.sccp.light_client.solana-testnet.v2",
    "iroha.sccp.light_client.solana-testnet.v3",
    "iroha.sccp.light_client.solana-testnet.v4",
];

/// The additions of [`SCCP`], the Solana testnet and Ethereum Sepolia verifiers and the Ethereum
/// mainnet verifier that follows version one. Its genesis also provisions the escrows of the
/// Solana testnet and Ethereum Sepolia routes.
const SCCP_TESTNETS: Recipe = Recipe {
    name: "runtime_sccp_testnets_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
    ],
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

/// The additions of [`SCCP_TESTNETS`] followed by those of [`CITIZEN_REFERENDA`].
const SCCP_TESTNETS_CITIZEN_REFERENDA: Recipe = Recipe {
    name: "runtime_sccp_testnets_citizen_referenda_foundation_v1",
    modules: &[
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
        additions::CITIZEN_REFERENDA.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        additions::CITIZEN_REFERENDA.instructions[0],
    ],
};

/// The private payment pools of Ironwood, the additions of [`SCCP_TESTNETS`], account signing keys
/// and the query that lets a contract read the transfer signed together with its call. Ironwood
/// replaces the native bundle and no change set composes it onto a root with SCCP accounting, so
/// it comes first and only a genesis can select the combination.
///
/// Every owner is composed against the Ironwood bundle and differs from its counterpart in the
/// other recipes. The bundle itself is no owner: [`LOCAL_TIME_IRONWOOD`] publishes it too. The
/// query binds no instruction and publishes one implementation per services profile, so the
/// signing keys stand for both.
const SCCP_TESTNETS_PRIVATE_PAYMENTS: Recipe = Recipe {
    name: "runtime_sccp_testnets_private_payments_foundation_v1",
    modules: &[
        ironwood::MODULE,
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.module,
        vault_deposit_query::MODULE,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.instructions[0],
    ],
};

/// Replacement Taira signs its application ballot owner in addition to every
/// private-payments owner. The strict superset identifies exactly this genesis,
/// even after an older root adopts polls through governance. No Parliament
/// attempt table, voting authority or custody permission is added.
const SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS: Recipe = Recipe {
    name: "runtime_sccp_testnets_private_payments_polls_foundation_v1",
    modules: &[
        ironwood::MODULE,
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.module,
        vault_deposit_query::MODULE,
        additions::APPLICATION_POLLS.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.instructions[0],
        additions::APPLICATION_POLLS.rebinds[0],
    ],
};

/// The paid SCCP token registration in addition to every owner of
/// [`SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS`]. The strict superset identifies exactly this genesis,
/// also after a root with the smaller recipe adopts the registration through governance. The
/// registration adds one instruction and one table and rebinds nothing.
const SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS: Recipe = Recipe {
    name: "runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1",
    modules: &[
        ironwood::MODULE,
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.module,
        vault_deposit_query::MODULE,
        additions::APPLICATION_POLLS.module,
        additions::SCCP_TOKEN_REGISTRATION.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.instructions[0],
        additions::APPLICATION_POLLS.rebinds[0],
        additions::SCCP_TOKEN_REGISTRATION.instructions[0],
    ],
};

/// Taira founds with [`SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS`], but its poll owner demands
/// validators and voters with ML-DSA-65 keys. Genesis refuses this recipe with any other
/// committee, and no later change set can select or leave that owner. It also selects the
/// [`SLEEPING_VERIFIERS`].
const SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS: Recipe = Recipe {
    name: "runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1",
    modules: &[
        ironwood::MODULE,
        additions::SCCP_RISK.module,
        SECOND_TON_TESTNET_VERIFIER,
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        SECOND_ETHEREUM_MAINNET_VERIFIER,
        SLEEPING_VERIFIERS[0],
        SLEEPING_VERIFIERS[1],
        SLEEPING_VERIFIERS[2],
        SLEEPING_VERIFIERS[3],
        SLEEPING_VERIFIERS[4],
        additions::ACCOUNT_SIGNING_KEYS.module,
        vault_deposit_query::MODULE,
        additions::MLDSA_THRESHOLD_POLLS.module,
        additions::SCCP_TOKEN_REGISTRATION.module,
    ],
    owners: &[
        additions::SCCP_RISK.instructions[0],
        SOLANA_TESTNET_VERIFIER,
        ETHEREUM_SEPOLIA_VERIFIER,
        additions::ACCOUNT_SIGNING_KEYS.instructions[0],
        additions::MLDSA_THRESHOLD_POLLS.rebinds[0],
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
    modules: &[ironwood::MODULE, "trigger_lifecycle"],
    owners: &[iroha_data_model::isi::privacy::BootstrapPrivacyIronwoodPoolV1::WIRE_ID],
};

/// Every foundation of this release.
const RECIPES: [Recipe; 15] = [
    PRIVATE_SWAP,
    SCCP,
    SORAFS_RELIABILITY,
    CITIZEN_REFERENDA,
    SCCP_CITIZEN_REFERENDA,
    NPOS_ELECTION,
    STAKING_COMMISSION,
    AXT_SOURCE_RECEIPTS,
    LOCAL_TIME_IRONWOOD,
    SCCP_TESTNETS,
    SCCP_TESTNETS_CITIZEN_REFERENDA,
    SCCP_TESTNETS_PRIVATE_PAYMENTS,
    SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS,
    SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS,
    SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS,
];

/// The SCCP routes whose escrows a genesis provisions. Every replay repeats that genesis, so
/// the routes of a published recipe are frozen like its selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SccpRouteInventory {
    /// The four routes of the installed baseline.
    Baseline,
    /// The baseline routes and TON testnet KUSD.
    TonTestnetKusd,
    /// The routes of [`Self::TonTestnetKusd`], Solana testnet and Ethereum Sepolia.
    Testnets,
}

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
    /// The original strict poll foundation, including the signed bridge inventory.
    pub(crate) fn taira_cars(&self) -> bool {
        self.parameter.id().name().as_ref()
            == SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS.name
    }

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
                    || (module == axt_source_receipts::MODULE
                        && !self.axt_receipt_compositions.is_empty())
                    || (module == vault_deposit_query::MODULE
                        && !self.vault_deposit_queries.is_empty())
                    || (module == ironwood::MODULE && self.ironwood.is_some())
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
                            self.selected_sccp_verifiers(&selection)
                                .find(|id| self.native_module(id) == Some(*owner))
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

    /// The founding selection of a bridge operator's network with private payments.
    ///
    /// # Errors
    /// This release does not compile the recipe.
    pub(crate) fn private_payments_foundation(&self) -> Result<&GlobalFoundation, CatalogError> {
        self.compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS)
    }

    /// The SCCP routes that the selection installed before genesis execution provisions.
    /// Only an exact recipe extends the baseline, with or without citizen referenda or private
    /// payments.
    pub(crate) fn sccp_route_inventory(
        &self,
        selection: &RootSelectionV1,
    ) -> Result<SccpRouteInventory, CatalogError> {
        use SccpRouteInventory::{Baseline, Testnets, TonTestnetKusd};
        for (recipe, inventory) in [
            (&SCCP, TonTestnetKusd),
            (&SCCP_CITIZEN_REFERENDA, TonTestnetKusd),
            (&SCCP_TESTNETS, Testnets),
            (&SCCP_TESTNETS_CITIZEN_REFERENDA, Testnets),
            (&SCCP_TESTNETS_PRIVATE_PAYMENTS, Testnets),
            (&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS, Testnets),
            (&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS, Testnets),
            (&SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS, Testnets),
        ] {
            if selection == &self.compiled_recipe(recipe)?.selection {
                return Ok(inventory);
            }
        }
        Ok(Baseline)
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

/// Canonical parameter for signing into an original global genesis to select the baseline
/// plus everything that [`sccp_genesis_parameter_v1`] selects, the verifiers and route escrows
/// of Solana testnet and Ethereum Sepolia, and the second Ethereum mainnet verifier, which reads
/// the headers of the Gloas upgrade. No later change can add an escrow, so a network that shall
/// ever serve one of these routes must be founded with it.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_testnets_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_TESTNETS)
}

/// Canonical parameter for signing into an original global genesis to select the baseline
/// plus everything that [`sccp_testnets_genesis_parameter_v1`] selects and citizen referenda.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_testnets_citizen_referenda_genesis_parameter_v1()
-> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_TESTNETS_CITIZEN_REFERENDA)
}

/// Canonical parameter for signing into an original global genesis to select the private payment
/// pools of Ironwood, everything that [`sccp_testnets_genesis_parameter_v1`] selects, account
/// signing keys and the query with which a contract reads the transfer signed together with its
/// call. No later change set adds the pools to a network with SCCP accounting. A network
/// founded with it can still adopt the anonymous Parliament, keyless referenda and keyed State
/// through governed change sets. It has no pool yet: a holder of `CanEnactGovernance` creates one
/// per asset.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn sccp_testnets_private_payments_genesis_parameter_v1() -> Result<CustomParameter, CatalogError>
{
    genesis_parameter(&SCCP_TESTNETS_PRIVATE_PAYMENTS)
}

/// Signed genesis parameter for the testnet bridges, private payments, signing
/// keys, vault receipts and native application polls from the first block.
///
/// # Errors
/// The release cannot compile the complete selection.
pub fn sccp_testnets_private_payments_polls_genesis_parameter_v1()
-> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS)
}

/// Canonical parameter for signing into an original global genesis to select everything that
/// [`sccp_testnets_private_payments_polls_genesis_parameter_v1`] selects and the paid SCCP token
/// registration, so any account can register a token from the first block without a vote.
/// It cannot activate or change a running network.
///
/// # Errors
/// The release cannot compile the complete selection.
pub fn sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
-> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS)
}

/// The same selection as [`sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1`]
/// with the poll owner for a network that votes with ML-DSA-65: only accounts with an ML-DSA-65
/// key can enroll. Genesis refuses it unless its authority and every validator have such a key,
/// the network uses NPoS and the XMSS keys of all seats are signed for its beacon family.
///
/// # Errors
/// The release cannot compile the complete selection.
pub fn sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()
-> Result<CustomParameter, CatalogError> {
    genesis_parameter(&SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS)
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
pub(in crate::runtime) use tests::print_selection_identities;

#[cfg(test)]
mod tests {
    use super::*;

    /// Print the public identity vector for the installer and Uranai's checkpoint check.
    #[test]
    fn application_poll_genesis_identities() {
        print_poll_identities(
            &SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS,
            additions::APPLICATION_POLLS,
        );
    }

    /// The same vector for the network that votes with ML-DSA-65. Its selection differs from the
    /// one with the ordinary polls in the poll owner and the sleeping verifiers alone.
    #[test]
    fn mldsa_genesis_identities_for_application_polls() {
        use crate::runtime::catalog::single_rebind::{
            application_polls_enabled, threshold_poll_owner,
        };
        let catalog = release_catalog().unwrap();
        let strict = catalog
            .compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS)
            .unwrap();
        let ordinary = catalog
            .compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS)
            .unwrap();
        assert!(threshold_poll_owner(&strict.selection).unwrap());
        assert!(!threshold_poll_owner(&ordinary.selection).unwrap());
        assert!(application_polls_enabled(&strict.selection).unwrap());
        assert!(!crate::runtime::parliament_anonymous_installed(&strict.selection).unwrap());
        let wire = additions::APPLICATION_POLLS.rebinds[0];
        let at = |selection: &RootSelectionV1| {
            let mut bindings = selection.bindings.iter();
            bindings
                .position(|binding| binding.wire_id == wire)
                .unwrap()
        };
        let (mut same, place) = (strict.selection.clone(), at(&strict.selection));
        let (before, after) = (&ordinary.selection.bindings[place], &same.bindings[place]);
        assert_eq!(at(&ordinary.selection), place);
        assert_eq!(before.interface, after.interface);
        assert_ne!(before.implementation, after.implementation);
        let implementations = (before.implementation, after.implementation);
        same.bindings[place] = before.clone();
        same.active.retain(|id| *id != implementations.1);
        same.active.push(implementations.0);
        same.active.sort_unstable();
        let sleeping: BTreeSet<_> = catalog
            .selected_sccp_verifiers(&strict.selection)
            .filter(|id| !ordinary.selection.active.contains(id))
            .collect();
        assert_eq!(
            sleeping
                .iter()
                .map(|id| catalog.native_module(id).unwrap())
                .collect::<BTreeSet<_>>(),
            SLEEPING_VERIFIERS.into()
        );
        same.active.retain(|id| !sleeping.contains(id));
        assert_eq!(same, ordinary.selection);
        print_poll_identities(
            &SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS,
            additions::MLDSA_THRESHOLD_POLLS,
        );
    }

    fn print_poll_identities(recipe: &Recipe, owner: additions::Addition) {
        let catalog = release_catalog().unwrap();
        let found = catalog.compiled_recipe(recipe).unwrap();
        assert_eq!(found.identity, found.selection.id().unwrap());
        let vault = catalog.vault_deposit_queries[&found.selection.services_profile];
        assert!(found.selection.active.contains(&vault));
        print_selection_identities(&found.selection, owner);
    }

    /// The identities that an application pins for one selection of a network.
    pub(in crate::runtime) fn print_selection_identities(
        root: &RootSelectionV1,
        owner: additions::Addition,
    ) {
        let catalog = release_catalog().unwrap();
        let vault = catalog
            .vault_deposit_queries
            .get(&root.services_profile)
            .filter(|vault| root.active.contains(vault))
            .map_or_else(|| "none".to_owned(), |vault| hex::encode(vault.0));
        println!("selection_id_hex={}", hex::encode(root.id().unwrap().0));
        println!("services_profile={}", hex::encode(root.services_profile.0));
        println!("signed_vault_deposit={vault}");
        for (name, wire) in [
            ("signing", "iroha.account.signing_key.set.v1"),
            ("transfer", "iroha.transfer"),
            ("poll", owner.rebinds[0]),
            (
                "token_registration",
                additions::SCCP_TOKEN_REGISTRATION.instructions[0],
            ),
        ] {
            let binding = root
                .bindings
                .iter()
                .find(|binding| binding.wire_id == wire)
                .unwrap();
            if name == "poll" {
                assert_eq!(
                    catalog.native_module(&binding.implementation),
                    Some(owner.module)
                );
            }
            println!("{name}_interface={}", hex::encode(binding.interface.0));
            println!(
                "{name}_implementation={}",
                hex::encode(binding.implementation.0)
            );
        }
    }

    /// The genesis commitments derived from the pinned foundation catalog.
    ///
    /// A founded network checks the recomputed selection against its signed parameter
    /// on every start. Each new composition needs its own recipe.
    #[test]
    fn a_published_recipe_keeps_its_signed_bytes() {
        let recipes: [(fn() -> Result<CustomParameter, CatalogError>, &str, &str); 14] = [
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
            (
                axt_source_receipts_genesis_parameter_v1,
                "runtime_axt_source_receipts_foundation_v1",
                "9d1e75a1e63b2a76cfa365d40ea1ff54734b1d7103974bad92db683c8d45e727",
            ),
            (
                sccp_testnets_genesis_parameter_v1,
                "runtime_sccp_testnets_foundation_v1",
                "dceb099b1b23382ed578ebef3d0454d0b7f4ea62fbf3cb5bf7cb57b4effd9d75",
            ),
            (
                sccp_testnets_citizen_referenda_genesis_parameter_v1,
                "runtime_sccp_testnets_citizen_referenda_foundation_v1",
                "7832ead18feb9f955dcf34b33962937b294924771c1a92426aa8fdd0e5a56d1f",
            ),
            (
                sccp_testnets_private_payments_genesis_parameter_v1,
                "runtime_sccp_testnets_private_payments_foundation_v1",
                "7b61959bc0cc4903e41ca20a76ac1897956178747dc8714f910e0ca9decb9483",
            ),
            (
                sccp_testnets_private_payments_polls_genesis_parameter_v1,
                "runtime_sccp_testnets_private_payments_polls_foundation_v1",
                "362d167901157c275f950a5a1a1475f6db8bf0c4def059984b903536cc800bcb",
            ),
            (
                sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1,
                "runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1",
                "2e5b044c92a88d569dca54d82387d18168eb599475ca19e799c819799dc19e87",
            ),
            (
                sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1,
                "runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1",
                "e4b5a5a11e02ed06b891fc37cf40dad7715f6785112c2f8458807ec7291c1ad3",
            ),
        ];
        assert_eq!(recipes.len() + 1, RECIPES.len());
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
        assert_eq!(
            catalog.sccp_route_inventory(&found.selection).unwrap(),
            SccpRouteInventory::Baseline
        );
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
        assert_eq!(
            catalog.sccp_route_inventory(&election.selection).unwrap(),
            SccpRouteInventory::Baseline
        );
    }

    #[test]
    fn sccp_routes_require_exact_selections_and_every_consulted_recipe() {
        let catalog = release_catalog().unwrap();
        let routes = |selection: &RootSelectionV1| catalog.sccp_route_inventory(selection).unwrap();
        let sccp = catalog.sccp_foundation().unwrap();
        let combined = catalog.compiled_recipe(&SCCP_CITIZEN_REFERENDA).unwrap();
        for (recipe, inventory) in [
            (&SCCP, SccpRouteInventory::TonTestnetKusd),
            (&SCCP_CITIZEN_REFERENDA, SccpRouteInventory::TonTestnetKusd),
            (&SCCP_TESTNETS, SccpRouteInventory::Testnets),
            (
                &SCCP_TESTNETS_CITIZEN_REFERENDA,
                SccpRouteInventory::Testnets,
            ),
            (
                &SCCP_TESTNETS_PRIVATE_PAYMENTS,
                SccpRouteInventory::Testnets,
            ),
            (
                &SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS,
                SccpRouteInventory::Testnets,
            ),
            (
                &SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS,
                SccpRouteInventory::Testnets,
            ),
            (
                &SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS,
                SccpRouteInventory::Testnets,
            ),
        ] {
            let found = catalog.compiled_recipe(recipe).unwrap();
            assert_eq!(routes(&found.selection), inventory, "{}", recipe.name);
        }
        assert_eq!(routes(&catalog.baseline), SccpRouteInventory::Baseline);
        let mut changed = sccp.selection.clone();
        changed.bindings.pop().unwrap();
        assert_eq!(routes(&changed), SccpRouteInventory::Baseline);

        // The short circuit can skip the combined recipe only on an exact first match.
        let mut partial = (*catalog).clone();
        partial
            .global_foundations
            .retain(|entry| entry.parameter.id() != combined.parameter.id());
        assert_eq!(
            partial.sccp_route_inventory(&sccp.selection).unwrap(),
            SccpRouteInventory::TonTestnetKusd
        );
        assert!(partial.sccp_route_inventory(&catalog.baseline).is_err());
        partial.global_foundations.push(combined.clone());
        partial
            .global_foundations
            .retain(|entry| entry.parameter.id() != sccp.parameter.id());
        assert!(partial.sccp_route_inventory(&combined.selection).is_err());
    }

    /// The testnets recipes add three verifiers to the published recipes. No other recipe names
    /// one of them, and only the genesis of a testnets recipe can publish them without a change
    /// set.
    #[test]
    fn the_testnets_recipes_add_exactly_their_verifiers() {
        use super::super::sccp;
        use iroha_data_model::bridge::SccpNetworkV1;
        use iroha_sccp::light_client::profile::{SccpLcProfileCatalogV1, SccpLcProfileRefV1};

        let catalog = release_catalog().unwrap();
        let profiles = SccpLcProfileCatalogV1::compiled();
        // The module, its network and version, and whether the recipe owns it.
        let added = [
            (
                SOLANA_TESTNET_VERIFIER,
                SccpNetworkV1::SolanaTestnet,
                1,
                true,
            ),
            (
                ETHEREUM_SEPOLIA_VERIFIER,
                SccpNetworkV1::EthereumSepolia,
                1,
                true,
            ),
            (
                SECOND_ETHEREUM_MAINNET_VERIFIER,
                SccpNetworkV1::EthereumMainnet,
                2,
                false,
            ),
        ]
        .map(|(module, network, version, owned)| {
            let profile = SccpLcProfileRefV1 {
                version,
                profile_hash: profiles.profile_hash(network, version).unwrap(),
            };
            (module, network, profile, owned)
        });
        for (smaller, larger) in [
            (&SCCP, &SCCP_TESTNETS),
            (&SCCP_CITIZEN_REFERENDA, &SCCP_TESTNETS_CITIZEN_REFERENDA),
        ] {
            let before = catalog.compiled_recipe(smaller).unwrap();
            let after = catalog.compiled_recipe(larger).unwrap();
            let mut expected = before.selection.clone();
            let mut implementations = before.implementations.clone();
            let mut definitions = before.definitions.clone();
            for (_, network, profile, owned) in added {
                let id = sccp::descriptor(after.selection.services_profile, network, profile)
                    .id()
                    .unwrap();
                assert!(!sccp::selected(&before.selection, network, profile));
                assert!(sccp::selected(&after.selection, network, profile));
                let at = expected.active.binary_search(&id).unwrap_err();
                expected.active.insert(at, id);
                assert!(!before.definitions.contains_key(&id));
                definitions.insert(id, catalog.definitions[&id].clone());
                if owned {
                    implementations.insert(id);
                }
            }
            assert_eq!(after.selection, expected);
            assert_eq!(after.implementations, implementations);
            assert_eq!(after.definitions, definitions);
            assert_eq!(catalog.unsupported(&after.selection), None);
        }
        for (module, network, profile, _) in added {
            for found in catalog.global_foundations() {
                assert_eq!(
                    sccp::selected(&found.selection, network, profile),
                    found.modules.contains(&module)
                );
            }
            assert!(!sccp::selected(&catalog.baseline, network, profile));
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

    /// The recipe is what a baseline root becomes when it adopts Ironwood, the additions of the
    /// testnets recipe, the signing keys and the deposit query, in this order. A bridge network
    /// cannot adopt Ironwood later, and the recipe keeps every later step of such a network open.
    #[test]
    fn the_private_payments_recipe_puts_ironwood_before_the_bridge_and_both_rules() {
        use crate::runtime::{
            citizen_referenda_enabled, keyed_state, trigger_lifecycle_enabled,
            vault_deposit_query::{Access, access},
        };
        type Root = (
            RootSelectionV1,
            BTreeMap<DefinitionId, DefinitionDescriptorV1>,
        );

        let catalog = release_catalog().expect("release catalog");
        let found = catalog
            .private_payments_foundation()
            .expect("compiled recipe");
        let testnets = catalog
            .compiled_recipe(&SCCP_TESTNETS)
            .expect("compiled recipe");
        let payments = &catalog.ironwood.as_ref().expect("Ironwood").selection;
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0; 32]),
        ));
        let step = |(now, known): &Root, module: &str| -> Result<Root, CatalogError> {
            let change = if module == ironwood::MODULE {
                ironwood::activation_change_set_for_selection(network, 2, [0x51; 32], now, known)?
            } else {
                catalog.activation(module, now, known, network, 2, [0x51; 32])?
            };
            let applied = change
                .apply(now, known)
                .map_err(|error| failure(module, &error.to_string()))?;
            assert_eq!(catalog.unsupported(&applied.selection), None, "{module}");
            let mut known = known.clone();
            known.extend(applied.published);
            Ok((applied.selection, known))
        };
        let adopt = |start: &Root, modules: &[&str]| {
            modules.iter().fold(start.clone(), |root, module| {
                step(&root, module).unwrap_or_else(|error| panic!("{module}: {error}"))
            })
        };
        let baseline: Root = (
            catalog.baseline.clone(),
            catalog
                .baseline_definitions
                .iter()
                .map(|id| (*id, catalog.definitions[id].clone()))
                .collect(),
        );
        let founded: Root = (found.selection.clone(), found.definitions.clone());
        let modules = SCCP_TESTNETS_PRIVATE_PAYMENTS.modules;
        assert_eq!(modules[0], ironwood::MODULE);
        assert_eq!(&modules[1..6], SCCP_TESTNETS.modules);
        let pair = [
            additions::ACCOUNT_SIGNING_KEYS.module,
            vault_deposit_query::MODULE,
        ];
        assert_eq!(modules[6..], pair);
        assert_eq!(adopt(&baseline, modules), founded);
        let bridge = adopt(&baseline, &modules[..6]);
        assert_eq!(adopt(&bridge, &[pair[1], pair[0]]), founded);
        // Nothing composes Ironwood onto the accounting, so only a genesis can combine them.
        let without_payments = (testnets.selection.clone(), testnets.definitions.clone());
        assert!(step(&without_payments, ironwood::MODULE).is_err());

        // Beyond Ironwood: three instructions with their owners, four tables and five verifiers
        // or queries. The kernel, services and commitment are those of Ironwood.
        let selected = &found.selection;
        assert_eq!(selected.bindings.len(), payments.bindings.len() + 3);
        assert_eq!(
            selected.installed_storage.len(),
            payments.installed_storage.len() + 4
        );
        assert_eq!(
            (
                selected.kernel,
                selected.services_profile,
                selected.commitment_profile,
                &selected.restrictions,
            ),
            (
                payments.kernel,
                payments.services_profile,
                payments.commitment_profile,
                &payments.restrictions,
            )
        );
        assert!(ironwood::enabled(selected));
        assert!(crate::smartcontracts::isi::sccp::risk::selected(selected));
        assert!(!trigger_lifecycle_enabled(selected).expect("a complete selection"));
        assert!(!citizen_referenda_enabled(selected).expect("a complete selection"));
        let verifiers = |selection: &RootSelectionV1| {
            catalog
                .selected_sccp_verifiers(selection)
                .map(|id| catalog.native_module(&id).expect("a module").to_owned())
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(verifiers(selected).len(), 4);
        assert_eq!(verifiers(selected), verifiers(&testnets.selection));
        assert_eq!(found.implementations.len(), 4);
        for other in catalog.global_foundations() {
            let own = found.implementations.is_subset(&other.implementations);
            assert_eq!(
                other.implementations.is_disjoint(&found.implementations),
                !own
            );
            // The rule holds from the first block, and only on a network founded with it.
            assert_eq!(
                access(&other.selection, 1) == Access::Enabled,
                own,
                "{}",
                other.parameter.id()
            );
        }

        // Later votes: the anonymous Parliament, keyless referenda and both keyed State steps.
        // A root that takes the rules after Parliament reaches the same selection.
        let later = [
            additions::PARLIAMENT_ANONYMOUS.module,
            additions::CITIZEN_REFERENDA_KEYLESS.module,
        ];
        let voted = adopt(&founded, &later);
        assert_eq!(
            adopt(&bridge, &[later[0], pair[0], later[1], pair[1]]).0,
            voted.0
        );
        // Application polls are a separate decision on the already founded network.
        // They must compose with the bridge, vault, ballot family and keyed State.
        use crate::runtime::{application_polls_enabled, parliament_anonymous_installed};
        assert!(!application_polls_enabled(selected).unwrap());
        assert!(!parliament_anonymous_installed(selected).unwrap());
        assert!(!application_polls_enabled(&voted.0).unwrap());
        let polls = [additions::APPLICATION_POLLS.module];
        let with_polls = catalog
            .compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS)
            .unwrap();
        let original = (with_polls.selection.clone(), with_polls.definitions.clone());
        assert_eq!(adopt(&founded, &polls), original);
        assert!(application_polls_enabled(&original.0).unwrap());
        assert!(!parliament_anonymous_installed(&original.0).unwrap());
        assert_eq!(original.0.installed_storage, selected.installed_storage);
        assert_eq!(verifiers(&original.0), verifiers(selected));
        assert_eq!(access(&original.0, 1), Access::Enabled);
        assert_eq!(
            with_polls.implementations.len(),
            found.implementations.len() + 1
        );
        let polling = adopt(&voted, &polls);
        assert_eq!(adopt(&original, &later).0, polling.0);
        assert!(application_polls_enabled(&polling.0).unwrap());
        assert!(parliament_anonymous_installed(&polling.0).unwrap());
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            &polling.0,
        )
        .unwrap();
        assert_eq!(verifiers(&polling.0), verifiers(selected));
        assert_eq!(access(&polling.0, 2), Access::Enabled);
        assert_eq!(polling.0.installed_storage, voted.0.installed_storage);
        let mut bindings = polling.0.bindings.clone();
        let at = bindings
            .iter()
            .position(|binding| binding.wire_id == additions::APPLICATION_POLLS.rebinds[0])
            .unwrap();
        assert_eq!(bindings[at].interface, voted.0.bindings[at].interface);
        assert_ne!(
            bindings[at].implementation,
            voted.0.bindings[at].implementation
        );
        bindings[at] = voted.0.bindings[at].clone();
        assert_eq!(bindings, voted.0.bindings);
        // The next recipe is the polls recipe with the token registration. The registration keeps
        // every binding, table and verifier, and every later vote reaches one selection whether
        // it comes before or after the registration.
        let tokens = additions::SCCP_TOKEN_REGISTRATION;
        let with_tokens = catalog
            .compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS)
            .unwrap();
        let taira = (
            with_tokens.selection.clone(),
            with_tokens.definitions.clone(),
        );
        assert_eq!(adopt(&original, &[tokens.module]), taira);
        assert_eq!(
            with_tokens.modules.split_last().unwrap(),
            (&tokens.module, with_polls.modules)
        );
        assert_eq!(taira.0.bindings.len(), original.0.bindings.len() + 1);
        assert!(
            original
                .0
                .bindings
                .iter()
                .all(|binding| taira.0.bindings.contains(binding))
        );
        let registration = taira
            .0
            .bindings
            .iter()
            .find(|binding| binding.wire_id == tokens.instructions[0])
            .unwrap();
        assert_eq!(
            catalog.native_module(&registration.implementation),
            Some(tokens.module)
        );
        let mut tables = original.0.installed_storage.clone();
        let table = catalog.world_storage["world.sccp_tokens"];
        tables.insert(tables.binary_search(&table).unwrap_err(), table);
        assert_eq!(taira.0.installed_storage, tables);
        assert_eq!(
            (
                taira.0.kernel,
                taira.0.services_profile,
                taira.0.commitment_profile,
                &taira.0.restrictions,
            ),
            (
                original.0.kernel,
                original.0.services_profile,
                original.0.commitment_profile,
                &original.0.restrictions,
            )
        );
        assert_eq!(verifiers(&taira.0), verifiers(&original.0));
        assert!(
            with_tokens
                .implementations
                .is_superset(&with_polls.implementations)
        );
        assert_eq!(
            with_tokens.implementations.len(),
            with_polls.implementations.len() + 1
        );
        let governed = adopt(&taira, &later);
        assert_eq!(adopt(&polling, &[tokens.module]).0, governed.0);
        assert!(parliament_anonymous_installed(&governed.0).unwrap());
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            &governed.0,
        )
        .unwrap();
        // Citizen referenda need no Parliament before them.
        let referenda_first = adopt(&taira, &[later[1], later[0]]);
        assert_eq!(referenda_first.0, governed.0);
        // Taira's recipe has the same later ways with the poll owner for ML-DSA-65.
        let strict = catalog
            .compiled_recipe(&SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS)
            .unwrap();
        let strict = (strict.selection.clone(), strict.definitions.clone());
        let strict_voted = adopt(&strict, &later);
        assert_eq!(adopt(&strict, &[later[1], later[0]]).0, strict_voted.0);
        assert!(parliament_anonymous_installed(&strict_voted.0).unwrap());
        crate::runtime::catalog::parliament_runtime_enactment::require_production_support(
            &strict_voted.0,
        )
        .unwrap();
        assert_eq!(strict.0.installed_storage, taira.0.installed_storage);
        assert_eq!(
            strict_voted.0.installed_storage,
            governed.0.installed_storage
        );
        for root in [&strict.0, &strict_voted.0] {
            assert!(crate::runtime::catalog::single_rebind::threshold_poll_owner(root).unwrap());
            assert!(application_polls_enabled(root).unwrap());
            assert!(verifiers(root).is_superset(&verifiers(selected)));
            assert_eq!(
                verifiers(root).len(),
                verifiers(selected).len() + SLEEPING_VERIFIERS.len()
            );
        }
        for start in [
            founded.clone(),
            original,
            voted,
            polling,
            taira,
            governed,
            strict,
            strict_voted,
        ] {
            let expects_polls = application_polls_enabled(&start.0).unwrap();
            let (keyed, _) = (0..2).fold(start, |(now, mut known), _| {
                let step = keyed_state::next_change_set(network, &now, &known, 50, [1; 32])
                    .expect("a keyed State step")
                    .apply(&now, &known)
                    .expect("the change set applies");
                known.extend(step.published);
                (step.selection, known)
            });
            assert!(keyed_state::selected(&keyed) && ironwood::enabled(&keyed));
            assert_eq!(catalog.unsupported(&keyed), None);
            assert_eq!(access(&keyed, 50), Access::Enabled);
            assert_eq!(application_polls_enabled(&keyed).unwrap(), expects_polls);
            keyed_state::schema_digest(&keyed).expect("a keyed schema");
        }

        // This release compiles these four for the services of the baseline only. A bridge network
        // can adopt them, one with private payments has to wait for a release that carries them.
        for addition in [
            &additions::ENDORSED_RUNTIME_UPGRADE_PROPOSAL,
            &additions::SORAFS_REPAIR,
            &additions::PRIVATE_SWAP,
            &additions::KAGEMUSHA_REDEMPTION,
        ] {
            let module = addition.module;
            assert!(step(&without_payments, module).is_ok(), "{module}");
            assert!(step(&founded, module).is_err(), "{module}");
        }
    }
}
