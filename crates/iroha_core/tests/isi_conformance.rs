//! Conformance of the Rust instruction handlers to their Lean models.
//!
//! `formal/lean/vectors/*.json` holds concrete runs of registered instruction models (see
//! `formal/lean/Conformance/Vector.lean`): a small world, one instruction and the outcome the model
//! computes. This test builds the same world in a `State` after an authenticated genesis, executes
//! the instruction through the executor as its authority and compares the outcome: the refusal
//! class, or every observed balance, definition total, account, NFT owner, asset metadata entry,
//! NFT metadata entry, transfer-control record, direct permission and role membership
//! afterwards.
//!
//! The correspondence between the two worlds is this file's responsibility:
//! - model account `n` is the Ed25519 account of seed `[0xC0, n]`; model definition `d` is
//!   `d<d>` and NFT `n` of model domain 0 is `n<n>`, both in the domain `conformance`, which
//!   account 0 owns;
//! - a quantity is the exact decimal the vector writes, compared after removing trailing zeros; a
//!   metadata value is the JSON text the vector writes, seeded through the world's metadata writer
//!   before the instruction runs;
//! - a refusal is classified by [`class`], the table that maps executor errors to the model's
//!   `Err` classes;
//! - model role `n` is the role `r<n>`; roles and their memberships are registered and granted by
//!   the signed genesis, the only public way to seed membership;
//! - the instruction runs in a transaction with a call hash, as the model's world has one.
//!
//! After a success the test also checks the frame: no balance, definition total or metadata row
//! outside the observed accounts and definitions changed. The vector's observed set contains every key the
//! model's run touches, so together the two comparisons cover the whole balance and supply tables.
//!
//! A vector checks one input. Agreement says nothing about other worlds or instructions.

#[path = "common/native_genesis.rs"]
mod native_genesis;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    num::NonZeroU64,
    path::PathBuf,
    str::FromStr,
};

