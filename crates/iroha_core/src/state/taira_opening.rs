//! Typed evidence for the offline Taira rehearsal. No installer uses the comparison overlay.

use super::{
    ContractAliasBindingRecord, MusubiResolverIndexRevisionV1, State, World, WorldReadOnly,
    WorldView, world_projection::WorldStateAccumulator,
};
use crate::{
    smartcontracts::{
        code::{self, ContractSubjectBinding},
        isi::escrow::escrow_custody_account_id,
    },
    sumeragi::schedule::RetainedConsensusSchedule,
};
use iroha_crypto::{Hash, PublicKey};
use iroha_data_model::{
    NetworkId,
    account::{Account, AccountController, AccountDetails, AccountId, AccountValue},
    asset::{AssetDefinitionId, AssetId},
    domain::Domain,
    escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus},
    musubi::MusubiRegistrySnapshotV1,
    nexus::AxtAssetIncarnationV1,
    prelude::Registrable,
    smart_contract::{
        CONTRACT_DEPLOY_NONCE_METADATA_KEY, ContractAddress, ContractArtifactId,
        ContractLifecycleOwnerV1,
    },
    sumeragi_finality::ScheduleOutcome,
};
use mv::storage::StorageReadOnly;

/// Only an untouched, permanently aliased first deployment can use this proof.
/// Ownership, the protocol subject and the original address stay byte-identical.
struct Deployment {
    address: ContractAddress,
    binding: ContractSubjectBinding,
    alias: ContractAliasBindingRecord,
    key: PublicKey,
    deployer: Account,
    storage: Option<(iroha_model_base::state_path::StatePath, Vec<u8>)>,
    artifact: ContractArtifactId,
    bytes: Vec<u8>,
}

fn plain_subject(world: &WorldView<'_>, id: &AccountId) -> bool {
    world.accounts.get(id) == Some(&AccountValue::new(AccountDetails::default()))
        && world.account_controller(id).is_none()
        && world.account_roles_iter(id).next().is_none()
        && world.account_inherent_permissions(id).next().is_none()
}

impl Deployment {
    fn read(world: &WorldView<'_>, address: &ContractAddress, hash: Hash) -> Option<Self> {
        let artifact = ContractArtifactId::for_address(address, hash).ok()?;
        let manifest = world.contract_manifests.get(&artifact)?;
        let bytes = world.contract_code.get(&artifact)?;
        if manifest.code_hash != Some(hash) || ivm::contract_code_hash(bytes) != hash {
            return None;
        }
        let binding = world.contract_subject_bindings.get(address)?;
        let ContractLifecycleOwnerV1::Account(owner) = &binding.lifecycle.owner else {
            return None;
        };
        let key = world.account_controller(owner)?.single_signatory()?;
        let mut direct = ContractSubjectBinding::new_direct(address, owner.clone());
        direct.lifecycle.active_code_hash = Some(hash);
        direct.lifecycle.retained_code_hash = Some(hash);
        let alias = world.contract_alias_bindings.get(address)?;
        let details = world.accounts.get(owner)?;
        let nonce = details.metadata.get(CONTRACT_DEPLOY_NONCE_METADATA_KEY)?;
        if details.metadata.iter().count() != 1
            || details.label.is_some()
            || details.uaid.is_some()
            || !details.opaque_ids.is_empty()
        {
            return None;
        }
        let deployer = Account::new(owner.clone())
            .with_metadata(details.metadata.clone())
            .build(owner);
        if binding != &direct
            || AccountId::new(key.clone()) != *owner
            || nonce.clone().try_into_any_norito::<u64>().ok()? != 1
            || !plain_subject(world, &binding.subject)
            || world.contract_subject_addresses.get(&binding.subject) != Some(address)
            || alias.lease_expiry_ms.is_some()
            || alias.grace_until_ms.is_some()
            || world.contract_aliases.get(&alias.alias) != Some(address)
            || code::ensure_contract_ready_for_view(world, address, hash).is_err()
        {
            return None;
        }
        // The pilot admits one immutable-address namespace with at most
        // one bounded canonical record. Never import global or foreign state.
        let mut records = world
            .smart_contract_state
            .iter()
            .filter(|(key, _)| key.as_ref().starts_with("sc/"));
        let storage = match records.next() {
            Some((path, bytes)) => {
                let scope = hex::encode(Hash::new(address.as_str().as_bytes()).as_ref());
                if records.next().is_some() || !path.as_ref().starts_with(&format!("sc/{scope}/")) {
                    return None;
                }
                ivm_abi::state_value::decode_canonical_state_value_record_v1(bytes).ok()?;
                Some((path.clone(), bytes.clone()))
            }
            None => None,
        };
        Some(Self {
            storage,
            deployer,
            address: address.clone(),
            binding: direct,
            alias: alias.clone(),
            key: key.clone(),
            artifact,
            bytes: bytes.clone(),
        })
    }
}

