//! Build the native NPoS fields of a fresh offline World. The original archive
//! and the independent source inventories remain the caller's trust anchors.
//! Neither a successful round trip nor admission into an allocation pool grants
//! voting authority, verifies the entire currency ledger or certifies a State.

use super::{AllocationBudget, MAX_COMPONENT, World};
use crate::{
    beacon::{
        AdaptiveGlobalThresholdBeaconDkgCryptoV1, FinalizedGlobalThresholdBeaconKeySessionRecordV1,
        GlobalThresholdBeaconDkgSnapshotV1, GlobalThresholdBeaconDkgStateV1,
        GlobalThresholdBeaconPulseLinkV1, RetainedFinalizedGlobalThresholdBeaconSessionV1,
        verified_persisted_global_threshold_beacon_pulse_v1,
    },
    state::{
        derive_committee_key_id, derive_validator_key_id, public_lane_stake_share_matches_key,
        public_lane_validator_record_matches_key, snapshot_storage, validator_committee,
    },
    sumeragi::schedule::RetainedConsensusSchedule,
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetId},
    consensus::{
        ConsensusKeyId, ConsensusKeyRecord, ConsensusKeyStatus,
        FinalizedGlobalThresholdBeaconPulseV1,
    },
    governance::types::BeaconSessionId,
    nexus::{
        DelegationContract, PublicLaneStakeShare, PublicLaneValidatorRecord,
        PublicLaneValidatorStatus, ValidatorCommitteeTransitionV1,
    },
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        ConsensusSchedule, ScheduledConfig, pq::TAIRA_NETWORK_ID_V1, validate_beacon_pulse_shape,
    },
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::{Quantity, XorQuantity};
use mv::{
    cell::Cell,
    storage::{Storage, StorageReadOnly},
};
use norito::{
    codec::{DecodeAll, Encode},
    json,
};
use std::collections::{BTreeMap, BTreeSet};

/// Current native key types from the retained source, before the first
/// current-encoding execution. Core has no dependency on the import program.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::NativeNposRowsV1")]
pub struct NposRows {
    /// The exact applied window, including all retained future slots.
    pub consensus_schedule: ConsensusSchedule,
    /// Certified pulses at and below the source tip.
    pub global_beacon_pulses: BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1>,
    /// Expected derived index. Core always recomputes the installed index.
    pub global_beacon_pulse_slots: BTreeMap<(BeaconSessionId, u64), [u8; 32]>,
    /// Committed registrations with the original activation heights.
    pub public_lane_validators: BTreeMap<(LaneId, AccountId), PublicLaneValidatorRecord>,
    /// All retained self-stakes and their liability heights.
    pub public_lane_stake_shares: BTreeMap<(LaneId, AccountId, AccountId), PublicLaneStakeShare>,
    /// Pinned asset and principal at each registration.
    pub public_lane_stake_custody: BTreeMap<(LaneId, AccountId), (AssetId, Quantity)>,
    /// Total liabilities at each escrow key.
    pub public_lane_stake_reserves: BTreeMap<AssetId, Quantity>,
    /// Independent complete balances at the escrow keys, never new credits.
    pub escrow_holdings: BTreeMap<AssetId, Quantity>,
}

/// Public service records from the independently authenticated source.
/// These do not contain private beacon shares or node-local safety records.
pub struct Services {
    /// Complete archived public registry, including the original undo map.
    pub consensus_keys: Vec<u8>,
    /// Original public-key index with both role IDs in their recorded order.
    pub consensus_keys_by_pk: Vec<u8>,
    /// Every finalized key and its complete lifecycle.
    pub global_beacon_key_sessions:
        BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconKeySessionRecordV1>,
    /// Unfinished public ceremonies.
    pub global_beacon_dkg: BTreeMap<[u8; 32], GlobalThresholdBeaconDkgSnapshotV1>,
    /// Active key pointer, retaining the original singleton key.
    pub global_beacon_active_session: BTreeMap<u64, [u8; 32]>,
    /// Latest pulse or the genesis origin.
    pub global_beacon_latest_pulse: BTreeMap<u64, GlobalThresholdBeaconPulseLinkV1>,
    /// Full committee records, including readiness and credentials.
    pub validator_committee_transitions: BTreeMap<u64, ValidatorCommitteeTransitionV1>,
}

