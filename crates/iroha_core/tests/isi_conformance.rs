//! Conformance of the Rust instruction handlers to their registered Lean models.
//!
//! Each case under `formal/lean/vectors/` supplies an authority, a world and one instruction.
//! The executor runs the instruction after authenticated genesis, or inside signed genesis for
//! genesis-only domain registration. Refusals are compared by their exact [`class`]. Successes
//! compare the successor rows exported by Lean and the frame outside the observed identities.
//!
//! Model accounts use the Ed25519 seed `[0xC0, n]`, except for account 201, the retained
//! contract's derived subject. Account 0 owns `conformance.universal`. Initial definitions
//! are named `d<n>` and NFTs `n<n>`. Model roles are `r<n>` apart from the two reserved
//! namespace fixtures in [`role`]. Signed genesis seeds role membership and registers triggers.
//! Quantities compare as exact decimals. Metadata compares by key and canonical JSON contents.
//! Each ordinary call gets a fresh transaction with a call hash and an exported block time set
//! after genesis. Dropping the uncommitted block isolates the next case.

#[path = "isi_conformance/contract.rs"]
mod contract;
#[path = "common/native_genesis.rs"]
mod native_genesis;
#[path = "isi_conformance/ownership.rs"]
mod ownership;
#[path = "isi_conformance/registrations.rs"]
mod registrations;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    num::NonZeroU64,
    path::PathBuf,
    str::FromStr,
};

use iroha_core::{
    smartcontracts::isi::triggers::set::SetReadOnly as _,
    state::{State, StateReadOnly as _, StateTransaction, World, WorldReadOnly},
    sumeragi::test_chain::TestChainConfig,
    tx::ValidationFail,
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    asset::{
        ASSET_TRANSFER_CONTROL_METADATA_KEY, AssetBalancePolicy, AssetDefinition,
        AssetDefinitionId, AssetId, AssetTransferAvailability, AssetTransferControlRecord,
        AssetTransferControlStoreV1, AssetTransferControlWindow, AssetTransferLimit, Mintable,
    },
    isi::{
        Burn, InstructionBox, Mint, RemoveAssetKeyValue, SetAssetHoldingLimit, SetAssetKeyValue,
        SetAssetTransferAvailability, SetAssetTransferBlacklist, SetAssetTransferControl, Transfer,
        error::{InstructionEvaluationError, InstructionExecutionError},
    },
    parameter::{CustomParameter, CustomParameterId, Parameter},
    permission::Permission,
    prelude::*,
    query::error::QueryExecutionFail,
    role::{Role, RoleId},
};
use iroha_executor_data_model::permission::{
    account::{CanModifyAccountMetadata, CanRegisterAccount},
    asset::{
        CanBurnAsset, CanBurnAssetWithDefinition, CanMintAssetToAccount,
        CanMintAssetWithDefinition, CanModifyAssetMetadata, CanModifyAssetMetadataWithDefinition,
        CanSetAssetHoldingLimit, CanSetAssetTransferAvailability, CanTransferAsset,
        CanTransferAssetWithDefinition,
    },
    asset_definition::CanModifyAssetDefinitionMetadata,
    domain::CanModifyDomainMetadata,
    nft::{CanModifyNftMetadata, CanRegisterNft, CanTransferNft},
    parameter::CanSetParameters,
    role::CanManageRoles,
    trigger::CanModifyTriggerMetadata,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, name::Name};
use iroha_primitives::{
    json::Json,
    numeric::{NumericSpec, Quantity},
};
use mv::storage::StorageReadOnly;
use norito::json::Value;

/// Vector files, relative to the repository root.
const VECTORS: &[&str] = &[
    "formal/lean/vectors/asset_numeric.json",
    "formal/lean/vectors/nft.json",
    "formal/lean/vectors/asset_metadata.json",
    "formal/lean/vectors/transfer_controls.json",
    "formal/lean/vectors/daily_limits.json",
    "formal/lean/vectors/account_lifecycle.json",
    "formal/lean/vectors/ownership_transfers.json",
    "formal/lean/vectors/domain_lifecycle.json",
    "formal/lean/vectors/nft_lifecycle.json",
    "formal/lean/vectors/definition_lifecycle.json",
    "formal/lean/vectors/permissions.json",
    "formal/lean/vectors/roles.json",
    "formal/lean/vectors/role_lifecycle.json",
    "formal/lean/vectors/contract_permissions.json",
    "formal/lean/vectors/nft_metadata.json",
    "formal/lean/vectors/account_metadata.json",
    "formal/lean/vectors/trigger_metadata.json",
    "formal/lean/vectors/domain_metadata.json",
    "formal/lean/vectors/definition_metadata.json",
];

fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn field<'v>(value: &'v Value, name: &str) -> &'v Value {
    value
        .as_object()
        .and_then(|object| object.get(name))
        .unwrap_or_else(|| panic!("vector field `{name}` is missing in {value:?}"))
}

fn number(value: &Value, name: &str) -> u64 {
    field(value, name)
        .as_u64()
        .unwrap_or_else(|| panic!("vector field `{name}` is not a number"))
}

fn text<'v>(value: &'v Value, name: &str) -> &'v str {
    field(value, name)
        .as_str()
        .unwrap_or_else(|| panic!("vector field `{name}` is not a string"))
}

fn items<'v>(value: &'v Value, name: &str) -> &'v [Value] {
    field(value, name)
        .as_array()
        .unwrap_or_else(|| panic!("vector field `{name}` is not an array"))
}

fn numbers(value: &Value, name: &str) -> Vec<u64> {
    items(value, name)
        .iter()
        .map(|item| item.as_u64().expect("vector identifier is a number"))
        .collect()
}

/// The account of model account `n`.
fn account(n: u64) -> AccountId {
    static IDS: [std::sync::OnceLock<AccountId>; 256] = [const { std::sync::OnceLock::new() }; 256];
    let seed = u8::try_from(n).expect("model account identifiers are small");
    IDS[usize::from(seed)]
        .get_or_init(|| {
            if seed == 201 {
                contract::subject()
            } else {
                AccountId::new(
                    KeyPair::from_seed(vec![0xC0, seed], Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                )
            }
        })
        .clone()
}

fn domain() -> DomainId {
    DomainId::try_new("conformance", "universal").expect("domain identifier")
}

fn model_domain(id: u64) -> DomainId {
    if id == 0 {
        domain()
    } else {
        DomainId::try_new(format!("domain{id}"), "universal").expect("model domain identifier")
    }
}

/// The definition of model definition `d`.
fn definition(d: u64) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(domain(), format!("d{d}").parse().expect("name"))
}