use iroha_core::{
    state::{State, StateTransaction, World, WorldReadOnly},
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
    permission::Permission,
    prelude::*,
    query::error::QueryExecutionFail,
    role::{Role, RoleId},
};
use iroha_executor_data_model::permission::{
    asset::{
        CanBurnAsset, CanBurnAssetWithDefinition, CanMintAssetToAccount,
        CanMintAssetWithDefinition, CanModifyAssetMetadata, CanModifyAssetMetadataWithDefinition,
        CanSetAssetHoldingLimit, CanSetAssetTransferAvailability, CanTransferAsset,
        CanTransferAssetWithDefinition,
    },
    nft::{CanModifyNftMetadata, CanRegisterNft, CanTransferNft},
    parameter::CanSetParameters,
    role::CanManageRoles,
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
    "formal/lean/vectors/permissions.json",
    "formal/lean/vectors/roles.json",
    "formal/lean/vectors/nft_metadata.json",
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
    let seed = u8::try_from(n).expect("model account identifiers are small");
    AccountId::new(
        KeyPair::from_seed(vec![0xC0, seed], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn domain() -> DomainId {
    DomainId::try_new("conformance", "universal").expect("domain identifier")
}

/// The definition of model definition `d`.
fn definition(d: u64) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(domain(), format!("d{d}").parse().expect("name"))
}

/// The role of model role `n`.
fn role(n: u64) -> RoleId {
    format!("r{n}").parse().expect("role id")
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
        "CanSetParameters" => CanSetParameters.into(),
        "CanManageRoles" => CanManageRoles.into(),
        "CanRegisterNft" => {
            assert_eq!(
                scope[0], 0,
                "the model's domain 0 is the conformance domain"
            );
            CanRegisterNft { domain: domain() }.into()
        }
        "CanModifyNftMetadata" => {
            assert_eq!(scope[0], 0, "model NFTs live in domain 0");
            CanModifyNftMetadata { nft: nft(scope[1]) }.into()
        }
        "CanTransferNft" => {
            assert_eq!(scope[0], 0, "model NFTs live in domain 0");
            CanTransferNft { nft: nft(scope[1]) }.into()
        }
        other => panic!("no Rust permission for model permission `{other}`"),
    }
}

/// The world of a vector's setup, after an authenticated genesis.
fn state(setup: &Value) -> State {
    let steward = account(0);
    let accounts = numbers(setup, "accounts")
        .into_iter()
        .map(|n| Account::new(account(n)).build(&account(n)));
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
        [Domain::new(domain()).build(&steward)],
        accounts,
        definitions,
        assets,
        nfts,
    );
    for grant in items(setup, "grants") {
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
    if roles.is_empty() {
        return native_genesis::certified_state(world);
    }
    let mut config = TestChainConfig::new(world, 0);
    for spec in roles {
        let members = numbers(spec, "members");
        let (first, rest) = members.split_first().expect("a role has a member");
        let mut registered = Role::new(role(number(spec, "id")), account(*first));
        for granted in items(spec, "permissions") {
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
    native_genesis::certified_state_with(config)
}

fn instruction(call: &Value) -> InstructionBox {
    let object = call.as_object().expect("call is an object");
    let (kind, args) = object.iter().next().expect("call names its instruction");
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
        "set_nft_metadata" => {
            let value: Json = text(args, "value").parse().expect("metadata value is JSON");
            return SetKeyValue::nft(nft(number(args, "nft")), name(args), value).into();
        }
        "remove_nft_metadata" => {
            return RemoveKeyValue::nft(nft(number(args, "nft")), name(args)).into();
        }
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
    let permissions = held(stx, &accounts);
    let roles = memberships(stx, &accounts);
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
         permissions [{}] roles [{}] supplies [{}]",
        present.join(" "),
        balances.join(" "),
        stored.join(" "),
        metadata.join(" "),
        nft_fields.join(" "),
        owners.join(" "),
        permissions.join(" "),
        roles.join(" "),
        supplies.join(" ")
    )
}

/// The model's outcome, written as [`observe`] writes the Rust one.
fn expected(ok: &Value) -> String {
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
         permissions [{}] roles [{}] supplies [{}]",
        present.join(" "),
        balances.join(" "),
        stored.join(" "),
        metadata.join(" "),
        nft_fields.join(" "),
        owners.join(" "),
        permissions.join(" "),
        roles.join(" "),
        supplies.join(" ")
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

fn ordinary_header(state: &State) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        NonZeroU64::new(2).expect("non-zero height"),
        state.view().latest_block_hash(),
        None,
        2,
        0,
    )
}

/// Run one vector; `None` when Rust agrees with the model.
fn disagreement(case: &Value) -> Option<String> {
    let state = state(field(case, "setup"));
    let mut block = state.block(ordinary_header(&state));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"isi conformance call"));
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
    let authority = account(number(case, "authority"));
    let observed = field(case, "observed");
    let executor = stx.world.executor().clone();
    let before = ledger(&stx);
    let result =
        executor.execute_instruction(&mut stx, &authority, &instruction(field(case, "call")));
    let outcome = field(case, "outcome");
    let (model, rust) = match (outcome.as_object().and_then(|o| o.get("ok")), result) {
        (Some(ok), Ok(())) => {
            let stray = outside_frame(&before, &ledger(&stx), observed);
            let rust = if stray.is_empty() {
                observe(&stx, observed)
            } else {
                format!("changed outside the observed keys: {}", stray.join(", "))
            };
            (expected(ok), rust)
        }
        (Some(ok), Err(error)) => (expected(ok), format!("refused {} ({error})", class(&error))),
        (None, Ok(())) => (
            format!("refused {}", text(outcome, "err")),
            format!("ok {}", observe(&stx, observed)),
        ),
        (None, Err(error)) => (
            format!("refused {}", text(outcome, "err")),
            format!("refused {} ({error})", class(&error)),
        ),
    };
    let agree = model == rust || rust.starts_with(&format!("{model} ("));
    (!agree).then(|| format!("{}\n  model: {model}\n  rust:  {rust}", text(case, "name")))
}

#[test]
fn handlers_agree_with_their_models() {
    let mut names = BTreeSet::new();
    let mut report = String::new();
    let mut total = 0;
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
            total += 1;
            if let Some(difference) = disagreement(case) {
                writeln!(report, "{difference}").expect("write report");
            }
        }
    }
    assert!(total > 0, "no conformance vectors");
    assert!(
        report.is_empty(),
        "handlers disagree with their models:\n{report}"
    );
}