type Registry = Storage<ConsensusKeyId, ConsensusKeyRecord>;
type RegistryIndex = Storage<String, Vec<ConsensusKeyId>>;
const MAX_REGISTRY_FIELD: usize = 1 << 20;

impl Services {
    fn registry(&self, next: &ScheduledConfig) -> Result<(Registry, RegistryIndex), &'static str> {
        fn original(bytes: &[u8]) -> Result<&str, &'static str> {
            if bytes.is_empty() || bytes.len() > MAX_REGISTRY_FIELD {
                return Err("Taira public registry field outside bounds");
            }
            std::str::from_utf8(bytes).map_err(|_| "invalid public registry UTF-8")
        }
        let keys: Registry = json::from_str(original(&self.consensus_keys)?)
            .map_err(|_| "invalid public consensus registry")?;
        let by_pk: RegistryIndex = json::from_str(original(&self.consensus_keys_by_pk)?)
            .map_err(|_| "invalid public consensus reverse index")?;
        self.verify_registry(next, &keys, &by_pk)?;
        Ok((keys, by_pk))
    }

    // This cut has just the original, unrotated validators. Check both
    // complete storage images before installation and again after cold decode.
    fn verify_registry(
        &self,
        next: &ScheduledConfig,
        keys: &Registry,
        by_pk: &RegistryIndex,
    ) -> Result<(), &'static str> {
        if json::to_json_bounded(keys, MAX_REGISTRY_FIELD)
            .map_err(|_| "public consensus registry encoding refused")?
            .as_bytes()
            != self.consensus_keys.as_slice()
            || json::to_json_bounded(by_pk, MAX_REGISTRY_FIELD)
                .map_err(|_| "public reverse index encoding refused")?
                .as_bytes()
                != self.consensus_keys_by_pk.as_slice()
        {
            return Err("public consensus registry differs from original fields");
        }
        let primary = keys.snapshot();
        let index = by_pk.snapshot();
        if !primary.revert_map().is_empty()
            || !index.revert_map().is_empty()
            || primary.current().len() != 8
            || index.current().len() != 4
            || next.epoch.committee.len() != 4
        {
            return Err("unexpected Taira key registry history or cardinality");
        }
        let mut seen = BTreeSet::new();
        for member in &next.epoch.committee {
            let public = member.validator.public_key();
            let pop = member.proof_of_possession.as_slice();
            iroha_crypto::bls_normal_pop_verify(public, pop)
                .map_err(|_| "invalid validator BLS proof of possession")?;
            let ids = [
                derive_validator_key_id(public),
                derive_committee_key_id(public),
            ];
            if index.current().get(&public.to_string()).map(Vec::as_slice) != Some(ids.as_slice()) {
                return Err("public consensus reverse index differs from elected roles");
            }
            for id in ids {
                let row = primary
                    .current()
                    .get(&id)
                    .ok_or("missing public consensus key")?;
                if row.id != id
                    || !seen.insert(id)
                    || &row.public_key != public
                    || row.pop.as_deref() != Some(pop)
                    || row.activation_height != 1
                    || row.status != ConsensusKeyStatus::Active
                    || row.expiry_height.is_some()
                    || row.replaces.is_some()
                {
                    return Err("unexpected Taira consensus key or lifecycle");
                }
            }
        }
        Ok(())
    }
}

const VALIDATORS: &str = "public_lane_validators";
const SHARES: &str = "public_lane_stake_shares";
const CUSTODY: &str = "public_lane_stake_custody";
const RESERVES: &str = "public_lane_stake_reserves";

type Fields = BTreeMap<&'static str, Vec<u8>>;

fn field<K: mv::Key + Encode, V: mv::Value + Encode>(
    storage: &Storage<K, V>,
) -> Result<Vec<u8>, &'static str> {
    let mut bytes = String::new();
    snapshot_storage::serialize(storage, &mut bytes);
    if bytes.len() > MAX_COMPONENT {
        return Err("stake field exceeds component limit");
    }
    Ok(bytes.into_bytes())
}

