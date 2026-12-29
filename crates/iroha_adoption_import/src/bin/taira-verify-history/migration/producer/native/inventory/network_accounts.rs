//! The accounts of the network itself, derived from the old State a second time.
//!
//! Nobody has a key for such an account: a contract, the custody of an escrow, the escrow of a
//! bridge route. The old release gave each of them the address of a key that cannot sign. This
//! release gives them an ID by a rule of their own, so the published rule for keys is wrong here.
//!
//! The converter derives them too, with its own list. Nothing of its code is used, so a mistake
//! in one of the two lists makes the comparison refuse. An account that the converter wrongly
//! takes for one of the network is not found here and refuses as well.
//!
//! The list of fixed accounts belongs to the original Taira network. An account of the list has
//! its ID whether or not anybody registered it, because a row can name it in both cases.

use super::{
    super::genesis_escrow_seed, IDENTITIES, Parts, Refusal, TAIRA_DISCRIMINANT, source::images,
};
use iroha_adoption_import::{
    decode_retired_literal,
    predecessor::{predecessor_contract_subject_key, predecessor_non_signing_key},
    rekey_controller_id, retired_controller, retired_ed25519_id, retired_literal,
};
use iroha_core::smartcontracts::isi::{
    escrow::escrow_custody_account_id, nft_custody::nft_custody_account_v1,
    vpn::vpn_lease_custody_account_id,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::{AccountController, AccountId, ProtocolDomain, protocol_domains},
    asset::AssetDefinitionId,
    bond::bond_vault_account_id,
    escrow::EscrowId,
    game::game_custody_account_v1,
    nft::NftId,
    nft_market::NftCustodyPurposeV1,
    smart_contract::ContractAddress,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use norito::json::{self, JsonDeserialize, JsonKeyCodec as _, Value};
use std::collections::BTreeMap;

/// Profiles of the old release. Each has one account for fees and stakes, and one for each role.
const PROFILES: [&str; 3] = ["sora-nexus-v1", "sora-nexus-v1-qual", "iroha-dev-v1"];
const PROFILE_ROLES: [&str; 7] = [
    "gov.citizenship_escrow_account",
    "gov.bond_escrow_account",
    "gov.slash_receiver_account",
    "gov.viral_incentive_pool_account",
    "gov.viral_escrow_account",
    "gov.sorafs_pin_fee_treasury_account",
    "network.soranet_vpn.operator_account_id",
];
/// The bridge routes of Taira. All of them move the asset with the short name `xor`.
const ROUTES: [&str; 4] = [
    "taira_eth_xor",
    "taira_bsc_xor",
    "taira_ton_xor",
    "taira_ton_testnet_xor",
];

/// Old address and new ID.
#[derive(Default)]
struct Found(BTreeMap<String, AccountId>);

impl Found {
    /// One address never gets two IDs.
    fn add(&mut self, old: String, new: AccountId) -> Option<()> {
        let known = self.0.entry(old).or_insert_with(|| new.clone());
        (*known == new).then_some(())
    }

    /// An account whose old address and new ID come from the same fields.
    fn fixed(&mut self, domain: ProtocolDomain, fields: &[&[u8]]) -> Option<()> {
        self.add(
            address(domain, fields)?,
            AccountId::protocol(domain, fields),
        )
    }
}

fn literal(key: &[u8; 32]) -> Option<String> {
    retired_literal(&retired_ed25519_id(key), TAIRA_DISCRIMINANT).ok()
}

/// The old address of an account that nobody can sign for.
fn address(domain: ProtocolDomain, fields: &[&[u8]]) -> Option<String> {
    literal(&predecessor_non_signing_key(domain.as_bytes(), fields))
}

/// The accounts that follow from names of the network.
fn constants(found: &mut Found) -> Option<()> {
    for profile in PROFILES.map(str::as_bytes) {
        found.fixed(protocol_domains::PROFILE_PROTOCOL_CUSTODY, &[profile])?;
        for role in PROFILE_ROLES {
            let fields = [profile, role.as_bytes()];
            found.fixed(protocol_domains::PROFILE_KEYLESS_ROLE, &fields)?;
        }
    }
    for route in ROUTES {
        let fields: [&[u8]; 3] = [&TAIRA_NETWORK_ID_V1, route.as_bytes(), b"xor"];
        found.fixed(protocol_domains::SCCP_ROUTE_ESCROW, &fields)?;
    }
    found.fixed(
        protocol_domains::NATIVE_AMX_CUSTODY,
        &[&TAIRA_NETWORK_ID_V1],
    )
}

/// The old address and the new ID of every account that belongs to the network by its name alone.
/// A row can name one that nobody registered.
pub(in crate::migration::producer::native) fn fixed() -> Option<BTreeMap<String, String>> {
    let mut found = Found::default();
    constants(&mut found)?;
    let texts = found.0.into_iter().map(|(old, id)| (old, id.to_string()));
    Some(texts.collect())
}

/// The rows of a table after A, and those that A changed as they were before A.
fn rows(world: &Parts<'_>, table: &'static str) -> Result<Vec<(String, Value)>, Refusal> {
    let [now, undo] = images(world, table)?;
    let mut rows: Vec<_> = now.into_iter().collect();
    for (key, prior) in undo {
        match prior {
            // A added the row, so it is in the first image.
            Value::Null => {}
            Value::Object(mut prior) if prior.len() == 1 => {
                rows.push((
                    key,
                    prior.remove("value").ok_or_else(|| Refusal::form(table))?,
                ));
            }
            _ => return Err(Refusal::form(table)),
        }
    }
    Ok(rows)
}

/// The account of every contract. It follows from the address of the contract alone, and the row
/// must name the same account.
fn contracts(world: &Parts<'_>, found: &mut Found) -> Result<(), Refusal> {
    const TABLE: &str = "contract_subject_bindings";
    for (contract, row) in rows(world, TABLE)? {
        let account = || {
            let contract: ContractAddress = contract.parse().ok()?;
            let old = literal(&predecessor_contract_subject_key(&contract))?;
            let named = row.get("subject")?.as_str()?;
            (named == old).then(|| (old, contract.subject_id()))
        };
        account()
            .and_then(|(old, new)| found.add(old, new))
            .ok_or(Refusal::form(TABLE))?;
    }
    Ok(())
}

fn member<T: JsonDeserialize>(row: &Value, name: &str) -> Option<T> {
    json::from_value(row.get(name)?.clone()).ok()
}

/// A table whose rows own an account, the member with its old address, and the ID that this
/// release gives it for the key and the row.
type Holder = (
    &'static str,
    &'static str,
    fn(&str, &Value) -> Option<AccountId>,
);

const HOLDERS: [Holder; 5] = [
    ("asset_escrows", "custody", |key, row| {
        let escrow = EscrowId::new(Hash::decode_json_key(key).ok()?);
        let asset: AssetDefinitionId = member(row, "asset_definition")?;
        Some(escrow_custody_account_id(&taira(), &escrow, &asset))
    }),
    ("vpn_leases", "custody_account_id", |key, row| {
        let lease = <[u8; 32]>::decode_json_key(key).ok()?;
        let asset: AssetDefinitionId = member(row, "asset_definition")?;
        Some(vpn_lease_custody_account_id(&taira(), &lease, &asset))
    }),
    ("bonds", "vault", |key, _| {
        let bond = AssetDefinitionId::decode_json_key(key).ok()?;
        Some(bond_vault_account_id(&bond))
    }),
    ("game_sessions", "custody", |key, row| {
        let session = Hash::decode_json_key(key).ok()?;
        let network: NetworkId = member(row, "network_id")?;
        let asset: AssetDefinitionId = member(row, "asset_definition")?;
        Some(game_custody_account_v1(&network, &session, &asset))
    }),
    ("nft_custody_records", "custody", |_, row| {
        let network: NetworkId = member(row, "network_id")?;
        let reservation: Hash = member(row, "reservation_id")?;
        let purpose: NftCustodyPurposeV1 = member(row, "purpose")?;
        let nft: NftId = member(row, "nft_id")?;
        Some(nft_custody_account_v1(
            &network,
            &reservation,
            purpose,
            &nft,
        ))
    }),
];

fn taira() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_NETWORK_ID_V1,
    )))
}