/// The role of model role `n`.
fn role(n: u64) -> RoleId {
    match n {
        90 => "MULTISIG_SIGNATORY".to_owned(),
        91 => "MULTISIG_SIGNATORY/test".to_owned(),
        _ => format!("r{n}"),
    }
    .parse()
    .expect("role id")
}

/// The NFT of model NFT `n` of domain 0.
fn nft(n: u64) -> NftId {
    NftId::new(domain(), format!("n{n}").parse().expect("name"))
}

fn quantity(value: &Value, name: &str) -> Quantity {
    Quantity::from_str(text(value, name)).expect("vector quantity is a canonical decimal")
}

/// The decimal a vector writes for a quantity: no trailing fractional zeros.
fn decimal(quantity: &Quantity) -> String {
    let written = quantity.to_string();
    if written.contains('.') {
        written
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        written
    }
}

fn mintable(name: &str) -> Mintable {
    match name {
        "infinitely" => Mintable::Infinitely,
        "once" => Mintable::Once,
        "not" => Mintable::Not,
        limited => {
            let tokens = limited
                .strip_prefix("limited:")
                .and_then(|tokens| tokens.parse().ok())
                .unwrap_or_else(|| panic!("unknown mintability `{name}`"));
            Mintable::limited_from_u32(tokens).expect("positive token budget")
        }
    }
}

/// The vector's name of a mintability.
fn mintable_name(mintable: Mintable) -> String {
    match mintable {
        Mintable::Infinitely => "infinitely".to_owned(),
        Mintable::Once => "once".to_owned(),
        Mintable::Not => "not".to_owned(),
        Mintable::Limited(tokens) => format!("limited:{}", u32::from(tokens)),
    }
}

fn permission(grant: &Value) -> Permission {
    let scope = numbers(grant, "scope");
    let asset = |at: usize| {
        assert_eq!(
            scope.len(),
            at + 2,
            "only global-scope asset tokens are mapped; a data space scope needs its own mapping"
        );
        AssetId::new(definition(scope[at + 1]), account(scope[at]))
    };
    match text(grant, "permission") {
        "CanSetAssetTransferDailyLimit" => {
            let [d, domain, space] = scope[..] else {
                panic!("daily-limit scope is [definition, account alias domain, data space]");
            };
            iroha_executor_data_model::permission::asset::CanSetAssetTransferDailyLimit {
                asset_definition: definition(d),
                account_domain: daily_alias_domain(domain),
                account_dataspace: iroha_model_base::topology::DataSpaceId::new(space),
            }
            .into()
        }
        "CanMintAssetWithDefinition" => CanMintAssetWithDefinition {
            asset_definition: definition(scope[0]),
        }
        .into(),
        "CanMintAssetToAccount" => CanMintAssetToAccount {
            asset_definition: definition(scope[0]),
            account: account(scope[1]),
        }
        .into(),
        "CanBurnAsset" => CanBurnAsset { asset: asset(0) }.into(),
        "CanBurnAssetWithDefinition" => CanBurnAssetWithDefinition {
            asset_definition: definition(scope[0]),
        }
        .into(),
        "CanTransferAsset" => CanTransferAsset { asset: asset(0) }.into(),
        "CanTransferAssetWithDefinition" => CanTransferAssetWithDefinition {
            asset_definition: definition(scope[0]),
        }
        .into(),
        "CanModifyAssetMetadata" => CanModifyAssetMetadata { asset: asset(0) }.into(),
        "CanModifyAssetMetadataWithDefinition" => CanModifyAssetMetadataWithDefinition {
            asset_definition: definition(scope[0]),
        }
        .into(),
        "CanSetAssetTransferAvailability" => CanSetAssetTransferAvailability {
            account: account(scope[0]),
            asset_definition: definition(scope[1]),
        }
        .into(),
        "CanSetAssetHoldingLimit" => CanSetAssetHoldingLimit {
            account: account(scope[0]),
            asset_definition: definition(scope[1]),
        }
        .into(),
        "CanUseContractPermission" => contract::token(&scope),
        "CanGrantSmartContractCodeManagement" => iroha_executor_data_model::permission::smart_contract::CanGrantSmartContractCodeManagement.into(),
        "CanManageSmartContractCode" => iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode.into(),
        "CanSetParameters" => CanSetParameters.into(),
        "CanManageRoles" => CanManageRoles.into(),
        "CanRegisterNft" => {
            assert_eq!(
                scope[0], 0,
                "the model's domain 0 is the conformance domain"
            );
            CanRegisterNft { domain: domain() }.into()
        }
        "CanModifyAccountMetadata" => CanModifyAccountMetadata { account: account(scope[0]) }.into(),
        "CanRegisterAccount" => CanRegisterAccount { domain: model_domain(scope[0]) }.into(),
        "CanModifyAssetDefinitionMetadata" => CanModifyAssetDefinitionMetadata {
            asset_definition: definition(scope[0]),
        }.into(),
        "CanModifyDomainMetadata" => CanModifyDomainMetadata { domain: model_domain(scope[0]) }.into(),
        "CanModifyTriggerMetadata" => CanModifyTriggerMetadata { trigger: registry_trigger(scope[0]) }.into(),
        "CanModifyNftMetadata" => {
            assert_eq!(scope[0], 0, "model NFTs live in domain 0");
            CanModifyNftMetadata { nft: nft(scope[1]) }.into()
        }
        "CanTransferNft" => {
            assert_eq!(scope[0], 0, "model NFTs live in domain 0");
            CanTransferNft { nft: nft(scope[1]) }.into()
        }
        other => registrations::permission(other, &scope).unwrap_or_else(|| panic!("no Rust permission for model permission `{other}`")),
    }
}

fn registry_trigger(id: u64) -> TriggerId {
    format!("t{id}").parse().expect("model trigger identifier")
}

fn registry_seed(setup: &Value, kind: &str, id: u64) -> Metadata {
    let mut metadata = Metadata::default();
    for entry in items(setup, "registry_metadata") {
        if text(entry, "kind") == kind && number(entry, "id") == id {
            metadata.insert(
                text(entry, "key").parse::<Name>().expect("metadata key"),
                text(entry, "value").parse::<Json>().expect("metadata JSON"),
            );
        }
    }
    metadata
}

/// Counted allowlists encode distinct canonical account identities at the typed codec boundary.
/// Both cardinality-boundary fixtures fit the default byte limit used by their vectors.
fn counted_allowlist(args: &Value, literal: &str) -> Option<Json> {
    let count = match literal {
        "<typed Kaigi relay allowlist of 500>" => 500,
        "<typed Kaigi relay allowlist of 501>" => 501,
        _ => return None,
    };
    assert_eq!(text(args, "kind"), "domain");
    assert_eq!(text(args, "key"), "kaigi_relay_allowlist");
    let mut list = iroha_data_model::kaigi::KaigiRelayAllowlist::default();
    for index in 0u16..count {
        let key = KeyPair::from_seed(index.to_be_bytes().to_vec(), Algorithm::Ed25519);
        assert!(
            list.allowed_relays
                .insert(AccountId::new(key.public_key().clone()))
        );
    }
    Some(Json::try_new(list).expect("valid relays fit one JSON document"))
}

