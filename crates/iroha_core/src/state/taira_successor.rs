//! Offline construction of native Taira successor components.
//!
//! These routines own fresh storage. No returned value is a State, accepted
//! execution tip, published snapshot, certificate, or replacement for Kura.
//! The caller must authenticate the source inventory before invoking them.
//!
//! The one exception is `source`, which only the offline run at the end of the archive
//! compiles: it opens the converted State itself.

use super::{
    AllocationBudget, StorageReadOnly, World, WorldData,
    storage_transactions::{TransactionsReadOnly, TransactionsStorage},
    world_projection::WorldStateAccumulator,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::prelude::TransactionEntrypoint;
use norito::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};

/// One field may fill the whole snapshot.
const MAX_COMPONENT: usize = crate::snapshot::TAIRA_SNAPSHOT_BOUND;
/// The importer takes the same number of transactions (`retained_history::MAX_ENTRIES`).
const MAX_TRANSACTIONS: usize = 1 << 24;
type TransactionKey = HashOf<TransactionEntrypoint>;

#[derive(crate::json_macros::JsonSerialize)]
struct Tip {
    transactions: BTreeSet<TransactionKey>,
    height: NonZeroUsize,
}
#[derive(crate::json_macros::JsonSerialize)]
struct Replay {
    latest_block: Tip,
    blocks: BTreeMap<TransactionKey, NonZeroUsize>,
}

fn height(value: u64) -> Result<NonZeroUsize, &'static str> {
    usize::try_from(value)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or("invalid replay height")
}

fn key(bytes: [u8; 32]) -> Result<TransactionKey, &'static str> {
    if bytes[31] & 1 == 0 {
        return Err("noncanonical transaction identity");
    }
    Ok(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)))
}

/// Restore every external input, including rejected ones, through Core's
/// native replay owner. The latest block must remain distinct from history.
/// Return the normal checkpoint field after two independent restorations.
///
/// # Errors
/// Refuses ambiguous tip ownership, noncanonical keys, a height outside the
/// authenticated prefix, insufficient capacity, or any loss during readback.
pub fn native_membership(
    budget: &AllocationBudget,
    through: u64,
    prefix: &BTreeMap<[u8; 32], u64>,
    tip: &[[u8; 32]],
) -> Result<Vec<u8>, &'static str> {
    membership_within(budget, through, prefix, tip, MAX_TRANSACTIONS)
}

