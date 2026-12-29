//! Offline Taira genesis rehearsal for a fixed four-seat founding committee.
//!
//! This emits ordinary genesis instructions and verifies **executed** openings.
//! It never installs a snapshot, grants deployment authority, or changes startup.
//! Both inputs must be independent, stopped, native replays. Retain the original
//! signed ledger and full snapshot under the old network for historical reads.
use super::{CapturedStateSnapshot, taira_offline_resources, validate_taira_snapshot_resources};
use crate::state::taira_opening::Bindings;
use crate::{
    state::{
        NativeExecutionTip, SnapshotNexusRuntime, State, StateViewReleases, World, WorldReadOnly,
        WorldStateSnapshot,
    },
    sumeragi::certified_chain::CertifiedChain,
};
use iroha_crypto::{Hash, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    account::{Account, AccountId},
    asset::AssetId,
    block::consensus::SumeragiRootScope,
    isi::escrow::OpenAssetLock,
    isi::smart_contract_code::{RegisterSmartContractBytes, RegisterSmartContractCode},
    isi::{InstructionBox, Log, Mint, Register, SetKeyValue},
    sumeragi_finality::ScheduleOutcome,
};
use iroha_genesis::GenesisBuilder;
use iroha_logger::Level;
use iroha_model_base::peer::PeerId;
use mv::storage::StorageReadOnly;
use sha2::{Digest, Sha256};
use std::num::NonZeroUsize;

const MARKER: &str = "iroha.taira.opening.v1/";

/// Refusals do not expose stored data or signing inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Refusal {
    /// Source identity or authenticated finality disagrees with the frozen cut.
    #[error("unverified stopped ledger or unexpected tip")]
    History,
    /// An offline comparison cannot resolve this root, schedule or execution profile.
    #[error("unsupported cutover profile")]
    Profile,
    /// The signed genesis does not bind the designated predecessor.
    #[error("genesis identity or source binding differs")]
    Binding,
    /// Native execution left different active records or execution policy.
    #[error("opening does not reproduce current State")]
    State,
    /// Missing or substituted approvals cannot authenticate this pair.
    #[error("missing or invalid custody attestations")]
    Approval,
}

struct Cut {
    network: NetworkId,
    tip: NativeExecutionTip,
    snapshot: [u8; 32],
    world: Hash,
    policy: [u8; 32],
    runtime: SnapshotNexusRuntime,
    topology: Vec<PeerId>,
    schedule: ScheduleOutcome,
    bindings: Bindings,
}