/// The world of a vector's setup, after an authenticated genesis.
fn genesis_state(case: &Value, apply_genesis_call: bool) -> State {
    let setup = field(case, "setup");
    let genesis_case = registrations::in_genesis(field(case, "call"));
    let steward = account(0);
    let accounts = numbers(setup, "accounts")
        .into_iter()
        .filter(|&n| n != 201 || field(setup, "contract").is_null()) // Retained fixtures materialize their subject.
        .map(|n| {
            Account::new(account(n))
                .with_metadata(registry_seed(setup, "account", n))
                .build(&account(n))
        });
    let definitions = items(setup, "definitions").iter().map(|d| {
        let spec = match field(d, "scale").as_u64() {
            Some(scale) => NumericSpec::fractional(u32::try_from(scale).expect("scale")),
            None => NumericSpec::unconstrained(),
        };
        let id = number(d, "id");
        let mut built = AssetDefinition::new(
            definition(id),
            format!("d{id}"),
            spec,
            AssetBalancePolicy::Global,
            Some(domain()),
        )
        .build(&account(number(d, "owner")));
        *built.metadata_mut() = registry_seed(setup, "definition", id);
        built.set_mintable(mintable(text(d, "mintable")));
        built
    });
    let assets = items(setup, "balances").iter().map(|b| {
        Asset::new(
            AssetId::new(
                definition(number(b, "definition")),
                account(number(b, "account")),
            ),
            quantity(b, "quantity"),
        )
    });
    let nfts = items(setup, "nfts").iter().map(|n| {
        let id = number(n, "id");
        let mut content = Metadata::default();
        for field in items(setup, "nft_metadata")
            .iter()
            .filter(|field| number(field, "nft") == id)
        {
            let key: Name = text(field, "key").parse().expect("metadata key");
            let value: Json = text(field, "value")
                .parse()
                .expect("metadata value is JSON");
            content.insert(key, value);
        }
        Nft::new(nft(id), content).build(&account(number(n, "owner")))
    });
    let mut world = World::with_assets(
        [Domain::new(domain())
            .with_metadata(registry_seed(setup, "domain", 0))
            .build(&steward)],
        accounts,
        definitions,
        assets,
        nfts,
    );
    for grant in items(setup, "grants") {
        if registrations::genesis_supplies(case, grant) {
            continue;
        }
        let holder = account(number(grant, "account"));
        let mut held = world
            .account_permissions_mut_for_testing()
            .view()
            .get(&holder)
            .cloned()
            .unwrap_or_default();
        held.insert(permission(grant));
        world
            .account_permissions_mut_for_testing()
            .insert(holder, held);
    }
    let roles = items(setup, "roles");
    let triggers = items(setup, "triggers");
    if roles.is_empty() && triggers.is_empty() && !genesis_case {
        return native_genesis::certified_state(world);
    }
    let mut config = TestChainConfig::new(world, 0);
    for spec in triggers {
        let id = number(spec, "id");
        let owner = account(number(spec, "owner"));
        let filter = DataEventFilter::Account(AccountEventFilter::new().for_account(owner.clone()));
        let action = Action::new(
            Vec::<InstructionBox>::new(),
            Repeats::Indefinitely,
            owner,
            filter,
        )
        .expect("scoped data trigger")
        .with_metadata(registry_seed(setup, "trigger", id));
        config
            .genesis_instructions
            .push(Register::trigger(Trigger::new(registry_trigger(id), action)).into());
    }
    for spec in roles {
        let members = numbers(spec, "members");
        let (first, rest) = members.split_first().expect("a role has a member");
        let mut registered = Role::new(role(number(spec, "id")), account(*first));
        for granted in items(spec, "permissions")
            .iter()
            .filter(|p| text(p, "permission") != "CanUseContractPermission")
        {
            registered = registered.add_permission(permission(granted));
        }
        config
            .genesis_instructions
            .push(Register::role(registered).into());
        for member in rest {
            config
                .genesis_instructions
                .push(Grant::account_role(role(number(spec, "id")), account(*member)).into());
        }
    }
    if genesis_case {
        registrations::configure_genesis(&mut config, case, apply_genesis_call);
    }
    native_genesis::certified_state_with(config)
}