fn membership_within(
    budget: &AllocationBudget,
    through: u64,
    prefix: &BTreeMap<[u8; 32], u64>,
    tip: &[[u8; 32]],
    maximum: usize,
) -> Result<Vec<u8>, &'static str> {
    if prefix.len().saturating_add(tip.len()) > maximum || through < 2 {
        return Err("replay cut exceeds offline limits");
    }
    let mut rows = Replay {
        latest_block: Tip {
            height: height(through)?,
            transactions: BTreeSet::new(),
        },
        blocks: BTreeMap::new(),
    };
    for (&id, &h) in prefix {
        if h >= through || rows.blocks.insert(key(id)?, height(h)?).is_some() {
            return Err("invalid historical transaction ownership");
        }
    }
    for &id in tip {
        if prefix.contains_key(&id) || !rows.latest_block.transactions.insert(key(id)?) {
            return Err("multiple transaction owners");
        }
    }
    let mut bytes =
        json::to_json_bounded(&rows, MAX_COMPONENT).map_err(|_| "encode replay rows")?;
    for _ in 0..2 {
        let storage = TransactionsStorage::from_json_with_budget(&bytes, budget.clone())
            .map_err(|_| "native replay admission refused")?;
        let view = storage.view();
        if rows.blocks.iter().any(|(id, h)| view.get(id) != Some(*h))
            || rows
                .latest_block
                .transactions
                .iter()
                .any(|id| view.get(id) != Some(rows.latest_block.height))
        {
            return Err("native replay membership changed");
        }
        drop(view);
        let encoded = json::to_json_bounded(&storage, MAX_COMPONENT)
            .map_err(|_| "native replay serialization refused")?;
        if encoded != bytes {
            return Err("native replay storage changed the canonical field");
        }
        bytes = encoded;
    }
    Ok(bytes.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_native_aliases_need_authenticated_primary_and_secondary_bindings() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_model_base::topology::DataSpaceId;
        let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let owner = AccountId::new(key.public_key().clone());
        let alias =
            |label: &str| AccountAlias::domainless(label.parse().unwrap(), DataSpaceId::new(7));
        let primary = alias("driver");
        let other = alias("driver-backup");
        let account = Account {
            id: owner.clone(),
            metadata: Default::default(),
            label: Some(primary.clone()),
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let accounts = BTreeMap::from([(owner.clone(), account)]);
        let mut bindings = BTreeMap::from([(other.clone(), owner.clone())]);
        let budget = AllocationBudget::new(64 << 20);
        let mut initial = WorldData::try_new_with_execution_budget(&budget).unwrap();
        assert!(seed_primary_aliases(&mut initial, &accounts, &bindings).is_err());
        bindings.insert(primary.clone(), owner.clone());
        seed_primary_aliases(&mut initial, &accounts, &bindings).unwrap();
        let mut world =
            World::try_with_assets_on(initial, [], accounts.into_values(), [], [], []).unwrap();
        restore_aliases(&mut world, &bindings).unwrap();
        assert_eq!(world.account_rekey_records.view().len(), 2);
        let wire = json::to_json_bounded(&world, MAX_COMPONENT).unwrap();
        let read = super::super::deserialize::reopen_taira_world(&wire, &budget).unwrap();
        assert!(read.account_aliases.view().iter().eq(bindings.iter()));
        for label in [primary, other] {
            assert_eq!(
                read.account_rekey_records.view().get(&label),
                Some(&AccountRekeyRecord::new(label, owner.clone()))
            );
        }
    }

    #[test]
    fn taira_native_membership_preserves_both_owners_and_empty_tips() {
        let budget = AllocationBudget::new(16 << 20);
        let original = BTreeMap::from([([1; 32], 1), ([5; 32], 2)]);
        let field = native_membership(&budget, 3, &original, &[[7; 32], [3; 32]]).unwrap();
        assert!(native_membership(&budget, 3, &original, &[]).is_ok());
        assert_eq!(
            field,
            native_membership(&budget, 3, &original, &[[3; 32], [7; 32]]).unwrap()
        );
    }

    #[test]
    fn taira_native_membership_counts_both_owners_at_its_limit() {
        let budget = AllocationBudget::new(16 << 20);
        let prefix = BTreeMap::from([([1; 32], 1), ([5; 32], 2)]);
        let within = |maximum| membership_within(&budget, 3, &prefix, &[[7; 32]], maximum);
        assert!(within(3).is_ok());
        assert_eq!(within(2), Err("replay cut exceeds offline limits"));
    }

    #[test]
    fn taira_native_membership_refuses_duplicates_omission_and_unfunded_storage() {
        let budget = AllocationBudget::new(16 << 20);
        let prefix = BTreeMap::from([([1; 32], 1)]);
        for tip in [vec![[1; 32]], vec![[3; 32], [3; 32]], vec![[2; 32]]] {
            assert!(native_membership(&budget, 2, &prefix, &tip).is_err());
        }
        for h in [0, 2, 3] {
            assert!(native_membership(&budget, 2, &BTreeMap::from([([1; 32], h)]), &[]).is_err());
        }
        assert!(native_membership(&AllocationBudget::new(1), 2, &prefix, &[]).is_err());
    }
}

pub mod npos;

/// Cold inspection of a complete current-format envelope in isolation.
pub mod cold;

pub mod encoding;

pub mod node_folders;

#[cfg(feature = "taira-cut")]
pub mod source;
#[cfg(test)]
mod source_build_text_tests;

use super::{
    Account, AccountAlias, AccountController, AccountId, AccountRekeyRecord, Asset,
    AssetDefinition, AssetDefinitionAliasBindingRecord, AssetDefinitionDirectHomeV1, AssetId,
    AssetValue, AxtAssetIncarnationV1, Permissions,
};
use iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1;