fn reopen<K, V>(
    fields: &Fields,
    name: &'static str,
    matches: impl Fn(&K, &V) -> bool,
) -> Result<Storage<K, V>, &'static str>
where
    K: mv::Key + Encode + DecodeAll,
    V: mv::Value + Encode + DecodeAll,
{
    let bytes = fields.get(name).ok_or("missing native stake field")?;
    let envelope: snapshot_storage::SnapshotStorage =
        json::from_slice(bytes).map_err(|_| "invalid native stake envelope")?;
    let storage = envelope
        .decode(name, matches)
        .map_err(|_| "native stake entry rejected")?;
    if &field(&storage)? != bytes {
        return Err("changed native stake field");
    }
    Ok(storage)
}

impl NposRows {
    fn next(&self) -> Result<&ScheduledConfig, &'static str> {
        let schedule = &self.consensus_schedule;
        let tip = schedule.tip().ok_or("empty Taira schedule")?;
        let next = schedule
            .ready(tip.checked_add(1).ok_or("schedule height overflow")?)
            .map_err(|_| "no ready successor")?;
        if !schedule.is_well_formed()
            || next.epoch.mode != ConsensusMode::Npos
            || next.epoch.network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
        {
            return Err("unexpected Taira schedule");
        }
        Ok(next)
    }

    // This one-time converter supports only the original self-funded positions.
    // A later stake, nomination, pending unbond or changed tenure requires its
    // own authenticated lot history before it can enter a native state.
    fn check(&self) -> Result<(), &'static str> {
        let next = self.next()?;
        let peers: BTreeSet<_> = next.epoch.committee.iter().map(|m| &m.validator).collect();
        if peers.len() != 4
            || self.public_lane_validators.len() != 8
            || self.public_lane_stake_shares.len() != 8
            || self.public_lane_stake_custody.len() != 8
        {
            return Err("incomplete Taira registrations");
        }
        let mut global = BTreeSet::new();
        let mut positions = BTreeSet::new();
        let mut reserves = BTreeMap::<AssetId, Quantity>::new();
        for (key, v) in &self.public_lane_validators {
            if !public_lane_validator_record_matches_key(key, v)
                || v.validator != v.stake_account
                || v.activation_height != 1
                || v.status != PublicLaneValidatorStatus::Active
                || v.election_exit_height.is_some()
                || v.deactivation_height.is_some()
                || v.self_stake.is_zero()
                || v.self_stake != v.total_stake
                || !positions.insert((key.0, &v.peer_id))
            {
                return Err("unrecognized Taira stake registration");
            }
            DelegationContract::read(&v.metadata).map_err(|_| "invalid delegation terms")?;
            if key.0 == LaneId::SINGLE {
                global.insert(&v.peer_id);
            }
            let share_key = (key.0, key.1.clone(), key.1.clone());
            let share = self
                .public_lane_stake_shares
                .get(&share_key)
                .ok_or("missing native self-stake")?;
            if !public_lane_stake_share_matches_key(&share_key, share)
                || share.bonded != v.self_stake
                || share.lots.len() != 1
                || share.lots.get(&1) != Some(&share.bonded)
                || !share.pending_unbonds.is_empty()
            {
                return Err("changed original liability");
            }
            share
                .validate_lots()
                .map_err(|_| "invalid native stake lots")?;
            let (asset, held) = self
                .public_lane_stake_custody
                .get(key)
                .ok_or("missing custody")?;
            if held != &share.bonded || asset.scope() != &AssetBalanceScope::Global {
                return Err("stake differs from pinned custody");
            }
            XorQuantity::try_from_quantity(held.clone()).map_err(|_| "stake precision")?;
            let total = reserves.entry(asset.clone()).or_insert_with(Quantity::zero);
            *total = total
                .checked_add(held)
                .map_err(|_| "stake reserve overflow")?;
        }
        if global != peers
            || reserves != self.public_lane_stake_reserves
            || !reserves.keys().eq(self.escrow_holdings.keys())
        {
            return Err("Taira voting or aggregate reserves differ");
        }
        let currency = reserves.keys().next().ok_or("empty reserves")?.definition();
        for (asset, balance) in &self.escrow_holdings {
            XorQuantity::try_from_quantity(balance.clone()).map_err(|_| "escrow precision")?;
            if asset.definition() != currency || reserves.get(asset).is_none_or(|q| balance < q) {
                return Err("incorrect escrow backing");
            }
        }
        let session = BeaconSessionId::for_network_checked_v1(&next.epoch.network_id)
            .map_err(|_| "invalid beacon network")?;
        let mut slots = BTreeMap::new();
        for (key, pulse) in &self.global_beacon_pulses {
            validate_beacon_pulse_shape(pulse).map_err(|_| "invalid native pulse")?;
            if key != &pulse.pulse_id
                || pulse.network_id != next.epoch.network_id
                || pulse.height >= next.height
                || slots.insert((session, pulse.height), *key).is_some()
            {
                return Err("pulse source differs from schedule");
            }
        }
        if slots != self.global_beacon_pulse_slots {
            return Err("invalid expected pulse slots");
        }
        Ok(())
    }

    /// Serialize the four top-level State fields with the ordinary snapshot codec.
    /// The source cut contains no fabricated undo and cannot be a standalone State.
    ///
    /// # Errors
    /// Rejects changed registrations, amounts, custody, index or unsupported sizes.
    pub fn stake_fields(&self) -> Result<BTreeMap<&'static str, Vec<u8>>, &'static str> {
        self.check()?;
        Ok(BTreeMap::from([
            (
                VALIDATORS,
                field(&self.public_lane_validators.clone().into_iter().collect())?,
            ),
            (
                SHARES,
                field(&self.public_lane_stake_shares.clone().into_iter().collect())?,
            ),
            (
                CUSTODY,
                field(&self.public_lane_stake_custody.clone().into_iter().collect())?,
            ),
            (
                RESERVES,
                field(
                    &self
                        .public_lane_stake_reserves
                        .clone()
                        .into_iter()
                        .collect(),
                )?,
            ),
        ]))
    }

    pub(super) fn restore_stakes(&self, world: &mut World) -> Result<(), &'static str> {
        if !world.public_lane_validators.view().is_empty()
            || !world.public_lane_stake_shares.view().is_empty()
            || !world.public_lane_stake_custody.view().is_empty()
            || !world.public_lane_stake_reserves.view().is_empty()
        {
            return Err("refuse to replace existing stakes");
        }
        let fields = self.stake_fields()?;
        let regs = reopen(
            &fields,
            VALIDATORS,
            public_lane_validator_record_matches_key,
        )?;
        let shares = reopen(&fields, SHARES, public_lane_stake_share_matches_key)?;
        let custody = reopen(
            &fields,
            CUSTODY,
            |_: &(LaneId, AccountId), v: &(AssetId, Quantity)| !v.1.is_zero(),
        )?;
        let reserves = reopen(&fields, RESERVES, |_: &AssetId, v: &Quantity| !v.is_zero())?;
        world.public_lane_validators = regs;
        world.public_lane_stake_shares = shares;
        world.public_lane_stake_custody = custody;
        world.public_lane_stake_reserves = reserves;
        Ok(())
    }

    // Only fresh, private allocations enter here. A failed installation drops
    // the enclosing staging World, never a live World or a snapshot pointer.
    pub(super) fn install(
        &self,
        world: &mut World,
        budget: &AllocationBudget,
        services: Option<&Services>,
    ) -> Result<(), &'static str> {
        self.check()?;
        let next = self.next()?;
        if !world.consensus_schedule.view().entries().is_empty() || !services_empty(world) {
            return Err("refuse to replace existing consensus state");
        }
        let registry = services.map(|rows| rows.registry(next)).transpose()?;
        let schedule = RetainedConsensusSchedule::admit(&self.consensus_schedule, budget)
            .map_err(|_| "Taira schedule admission refused")?;
        if !schedule.belongs_to(budget) {
            return Err("unfunded retained schedule");
        }
        let mut sessions = Storage::default();
        if let Some(rows) = services {
            for (id, record) in &rows.global_beacon_key_sessions {
                if id != &record.session.session_id
                    || record.session.network_id != next.epoch.network_id
                    || record.session.adaptive_dkg.finalized_at_height >= next.height
                {
                    return Err("unrecognized finalized beacon session");
                }
                let retained =
                    RetainedFinalizedGlobalThresholdBeaconSessionV1::admit(record, budget)
                        .map_err(|_| "retained beacon session admission refused")?;
                if !retained.session.belongs_to(budget) {
                    return Err("unfunded retained beacon session");
                }
                sessions.insert(*id, retained);
            }
            for (id, dkg) in &rows.global_beacon_dkg {
                if id != &dkg.session.session_id
                    || dkg.session.network_id != next.epoch.network_id
                    || dkg.last_updated_height >= next.height
                    || rows.global_beacon_key_sessions.contains_key(id)
                {
                    return Err("unrecognized active beacon ceremony");
                }
                GlobalThresholdBeaconDkgStateV1::from_snapshot(
                    dkg,
                    &AdaptiveGlobalThresholdBeaconDkgCryptoV1,
                    budget,
                )
                .map_err(|_| "active beacon ceremony did not verify")?;
            }
        }
        self.restore_stakes(world)?;
        world.consensus_schedule = Cell::new(schedule);
        // A partial component cannot install orphan pulse rows. Their IDs and
        // slots were checked above and remain in the preparation until their
        // real key sessions, progress and public cursor have been recovered.
        if let (Some(rows), Some((keys, by_pk))) = (services, registry) {
            world.consensus_keys = keys;
            world.consensus_keys_by_pk = by_pk;
            world.global_beacon_key_sessions = sessions;
            world.global_beacon_dkg = rows.global_beacon_dkg.clone().into_iter().collect();
            world.global_beacon_active_session = rows
                .global_beacon_active_session
                .clone()
                .into_iter()
                .collect();
            world.global_beacon_latest_pulse = rows
                .global_beacon_latest_pulse
                .clone()
                .into_iter()
                .collect();
            world.global_beacon_pulses = self.global_beacon_pulses.clone().into_iter().collect();
            world.validator_committee_transitions = rows
                .validator_committee_transitions
                .clone()
                .into_iter()
                .collect();
            world
                .rebuild_global_beacon_pulse_slots()
                .map_err(|_| "pulse slot rebuild refused")?;
        }
        Ok(())
    }

    pub(super) fn verify(
        &self,
        world: &World,
        services: Option<&Services>,
    ) -> Result<(), &'static str> {
        self.check()?;
        if world.consensus_schedule.view().canonical() != &self.consensus_schedule
            || !world
                .public_lane_validators
                .view()
                .iter()
                .eq(self.public_lane_validators.iter())
            || !world
                .public_lane_stake_shares
                .view()
                .iter()
                .eq(self.public_lane_stake_shares.iter())
            || !world
                .public_lane_stake_custody
                .view()
                .iter()
                .eq(self.public_lane_stake_custody.iter())
            || !world
                .public_lane_stake_reserves
                .view()
                .iter()
                .eq(self.public_lane_stake_reserves.iter())
        {
            return Err("cold NPoS rows differ");
        }
        // The selected issue can be separate from the currency. Never insert
        // a balance to satisfy a reserve. Once the currency is supplied every
        // escrow bucket must exist at its exact independently observed value.
        let assets = world.assets.view();
        let definitions = world.asset_definitions.view();
        for (id, expected) in &self.escrow_holdings {
            match assets.get(id) {
                Some(value)
                    if &value.0 == expected && definitions.get(id.definition()).is_some() => {}
                None if definitions.get(id.definition()).is_none() => (),
                _ => return Err("native escrow balance differs"),
            }
        }
        if let Some(rows) = services {
            let next = self.next()?;
            rows.verify_registry(next, &world.consensus_keys, &world.consensus_keys_by_pk)?;
            let sessions = world.global_beacon_key_sessions.view();
            if sessions.len() != rows.global_beacon_key_sessions.len()
                || rows.global_beacon_key_sessions.iter().any(|(id, source)| {
                    sessions.get(id).is_none_or(|actual| {
                        actual.session.record() != &source.session
                            || actual.activated_at_height != source.activated_at_height
                            || actual.retired_at_height != source.retired_at_height
                    })
                })
                || !world
                    .global_beacon_dkg
                    .view()
                    .iter()
                    .eq(rows.global_beacon_dkg.iter())
                || !world
                    .global_beacon_active_session
                    .view()
                    .iter()
                    .eq(rows.global_beacon_active_session.iter())
                || !world
                    .global_beacon_latest_pulse
                    .view()
                    .iter()
                    .eq(rows.global_beacon_latest_pulse.iter())
                || !world
                    .validator_committee_transitions
                    .view()
                    .iter()
                    .eq(rows.validator_committee_transitions.iter())
                || !world
                    .global_beacon_pulses
                    .view()
                    .iter()
                    .eq(self.global_beacon_pulses.iter())
                || !world
                    .global_beacon_pulse_slots
                    .view()
                    .iter()
                    .eq(self.global_beacon_pulse_slots.iter())
            {
                return Err("cold NPoS services differ");
            }
            crate::state::deserialize::validate_global_beacon_persistence(world)
                .map_err(|_| "native beacon cursor or lifecycle differs")?;
            let view = world.view();
            validator_committee::validate_persisted_progress(&view)
                .map_err(|_| "committee readiness evidence refused")?;
            validator_committee::validate_current_beacon(
                &view,
                &next.epoch.generation(),
                &next.epoch.authorization,
                self.consensus_schedule.tip().ok_or("missing NPoS cut")?,
            )
            .map_err(|_| "scheduled beacon does not match active key")?;
            for pulse in self.global_beacon_pulses.values() {
                verified_persisted_global_threshold_beacon_pulse_v1(
                    &view,
                    &next.epoch.network_id,
                    pulse,
                )
                .map_err(|_| "native beacon pulse failed verification")?;
            }
        } else if !services_empty(world) {
            return Err("unexpected unstaged beacon or committee service rows");
        }
        Ok(())
    }
}