fn instruction(call: &Value) -> InstructionBox {
    let object = call.as_object().expect("call is an object");
    let (kind, args) = object.iter().next().expect("call names its instruction");
    if let Some(inst) =
        ownership::instruction(kind, args).or_else(|| registrations::instruction(kind, args))
    {
        return inst;
    }
    let name = |args: &Value| -> Name { text(args, "key").parse().expect("metadata key") };
    let holder = || account(number(args, "account"));
    let controlled = || definition(number(args, "definition"));
    let optional = |name: &str| {
        let value = field(args, name);
        (!value.is_null()).then(|| quantity(args, name))
    };
    match kind.as_str() {
        "set_transfer_availability" => {
            let available = |name: &str| {
                if field(args, name)
                    .as_bool()
                    .expect("availability is a boolean")
                {
                    AssetTransferAvailability::Enabled
                } else {
                    AssetTransferAvailability::Disabled
                }
            };
            return SetAssetTransferAvailability {
                account_id: holder(),
                asset_definition_id: controlled(),
                expected_revision: number(args, "expected_revision"),
                incoming: available("incoming"),
                outgoing: available("outgoing"),
                reason: field(args, "reason").as_str().map(ToOwned::to_owned),
            }
            .into();
        }
        "set_transfer_blacklist" => {
            return SetAssetTransferBlacklist {
                account_id: holder(),
                asset_definition_id: controlled(),
                blacklisted: field(args, "blacklisted").as_bool().expect("flag"),
            }
            .into();
        }
        "set_transfer_limits" => {
            let limits = items(args, "limits")
                .iter()
                .map(|limit| AssetTransferLimit {
                    window: match text(limit, "window") {
                        "day" => AssetTransferControlWindow::Day,
                        "week" => AssetTransferControlWindow::Week,
                        "month" => AssetTransferControlWindow::Month,
                        other => panic!("unknown window `{other}`"),
                    },
                    cap_amount: (!field(limit, "cap").is_null()).then(|| quantity(limit, "cap")),
                })
                .collect();
            return SetAssetTransferControl {
                account_id: holder(),
                asset_definition_id: controlled(),
                limits,
            }
            .into();
        }
        "registry_metadata" => {
            let id = number(args, "id");
            let key = name(args);
            let value = field(args, "value").as_str().map(|v| {
                counted_allowlist(args, v)
                    .unwrap_or_else(|| v.parse().expect("metadata value is JSON"))
            });
            return match (text(args, "kind"), value) {
                ("account", Some(v)) => SetKeyValue::account(account(id), key, v).into(),
                ("account", None) => RemoveKeyValue::account(account(id), key).into(),
                ("domain", Some(v)) => SetKeyValue::domain(model_domain(id), key, v).into(),
                ("domain", None) => RemoveKeyValue::domain(model_domain(id), key).into(),
                ("definition", Some(v)) => {
                    SetKeyValue::asset_definition(definition(id), key, v).into()
                }
                ("definition", None) => {
                    RemoveKeyValue::asset_definition(definition(id), key).into()
                }
                ("trigger", Some(v)) => SetKeyValue::trigger(registry_trigger(id), key, v).into(),
                ("trigger", None) => RemoveKeyValue::trigger(registry_trigger(id), key).into(),
                (kind, _) => panic!("unknown metadata kind {kind}"),
            };
        }
        "set_nft_metadata" => {
            let value: Json = text(args, "value").parse().expect("metadata value is JSON");
            return SetKeyValue::nft(nft(number(args, "nft")), name(args), value).into();
        }
        "remove_nft_metadata" => {
            return RemoveKeyValue::nft(nft(number(args, "nft")), name(args)).into();
        }
        "register_role" => {
            let mut registered = Role::new(role(number(args, "role")), holder());
            for grant in items(args, "permissions") {
                registered = registered.add_permission(permission(grant));
            }
            return Register::role(registered).into();
        }
        "unregister_role" => return Unregister::role(role(number(args, "role"))).into(),
        "grant_role" => {
            return Grant::account_role(role(number(args, "role")), holder()).into();
        }
        "revoke_role" => {
            return Revoke::account_role(role(number(args, "role")), holder()).into();
        }
        "grant_permission" => {
            return Grant::account_permission(permission(args), holder()).into();
        }
        "revoke_permission" => {
            return Revoke::account_permission(permission(args), holder()).into();
        }
        "set_holding_limit" => {
            return SetAssetHoldingLimit {
                account_id: holder(),
                asset_definition_id: controlled(),
                holding_limit: optional("limit"),
            }
            .into();
        }
        _ => {}
    }
    match kind.as_str() {
        "set_asset_metadata" => {
            let asset = AssetId::new(
                definition(number(args, "definition")),
                account(number(args, "account")),
            );
            let value: Json = text(args, "value").parse().expect("metadata value is JSON");
            return SetAssetKeyValue::new(asset, name(args), value).into();
        }
        "remove_asset_metadata" => {
            let asset = AssetId::new(
                definition(number(args, "definition")),
                account(number(args, "account")),
            );
            return RemoveAssetKeyValue::new(asset, name(args)).into();
        }
        _ => {}
    }
    if kind == "transfer_nft" {
        return Transfer::nft(
            account(number(args, "account")),
            nft(number(args, "nft")),
            account(number(args, "destination")),
        )
        .into();
    }
    let asset = AssetId::new(
        definition(number(args, "definition")),
        account(number(args, "account")),
    );
    let amount = quantity(args, "quantity");
    match kind.as_str() {
        "mint" => Mint::asset_quantity(amount, asset).into(),
        "burn" => Burn::asset_quantity(amount, asset).into(),
        "transfer" => {
            Transfer::asset_quantity(asset, amount, account(number(args, "destination"))).into()
        }
        other => panic!("no Rust instruction for model call `{other}`"),
    }
}

/// The model `Err` class of an executor refusal.
fn class(error: &ValidationFail) -> String {
    use InstructionExecutionError as E;
    match error {
        ValidationFail::NotPermitted(_) => "unauthorized".to_owned(),
        ValidationFail::InstructionFailed(failure) => match failure {
            E::Find(_) | E::Query(QueryExecutionFail::Find(_)) => "not_found",
            E::Repetition(_) => "already_exists",
            E::Math(_) => "arithmetic",
            E::Evaluate(InstructionEvaluationError::Type(_)) => "spec",
            E::Evaluate(_) | E::Conversion(_) => "malformed",
            E::Mintability(_)
            | E::InvariantViolation(_)
            | E::AccountAdmission(_)
            | E::AssetTransferAdmission(_) => "policy",
            // The native metadata handlers use SmartContract for the JSON byte ceiling,
            // the governance allowlist cardinality cap and registration-only trigger state.
            // Other SmartContract refusals retain the unmapped invalid_parameter class.
            E::InvalidParameter(
                iroha_data_model::isi::error::InvalidParameterError::SmartContract(message),
            ) if message.starts_with("Payload too large for max_metadata_value_bytes: ")
                || message == "Kaigi relay allowlist exceeds the 500-entry limit"
                || (message.starts_with("Metadata key `")
                    && message.ends_with("` is reserved for trigger lifecycle management"))
                || message == "native progress declaration is registration-only" =>
            {
                "policy"
            }
            // A failed typed KaigiRelayAllowlist decode reports its original parser diagnostic.
            E::InvalidParameter(
                iroha_data_model::isi::error::InvalidParameterError::SmartContract(message),
            ) if message.starts_with("malformed Kaigi relay allowlist: ") => "malformed",
            E::InvalidParameter(_) => "invalid_parameter",
            E::Query(_) => "query",
            E::Runtime(_) => "closed",
        }
        .to_owned(),
        other => format!("unclassified: {other:?}"),
    }
}

/// The entries of a metadata row as `(key, JSON text)`, in key order.
fn entries(row: &Metadata) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = row
        .iter()
        .map(|(key, value)| (key.to_string(), value.get().clone()))
        .collect();
    entries.sort();
    entries
}

fn window_name(window: AssetTransferControlWindow) -> &'static str {
    match window {
        AssetTransferControlWindow::Day => "day",
        AssetTransferControlWindow::Week => "week",
        AssetTransferControlWindow::Month => "month",
    }
}