/// Full registration for a domainless issue. The definition and alias row must
/// come from the source, separately from the retained monetary projection.
pub struct IssueRegistration {
    /// Current registration with its original supply and no inline alias.
    pub definition: AssetDefinition,
    /// Separately stored immutable registration incarnation.
    pub incarnation: Option<AxtAssetIncarnationV1>,
    /// Authoritative direct home, if one exists. Never inferred from an alias.
    pub home: Option<AssetDefinitionDirectHomeV1>,
    /// Separate lease with the original binding time.
    pub binding: Option<AssetDefinitionAliasBindingRecord>,
}

/// A single account and balance namespace for all selected issues.
pub struct IssueRows {
    /// Complete source registrations. Shared holders have only one controller.
    pub definitions: BTreeMap<iroha_data_model::asset::AssetDefinitionId, IssueRegistration>,
    /// Registration values, including any retained identifiers.
    pub accounts: BTreeMap<AccountId, Account>,
    /// Source-authoritative alias bindings. Only proven initial bindings with
    /// no previous account or transition may enter this one-time path.
    pub aliases: BTreeMap<AccountAlias, AccountId>,
    /// One controller for each signing principal. Protocol accounts have none.
    pub controllers: BTreeMap<AccountId, AccountController>,
    /// Positive balances for all selected issues.
    pub holdings: BTreeMap<AssetId, AssetValue>,
    /// The original direct grant set on this definition.
    pub permissions: BTreeMap<AccountId, Permissions>,
    /// Verified wallet records, only available in the private custody environment.
    pub wallets: BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>>,
}

// The ordinary constructor validates primary bindings before it returns and
// creates only their initial continuity rows. Install precisely that subset
// first. Never infer alias authority from an account's preferred label.
fn seed_primary_aliases(
    initial: &mut WorldData,
    accounts: &BTreeMap<AccountId, Account>,
    aliases: &BTreeMap<AccountAlias, AccountId>,
) -> Result<(), &'static str> {
    if !initial.account_aliases.view().is_empty()
        || aliases.values().any(|id| !accounts.contains_key(id))
    {
        return Err("unexpected alias owner or prior aliases");
    }
    for (id, account) in accounts {
        if let Some(label) = account.label() {
            if aliases.get(label) != Some(id) {
                return Err("missing or mismatched source primary binding");
            }
            initial.account_aliases.insert(label.clone(), id.clone());
        }
    }
    Ok(())
}

fn restore_aliases(
    world: &mut World,
    aliases: &BTreeMap<AccountAlias, AccountId>,
) -> Result<(), &'static str> {
    for (label, id) in aliases {
        let record = AccountRekeyRecord::new(label.clone(), id.clone());
        if world.account_aliases.view().get(label).is_some() {
            if world.account_aliases.view().get(label) != Some(id)
                || world.account_rekey_records.view().get(label) != Some(&record)
            {
                return Err("unexpected alias continuity");
            }
        } else {
            if world.account_rekey_records.view().get(label).is_some() {
                return Err("unexpected pre-existing alias history");
            }
            world.account_aliases.insert(label.clone(), id.clone());
            world.account_rekey_records.insert(label.clone(), record);
        }
    }
    world
        .rebuild_account_alias_index()
        .map_err(|_| "alias index rejected")?;
    world
        .rebuild_account_rekey_records()
        .map_err(|_| "alias continuity rejected")?;
    world
        .rebuild_account_scope_directory()
        .map_err(|_| "alias scope rejected")?;
    Ok(())
}