impl Cut {
    fn read(state: &State, owner: &AccountId, binding: Option<&str>) -> Result<Self, Refusal> {
        let generation = state.state_view_generation();
        let image =
            CapturedStateSnapshot::capture_with_releases(&mut StateViewReleases::new(state))
                .map_err(|_| Refusal::State)?;
        let id = &image.identity;
        let tip = id.native_tip.ok_or(Refusal::History)?;
        if !validate_taira_snapshot_resources(
            image.json.as_bytes(),
            NonZeroUsize::MAX,
            taira_offline_resources(),
        ) || id.tip != Some(tip.iroha_hash())
            || u64::try_from(id.height).ok() != Some(tip.height())
            || id.height != state.kura().blocks_count()
            || tip.root_scope() != SumeragiRootScope::Global
        {
            return Err(Refusal::History);
        }
        // The complete cold World is independently checked against publication.
        // A keyed State also commits history and needs a separate migration proof.
        let world = state
            .verify_world_state_accumulator()
            .map_err(|_| Refusal::State)?;
        let policy = state
            .execution_policy_digest_v1()
            .map_err(|_| Refusal::Profile)?;
        let view = state.view();
        let chain = CertifiedChain::new(&view).map_err(|_| Refusal::History)?;
        let genesis = chain.genesis();
        crate::block::check_genesis_block_intents(genesis, owner).map_err(|_| Refusal::Binding)?;
        if let Some(expected) = binding {
            let mut markers = genesis
                .external_transactions()
                .flat_map(|tx| tx.instructions().explicit_instructions())
                .filter_map(|instruction| instruction.as_any().downcast_ref::<Log>())
                .filter(|log| log.msg.starts_with(MARKER));
            if !markers
                .next()
                .is_some_and(|log| log.level == Level::INFO && log.msg == expected)
                || markers.next().is_some()
            {
                return Err(Refusal::Binding);
            }
        }
        let block = chain
            .certified(tip.height())
            .map_err(|_| Refusal::History)?;
        let tip_hash = tip.iroha_hash();
        if block.block_hash() != tip_hash
            || block.core_hash() != tip.core_hash()
            || block.result() != tip.result()
            || block.root_scope() != tip.root_scope()
            || (tip.height() > 1 && block.commit_qc().is_none())
            || !crate::state::is_stable_state_view_generation(
                generation,
                state.state_view_generation(),
            )
        {
            return Err(Refusal::History);
        }
        let schedule = &block.commitment().schedule;
        let (founding, _) = crate::sumeragi::epoch::authenticated_genesis(genesis)
            .map_err(|_| Refusal::History)?
            .into_parts();
        if schedule.current != founding
            || schedule.current.committee.len() != 4
            || schedule.current.authorization.first_height != 1
            || schedule.current.authorization.authority_generation != 0
            || schedule.height.saturating_add(2) > schedule.current.authorization.last_height
            || schedule.boundary.is_some()
            || schedule.next.params() != schedule.after_next.params()
        {
            return Err(Refusal::Profile);
        }
        let mut runtime = view.canonical_runtime.get().clone();
        if runtime.owner_policy.autoscale_enabled || runtime.autoscale_last_transition_height != 0 {
            return Err(Refusal::Profile);
        }
        // Only an inactive autoscaler with no transition may start a new historical
        // sample suffix. Validate every archived sample against the replayed chain.
        for sample in &runtime.autoscale_sample_history {
            let index = usize::try_from(sample.block_height)
                .ok()
                .and_then(|height| height.checked_sub(1))
                .ok_or(Refusal::History)?;
            if view.block_hashes().get(index) != Some(&sample.block_hash) {
                return Err(Refusal::History);
            }
        }
        runtime.autoscale_sample_history.clear();
        // Both signed plans must actually run bytecode and manifest admission
        // in order. A bootstrap alone is never proof of a successful upload.
        if let Some((artifact, bytes)) = view.world().contract_code().iter().next() {
            let manifest = view
                .world()
                .contract_manifests()
                .get(artifact)
                .ok_or(Refusal::Profile)?;
            let mut registrations = genesis
                .external_transactions()
                .flat_map(|tx| tx.instructions().explicit_instructions())
                .filter_map(|instruction| {
                    let any = instruction.as_any();
                    if let Some(upload) = any.downcast_ref::<RegisterSmartContractBytes>() {
                        return Some((
                            true,
                            upload.artifact_id() == artifact && upload.code() == bytes,
                        ));
                    }
                    any.downcast_ref::<RegisterSmartContractCode>()
                        .map(|registration| {
                            (
                                false,
                                registration.artifact_id() == artifact
                                    && registration.manifest() == manifest,
                            )
                        })
                });
            if registrations.next() != Some((true, true))
                || registrations.next() != Some((false, true))
                || registrations.next().is_some()
            {
                return Err(Refusal::Binding);
            }
        }
        let bindings = Bindings::read(
            view.world(),
            id.network_id,
            schedule,
            owner,
            u64::try_from(genesis.header().creation_time().as_millis())
                .map_err(|_| Refusal::History)?,
        )
        .ok_or(Refusal::Profile)?;
        Ok(Self {
            bindings,
            network: id.network_id,
            tip,
            snapshot: Sha256::digest(image.json.as_bytes()).into(),
            world,
            policy,
            runtime,
            topology: WorldStateSnapshot::commit_topology(&view).to_vec(),
            schedule: schedule.clone(),
        })
    }

    // Fixed-width fields. The complete image binds chain identity, every original
    // transaction, native result, undo records, historical indexes and both topologies.
    fn digest(&self) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"iroha.taira.stopped-state.v1\0")
            .chain_update(self.network.as_bytes())
            .chain_update(self.tip.height().to_le_bytes())
            .chain_update(self.tip.iroha_hash().as_ref())
            .chain_update(self.tip.core_hash().0)
            .chain_update(self.tip.result().0)
            .chain_update(self.world.as_ref())
            .chain_update(self.policy)
            .chain_update(self.snapshot)
            .finalize()
            .into()
    }
}

/// The separately replayed original registration boundary.
pub struct SourceGenesis(Cut);