/// One stored transfer-control record, written as the vector writes it.
fn control_text(a: u64, record: &AssetTransferControlRecord, definitions: &[u64]) -> String {
    let d = definitions
        .iter()
        .find(|&&d| definition(d) == record.asset_definition_id)
        .map_or_else(
            || record.asset_definition_id.to_string(),
            ToString::to_string,
        );
    let enabled = |availability: AssetTransferAvailability| {
        matches!(availability, AssetTransferAvailability::Enabled)
    };
    let limits: Vec<String> = record
        .limits
        .iter()
        .map(|limit| {
            let cap = limit
                .cap_amount
                .as_ref()
                .map_or_else(|| "-".to_owned(), decimal);
            format!("{}:{cap}", window_name(limit.window))
        })
        .collect();
    let usages: Vec<String> = record
        .usages
        .iter()
        .map(|usage| {
            format!(
                "{}@{}:{}",
                window_name(usage.window),
                usage.bucket_start_ms,
                decimal(&usage.spent_amount)
            )
        })
        .collect();
    format!(
        "{a}/{d}:rev={},in={},out={},reason={},black={},hold={},limits=[{}],usages=[{}],updated={}",
        record.availability_revision,
        enabled(record.incoming_availability),
        enabled(record.outgoing_availability),
        record.availability_reason.as_deref().unwrap_or("-"),
        record.blacklisted,
        record
            .holding_limit
            .as_ref()
            .map_or_else(|| "-".to_owned(), decimal),
        limits.join(","),
        usages.join(","),
        record
            .updated_at_ms
            .map_or_else(|| "-".to_owned(), |at| at.to_string()),
    )
}

/// The transfer-control records stored on an account, written as the vector writes them.
fn controls(stx: &StateTransaction<'_, '_>, a: u64, definitions: &[u64]) -> Vec<String> {
    let id = account(a);
    let Ok(entry) = stx.world.account(&id) else {
        return Vec::new();
    };
    let key: Name = ASSET_TRANSFER_CONTROL_METADATA_KEY.parse().expect("key");
    let Some(raw) = entry.metadata().get(&key) else {
        return Vec::new();
    };
    match raw.try_into_any_norito::<AssetTransferControlStoreV1>() {
        // The model stores no store without records; the host refuses to read one.
        Ok(store) if store.controls.is_empty() => vec![format!("{a}: <empty store>")],
        Ok(store) => store
            .controls
            .iter()
            .map(|record| control_text(a, record, definitions))
            .collect(),
        Err(error) => vec![format!("{a}: undecodable {error}")],
    }
}

/// The role memberships of observed accounts, written as the vector writes them.
fn memberships(stx: &StateTransaction<'_, '_>, accounts: &[u64]) -> Vec<String> {
    let mut held = Vec::new();
    for &a in accounts {
        let id = account(a);
        held.extend(
            stx.world
                .account_roles_iter(&id)
                .map(|member_of| format!("{a}:{member_of}")),
        );
    }
    held.sort();
    held
}

/// The direct permissions of observed accounts, written the same way for both sides.
fn held(stx: &StateTransaction<'_, '_>, accounts: &[u64]) -> Vec<String> {
    let mut held = Vec::new();
    for &a in accounts {
        let id = account(a);
        if let Ok(permissions) = stx.world.account_permissions_iter(&id) {
            held.extend(
                permissions
                    .into_iter()
                    .map(|permission| format!("{a}:{permission:?}")),
            );
        }
    }
    held.sort();
    held
}

/// All metadata keys on every observed registry object, including unexpected inserted fields.
fn registry_observation(stx: &StateTransaction<'_, '_>, observed: &Value) -> Vec<String> {
    let mut fields = Vec::new();
    for target in items(observed, "registry_targets") {
        let id = number(target, "id");
        let kind = text(target, "kind");
        let values = match kind {
            "account" => stx
                .world
                .account(&account(id))
                .ok()
                .map(|a| entries(a.metadata())),
            "domain" => stx
                .world
                .domain(&model_domain(id))
                .ok()
                .map(|d| entries(d.metadata())),
            "definition" => stx
                .world
                .asset_definition(&definition(id))
                .ok()
                .map(|d| entries(d.metadata())),
            "trigger" => stx
                .world
                .triggers()
                .inspect_by_id(&registry_trigger(id), |action| entries(action.metadata())),
            _ => panic!("unknown registry object {kind}"),
        };
        for (k, v) in values.unwrap_or_default() {
            fields.push(format!("{kind}/{id}:{k}={v}"));
        }
    }
    fields
}

/// Observed balances, totals, accounts, NFT owners and metadata, written as the vector writes them.
fn observe(stx: &StateTransaction<'_, '_>, observed: &Value) -> String {
    let accounts = numbers(observed, "accounts");
    let definitions = numbers(observed, "definitions");
    let mut balances = Vec::new();
    let mut metadata = Vec::new();
    for &a in &accounts {
        for &d in &definitions {
            let id = AssetId::new(definition(d), account(a));
            if let Some(value) = stx.world.assets().get(&id) {
                balances.push(format!("{a}/{d}={}", decimal(value.as_ref())));
            }
            if let Some(row) = stx.world.asset_metadata().get(&id) {
                let row = entries(row);
                if row.is_empty() {
                    // The model stores no row without entries.
                    metadata.push(format!("{a}/{d}:<empty row>"));
                }
                for (key, value) in row {
                    metadata.push(format!("{a}/{d}:{key}={value}"));
                }
            }
        }
    }
    let supplies: Vec<String> = definitions
        .iter()
        .filter_map(|&d| {
            stx.world
                .asset_definition(&definition(d))
                .ok()
                .map(|found| {
                    format!(
                        "{d}={}/{}",
                        decimal(found.total_quantity()),
                        mintable_name(found.mintable())
                    )
                })
        })
        .collect();
    let present: Vec<String> = accounts
        .iter()
        .filter(|&&a| stx.world.account(&account(a)).is_ok())
        .map(ToString::to_string)
        .collect();
    let stored: Vec<String> = accounts
        .iter()
        .flat_map(|&a| controls(stx, a, &definitions))
        .collect();
    let lifecycle = registrations::observe(stx, observed);
    let ownership = ownership::observe(stx, observed);
    let registry = registry_observation(stx, observed);
    let active: Vec<_> = numbers(observed, "triggers")
        .into_iter()
        .filter(|&id| {
            stx.world
                .triggers()
                .active_data_trigger_ids()
                .get(&registry_trigger(id))
                .is_some()
        })
        .collect();
    let permissions = held(stx, &accounts);
    let roles = memberships(stx, &accounts);
    let role_definitions: Vec<_> = numbers(observed, "roles")
        .into_iter()
        .filter_map(|n| {
            stx.world
                .roles()
                .get(&role(n))
                .map(|r| (n, r.permissions().cloned().collect::<BTreeSet<_>>()))
        })
        .collect();
    let nft_fields: Vec<String> = numbers(observed, "nfts")
        .iter()
        .flat_map(|&n| {
            stx.world
                .nfts()
                .get(&nft(n))
                .map(|found| entries(&found.content))
                .unwrap_or_default()
                .into_iter()
                .map(move |(key, value)| format!("{n}:{key}={value}"))
        })
        .collect();
    let owners: Vec<String> = numbers(observed, "nfts")
        .iter()
        .filter_map(|&n| {
            stx.world.nfts().get(&nft(n)).map(|found| {
                let owner = accounts
                    .iter()
                    .find(|&&a| account(a) == found.owned_by)
                    .map_or_else(|| format!("{}", found.owned_by), ToString::to_string);
                format!("{n}:{owner}")
            })
        })
        .collect();
    format!(
        "accounts [{}] balances [{}] controls [{}] metadata [{}] nft metadata [{}] nfts [{}] \
         permissions [{}] roles [{}] role definitions {role_definitions:?} supplies [{}] registry [{}] active {active:?} {lifecycle} ownership {ownership:?}",
        present.join(" "),
        balances.join(" "),
        stored.join(" "),
        metadata.join(" "),
        nft_fields.join(" "),
        owners.join(" "),
        permissions.join(" "),
        roles.join(" "),
        supplies.join(" "),
        registry.join(" ")
    )
}