impl IssueRows {
    fn build(&self, budget: &AllocationBudget) -> Result<World, &'static str> {
        if self.definitions.is_empty()
            || self.accounts.is_empty()
            || !self.controllers.keys().eq(self
                .accounts
                .keys()
                .filter(|id| id.class() != iroha_data_model::account::AccountClass::Protocol))
            || self.accounts.iter().any(|(k, a)| &a.id != k)
            || self.controllers.iter().any(|(k, c)| !k.is_bound_to(c))
            || self
                .permissions
                .keys()
                .any(|k| !self.accounts.contains_key(k))
            || self.holdings.is_empty()
            || self.holdings.keys().any(|k| {
                !self.definitions.contains_key(k.definition())
                    || !self.accounts.contains_key(k.account())
            })
        {
            return Err("incomplete issue accounts or noncanonical ownership");
        }
        let mut initial = WorldData::try_new_with_execution_budget(budget)
            .map_err(|_| "world admission refused")?;
        seed_primary_aliases(&mut initial, &self.accounts, &self.aliases)?;
        let mut registrations = Vec::with_capacity(self.definitions.len());
        for (id, original) in &self.definitions {
            let definition = &original.definition;
            if &definition.id != id
                || definition.owning_domain.is_some()
                || definition.alias.is_some()
                || !self.accounts.contains_key(&definition.owned_by)
            {
                return Err("noncanonical asset registration");
            }
            let home = super::direct_home_dataspace(
                original.home.as_ref(),
                Some(definition),
                original.incarnation.as_ref(),
            )
            .map_err(|_| "invalid asset definition incarnation")?;
            iroha_data_model::asset::AssetDefinitionHome::validate_definition(definition, home)
                .map_err(|_| "unresolved asset home")?;
            if let Some(row) = original.incarnation {
                initial.axt_asset_incarnations.insert(id.clone(), row);
            }
            if let Some(row) = original.home {
                initial
                    .asset_definition_direct_homes
                    .insert(id.clone(), row);
            }
            let mut registration = definition.clone();
            if let Some(binding) = &original.binding {
                registration.alias = Some(binding.alias.clone());
            }
            registrations.push(registration);
        }
        let assets = self
            .holdings
            .iter()
            .map(|(k, v)| Asset::new(k.clone(), v.0.clone()));
        let mut world = World::try_with_assets_on(
            initial,
            [],
            self.accounts.values().cloned(),
            registrations,
            assets,
            [],
        )
        .map_err(|_| "native balance or registration validation refused")?;
        restore_aliases(&mut world, &self.aliases)?;
        world.account_controllers = self.controllers.clone().into_iter().collect();
        world.account_permissions = self.permissions.clone().into_iter().collect();
        world.kagemusha_wallet_ledger = self.wallets.clone().into_iter().collect();
        for (id, original) in &self.definitions {
            if let Some(row) = &original.binding {
                world
                    .asset_definition_alias_bindings
                    .insert(id.clone(), row.clone());
            }
        }
        world
            .rebuild_asset_definition_alias_indexes()
            .map_err(|_| "asset alias rebuild refused")?;
        self.verify(&world)?;
        Ok(world)
    }

    fn verify(&self, world: &World) -> Result<(), &'static str> {
        let accounts = world.accounts.view();
        let records = world.account_rekey_records.view();
        if !world.account_aliases.view().iter().eq(self.aliases.iter())
            || records.len() != self.aliases.len()
            || self.aliases.iter().any(|(label, id)| {
                records.get(label) != Some(&AccountRekeyRecord::new(label.clone(), id.clone()))
            })
            || accounts.len() != self.accounts.len()
            || self.accounts.iter().any(|(id, original)| {
                let Some(value) = accounts.get(id) else {
                    return true;
                };
                let details = value.as_ref();
                details.label != original.label
                    || details.metadata != original.metadata
                    || details.uaid != original.uaid
                    || details.opaque_ids != original.opaque_ids
            })
        {
            return Err("cold account details or alias history differ");
        }
        world
            .validate_account_controller_records()
            .map_err(|_| "invalid reopened controller")?;
        let definitions = world.asset_definitions.view();
        if definitions.len() != self.definitions.len()
            || world.asset_definition_alias_bindings.view().len()
                != self
                    .definitions
                    .values()
                    .filter(|d| d.binding.is_some())
                    .count()
            || world.axt_asset_incarnations.view().len()
                != self
                    .definitions
                    .values()
                    .filter(|d| d.incarnation.is_some())
                    .count()
            || world.asset_definition_direct_homes.view().len()
                != self
                    .definitions
                    .values()
                    .filter(|d| d.home.is_some())
                    .count()
        {
            return Err("unexpected asset registration count");
        }
        for (id, original) in &self.definitions {
            let registration = definitions.get(id).ok_or("missing registration")?;
            // Equality for model entities is by ID. Compare every registered
            // column including the independently recomputed total instead.
            if json::to_json_bounded(registration, MAX_COMPONENT)
                .map_err(|_| "definition readback refused")?
                != json::to_json_bounded(&original.definition, MAX_COMPONENT)
                    .map_err(|_| "registration refused")?
                || world.asset_definition_alias_bindings.view().get(id) != original.binding.as_ref()
                || world.axt_asset_incarnations.view().get(id) != original.incarnation.as_ref()
                || world.asset_definition_direct_homes.view().get(id) != original.home.as_ref()
            {
                return Err("cold monetary registration differs");
            }
        }
        if !world.assets.view().iter().eq(self.holdings.iter())
            || !world
                .account_controllers
                .view()
                .iter()
                .eq(self.controllers.iter())
            || !world
                .account_permissions
                .view()
                .iter()
                .eq(self.permissions.iter())
            || !world
                .kagemusha_wallet_ledger
                .view()
                .iter()
                .eq(self.wallets.iter())
        {
            return Err("cold monetary rows differ");
        }
        Ok(())
    }
}