impl SourceGenesis {
    /// Authenticate the ordinary original height-one execution before freezing the donor.
    ///
    /// # Errors
    /// Refuses a substituted identity, signer, or later execution.
    pub fn pin(state: &State, network: NetworkId, owner: &AccountId) -> Result<Self, Refusal> {
        let genesis = Cut::read(state, owner, None)?;
        if genesis.network != network || genesis.tip.height() != 1 {
            return Err(Refusal::Binding);
        }
        Ok(Self(genesis))
    }
}

/// A frozen source and its canonical opening instructions. No credentials are retained.
pub struct Opening {
    source: Cut,
    owner: AccountId,
    instructions: Vec<InstructionBox>,
    marker: String,
}

impl Opening {
    /// Build the opening from an independent replay pinned by the pre-stop observations.
    /// The reviewed genesis plan supplies policies, definitions, the genesis account and other owners.
    ///
    /// # Errors
    /// Refuses any unauthenticated, stale or unsupported cut.
    pub fn capture(
        state: &State,
        genesis: &SourceGenesis,
        tip: NativeExecutionTip,
        owner: &AccountId,
    ) -> Result<Self, Refusal> {
        let generation = state.state_view_generation();
        let source = Cut::read(state, owner, None)?;
        if source.network != genesis.0.network
            || source.tip != tip
            || tip.height() <= 1
            || !source
                .bindings
                .same_registrations(&genesis.0.bindings, source.network)
            || source.schedule.current != genesis.0.schedule.current
        {
            return Err(Refusal::History);
        }
        if let Some(deployer) = source.bindings.deployer()
            && (AccountId::new(deployer.clone()) == *owner
                || source
                    .schedule
                    .current
                    .committee
                    .iter()
                    .any(|member| member.validator.public_key() == &deployer))
        {
            return Err(Refusal::Profile);
        }
        let view = state.view();
        let mut instructions = Vec::new();
        for (id, code) in view.world().contract_code().iter() {
            let manifest = view
                .world()
                .contract_manifests()
                .get(id)
                .ok_or(Refusal::Profile)?;
            instructions.push(
                RegisterSmartContractBytes {
                    artifact_id: *id,
                    code: code.clone(),
                }
                .into(),
            );
            instructions.push(
                RegisterSmartContractCode {
                    artifact_id: *id,
                    manifest: manifest.clone(),
                }
                .into(),
            );
        }
        for (id, account) in view.world().accounts().iter() {
            if source.bindings.is_subject(id) {
                continue;
            }
            if id == owner {
                for (key, value) in account.metadata.iter() {
                    instructions
                        .push(SetKeyValue::account(id.clone(), key.clone(), value.clone()).into());
                }
                continue;
            }
            let registration = Account::new(id.clone())
                .with_controller(view.world().account_controller(id).cloned())
                .with_metadata(account.metadata.clone())
                .with_label(account.label.clone())
                .with_uaid(account.uaid)
                .with_opaque_ids(account.opaque_ids.clone());
            instructions.push(Register::account(registration).into());
        }
        for (id, balance) in view.world().assets().iter() {
            let target = if source
                .bindings
                .lock
                .as_ref()
                .is_some_and(|lock| id.account() == &lock.custody)
            {
                AssetId::new(id.definition().clone(), owner.clone())
            } else {
                id.clone()
            };
            instructions.push(Mint::asset_quantity(balance.as_ref().clone(), target).into());
        }
        if let Some(lock) = &source.bindings.lock {
            instructions.push(
                OpenAssetLock::with_options(
                    lock.id,
                    lock.asset_definition.clone(),
                    lock.buyer.clone().ok_or(Refusal::Profile)?,
                    lock.amount.clone(),
                    lock.release_authority.clone(),
                    None,
                    Vec::new(),
                )
                .into(),
            );
        }
        if !crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            return Err(Refusal::History);
        }
        let marker = format!("{MARKER}{}", hex::encode(source.digest()));
        Ok(Self {
            source,
            owner: owner.clone(),
            instructions,
            marker,
        })
    }

    /// Request prior consent to retain a direct deployment across networks.
    /// Append the proven deployer to the four ordered incumbent signers. This
    /// consent never substitutes for review of the resulting signed genesis.
    ///
    /// # Errors
    /// Requires an authenticated first deployment and a later genesis time.
    pub fn subject_consent(&self, genesis_ms: u64) -> Result<Review, Refusal> {
        if genesis_ms <= self.source.tip.creation_time_ms() {
            return Err(Refusal::Binding);
        }
        self.source.bindings.deployer().ok_or(Refusal::Profile)?;
        let digest = Sha256::new()
            .chain_update(b"iroha.taira.subject-consent.v1\0")
            .chain_update(self.source.digest())
            .chain_update(genesis_ms.to_le_bytes())
            .finalize()
            .into();
        Ok(self.source.review(digest))
    }

    /// Reconstruct the reviewed pre-genesis identities for each offline rehearsal.
    /// Requires the original frozen opening again on restart. The ordinary node
    /// has no local override for missing custody evidence or registered code.
    ///
    /// # Errors
    /// Rejects incomplete consent, a different cut or time, or insufficient space.
    pub fn contract_bootstrap(
        &self,
        genesis_ms: u64,
        signatures: &[Signature],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<World, Refusal> {
        self.subject_consent(genesis_ms)?.verify(signatures)?;
        self.source
            .bindings
            .bootstrap(&self.owner, budget)
            .ok_or(Refusal::State)
    }

    /// Append the exact opening and its signed source commitment before genesis signing.
    /// The marker is an ordinary log instruction and has no protocol dispatch semantics.
    #[must_use]
    pub fn append_to(&self, mut builder: GenesisBuilder) -> GenesisBuilder {
        for instruction in &self.instructions {
            builder = builder.append_instruction(instruction.clone());
        }
        builder.append_instruction(Log::new(Level::INFO, self.marker.clone()))
    }

    /// Compare the executed height-one State with the donor before requesting any approvals.
    ///
    /// # Errors
    /// Refuses changed current records, policies, authority, or missing source commitment.
    pub fn compare(&self, target: &State, owner: &AccountId) -> Result<Review, Refusal> {
        let generation = target.state_view_generation();
        let new = Cut::read(target, owner, Some(&self.marker))?;
        let old = &self.source;
        if owner != &self.owner
            || new.tip.height() != 1
            || old.network == new.network
            || new.tip.creation_time_ms() <= old.tip.creation_time_ms()
        {
            return Err(Refusal::Binding);
        }
        // Both generation-zero authorizations have been authenticated. Only
        // the network, derived roster digest and permissioned leader seed
        // depend on genesis identity. NPoS signs its explicit seed instead.
        let mut epoch = new.schedule.current.clone();
        epoch.network_id = old.network;
        epoch.authorization.network_id = old.network;
        epoch.authorization.authority_id = old.schedule.current.authorization.authority_id;
        if epoch.mode.is_permissioned() {
            epoch.leader_seed = old.schedule.current.leader_seed;
        }
        if old.policy != new.policy
            || old.runtime != new.runtime
            || old.topology != new.topology
            || old.schedule.current != epoch
            || old.schedule.next.params() != new.schedule.next.params()
        {
            return Err(Refusal::State);
        }
        if old.bindings.original_root(target, &new.bindings) != Some(old.world)
            || !crate::state::is_stable_state_view_generation(
                generation,
                target.state_view_generation(),
            )
        {
            return Err(Refusal::State);
        }
        let digest = Sha256::new()
            .chain_update(b"iroha.taira.genesis-review.v1\0")
            .chain_update(old.digest())
            .chain_update(new.digest())
            .finalize()
            .into();
        Ok(old.review(digest))
    }
}

impl Cut {
    fn review(&self, digest: [u8; 32]) -> Review {
        Review {
            digest,
            signers: self
                .schedule
                .current
                .committee
                .iter()
                .map(|member| member.validator.public_key().clone())
                .chain(self.bindings.deployer())
                .collect(),
        }
    }
}

/// Independent custody attestation over the exact signed genesis and both execution cuts.
/// All four incumbents and any retained deployer sign separately from the three-vote CommitQC.
pub struct Review {
    digest: [u8; 32],
    signers: Vec<PublicKey>,
}
impl Review {
    /// Domain-separated message for each independently replaying validator.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Check one signature per incumbent in roster order, followed by any retained deployer.
    ///
    /// # Errors
    /// Rejects missing, extra, substituted, duplicate or stale statements.
    pub fn verify(&self, signatures: &[Signature]) -> Result<(), Refusal> {
        if signatures.len() != self.signers.len() {
            return Err(Refusal::Approval);
        }
        for (validator, signature) in self.signers.iter().zip(signatures) {
            signature
                .verify(validator, &self.digest)
                .map_err(|_| Refusal::Approval)?;
        }
        Ok(())
    }
}