/// The accounts that hold money or tokens for an open row. The old address stands in the row.
fn holders(world: &Parts<'_>, found: &mut Found) -> Result<(), Refusal> {
    for (table, account, id) in HOLDERS {
        for (key, row) in rows(world, table)? {
            let old: Option<String> = member(&row, account);
            old.zip(id(&key, &row))
                .and_then(|(old, new)| found.add(old, new))
                .ok_or_else(|| Refusal::form(table))?;
        }
    }
    Ok(())
}

/// The account ID of the old release as a canonical frame holds it.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
pub(super) struct OldAccount(pub(super) AccountController);

impl norito::SerializePayload for OldAccount {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, writer)
    }
}

/// The two reserve accounts of an operator. They commit to the frame of the operator's account,
/// which has another form in this release. Only the registered ones count, because every account
/// would have two.
fn reserves(accounts: &BTreeMap<String, String>, found: &mut Found) -> Option<()> {
    for operator in accounts.keys() {
        if found.0.contains_key(operator) {
            continue;
        }
        let retired = decode_retired_literal(operator, TAIRA_DISCRIMINANT).ok()?;
        let controller = OldAccount(retired_controller(&retired).ok()?);
        let id = AccountId::from_id_bytes(rekey_controller_id(&retired).ok()?);
        let before = norito::encode_canonical(&controller).ok()?;
        let after = norito::encode_canonical(&id).ok()?;
        for domain in [
            protocol_domains::LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY,
            protocol_domains::LOCALNET_STREAM_TOKEN_RESERVE_TREASURY,
        ] {
            let reserve = address(domain, &[&before])?;
            if accounts.contains_key(&reserve) {
                found.add(reserve, AccountId::protocol(domain, &[&after]))?;
            }
        }
    }
    Some(())
}

/// The old address and the new ID of every account of the network that the old State can name.
///
/// `accounts` are the accounts of the old State. Their text depends on the network of the
/// thread, so the caller has entered Taira's.
pub(super) fn derive(
    world: &Parts<'_>,
    accounts: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, Refusal> {
    let differs = || Refusal::new(IDENTITIES, "accounts");
    let mut found = Found::default();
    constants(&mut found).ok_or_else(differs)?;

    // The genesis names its author in the seed of the gas account. This program reads the seed
    // with the converter's function. A wrong seed gives an address that is no account.
    let seed = genesis_escrow_seed().map_err(|_| differs())?;
    let gas = protocol_domains::LOCALNET_GAS_CUSTODY;
    let old = address(gas, &[&seed]).ok_or_else(differs)?;
    if !accounts.contains_key(&old) {
        return Err(differs());
    }
    found
        .add(old, AccountId::protocol(gas, &[&seed]))
        .ok_or_else(differs)?;

    contracts(world, &mut found)?;
    holders(world, &mut found)?;
    reserves(accounts, &mut found).ok_or_else(differs)?;
    let text = |(old, new): (String, AccountId)| (old, new.to_string());
    Ok(found.0.into_iter().map(text).collect())
}