/// The model's outcome, written as [`observe`] writes the Rust one.
fn expected(ok: &Value) -> String {
    let registry: Vec<_> = items(ok, "registry_metadata")
        .iter()
        .map(|e| {
            let literal = text(e, "value");
            let typed = counted_allowlist(e, literal);
            let value = typed.as_ref().map_or(literal, |json| json.get().as_str());
            format!(
                "{}/{}:{}={value}",
                text(e, "kind"),
                number(e, "id"),
                text(e, "key")
            )
        })
        .collect();
    let lifecycle = registrations::expected(ok);
    let ownership: Vec<_> = items(ok, "ownership_rows")
        .iter()
        .map(|row| row.as_str().expect("ownership row"))
        .collect();
    let active = numbers(ok, "active_triggers");
    let present: Vec<String> = numbers(ok, "accounts")
        .iter()
        .map(ToString::to_string)
        .collect();
    let balances: Vec<String> = items(ok, "balances")
        .iter()
        .map(|b| {
            format!(
                "{}/{}={}",
                number(b, "account"),
                number(b, "definition"),
                text(b, "quantity")
            )
        })
        .collect();
    let supplies: Vec<String> = items(ok, "supplies")
        .iter()
        .map(|s| {
            format!(
                "{}={}/{}",
                number(s, "definition"),
                text(s, "quantity"),
                text(s, "mintable")
            )
        })
        .collect();
    let owners: Vec<String> = items(ok, "nfts")
        .iter()
        .map(|n| format!("{}:{}", number(n, "id"), number(n, "owner")))
        .collect();
    let metadata: Vec<String> = items(ok, "metadata")
        .iter()
        .map(|m| {
            format!(
                "{}/{}:{}={}",
                number(m, "account"),
                number(m, "definition"),
                text(m, "key"),
                text(m, "value")
            )
        })
        .collect();
    let stored: Vec<String> = items(ok, "controls")
        .iter()
        .map(|record| record.as_str().expect("control record text").to_owned())
        .collect();
    let mut permissions: Vec<String> = items(ok, "permissions")
        .iter()
        .map(|grant| format!("{}:{:?}", number(grant, "account"), permission(grant)))
        .collect();
    permissions.sort();
    let mut roles: Vec<String> = items(ok, "roles")
        .iter()
        .map(|member| {
            format!(
                "{}:{}",
                number(member, "account"),
                role(number(member, "role"))
            )
        })
        .collect();
    roles.sort();
    let role_definitions: Vec<_> = items(ok, "role_definitions")
        .iter()
        .map(|r| {
            (
                number(r, "id"),
                items(r, "permissions")
                    .iter()
                    .map(permission)
                    .collect::<BTreeSet<_>>(),
            )
        })
        .collect();
    let nft_fields: Vec<String> = items(ok, "nft_metadata")
        .iter()
        .map(|field| {
            format!(
                "{}:{}={}",
                number(field, "nft"),
                text(field, "key"),
                text(field, "value")
            )
        })
        .collect();
    format!(
        "accounts [{}] balances [{}] controls [{}] metadata [{}] nft metadata [{}] nfts [{}] \
         permissions [{}] roles [{}] role definitions {role_definitions:?} supplies [{}] registry [{}] active {active:?} {lifecycle} ownership {ownership:?}",
        present.join(" "),
        balances.join(" "),
        stored.join(" "),
        metadata.join(" "),
        nft_fields.join(" "),
        owners.join(" "),
        permissions.join(" "),
        roles.join(" "),
        supplies.join(" "),
        registry.join(" ")
    )
}

/// Every balance, definition total and asset metadata row of the world.
type Ledger = (
    BTreeMap<AssetId, Quantity>,
    BTreeMap<AssetDefinitionId, Quantity>,
    BTreeMap<AssetId, Vec<(String, String)>>,
);

fn ledger(stx: &StateTransaction<'_, '_>) -> Ledger {
    let balances = stx
        .world
        .assets()
        .iter()
        .map(|(id, value)| (id.clone(), value.as_ref().clone()))
        .collect();
    let supplies = stx
        .world
        .asset_definitions()
        .iter()
        .map(|(id, found)| (id.clone(), found.total_quantity().clone()))
        .collect();
    let metadata = stx
        .world
        .asset_metadata()
        .iter()
        .map(|(id, row)| (id.clone(), entries(row)))
        .collect();
    (balances, supplies, metadata)
}

/// Balances, totals and metadata rows that changed outside the observed accounts and definitions.
fn outside_frame(before: &Ledger, after: &Ledger, observed: &Value) -> Vec<String> {
    let accounts = numbers(observed, "accounts");
    let definitions: BTreeSet<AssetDefinitionId> = numbers(observed, "definitions")
        .into_iter()
        .map(definition)
        .collect();
    // The comparison observes the global balance of each observed account and definition only;
    // any other partition, a data space bucket included, is outside it.
    let seen: BTreeSet<AssetId> = accounts
        .iter()
        .flat_map(|&a| {
            definitions
                .iter()
                .map(move |d| AssetId::new(d.clone(), account(a)))
        })
        .collect();
    let mut changed = Vec::new();
    let keys: BTreeSet<&AssetId> = before.0.keys().chain(after.0.keys()).collect();
    for id in keys {
        if !seen.contains(id) && before.0.get(id) != after.0.get(id) {
            changed.push(format!("balance {id}"));
        }
    }
    let keys: BTreeSet<&AssetId> = before.2.keys().chain(after.2.keys()).collect();
    for id in keys {
        if !seen.contains(id) && before.2.get(id) != after.2.get(id) {
            changed.push(format!("metadata {id}"));
        }
    }
    let keys: BTreeSet<&AssetDefinitionId> = before.1.keys().chain(after.1.keys()).collect();
    for id in keys {
        if !definitions.contains(id) && before.1.get(id) != after.1.get(id) {
            changed.push(format!("total {id}"));
        }
    }
    changed
}