/// Both original cuts retain all canonical owners, including network-specific ones.
pub(crate) struct Bindings {
    schedule: RetainedConsensusSchedule,
    deployment: Option<Deployment>,
    pub(crate) lock: Option<AssetEscrowRecord>,
    checkpoint: MusubiRegistrySnapshotV1,
    assets: Vec<(AssetDefinitionId, AxtAssetIncarnationV1)>,
}

impl Bindings {
    /// Only an unused resolver and genesis assets with no selected captures can move.
    /// Authorization-bearing rows need their own migration, even if their bytes match.
    pub(crate) fn read(
        world: &WorldView<'_>,
        network: NetworkId,
        outcome: &ScheduleOutcome,
        owner: &AccountId,
        genesis_ms: u64,
    ) -> Option<Self> {
        let revision = *world.musubi_resolver_index_revision.get();
        let checkpoint = world.musubi_resolver_index_checkpoints.get(&revision)?;
        if revision != MusubiResolverIndexRevisionV1::default()
            || world.musubi_resolver_index_checkpoints.len() != 1
            || checkpoint.index_revision != revision.get()
            || checkpoint.finalized_height != 1
            || checkpoint.finalized_block_hash != *network.as_bytes()
            || !world.musubi_resolver_index.is_empty()
            || !world.musubi_releases.is_empty()
            || world.asset_escrows.len() > 1
            || !world.viral_escrows.is_empty()
            || !world.runtime_obligations.is_empty()
            || !world.runtime_deferred_consents.is_empty()
            || !world.runtime_amx_captures.is_empty()
            || !world.runtime_game_transfers.is_empty()
            || !world.runtime_escrow_captures.is_empty()
            || !world.runtime_migrations.is_empty()
            || !world.runtime_change_sets.is_empty()
            || world.contract_instances.len() > 1
            || world.contract_code.len() > 1
            || world.contract_manifests.len() != world.contract_code.len()
            || (outcome.height > 1 && world.contract_code.len() != world.contract_instances.len())
            || world.contract_aliases.len() != world.contract_instances.len()
            || world.contract_alias_bindings.len() != world.contract_instances.len()
            || world.contract_subject_bindings.len() != world.contract_instances.len()
            || world.contract_subject_addresses.len() != world.contract_instances.len()
            || !world.c10_contract_manifests.is_empty()
            || !world.contract_code_uploads.is_empty()
            || !world.contract_code_upload_chunks.is_empty()
            || !world.axt_policies.is_empty()
            || !world.axt_handle_counters.is_empty()
            || !world.axt_replay_ledger.is_empty()
            || !world.axt_spend_nonce_ledger.is_empty()
            || !world.axt_source_transfer_replay_ledger.is_empty()
            || !world.axt_handle_budget_ledger.is_empty()
        {
            return None;
        }
        let deployment = match world.contract_instances.iter().next() {
            Some((address, hash)) => Some(Deployment::read(world, address, *hash)?),
            None if world
                .smart_contract_state
                .iter()
                .any(|(key, _)| key.as_ref().starts_with("sc/")) =>
            {
                return None;
            }
            None => None,
        };
        let lock = match world.asset_escrows.iter().next() {
            None => None,
            Some((id, entry)) => {
                let custody = escrow_custody_account_id(&network, id, &entry.asset_definition);
                let buyer = entry.buyer.as_ref()?;
                let release = entry.release_authority.as_ref()?;
                let asset = AssetId::new(entry.asset_definition.clone(), custody.clone());
                if entry.id != *id
                    || entry.kind != AssetEscrowKind::Lock
                    || entry.status != AssetEscrowStatus::Locked
                    || entry.seller != *owner
                    || entry.custody != custody
                    || entry.created_at_ms != genesis_ms
                    || entry.expires_at_ms.is_some()
                    || entry.amount.is_zero()
                    || entry.amount != entry.remaining_amount
                    || !entry.evidence_hashes.is_empty()
                    || !entry.conditions.is_empty()
                    || entry.accepted_at_ms.is_some()
                    || entry.payment_sent_at_ms.is_some()
                    || entry.disputed_at_ms.is_some()
                    || entry.closed_at_ms.is_some()
                    || entry.resolution.is_some()
                    || buyer == release
                    || buyer == owner
                    || release == owner
                    || buyer == &custody
                    || release == &custody
                    || world.accounts.get(buyer).is_none()
                    || world.accounts.get(release).is_none()
                    || (outcome.height > 1
                        && world
                            .account_controller(release)
                            .and_then(AccountController::single_signatory)
                            .is_none_or(|key| AccountId::new(key.clone()) != *release))
                    || !plain_subject(world, &custody)
                    || world.assets.get(&asset)?.as_ref() != &entry.amount
                    || world
                        .assets
                        .iter()
                        .any(|(id, _)| id.account() == &custody && id != &asset)
                {
                    return None;
                }
                Some(entry.clone())
            }
        };
        let schedule = world.consensus_schedule.get();
        if schedule.tip() != Some(outcome.height)
            || schedule.ready(outcome.height).ok()?.epoch != outcome.current
            || schedule.get(outcome.height.checked_add(1)?) != Some(&outcome.next)
            || schedule.get(outcome.height.checked_add(2)?) != Some(&outcome.after_next)
            || schedule.ready(outcome.height).ok()?.params != *outcome.next.params()
            || outcome.current.network_id != network
        {
            return None;
        }
        let mut assets = Vec::new();
        for (id, incarnation) in world.axt_asset_incarnations.iter() {
            incarnation.validate().ok()?;
            world.asset_definitions.get(id)?;
            assets.push((id.clone(), *incarnation));
        }
        if assets.len() != world.asset_definitions.len() {
            return None;
        }
        Some(Self {
            schedule: schedule.clone(),
            deployment,
            lock,
            checkpoint: checkpoint.clone(),
            assets,
        })
    }