/// A native World component for inspection. It deliberately lacks a tip, a
/// published execution result and a State envelope. Its root commits only to
/// this offline World, never to a certified source or destination.
pub struct StagedWorld {
    /// Original canonical World field bytes after cold decoding.
    pub field: Vec<u8>,
    /// Recomputed component commitment for independent comparison.
    pub component_root: [u8; 32],
    /// Number of canonical rows in the cold capture.
    pub entries: u64,
}

pub(in crate::state) fn capture(
    world: &World,
    budget: &AllocationBudget,
) -> Result<(WorldStateAccumulator, [u8; 32]), &'static str> {
    let block = world
        .try_block(budget)
        .map_err(|_| "World overlay refused")?;
    let rows = WorldStateAccumulator::capture(&block).map_err(|_| "World commitment refused")?;
    let root = rows
        .root(block.runtime_selection.get())
        .map_err(|_| "World selection refused")?;
    Ok((rows, root.into()))
}

/// Build and cold-reopen the actual World component. The stake tables are
/// separate top-level State fields and must be supplied again on cold read.
/// This offline component cannot be installed as an executable State.
///
/// # Errors
/// Fails closed on any inconsistent key, invalid service graph, insufficient
/// original execution pool, serialization failure or changed commitment.
pub fn stage_world(
    budget: &AllocationBudget,
    issue: Option<&IssueRows>,
    stakes: &npos::NposRows,
    services: Option<&npos::Services>,
) -> Result<StagedWorld, &'static str> {
    let mut world = match issue {
        Some(rows) => {
            for id in rows
                .accounts
                .keys()
                .filter(|id| id.class() == iroha_data_model::account::AccountClass::Protocol)
            {
                if !stakes
                    .escrow_holdings
                    .keys()
                    .any(|asset| asset.account() == id && rows.holdings.contains_key(asset))
                {
                    return Err("protocol account outside the authenticated escrow set");
                }
            }
            rows.build(budget)?
        }
        None => World::try_with_execution_budget([], [], [], budget)
            .map_err(|_| "World allocation refused")?,
    };
    stakes.install(&mut world, budget, services)?;
    stakes.verify(&world, services)?;
    let (rows, component_root) = capture(&world, budget)?;
    let entries = rows.entries();
    world.state_accumulator = mv::cell::Cell::new(rows);
    let bytes =
        json::to_json_bounded(&world, MAX_COMPONENT).map_err(|_| "World encoding refused")?;
    drop(world);
    let mut restored = super::deserialize::reopen_taira_world(&bytes, budget)
        .map_err(|_| "native World decoder refused component")?;
    stakes.restore_stakes(&mut restored)?;
    stakes.verify(&restored, services)?;
    if let Some(rows) = issue {
        rows.verify(&restored)?;
    }
    let (cold, actual) = capture(&restored, budget)?;
    if actual != component_root
        || entries != cold.entries()
        || json::to_json_bounded(&restored, MAX_COMPONENT)
            .map_err(|_| "World re-encoding refused")?
            != bytes
    {
        return Err("native World readback differs");
    }
    Ok(StagedWorld {
        field: bytes.into_bytes(),
        component_root,
        entries,
    })
}