/// Project registry rows outside the model's observed identities. A stray insert, removal or
/// edit there must change this snapshot, even when the affected ID never appears in the case.
fn registry_frame(stx: &StateTransaction<'_, '_>, case: &Value) -> BTreeSet<String> {
    let observed = field(case, "observed");
    let accounts: BTreeSet<_> = numbers(observed, "accounts")
        .into_iter()
        .map(account)
        .collect();
    let domains: BTreeSet<_> = numbers(observed, "domains")
        .into_iter()
        .map(model_domain)
        .collect();
    let definitions: BTreeSet<_> = numbers(observed, "definitions")
        .into_iter()
        .map(definition)
        .collect();
    let roles: BTreeSet<_> = numbers(observed, "roles").into_iter().map(role).collect();
    let nfts: BTreeSet<_> = numbers(observed, "nfts").into_iter().map(nft).collect();
    let triggers: BTreeSet<_> = numbers(observed, "triggers")
        .into_iter()
        .map(registry_trigger)
        .collect();
    let w = &stx.world;
    let mut frame = BTreeSet::new();
    for (id, _) in w.accounts().iter().filter(|(id, _)| !accounts.contains(id)) {
        let account = w.account(id).expect("listed account");
        frame.insert(format!("account {id} {:?}", entries(account.metadata())));
    }
    for (id, permissions) in w
        .account_permissions()
        .iter()
        .filter(|(id, _)| !accounts.contains(id))
    {
        frame.insert(format!("grants {id} {permissions:?}"));
    }
    for (membership, ()) in w.account_roles().iter() {
        if !accounts.contains(&membership.account) {
            frame.insert(format!(
                "membership {} {}",
                membership.account, membership.id
            ));
        }
    }
    for (id, role) in w.roles().iter().filter(|(id, _)| !roles.contains(id)) {
        frame.insert(format!(
            "role {id} {:?}",
            role.permissions().collect::<BTreeSet<_>>()
        ));
    }
    for (id, row) in w.domains().iter().filter(|(id, _)| !domains.contains(id)) {
        frame.insert(format!(
            "domain {id} {} {:?}",
            row.owned_by(),
            entries(row.metadata())
        ));
    }
    for (id, row) in w
        .asset_definitions()
        .iter()
        .filter(|(id, _)| !definitions.contains(id))
    {
        frame.insert(format!(
            "definition {id} {} {:?} {:?}",
            row.owned_by(),
            row.mintable(),
            entries(row.metadata())
        ));
    }
    for (id, row) in w.nfts().iter().filter(|(id, _)| !nfts.contains(*id)) {
        frame.insert(format!(
            "nft {id} {} {:?}",
            row.owned_by,
            entries(&row.content)
        ));
    }
    for id in w.triggers().ids_iter().filter(|id| !triggers.contains(id)) {
        let metadata = w
            .triggers()
            .inspect_by_id(id, |action| entries(action.metadata()));
        frame.insert(format!("trigger {id} {metadata:?}"));
    }
    for id in w
        .triggers()
        .active_trigger_ids_iter()
        .filter(|id| !triggers.contains(id))
    {
        frame.insert(format!("active trigger {id}"));
    }
    let call = field(case, "call").as_object().expect("boxed instruction");
    if call.contains_key("registry_metadata") || call.contains_key("set_transfer_limits") {
        let target = call
            .get("set_transfer_limits")
            .map(|args| account(number(args, "account")));
        for (id, row) in w.accounts().iter() {
            frame.insert(format!("primary label {id} {:?}", row.label()));
            if let Some(target) = &target {
                let mut fields = entries(row.metadata());
                if id == target {
                    // The typed controls observation compares this complete record separately.
                    fields.retain(|(key, _)| key != ASSET_TRANSFER_CONTROL_METADATA_KEY);
                }
                frame.insert(format!("ordinary account metadata {id} {fields:?}"));
            }
        }
        for (alias, owner) in w.account_aliases().iter() {
            frame.insert(format!("alias {alias:?} {owner}"));
        }
        for (owner, aliases) in w.account_aliases_by_account().iter() {
            frame.insert(format!("reverse aliases {owner} {aliases:?}"));
        }
        for (alias, record) in w.account_rekey_records().iter() {
            frame.insert(format!("rekey {alias:?} {record:?}"));
        }
        for (key, bytes) in w.smart_contract_state().iter() {
            if key.as_ref().starts_with("sns/records/") || key.as_ref().starts_with("retail_fee_") {
                frame.insert(format!("protected state {key} {}", hex::encode(bytes)));
            }
        }
    }
    frame
}

fn ordinary_header(state: &State, case: &Value) -> iroha_data_model::block::BlockHeader {
    let block_time = number(case, "block_time_ms");
    let genesis_time = state
        .view()
        .latest_block_creation_time()
        .expect("read genesis")
        .expect("signed genesis exists");
    assert!(std::time::Duration::from_millis(block_time) > genesis_time);
    iroha_data_model::block::BlockHeader::new(
        NonZeroU64::new(2).expect("non-zero height"),
        state.view().latest_block_hash(),
        None,
        block_time,
        0,
    )
}

fn daily_alias_domain(id: u64) -> iroha_data_model::account::rekey::AccountAliasDomain {
    iroha_data_model::account::rekey::AccountAliasDomain::new(model_domain(id).name().clone())
}

/// Seed each independently observed input to the strict SNS binding lookup. The default
/// configuration supplies the universal data space. The ordinary block runs at the exported ordinary block time.
fn seed_daily_aliases(stx: &mut StateTransaction<'_, '_>, setup: &Value) {
    use iroha_data_model::{
        account::{
            AccountAddress,
            rekey::{AccountAlias, AccountRekeyRecord},
        },
        sns::{NameControllerV1, NameRecordV1},
    };
    use iroha_model_base::topology::DataSpaceId;
    use norito::codec::Encode;

    for row in items(setup, "daily_aliases") {
        let id = number(row, "account");
        let alias = AccountAlias::new(
            format!("user{id}").parse().expect("alias label"),
            field(row, "domain").as_u64().map(daily_alias_domain),
            DataSpaceId::new(number(row, "space")),
        );
        stx.world
            .account_mut(&account(id))
            .expect("label target")
            .set_label(Some(alias.clone()));
        if let Some(owner) = field(row, "index_owner").as_u64().map(account) {
            stx.world
                .account_aliases_mut_for_testing()
                .insert(alias.clone(), owner.clone());
            let reverse = stx.world.account_aliases_by_account_mut_for_testing();
            let mut labels = reverse.get(&owner).cloned().unwrap_or_default();
            labels.insert(alias.clone());
            reverse.insert(owner, labels);
        }
        if let Some(owner) = field(row, "rekey_owner").as_u64().map(account) {
            stx.world
                .replace_account_rekey_record_for_testing(AccountRekeyRecord::new(
                    alias.clone(),
                    owner,
                ));
        }
        if let Some(owner) = field(row, "lease_owner").as_u64().map(account) {
            let selector = iroha_core::sns::active_account_alias_selector(
                &stx.world,
                &stx.nexus.dataspace_catalog,
                &alias,
                stx.block_unix_timestamp_ms(),
            )
            .expect("leased label has a data space in the catalog");
            let address = AccountAddress::from_account_id(&owner).expect("lease owner address");
            let expires = number(row, "expires_ms");
            let record = NameRecordV1::new(
                selector.clone(),
                owner,
                vec![NameControllerV1::account(&address)],
                0,
                0,
                expires,
                expires,
                expires,
                Metadata::default(),
            );
            stx.world.smart_contract_state_mut_for_testing().insert(
                iroha_core::sns::record_storage_key(&selector),
                record.encode(),
            );
        }
    }
}