    /// A deregistration and re-registration under the same asset ID is not a genesis asset.
    pub(crate) fn same_registrations(&self, genesis: &Self, network: NetworkId) -> bool {
        self.assets == genesis.assets
            && self.lock == genesis.lock
            && genesis.deployment.is_none()
            && self.deployment.as_ref().is_none_or(|d| {
                d.address
                    .dataspace_id()
                    .ok()
                    .and_then(|space| {
                        ContractAddress::derive(&network, &AccountId::new(d.key.clone()), 0, space)
                            .ok()
                    })
                    .as_ref()
                    == Some(&d.address)
            })
    }

    pub(crate) fn is_subject(&self, id: &AccountId) -> bool {
        self.deployment
            .as_ref()
            .is_some_and(|d| d.binding.subject == *id || &AccountId::new(d.key.clone()) == id)
            || self.lock.as_ref().is_some_and(|lock| lock.custody == *id)
    }

    pub(crate) fn deployer(&self) -> Option<PublicKey> {
        self.deployment.as_ref().map(|d| d.key.clone())
    }

    /// Preserve the protocol subject, deployer with its reserved nonce, and
    /// scoped record. Bind only to the exact verified artifact. Its signed
    /// registration is repeated in genesis, which validates the bytes before
    /// recognizing identical content. Genesis must register the manifest.
    pub(crate) fn bootstrap(
        &self,
        owner: &AccountId,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Option<World> {
        let d = self.deployment.as_ref()?;
        let deployer = AccountId::new(d.key.clone());
        if deployer == *owner {
            return None;
        }
        let mut world = World::try_with_execution_budget(
            [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(owner)],
            [
                Account::new(owner.clone()).build(owner),
                Account::new(d.binding.subject.clone()).build(owner),
                d.deployer.clone(),
            ],
            [],
            budget,
        )
        .ok()?;
        world
            .account_controllers
            .insert(deployer, AccountController::single(d.key.clone()));
        world.validate_account_controller_records().ok()?;
        if let Some((key, bytes)) = &d.storage {
            world
                .smart_contract_state
                .insert(key.clone(), bytes.clone());
        }
        world.contract_code.insert(d.artifact, d.bytes.clone());
        world
            .contract_subject_addresses
            .insert(d.binding.subject.clone(), d.address.clone());
        world
            .contract_subject_bindings
            .insert(d.address.clone(), d.binding.clone());
        world
            .contract_instances
            .insert(d.address.clone(), d.artifact.code_hash);
        world
            .bind_contract_alias(
                &d.address,
                d.alias.alias.clone(),
                None,
                None,
                d.alias.bound_at_ms,
            )
            .ok()?;
        Some(world)
    }

    /// Translate the new network coordinates back to the original coordinates on
    /// a private scratch overlay. Recompute the *entire* World using the normal
    /// registry visitor. Dropping the overlay cannot publish the projected rows.
    pub(crate) fn original_root(&self, target: &State, new: &Self) -> Option<Hash> {
        if new.assets.len() != self.assets.len()
            || !self
                .assets
                .iter()
                .zip(&new.assets)
                .all(|((left, old), (right, current))| left == right && old != current)
        {
            return None;
        }
        let mut overlay = target
            .world
            .try_block(&target.ivm_execution_budget())
            .ok()?;
        match (&self.lock, &new.lock) {
            (None, None) => {}
            (Some(old), Some(current)) => {
                // Only the genesis timestamp of a timeless lock and the two
                // derived custody keys may differ. Never rewrite its terms.
                let mut expected = old.clone();
                expected.created_at_ms = current.created_at_ms;
                expected.custody = current.custody.clone();
                if expected != *current
                    || old.custody == current.custody
                    || overlay.accounts.get(&old.custody).is_some()
                {
                    return None;
                }
                let account = overlay.accounts.remove(current.custody.clone())?;
                let balance = overlay.assets.remove(AssetId::new(
                    current.asset_definition.clone(),
                    current.custody.clone(),
                ))?;
                overlay.accounts.insert(old.custody.clone(), account);
                if overlay
                    .assets
                    .insert(
                        AssetId::new(old.asset_definition.clone(), old.custody.clone()),
                        balance,
                    )
                    .is_some()
                {
                    return None;
                }
                overlay.asset_escrows.insert(old.id, old.clone());
            }
            _ => return None,
        }
        *overlay.consensus_schedule.get_mut() = self.schedule.clone();
        overlay.musubi_resolver_index_checkpoints.insert(
            MusubiResolverIndexRevisionV1::default(),
            self.checkpoint.clone(),
        );
        for (id, incarnation) in &self.assets {
            overlay
                .axt_asset_incarnations
                .insert(id.clone(), *incarnation);
        }
        WorldStateAccumulator::capture(&overlay)
            .ok()?
            .root(overlay.runtime_selection())
            .ok()
    }
}