fn services_empty(world: &World) -> bool {
    world.consensus_keys.view().is_empty()
        && world.consensus_keys.snapshot().revert_map().is_empty()
        && world.consensus_keys_by_pk.view().is_empty()
        && world
            .consensus_keys_by_pk
            .snapshot()
            .revert_map()
            .is_empty()
        && world.global_beacon_key_sessions.view().is_empty()
        && world.global_beacon_dkg.view().is_empty()
        && world.global_beacon_active_session.view().is_empty()
        && world.global_beacon_latest_pulse.view().is_empty()
        && world.validator_committee_transitions.view().is_empty()
        && world.global_beacon_pulses.view().is_empty()
        && world.global_beacon_pulse_slots.view().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        parameter::system::SumeragiNposParameters,
        sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
    };

    fn fixture() -> NposRows {
        let wire = crate::archive_fixture::proof(1);
        let first: SumeragiFinalityProof = norito::decode_canonical(wire).unwrap();
        let origin = TairaOriginV1::authenticate(&first).unwrap();
        let schedule =
            ConsensusSchedule::from_genesis_outcome(&origin.commitment().schedule).unwrap();
        let mut validators = BTreeMap::new();
        let mut shares = BTreeMap::new();
        let mut custody = BTreeMap::new();
        let owner = |seed| {
            AccountId::new(
                KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            )
        };
        let asset = AssetId::new(
            SumeragiNposParameters::default().xor_asset_definition_id,
            owner(1),
        );
        for (seed, member) in (2u8..).zip(&schedule.ready(2).unwrap().epoch.committee) {
            let account = owner(seed);
            for lane in [LaneId::SINGLE, LaneId::new(2)] {
                let key = (lane, account.clone());
                validators.insert(
                    key.clone(),
                    PublicLaneValidatorRecord {
                        lane_id: lane,
                        validator: account.clone(),
                        stake_account: account.clone(),
                        peer_id: member.validator.clone(),
                        total_stake: Quantity::one(),
                        self_stake: Quantity::one(),
                        metadata: Default::default(),
                        activation_height: 1,
                        status: PublicLaneValidatorStatus::Active,
                        deactivation_height: None,
                        election_exit_height: None,
                    },
                );
                shares.insert(
                    (lane, account.clone(), account.clone()),
                    PublicLaneStakeShare {
                        lane_id: lane,
                        validator: account.clone(),
                        staker: account.clone(),
                        bonded: Quantity::one(),
                        lots: BTreeMap::from([(1, Quantity::one())]),
                        pending_unbonds: BTreeMap::new(),
                        metadata: Default::default(),
                    },
                );
                custody.insert(key, (asset.clone(), Quantity::one()));
            }
        }
        NposRows {
            consensus_schedule: schedule,
            global_beacon_pulses: BTreeMap::new(),
            global_beacon_pulse_slots: BTreeMap::new(),
            public_lane_validators: validators,
            public_lane_stake_shares: shares,
            public_lane_stake_custody: custody,
            public_lane_stake_reserves: BTreeMap::from([(asset.clone(), Quantity::from(8u64))]),
            escrow_holdings: BTreeMap::from([(asset, Quantity::from(12u64))]),
        }
    }

    fn registry_fixture(rows: &NposRows) -> Services {
        let mut keys = Registry::default();
        let mut index = RegistryIndex::default();
        for member in &rows.next().unwrap().epoch.committee {
            let public = member.validator.public_key();
            let ids = vec![
                derive_validator_key_id(public),
                derive_committee_key_id(public),
            ];
            for id in &ids {
                keys.insert(
                    id.clone(),
                    ConsensusKeyRecord {
                        id: id.clone(),
                        public_key: public.clone(),
                        pop: Some(member.proof_of_possession.clone()),
                        activation_height: 1,
                        expiry_height: None,
                        replaces: None,
                        status: ConsensusKeyStatus::Active,
                    },
                );
            }
            index.insert(public.to_string(), ids);
        }
        Services {
            consensus_keys: json::to_json_bounded(&keys, MAX_REGISTRY_FIELD)
                .unwrap()
                .into_bytes(),
            consensus_keys_by_pk: json::to_json_bounded(&index, MAX_REGISTRY_FIELD)
                .unwrap()
                .into_bytes(),
            global_beacon_key_sessions: BTreeMap::new(),
            global_beacon_dkg: BTreeMap::new(),
            global_beacon_active_session: BTreeMap::new(),
            global_beacon_latest_pulse: BTreeMap::new(),
            validator_committee_transitions: BTreeMap::new(),
        }
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn taira_native_registry_checks_original_fields_and_both_elected_roles() {
        let rows = fixture();
        let next = rows.next().unwrap();
        let services = registry_fixture(&rows);
        let (keys, mut index) = services.registry(next).unwrap();
        let key = next.epoch.committee[0].validator.public_key();
        let id = derive_validator_key_id(key);
        let record = keys.view().get(&id).unwrap().clone();
        let mut bad = registry_fixture(&rows);
        bad.consensus_keys.push(b' ');
        assert!(bad.registry(next).is_err());
        bad = registry_fixture(&rows);
        bad.consensus_keys_by_pk = vec![0xff];
        let mut world = World::new();
        assert!(
            rows.install(&mut world, &AllocationBudget::new(64 << 20), Some(&bad))
                .is_err()
        );
        assert!(services_empty(&world));
        assert!(world.consensus_schedule.view().entries().is_empty());
        index.insert(
            key.to_string(),
            vec![derive_committee_key_id(key), id.clone()],
        );
        bad.consensus_keys_by_pk = json::to_json_bounded(&index, MAX_REGISTRY_FIELD)
            .unwrap()
            .into_bytes();
        assert!(bad.registry(next).is_err());
        assert!(services.verify_registry(next, &keys, &index).is_err());

        let reject = |change: fn(&mut ConsensusKeyRecord)| {
            let mut bad = registry_fixture(&rows);
            let (mut keys, _) = bad.registry(next).unwrap();
            let mut changed = record.clone();
            change(&mut changed);
            keys.insert(id.clone(), changed);
            bad.consensus_keys = json::to_json_bounded(&keys, MAX_REGISTRY_FIELD)
                .unwrap()
                .into_bytes();
            assert!(bad.registry(next).is_err());
        };
        reject(|r| r.pop.as_mut().unwrap()[0] ^= 1);
        reject(|r| r.activation_height = 0);
        reject(|r| r.expiry_height = Some(99));
        reject(|r| r.status = ConsensusKeyStatus::Retiring);
        reject(|r| r.replaces = Some(r.id.clone()));
        let current = keys
            .view()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let hidden = Registry::from_snapshot_parts(current, BTreeMap::from([(id, None)]));
        bad = registry_fixture(&rows);
        bad.consensus_keys = json::to_json_bounded(&hidden, MAX_REGISTRY_FIELD)
            .unwrap()
            .into_bytes();
        assert!(bad.registry(next).is_err());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn taira_native_stake_roundtrip_uses_each_real_state_field() {
        let rows = fixture();
        let budget = AllocationBudget::new(64 << 20);
        let mut world = World::new();
        rows.install(&mut world, &budget, None).unwrap();
        rows.verify(&world, None).unwrap();
        assert!(world.consensus_schedule.view().belongs_to(&budget));
        assert!(world.assets.view().is_empty());
        let fields = rows.stake_fields().unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(
            fields[VALIDATORS],
            field(&world.public_lane_validators).unwrap()
        );
        assert_eq!(
            fields[SHARES],
            field(&world.public_lane_stake_shares).unwrap()
        );
        assert_eq!(
            fields[CUSTODY],
            field(&world.public_lane_stake_custody).unwrap()
        );
        assert_eq!(
            fields[RESERVES],
            field(&world.public_lane_stake_reserves).unwrap()
        );
        assert!(rows.restore_stakes(&mut world).is_err());
        let mut corrupt = fields;
        corrupt.get_mut(SHARES).unwrap().push(b' ');
        assert!(reopen(&corrupt, SHARES, public_lane_stake_share_matches_key).is_err());
        let key = rows
            .public_lane_stake_reserves
            .keys()
            .next()
            .unwrap()
            .clone();
        world
            .public_lane_stake_reserves
            .insert(key, Quantity::one());
        assert!(rows.verify(&world, None).is_err());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn taira_native_stake_fields_refuse_unbacked_or_misassigned_rows() {
        let rows = fixture();
        let reject = |modify: fn(&mut NposRows)| {
            let mut bad = rows.clone();
            modify(&mut bad);
            assert!(bad.stake_fields().is_err());
        };
        reject(|r| r.public_lane_validators.clear());
        reject(|r| {
            r.public_lane_validators
                .values_mut()
                .next()
                .unwrap()
                .activation_height = 2
        });
        reject(|r| r.public_lane_stake_custody.clear());
        reject(|r| {
            r.public_lane_stake_shares
                .values_mut()
                .next()
                .unwrap()
                .lots
                .clear()
        });
        reject(|r| *r.public_lane_stake_reserves.values_mut().next().unwrap() = Quantity::one());
        reject(|r| *r.escrow_holdings.values_mut().next().unwrap() = Quantity::one());
        reject(|r| r.consensus_schedule = ConsensusSchedule::empty());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn taira_native_stake_fields_refuse_wrong_services_or_unfunded_schedule() {
        let rows = fixture();
        let mut world = World::new();
        assert!(
            rows.install(&mut world, &AllocationBudget::new(1), None)
                .is_err()
        );
        assert!(world.consensus_schedule.view().entries().is_empty());
        let budget = AllocationBudget::new(64 << 20);
        let foreign = Services {
            global_beacon_active_session: BTreeMap::from([(0, [2; 32])]),
            ..registry_fixture(&rows)
        };
        rows.install(&mut world, &budget, Some(&foreign)).unwrap();
        foreign
            .verify_registry(
                rows.next().unwrap(),
                &world.consensus_keys,
                &world.consensus_keys_by_pk,
            )
            .unwrap();
        assert!(rows.verify(&world, Some(&foreign)).is_err());
        assert!(rows.verify(&world, None).is_err());
    }
}