/// Run one vector; `None` when Rust agrees with the model.
fn disagreement(state: &State, case: &Value) -> Option<String> {
    let genesis_case = registrations::in_genesis(field(case, "call"));
    let observed = field(case, "observed");
    let genesis_frame = genesis_case.then(|| {
        let control = genesis_state(case, false);
        let mut block = control.block(ordinary_header(&control, case));
        let stx = block.transaction_for_fastpq_testing(Hash::new(b"isi conformance call"));
        registrations::check_control_grants(&stx, case);
        (ledger(&stx), registry_frame(&stx, case))
    });
    let mut block = state.block(ordinary_header(state, case));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"isi conformance call"));
    seed_daily_aliases(&mut stx, field(case, "setup"));
    if let Some(limit) = field(field(case, "setup"), "metadata_limit").as_u64() {
        let id = CustomParameterId::from_str("max_metadata_value_bytes").expect("parameter id");
        stx.world
            .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                id,
                Json::new(limit),
            )))
            .expect("set the vector's metadata byte bound");
    }
    for entry in items(field(case, "setup"), "metadata") {
        let id = AssetId::new(
            definition(number(entry, "definition")),
            account(number(entry, "account")),
        );
        let key: Name = text(entry, "key").parse().expect("metadata key");
        let value: Json = text(entry, "value")
            .parse()
            .expect("metadata value is JSON");
        stx.world
            .asset_metadata_mut_or_default(&id)
            .expect("metadata belongs to a listed balance")
            .insert(key, value);
    }
    contract::seed(&mut stx, field(case, "setup"));
    ownership::seed(&mut stx, field(case, "setup"));
    let authority = account(number(case, "authority"));
    let executor = stx.world.executor().clone();
    let (before, outside) =
        genesis_frame.unwrap_or_else(|| (ledger(&stx), registry_frame(&stx, case)));
    let result = if genesis_case {
        // This call already succeeded as part of authenticated genesis.
        Ok(())
    } else {
        executor.execute_instruction(&mut stx, &authority, &instruction(field(case, "call")))
    };
    let outcome = field(case, "outcome");
    let (model, rust) = match (outcome.as_object().and_then(|o| o.get("ok")), result) {
        (Some(ok), Ok(())) => {
            let mut stray = outside_frame(&before, &ledger(&stx), observed);
            stray.extend(
                outside
                    .symmetric_difference(&registry_frame(&stx, case))
                    .cloned(),
            );
            let rust = if stray.is_empty() {
                observe(&stx, observed)
            } else {
                format!("changed outside the observed keys: {}", stray.join(", "))
            };
            (expected(ok), rust)
        }
        (Some(ok), Err(error)) => (
            expected(ok),
            format!("refused {} ({error:?})", class(&error)),
        ),
        (None, Ok(())) => (
            format!("refused {}", text(outcome, "err")),
            format!("ok {}", observe(&stx, observed)),
        ),
        (None, Err(error)) => {
            let actual = class(&error);
            let wanted = text(outcome, "err");
            if actual == wanted {
                return None;
            }
            (
                format!("refused {wanted}"),
                format!("refused {actual} ({error:?})"),
            )
        }
    };
    (model != rust).then(|| format!("{}\n  model: {model}\n  rust:  {rust}", text(case, "name")))
}

/// Group cases by signed genesis inputs. Each excluded field is seeded in the case transaction.
fn genesis_group(case: &Value) -> String {
    if registrations::in_genesis(field(case, "call")) {
        return format!("genesis call {}", text(case, "name"));
    }
    let mut setup = field(case, "setup").clone();
    let fields = setup.as_object_mut().expect("setup object");
    for field in [
        "daily_aliases",
        "metadata_limit",
        "metadata",
        "ownership_generations",
    ] {
        fields.remove(field);
    }
    norito::json::to_json(&setup).expect("canonical setup")
}

#[test]
fn handlers_agree_with_their_models() {
    let mut names = BTreeSet::new();
    let mut groups = BTreeMap::<String, Vec<Value>>::new();
    for file in VECTORS {
        let path = repository_root().join(file);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let vectors: Value = norito::json::from_str(&source).expect("vectors parse as JSON");
        assert_eq!(text(&vectors, "schema"), "iroha.isi_conformance.v1");
        for case in items(&vectors, "cases") {
            assert!(
                names.insert(text(case, "name").to_owned()),
                "duplicate vector name"
            );
            groups
                .entry(genesis_group(case))
                .or_default()
                .push(case.clone());
        }
    }
    assert!(!names.is_empty(), "no conformance vectors");
    let mut report = String::new();
    for cases in groups.values() {
        let result = std::panic::catch_unwind(|| {
            let state = genesis_state(&cases[0], true);
            let mut differences = String::new();
            for case in cases {
                // Each invocation drops both its transaction and its uncommitted block.
                if let Some(difference) = disagreement(&state, case) {
                    eprintln!("{difference}");
                    writeln!(differences, "{difference}").expect("write report");
                }
            }
            differences
        });
        match result {
            Ok(differences) => report.push_str(&differences),
            Err(cause) => {
                let message = cause
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| cause.downcast_ref::<&str>().copied())
                    .unwrap_or("panic");
                let labels: Vec<_> = cases.iter().map(|case| text(case, "name")).collect();
                writeln!(report, "fixture panic for group {labels:?}: {message}")
                    .expect("write report");
            }
        }
    }
    assert!(
        report.is_empty(),
        "handlers disagree with their models:\n{report}"
    );
    println!(
        "{} conformance vectors agreed across {} signed genesis setups",
        names.len(),
        groups.len()
    );
}
