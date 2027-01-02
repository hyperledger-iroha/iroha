//! Startup verifies the State reconstructed by executing the original Kura history, and
//! authenticates a State decoded from a snapshot before any block is replayed onto it.
use super::*;
use crate::state::authority_registry::original_stream::capture_committed_keyed_image;
use crate::state::canonical_runtime::CanonicalRuntimeAcquisitionError;
use crate::{
    execution_attempt::ExecutionAttemptError,
    sumeragi::certified_chain::{CertifiedBlock, CertifiedChain},
};

impl State {
    /// Authenticate a State decoded from a snapshot under the keyed commitment and install
    /// its published version (`specs/sumeragi.md` §16.5, E56). Returns whether a snapshot
    /// claim was discharged; a State that carries none is left untouched.
    ///
    /// The certified successor of the restored tip binds `root(P_h)` over the whole selected
    /// schema as its parent State root. A cold build of that schema from the restored State
    /// must reproduce it, which covers the World and every State-level field: transaction
    /// membership, commit topologies, the canonical runtime, chain and network identity,
    /// lane policy and the policy cells. The policy cells still come from node configuration
    /// (G1-D3), so the caller installs that configuration first; a node whose configuration
    /// differs from the committed policy fails here exactly as it would on a full replay.
    ///
    /// # Errors
    /// The restored tip is not the stored block the claim names, the State does not select
    /// the keyed commitment, original storage is locally unavailable, or the rebuilt root
    /// differs from the certified one. The claim survives a local refusal for a retry.
    pub(crate) fn authenticate_restored_keyed_state(
        &self,
    ) -> Result<bool, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let Some((claim, cut)) = self.verified_restored_keyed_cut()? else {
            return Ok(false);
        };
        let mut versions = self.keyed_versions.lock();
        // Publication cannot have run on a State without a version at its tip.
        if versions.restored_claim() != Some(claim) {
            return Err(Error::Capture(
                "restored keyed State claim changed during authentication".into(),
            ));
        }
        drop(versions.install(Some(cut)));
        Ok(true)
    }

    /// A fresh portable store must authenticate the complete snapshot before creating any
    /// lane instances. This check leaves the claim intact for independent node preparation.
    pub(in crate::state) fn verified_restored_keyed_cut(
        &self,
    ) -> Result<Option<(RestoredKeyedClaim, KeyedCut)>, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let Some(claim) = self.keyed_versions.lock().restored_claim() else {
            return Ok(None);
        };
        let view = self.view();
        if view.native_execution_tip() != Some(claim.tip)
            || view.latest_block_hash() != Some(claim.tip.iroha_hash())
            || !runtime::keyed_state::selected(view.world().runtime_selection())
        {
            return Err(Error::Capture(
                "restored keyed State differs from its snapshot claim".into(),
            ));
        }
        let replay_sessions = runtime::stock_replay::selected(view.world().runtime_selection());
        let header = self.authenticated_snapshot_header(&view, claim)?;
        drop(view);
        let (schema, published) = self.cold_committed_keyed_image(claim.tip, header)?;
        let captured = KeyedStateRoot(published.root());
        if captured != claim.certified {
            return Err(Error::RestoredKeyedMismatch {
                height: claim.tip.height(),
                certified: claim.certified,
                captured,
            });
        }
        Ok(Some((
            claim,
            KeyedCut {
                tip: claim.tip,
                execution: None,
                published,
                schema,
                replay_sessions,
                public_stock: None,
            },
        )))
    }

    /// Recheck the durable source at the point where a claim can acquire publication
    /// authority. A decoded body or a shared prefix from an earlier read cannot establish
    /// that every retained frame, including the certified successor, is still available.
    #[inline(never)]
    fn authenticated_snapshot_header(
        &self,
        view: &StateView<'_>,
        claim: RestoredKeyedClaim,
    ) -> Result<BlockHeader, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let hashes = view.block_hashes();
        let height = claim.tip.height();
        let successor = height
            .checked_add(1)
            .filter(|_| usize::try_from(height) == Ok(hashes.len()))
            .ok_or_else(|| Error::Capture("snapshot history differs from its native tip".into()))?;
        let successor_hash = usize::try_from(successor)
            .ok()
            .and_then(std::num::NonZeroUsize::new)
            .and_then(|index| self.kura.get_block_hash(index))
            .ok_or_else(|| Error::Capture("snapshot certified successor is unavailable".into()))?;
        if self.kura.has_taira_archive() {
            // Restore walked the archive and suffix. Recheck the original
            // current pair before publication, even if Kura cached both bodies.
            let (block, successor) =
                CertifiedChain::certified_taira_snapshot_pair(view, successor_hash)
                    .map_err(history_error)?;
            return Self::taira_snapshot_header(claim, &block, &successor);
        }
        let chain = CertifiedChain::for_snapshot(
            self.chain_id_ref(),
            self.network_id_ref(),
            hashes,
            successor_hash,
            &self.kura,
            &self.ivm_execution_budget(),
        )
        .map_err(history_error)?;
        // The pinned verifier checks the whole prefix without borrowing the restored
        // World's committee. A portable checkpoint still requires the actual H+1 frame.
        let next = chain
            .certified(successor)
            .map_err(history_error)?
            .into_committed();
        if next.block().header().prev_block_hash() != Some(claim.tip.iroha_hash())
            || !next.header().is_some_and(|header| {
                header.parent_hash == claim.tip.core_hash()
                    && header.parent_result == claim.tip.result()
            })
            || next.commitment().execution.parent_world_state_root != claim.certified
        {
            return Err(Error::Capture(
                "restored keyed State differs from its certified successor".into(),
            ));
        }
        drop(next);
        let header = if self.kura.checkpoint_prefix_height() == Some(height) {
            let portable = self
                .kura
                .walk_checkpoint_prefix_lookup(
                    self.chain_id_ref(),
                    *self.network_id_ref(),
                    hashes.len(),
                    &|index| hashes.get(index).copied(),
                    &mut |_| Ok(()),
                )
                .map_err(history_error)?
                .ok_or_else(|| {
                    Error::Capture("restored portable checkpoint source disappeared".into())
                })?;
            let block = portable.checkpoint();
            if block.header().hash() != claim.tip.iroha_hash()
                || block.core_hash() != claim.tip.core_hash()
                || block.result() != claim.tip.result()
                || block.root_scope() != claim.tip.root_scope()
                || portable.published_root() != claim.certified
            {
                return Err(Error::Capture(
                    "restored keyed State differs from its portable certified checkpoint".into(),
                ));
            }
            *block.header()
        } else {
            let block = chain.committed(height).map_err(history_error)?;
            if block.block_hash() != claim.tip.iroha_hash()
                || block.core_hash() != claim.tip.core_hash()
                || block.result() != claim.tip.result()
                || block.root_scope() != claim.tip.root_scope()
            {
                return Err(Error::Capture(
                    "restored keyed State tip differs from the stored certified block".into(),
                ));
            }
            block.block().header()
        };
        Ok(header)
    }

    /// Match a restored Taira claim with its original block and certified successor, both
    /// authenticated from canonical history without opening a retired genesis body.
    fn taira_snapshot_header(
        claim: RestoredKeyedClaim,
        block: &CommittedBlock,
        successor: &CertifiedBlock,
    ) -> Result<BlockHeader, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        if successor
            .committed()
            .commitment()
            .execution
            .parent_world_state_root
            != claim.certified
        {
            return Err(Error::Capture(
                "restored Taira keyed State differs from its certified successor".into(),
            ));
        }
        if block.height() != claim.tip.height()
            || block.block_hash() != claim.tip.iroha_hash()
            || block.core_hash() != claim.tip.core_hash()
            || block.result() != claim.tip.result()
            || block.root_scope() != claim.tip.root_scope()
        {
            return Err(Error::Capture(
                "restored Taira keyed State differs from its certified tip".into(),
            ));
        }
        Ok(block.block().header())
    }

    /// Build the complete selected State published at `tip` from a pristine acquisition of
    /// the committed fields. `header` is the stored header of that tip.
    fn cold_committed_keyed_image(
        &self,
        tip: NativeExecutionTip,
        header: BlockHeader,
    ) -> Result<(SelectedSchemaHandle, KeyedStateTreeV1), WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        // Acquire a pristine version containing the exact committed State. Ordinary
        // block-start hooks (including due work) would already mutate the captured state.
        let acquired =
            self.acquire_canonical_runtime_block(false)
                .map_err(|error| match error {
                    CanonicalRuntimeAcquisitionError::Admission(original) => {
                        Error::KeyedAdmission(Box::new(original))
                    }
                    CanonicalRuntimeAcquisitionError::Runtime(
                        crate::state::LaneLifecycleError::ParameterDeferred(original),
                    ) => Error::KeyedDeferred(original),
                    CanonicalRuntimeAcquisitionError::Runtime(other) => {
                        Error::Capture(other.to_string())
                    }
                })?;
        let snapshot = self.construct_acquired_block(acquired, header, Box::new);
        let fields = snapshot
            .fields
            .as_ref()
            .expect("pristine original acquisition");
        if *fields.native_execution_tip.get() != Some(tip)
            || fields.world.runtime_selection.get()
                != fields.world.runtime_selection.get_before_block()
        {
            return Err(Error::Capture(
                "State changed while rebuilding its committed keyed publication".into(),
            ));
        }
        let schema = schema_for_world(&fields.world, &self.ivm_execution_budget(), None).map_err(
            |error| match error {
                CutError::Invalid(reason) => Error::Capture(reason),
                CutError::Deferred(original) => Error::KeyedDeferred(original),
            },
        )?;
        let cold =
            capture_committed_keyed_image(fields, &schema).map_err(|error| match capture_error(
                error,
            ) {
                CutError::Invalid(reason) => Error::Capture(reason),
                CutError::Deferred(reason) => Error::KeyedDeferred(reason),
            })?;
        Ok((schema, cold))
    }

    /// Read-only predecessor of a locally published pulse. A replacement
    /// overlay exposes the retained original rows without block-start work.
    /// The caller verifies both original tips, holds the generation fence
    /// through consumption, and drops this overlay without applying it.
    pub(crate) fn pq_predecessor_world(
        &self,
        previous: NativeExecutionTip,
        current: NativeExecutionTip,
        expected: KeyedStateRoot,
    ) -> Result<WorldBlock<'_>, String> {
        let world = self
            .world
            .try_block_and_revert(&self.ivm_execution_budget())
            .map_err(|error| error.to_string())?;
        if runtime::keyed_state::selected(world.runtime_selection.get()) {
            // The publication owner installs previous only on consecutive
            // successful commits. Snapshot decoding cannot populate it. In
            // particular, restoration at B−1 requires a separate B−2 replay.
            let versions = self.keyed_versions.lock();
            let original = versions
                .previous
                .as_ref()
                .filter(|cut| cut.tip == previous)
                .ok_or("missing original pre-opening keyed publication")?;
            if versions
                .current
                .as_ref()
                .is_none_or(|cut| cut.tip != current || cut.execution.is_none())
                || KeyedStateRoot(original.published.root()) != expected
            {
                return Err("PQ election keyed publications differ from certified parent".into());
            }
            // Only reuse the funded schema of this authenticated predecessor.
            // Resolve the overlay selection outside the publication lock.
            let prior = original.schema.clone();
            drop(versions);
            let schema = schema_for_world(&world, &self.ivm_execution_budget(), Some(&prior))
                .map_err(|_| "unavailable pre-opening schema")?;
            if prior.digest != schema.digest {
                return Err("PQ election keyed schema differs from certified parent".into());
            }
        } else {
            let selection = world.runtime_selection.get();
            let captured = crate::state::world_projection::WorldStateAccumulator::capture(&world)?
                .root(selection)?;
            if captured != world.state_accumulator.get().root(selection)? || expected != captured {
                return Err("PQ election predecessor World differs from certified parent".into());
            }
        }
        Ok(world)
    }

    /// Verify the selected State commitment at the end of native replay. This is an
    /// audit of an already executed/published cut; it never initializes one.
    ///
    /// # Errors
    /// Incomplete history, a different native tip or unavailable original storage;
    /// a cold State capture that disagrees with replayed publication.
    pub(crate) fn verify_replayed_state_commitment(
        &self,
    ) -> Result<KeyedStateRoot, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let view = self.view();
        if !runtime::keyed_state::selected(view.world().runtime_selection()) {
            drop(view);
            return self.verify_world_state_accumulator().map(Into::into);
        }
        let tip = view
            .native_execution_tip()
            .ok_or_else(|| Error::Capture("missing replayed keyed State execution".into()))?;
        let cut = self
            .keyed_versions
            .lock()
            .published_at(tip)
            .cloned()
            .ok_or_else(|| Error::Capture("missing original keyed State publication".into()))?;
        // Replay always executes the certified successor of a restored height, so the tip
        // audited here was executed natively and retains its pre-tail version.
        let Some(execution) = cut.execution.as_ref() else {
            return Err(Error::Capture(
                "keyed State restored at the Kura tip was never replayed".into(),
            ));
        };
        // The original worker replayed this exact result. At genesis the signed body
        // authenticates only the input, so matching the locally reproduced R is essential.
        // At later heights the native chain also verifies the CommitQC and its committee.
        let block = if view.kura().has_taira_archive() {
            // Restoring the current snapshot already authenticated the archive.
            // Recheck its authority and verify the final two current receipts
            // without treating the archived genesis as a current signed body.
            CertifiedChain::certified_taira_replay_tip(&view)
                .map_err(history_error)?
                .into_committed()
        } else {
            let chain = CertifiedChain::new(&view).map_err(history_error)?;
            if tip.height() == 1 {
                chain.committed(1).map_err(history_error)?
            } else if view.kura().checkpoint_prefix_height() == Some(tip.height() - 1) {
                // The parent is a sealed portable checkpoint whose body and execution receipt the
                // store omits. The portable native prefix verifies this actual successor frame,
                // its header and its exact-quorum CommitQC against the sealed parent instead.
                chain
                    .certified(tip.height())
                    .map_err(history_error)?
                    .into_committed()
            } else {
                // Native replay has already authenticated the prefix. The terminal QC
                // can be independently checked from its original parent in bounded work.
                let index = usize::try_from(tip.height())
                    .ok()
                    .and_then(std::num::NonZeroUsize::new)
                    .ok_or_else(|| {
                        Error::Capture("keyed replay height exceeds host capacity".into())
                    })?;
                chain
                    .certified_from_execution(index, |_, _| Ok(()))
                    .map_err(history_error)?
                    .into_committed()
            }
        };
        if view.latest_block_hash() != Some(tip.iroha_hash())
            || block.block_hash() != tip.iroha_hash()
            || block.core_hash() != tip.core_hash()
            || block.result() != tip.result()
            || block.root_scope() != tip.root_scope()
            || block.commitment().execution.world_state_root.payload() != &execution.root()
        {
            return Err(Error::Capture(
                "keyed execution differs from original native replay history".into(),
            ));
        }
        let header = block.block().header();
        drop(block);
        drop(view);
        self.verify_cold_publication(&cut, execution, header)
    }

    fn verify_cold_publication(
        &self,
        cut: &KeyedCut,
        execution: &KeyedStateTreeV1,
        header: BlockHeader,
    ) -> Result<KeyedStateRoot, WorldStateVerificationError> {
        use WorldStateVerificationError as Error;
        let tip = cut.tip;
        let (schema, cold) = self.cold_committed_keyed_image(tip, header)?;
        if cut.schema.digest != schema.digest
            || execution.schema_digest() != schema.digest
            || cut.published.schema_digest() != schema.digest
        {
            return Err(Error::Capture(
                "replayed keyed schema differs from the selected publication".into(),
            ));
        }
        let actual = KeyedStateRoot(cold.root());
        let retained = KeyedStateRoot(cut.published.root());
        if actual != retained {
            return Err(Error::KeyedMismatch {
                retained,
                captured: actual,
            });
        }
        Ok(actual)
    }
}

fn history_error<E: std::fmt::Display>(
    error: ExecutionAttemptError<E>,
) -> WorldStateVerificationError {
    match error {
        ExecutionAttemptError::Rejected(reason) => {
            WorldStateVerificationError::Capture(reason.to_string())
        }
        ExecutionAttemptError::Deferred(reason) => {
            WorldStateVerificationError::KeyedDeferred(reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::native_execution_tip::NativeExecutionTipRecord;
    use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
    use iroha_data_model::block::consensus::SumeragiRootScope;

    #[test]
    fn keyed_execution_requires_the_policy_at_its_published_predecessor() {
        let mut world = World::new();
        runtime::keyed_state::install_for_test(&mut world);
        let chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
        let state = chain.state();
        let genesis = chain.committed(1);
        let next = BlockHeader::new(
            std::num::NonZeroU64::new(2).unwrap(),
            Some(genesis.block_hash()),
            None,
            2000,
            0,
        );
        let cut = state
            .keyed_versions
            .lock()
            .current
            .as_ref()
            .unwrap()
            .clone();
        let mut foreign = cut.clone();
        let policy = StateKeyV1 {
            table: "state.gov".into(),
            key: Vec::new(),
        };
        foreign
            .published
            .replace(&policy, Some(b"foreign policy"))
            .unwrap();
        state.keyed_versions.lock().current = Some(foreign);
        assert!(matches!(
            state.try_block(next),
            Err(StateBlockStartError::Storage(StateStorageAdmissionError::UnsupportedRuntime { reason, .. }))
                if reason.contains("state.gov")
        ));
        state.keyed_versions.lock().current = Some(cut);
        assert!(state.try_block(next).is_ok());
    }

    #[test]
    fn keyed_replay_checks_terminal_native_prefix_and_recomputes_publication() {
        let mut world = World::new();
        runtime::keyed_state::install_for_test(&mut world);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
        // A signed genesis is independently replayed here; no successor is available.
        let genesis = chain.state().verify_replayed_state_commitment().unwrap();
        assert_eq!(
            genesis.payload(),
            &chain
                .state()
                .keyed_versions
                .lock()
                .current
                .as_ref()
                .unwrap()
                .published
                .root()
        );
        chain.commit(Vec::new());
        let state = chain.state();
        let native = state.view().native_execution_tip().unwrap();
        assert_eq!(native.height(), 2);
        let validated = state.verify_replayed_state_commitment().unwrap();
        let cut = state
            .keyed_versions
            .lock()
            .published_at(native)
            .unwrap()
            .clone();
        assert_eq!(&cut.published.root(), validated.payload());
        let bad_key = StateKeyV1 {
            table: "state.network_id".into(),
            key: Vec::new(),
        };
        let mut bad = cut.clone();
        bad.published.replace(&bad_key, Some(&[0xba])).unwrap();
        state.keyed_versions.lock().current = Some(bad);
        assert!(matches!(
            state.verify_replayed_state_commitment(),
            Err(WorldStateVerificationError::KeyedMismatch { .. })
        ));
        let mut bad = cut.clone();
        bad.execution
            .as_mut()
            .unwrap()
            .replace(&bad_key, Some(&[0xba]))
            .unwrap();
        state.keyed_versions.lock().current = Some(bad);
        assert!(matches!(
            state.verify_replayed_state_commitment(),
            Err(WorldStateVerificationError::Capture(_))
        ));
        state.keyed_versions.lock().current = None;
        assert!(state.verify_replayed_state_commitment().is_err());
    }

    use crate::{snapshot::CapturedStateSnapshot, state::deserialize::StateRestoreError};

    /// Decode a snapshot over the chain's Kura, then install the node configuration the
    /// source executed under, as the daemon does between the decode and node preparation.
    fn decode(chain: &CertifiedTestChain, snapshot: &str) -> Result<Box<State>, StateRestoreError> {
        let source = chain.state();
        let mut state = crate::state::deserialize::KuraSeed {
            execution_budget: iroha_allocation::AllocationBudget::new(
                iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
            ),
            lane_manifests: source.lane_manifests.read().clone(),
            kura: Arc::clone(chain.kura()),
            query_handle: crate::query::store::LiveQueryStore::start_test(),
            #[cfg(feature = "telemetry")]
            telemetry: crate::telemetry::StateTelemetry::default(),
        }
        .into_state_from_json_str_with_configured_nexus(snapshot, source.nexus_snapshot())?;
        state.set_gov(source.gov.clone());
        state.set_pipeline(iroha_config::parameters::actual::Pipeline::default());
        state.install_node_fraud_monitoring(
            iroha_config::parameters::actual::FraudMonitoring::default(),
        );
        Ok(state)
    }

    /// The fresh recipe publishes no predecessor definition. The signed genesis still
    /// requires original execution, and the first ordinary snapshot needs its successor.
    #[test]
    fn keyed_genesis_foundation_executes_and_restores_from_its_first_certified_snapshot() {
        let catalog = runtime::release_catalog().unwrap();
        let recipe = catalog.keyed_genesis_foundation().unwrap();
        let schema = runtime::keyed_state::schema_digest(&recipe.selection).unwrap();
        let mut world = World::new();
        world.runtime_definitions = recipe
            .definition_ids
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        world.runtime_selection = mv::cell::Cell::new(recipe.selection.clone());
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
        let empty = KeyedStateTreeV1::new(schema, &chain.state().ivm_execution_budget());
        assert_eq!(
            chain
                .committed(1)
                .commitment()
                .execution
                .parent_world_state_root,
            KeyedStateRoot(empty.root()),
        );
        let published = chain.state().verify_replayed_state_commitment().unwrap();
        let genesis = CapturedStateSnapshot::capture(chain.state()).unwrap();
        chain.commit_at(2_000, vec![]);
        assert_eq!(chain.height(), 2);
        assert_eq!(
            chain
                .committed(2)
                .commitment()
                .execution
                .parent_world_state_root,
            published
        );
        assert!(matches!(
            decode(&chain, genesis.as_json()),
            Err(StateRestoreError::NativeExecutionReplayRequired)
        ));

        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        chain.commit_at(3_000, vec![]);
        let original = chain.state().verify_replayed_state_commitment().unwrap();
        let restored: Arc<State> = Arc::from(decode(&chain, snapshot.as_json()).unwrap());
        assert_eq!(restored.committed_height(), 2);
        let _prepared = crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
            state: Arc::clone(&restored),
            events: tokio::sync::broadcast::channel(16).0,
            genesis: None,
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        })
        .expect("authenticate the first complete claim and replay its certified successor");
        assert_eq!(restored.committed_height(), 3);
        assert_eq!(restored.world_view().runtime_selection(), &recipe.selection);
        assert_eq!(
            restored.view().native_execution_tip(),
            chain.state().view().native_execution_tip()
        );
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            original
        );
    }

    /// A keyed chain at height 3 and the snapshot its State had at height 2.
    fn keyed_chain_with_snapshot() -> (CertifiedTestChain, CapturedStateSnapshot) {
        let mut world = World::new();
        runtime::keyed_state::install_for_test(&mut world);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
        chain.commit(Vec::new());
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        // The newest height has no certified successor to bind its published State.
        assert!(matches!(
            decode(&chain, snapshot.as_json()),
            Err(StateRestoreError::SuccessorRequired { height: 2 })
        ));
        chain.commit(Vec::new());
        (chain, snapshot)
    }

    #[test]
    fn keyed_snapshot_checks_x509_transport_at_the_current_and_undo_limits() {
        use iroha_data_model::{
            Registrable as _,
            account::Account,
            isi::{SetParameter, privacy::SchedulePrivacyConsensusPolicyUpdateV1},
            parameter::{Parameter, system::TransactionParameter},
            privacy::PrivacyConsensusLimitsV1,
        };
        use iroha_executor_data_model::permission::{
            governance::CanEnactGovernance, parameter::CanSetParameters,
        };
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
        use std::num::NonZeroU64;

        // Policy reserves 10,205 bytes of framing and 11,884 per signer beyond the
        // measured X.509 charge. Distinct exact caps identify each serialized cut.
        const ACTION: u32 = 9_438_011;
        const CURRENT: u64 = 9_638_360;
        const UNDO: u64 = CURRENT - 11_884;
        let limits = PrivacyConsensusLimitsV1 {
            max_action_bytes: ACTION,
            max_privacy_bytes_per_transaction: ACTION,
            ..PrivacyConsensusLimitsV1::taira_default()
        };
        let caps = |signers, bytes| {
            [
                Parameter::Transaction(TransactionParameter::MaxSignatures(
                    NonZeroU64::new(signers).unwrap(),
                )),
                Parameter::Transaction(TransactionParameter::MaxTxBytes(
                    NonZeroU64::new(bytes).unwrap(),
                )),
            ]
        };
        let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        world.account_permissions.insert(
            ALICE_ID.clone(),
            [CanSetParameters.into(), CanEnactGovernance.into()]
                .into_iter()
                .collect(),
        );
        runtime::keyed_state::install_for_test(&mut world);
        let mut config = TestChainConfig::new(world, 1000);
        config.genesis_key = ALICE_KEYPAIR.clone();
        config.genesis_parameters.extend(caps(15, UNDO));
        config
            .genesis_instructions
            .push(SchedulePrivacyConsensusPolicyUpdateV1::new(2, limits).into());
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let update = chain.sign(
            &ALICE_KEYPAIR,
            caps(16, CURRENT).map(|parameter| SetParameter::new(parameter).into()),
            1001,
        );
        assert_eq!(chain.commit(vec![update]), vec![true]);
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        // The certified successor commits the numeric rejection as part of its result.
        // Replaying it must reproduce that result, even though the policy is unchanged.
        let short = chain.sign(
            &ALICE_KEYPAIR,
            caps(16, CURRENT - 1).map(|parameter| SetParameter::new(parameter).into()),
            1002,
        );
        assert_eq!(chain.commit(vec![short]), vec![false]);
        let failure = format!("{:?}", chain.committed(3).block().output_error(0));
        assert!(
            failure.contains(&format!("requires {CURRENT} transaction bytes")),
            "{failure}"
        );
        let restored: Arc<State> =
            Arc::from(decode(&chain, snapshot.as_json()).expect("both exact caps fit"));
        let policy = &restored.world.privacy_consensus_policy;
        assert_eq!(policy.view().get().current_limits, limits);
        assert_eq!(
            policy
                .predecessor_view()
                .get()
                .as_ref()
                .unwrap()
                .pending_update
                .unwrap()
                .next_limits,
            limits
        );

        // Refuse the exact offending cut during decode, before root authentication.
        for (cap, height, field) in [
            (CURRENT, 3, "state.world.resource_policy"),
            (UNDO, 2, "state.world.resource_policy.revert"),
        ] {
            let original = format!(r#""max_tx_bytes":{cap}"#);
            assert_eq!(snapshot.as_json().matches(&original).count(), 1);
            let short = snapshot
                .as_json()
                .replace(&original, &format!(r#""max_tx_bytes":{}"#, cap - 1));
            let error = decode(&chain, &short).err().expect("one byte short");
            let StateRestoreError::Serialization(norito::json::Error::InvalidField {
                field: actual,
                message,
            }) = error
            else {
                panic!("expected a resource policy rejection, got {error:?}");
            };
            assert_eq!(actual, field);
            assert!(
                message.contains(&format!("at height {height}:")),
                "{message}"
            );
            assert!(
                message.contains(&format!("requires {cap} transaction bytes")),
                "{message}"
            );
        }
        let _prepared = replay_successors(&chain, &restored);
        assert_eq!(restored.committed_height(), 3);
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            chain.state().verify_replayed_state_commitment().unwrap()
        );
    }

    /// A role row commits the height of each grant. The restored State and its undo State
    /// carry the exact rows, so the complete root is the one the certified successor binds.
    #[test]
    fn keyed_snapshot_restores_the_grant_heights_of_current_and_undo_roles() {
        use iroha_data_model::{
            Registrable as _,
            account::Account,
            isi::{Grant, Register},
            permission::Permission,
            role::{Role, RoleId},
        };
        use iroha_executor_data_model::permission::{
            governance::CanEnactGovernance, parameter::CanSetParameters, role::CanManageRoles,
        };
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
        use std::collections::BTreeMap;

        let founding: Permission = CanSetParameters.into();
        let granted: Permission = CanEnactGovernance.into();
        let role_id: RoleId = "parameter_keeper".parse().unwrap();
        let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        world.account_permissions.insert(
            ALICE_ID.clone(),
            [CanManageRoles.into(), founding.clone(), granted.clone()]
                .into_iter()
                .collect(),
        );
        runtime::keyed_state::install_for_test(&mut world);
        let mut config = TestChainConfig::new(world, 1000);
        config.genesis_key = ALICE_KEYPAIR.clone();
        config.genesis_instructions.push(
            Register::role(
                Role::new(role_id.clone(), ALICE_ID.clone()).add_permission(founding.clone()),
            )
            .into(),
        );
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let grant = chain.sign(
            &ALICE_KEYPAIR,
            [Grant::role_permission(granted.clone(), role_id.clone()).into()],
            1001,
        );
        assert_eq!(chain.commit(vec![grant]), vec![true]);
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        chain.commit(Vec::new());

        let restored: Arc<State> = Arc::from(decode(&chain, snapshot.as_json()).unwrap());
        {
            use mv::storage::StorageReadOnly as _;
            let roles = restored.world.roles.snapshot();
            let current = roles
                .current()
                .iter()
                .find(|(id, _)| **id == role_id)
                .map(|(_, role)| role.permission_epochs().clone());
            let undo = roles
                .revert_map()
                .iter()
                .find(|(id, _)| **id == role_id)
                .and_then(|(_, role)| role.as_ref())
                .map(|role| role.permission_epochs().clone());
            assert_eq!(
                current,
                Some(BTreeMap::from([(founding.clone(), 1), (granted, 2)]))
            );
            assert_eq!(undo, Some(BTreeMap::from([(founding, 1)])));
        }
        let _prepared = replay_successors(&chain, &restored);
        assert_eq!(restored.committed_height(), 3);
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            chain.state().verify_replayed_state_commitment().unwrap()
        );
        assert_eq!(
            CapturedStateSnapshot::capture(&restored).unwrap().as_json(),
            CapturedStateSnapshot::capture(chain.state())
                .unwrap()
                .as_json()
        );
    }

    fn header_after(chain: &CertifiedTestChain, height: u64) -> BlockHeader {
        let parent = chain.committed(height);
        BlockHeader::new(
            std::num::NonZeroU64::new(height + 1).unwrap(),
            Some(parent.block_hash()),
            None,
            parent.block_time_ms() + 1_000,
            0,
        )
    }

    #[test]
    fn keyed_snapshot_is_a_claim_until_its_complete_state_matches_the_certified_successor() {
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let certified = chain
            .committed(3)
            .commitment()
            .execution
            .parent_world_state_root;
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        assert_eq!(restored.committed_height(), 2);
        let tip = restored.view().native_execution_tip().unwrap();
        assert_eq!(tip.height(), 2);
        // The decoded State has no version at its tip: nothing executes on the claim.
        assert!(restored.keyed_versions.lock().published_at(tip).is_none());
        assert!(matches!(
            restored.try_block(header_after(&chain, 2)),
            Err(StateBlockStartError::Storage(StateStorageAdmissionError::UnsupportedRuntime { reason, .. }))
                if reason.contains("native replay")
        ));
        assert!(restored.authenticate_restored_keyed_state().unwrap());
        let cut = restored
            .keyed_versions
            .lock()
            .published_at(tip)
            .cloned()
            .unwrap();
        assert_eq!(KeyedStateRoot(cut.published.root()), certified);
        // The same published State that original execution retained at that height.
        let original = chain
            .state()
            .keyed_versions
            .lock()
            .published_at(tip)
            .cloned()
            .unwrap();
        assert_eq!(cut.published.root(), original.published.root());
        assert_eq!(cut.schema.digest, original.schema.digest);
        // Restoration rebuilds P_h only: the restored height serves no row proof.
        assert!(cut.execution.is_none() && original.execution.is_some());
        // The claim is discharged once, and the successor is admitted on the restored parent.
        assert!(!restored.authenticate_restored_keyed_state().unwrap());
        assert!(restored.try_block(header_after(&chain, 2)).is_ok());
    }

    fn replay_successors(
        chain: &CertifiedTestChain,
        restored: &Arc<State>,
    ) -> crate::sumeragi::node::Prepared {
        crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
            state: Arc::clone(restored),
            events: tokio::sync::broadcast::channel(16).0,
            genesis: None,
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        })
        .expect("authenticate complete State before replaying its certified successors")
    }

    #[test]
    fn keyed_snapshot_successor_replay_reproduces_original_publication() {
        let (mut chain, snapshot) = keyed_chain_with_snapshot();
        chain.commit(Vec::new());
        let original = chain.state().verify_replayed_state_commitment().unwrap();
        let original_tip = chain.state().view().native_execution_tip().unwrap();
        let original_snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        let restored: Arc<State> = Arc::from(decode(&chain, snapshot.as_json()).unwrap());
        assert_eq!(restored.committed_height(), 2);
        let prepared = replay_successors(&chain, &restored);
        assert_eq!(restored.committed_height(), 4);
        assert_eq!(restored.view().native_execution_tip(), Some(original_tip));
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            original
        );
        assert_eq!(
            CapturedStateSnapshot::capture(&restored).unwrap().as_json(),
            original_snapshot.as_json(),
            "successor replay reproduces every serialized State field and undo"
        );
        assert!(
            restored
                .keyed_state_rows(
                    restored.view(),
                    &chain.committed(4),
                    &[("state.network_id".to_owned(), Vec::new())],
                    &restored.ivm_execution_budget(),
                )
                .is_ok(),
            "the replayed height owns its pre-tail execution and serves certified row proofs"
        );
        drop(prepared);
    }

    /// A new root whose signed genesis schedules the kernel adoption at height four and the
    /// keyed cutover at height five. The universal lane admits support under Parliament's
    /// module, as deployed nodes configure it.
    fn scheduled_keyed_root() -> CertifiedTestChain {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            crypto_admission_policy::CryptoAdmissionPolicyV1,
            parameter::{Parameter, RuntimeUpgradePolicyV1},
            prelude::*,
            runtime::lifecycle::RuntimeNoticeV1,
        };
        use iroha_test_samples::ALICE_ID;

        let key = |seed: u8| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
        let world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
        let mut config = TestChainConfig::new(world, 1_000);
        config.genesis_key = key(0x51);
        config.validator_keys = Some((0x52..=0x55).map(key).collect());
        let floor = RuntimeNoticeV1 {
            blocks: 3,
            ms: 1_000,
            approval_cushion_ms: 500,
        };
        let notice = RuntimeUpgradePolicyV1 {
            activation: floor,
            disable: floor,
            support_window_blocks: std::num::NonZeroU64::MIN,
        };
        let (recipe, _) =
            runtime::keyed_state::genesis_recipe([4, 5], [[0x43; 32], [0xac; 32]]).unwrap();
        config.genesis_parameters.extend([
            Parameter::Custom(notice.to_custom_parameter().unwrap()),
            Parameter::Custom(recipe),
        ]);
        let mut nexus = iroha_config::parameters::actual::Nexus::default();
        nexus.governance.default_module = Some("parliament".to_owned());
        nexus.governance.modules.insert(
            "parliament".to_owned(),
            iroha_config::parameters::actual::GovernanceModule {
                module_type: Some("parliament_sortition_jit".to_owned()),
                ..Default::default()
            },
        );
        config.nexus = Some(nexus);
        let crypto =
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::MlDsa]).unwrap();
        let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, crypto).unwrap();
        CertifiedTestChain::from_prepared(prepared).unwrap()
    }

    /// The cutover block executes on a World root and publishes the first keyed one, so its
    /// snapshot is the first a restart may accept. No earlier snapshot of this root and no
    /// cutover snapshot without its certified successor can stand in for original execution.
    #[test]
    fn the_first_snapshot_of_a_governed_cutover_restores_only_under_its_successor() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            isi::runtime_upgrade::AttestRuntimeSupportV1,
            runtime::{keyed_state::profile_id, lifecycle::ChangeSetStatusV1},
        };
        use iroha_test_samples::ALICE_KEYPAIR;

        let mut chain = scheduled_keyed_root();
        let committee: Vec<_> = chain
            .validators()
            .iter()
            .map(|(peer, _)| peer.public_key().clone())
            .collect();
        // Every validator signs its own support for both schedules. Another account relays
        // the statements as ordinary transactions of one certified block.
        let mut support = Vec::new();
        {
            let view = chain.state().view();
            let world = view.world();
            assert_eq!(world.runtime_change_sets().len(), 2);
            for (id, _) in world.runtime_change_sets().iter() {
                for seed in 0x52..=0x55 {
                    let validator = KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa);
                    support.push(
                        runtime::attestation::sign_support(
                            world, &committee, 1, *id, &validator, [0x75; 32],
                        )
                        .expect("this release supports both scheduled successors"),
                    );
                }
            }
        }
        let relayed: Vec<_> = support
            .into_iter()
            .map(|attestation| {
                chain.sign(
                    &ALICE_KEYPAIR,
                    [AttestRuntimeSupportV1 { attestation }.into()],
                    1_999,
                )
            })
            .collect();
        assert_eq!(chain.commit_at(2_000, relayed), [true; 8]);
        chain.commit_at(3_000, Vec::new());
        chain.commit_at(4_000, Vec::new());
        let before = CapturedStateSnapshot::capture(chain.state()).unwrap();
        let world_only = chain.committed(4).commitment().execution.world_state_root;
        assert!(!runtime::keyed_state::selected(
            chain.state().world_view().runtime_selection()
        ));

        chain.commit_at(5_000, Vec::new());
        {
            let world = chain.state().world_view();
            assert_eq!(world.runtime_selection().commitment_profile, profile_id());
            for (_, record) in world.runtime_change_sets().iter() {
                assert_eq!(
                    record.status,
                    ChangeSetStatusV1::Activated(record.change_set.effective_height)
                );
                assert_eq!(record.attestations.len(), 4);
            }
        }
        let cutover = CapturedStateSnapshot::capture(chain.state()).unwrap();
        let published = chain.state().verify_replayed_state_commitment().unwrap();
        let executed = chain.committed(5).commitment().execution;
        assert_eq!(executed.parent_world_state_root, world_only);
        assert_ne!(published, world_only);
        assert!(matches!(
            decode(&chain, cutover.as_json()),
            Err(StateRestoreError::SuccessorRequired { height: 5 })
        ));

        chain.commit_at(6_000, Vec::new());
        assert_eq!(
            chain
                .committed(6)
                .commitment()
                .execution
                .parent_world_state_root,
            published
        );
        chain.commit_at(7_000, Vec::new());
        assert!(matches!(
            decode(&chain, before.as_json()),
            Err(StateRestoreError::NativeExecutionReplayRequired)
        ));
        let restored: Arc<State> = Arc::from(decode(&chain, cutover.as_json()).unwrap());
        assert_eq!(restored.committed_height(), 5);
        let _prepared = replay_successors(&chain, &restored);
        assert_eq!(restored.committed_height(), 7);
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            chain.state().verify_replayed_state_commitment().unwrap()
        );
        assert_eq!(
            CapturedStateSnapshot::capture(&restored).unwrap().as_json(),
            CapturedStateSnapshot::capture(chain.state())
                .unwrap()
                .as_json(),
            "the restored root reproduces the original publication above the cutover"
        );
    }

    #[test]
    fn native_schema_is_funded_once_by_its_original_pool_until_the_last_reader() {
        use iroha_allocation::AllocationBudget;
        use iroha_data_model::runtime::definition::DefinitionId;
        let mut world = World::new();
        runtime::keyed_state::install_for_test(&mut world);
        let view = world.view();
        let selection = view.runtime_selection();
        let cached = schema_for(selection).unwrap();
        let tables = cached.schema.tables();
        let retained = SelectedSchemaHandle::allocation_layout().size()
            + std::mem::size_of_val(tables)
            + std::mem::size_of_val(selection.installed_storage.as_slice())
            + tables
                .iter()
                .map(|table| {
                    table.id().len() + table.key_schema().len() + table.value_schema().len()
                })
                .sum::<usize>();
        let budget = AllocationBudget::new(retained);
        let blocker = budget.try_reserve_bytes(1).unwrap();
        assert!(matches!(
            schema_for_world(&view, &budget, None),
            Err(CutError::Deferred(_))
        ));
        assert_eq!(budget.reserved_bytes(), 1);
        drop(blocker);
        let original = schema_for_world(&view, &budget, None).unwrap();
        assert_eq!(original.digest, cached.digest);
        assert_eq!(budget.reserved_bytes(), retained);
        let reader = schema_for_world(&view, &budget, Some(&original)).unwrap();
        assert!(SelectedSchemaHandle::ptr_eq(&original, &reader));
        assert!(matches!(
            schema_for_world(&view, &AllocationBudget::new(0), Some(&original)),
            Err(CutError::Deferred(_))
        ));
        let catalog = runtime::release_catalog().unwrap();
        let mut missing = selection.clone();
        missing
            .installed_storage
            .retain(|id| *id != catalog.keyed_storage[0]);
        assert!(matches!(
            SelectedStateSchema::resolve_native_funded(catalog, &missing, &budget, Some(&original)),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        let mut substituted = selection.clone();
        substituted.installed_storage.push(DefinitionId([0xff; 32]));
        substituted.installed_storage.sort_unstable();
        assert!(matches!(
            SelectedStateSchema::resolve_native_funded(
                catalog,
                &substituted,
                &budget,
                Some(&original)
            ),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        drop(original);
        assert_eq!(budget.reserved_bytes(), retained);
        drop(reader);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn funded_queue_payment_recovers_from_the_authenticated_publication() {
        use crate::sumeragi::test_chain::{
            Signers,
            native_payment::{QueuedPayment, assert_single_effect, queued_payment},
        };
        let QueuedPayment {
            mut chain,
            queue,
            original,
            body,
            admission: _admission,
        } = queued_payment();
        let directory = |state: &State| {
            state
                .keyed_versions
                .lock()
                .current
                .as_ref()
                .unwrap()
                .schema
                .clone()
        };
        let genesis_schema = directory(chain.state());
        let mut pending = chain.begin_available_proposal(body).unwrap();
        pending.publish(Signers::Quorum).unwrap();
        drop(pending);
        assert!(SelectedSchemaHandle::ptr_eq(
            &genesis_schema,
            &directory(chain.state())
        ));
        assert_eq!(queue.queued_len(), 0);
        assert_single_effect(chain.state(), &original, 2);
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        let paid = chain.state().verify_replayed_state_commitment().unwrap();
        let restored: Arc<State> = Arc::from(
            crate::snapshot::tests::reopen_paid_snapshot_at_write_cuts(&mut chain),
        );
        assert_eq!(
            chain
                .committed(3)
                .commitment()
                .execution
                .parent_world_state_root,
            paid
        );
        assert!(restored.authenticate_restored_keyed_state().unwrap());
        let restored_schema = directory(&restored);
        assert!(restored_schema.belongs_to(&restored.ivm_execution_budget()));
        assert!(!SelectedSchemaHandle::ptr_eq(
            &restored_schema,
            &genesis_schema
        ));
        assert_eq!(
            CapturedStateSnapshot::capture(&restored).unwrap().as_json(),
            snapshot.as_json()
        );
        assert_single_effect(&restored, &original, 2);
        let _prepared = replay_successors(&chain, &restored);
        assert!(SelectedSchemaHandle::ptr_eq(
            &restored_schema,
            &directory(&restored)
        ));
        // The signed clock input advances history. Neither forward execution nor
        // promotion of H2 membership during replay may debit the payment again.
        assert_single_effect(chain.state(), &original, 3);
        assert_single_effect(&restored, &original, 3);
        assert_eq!(
            restored.verify_replayed_state_commitment().unwrap(),
            chain.state().verify_replayed_state_commitment().unwrap()
        );
        assert_eq!(
            CapturedStateSnapshot::capture(&restored).unwrap().as_json(),
            CapturedStateSnapshot::capture(chain.state())
                .unwrap()
                .as_json(),
        );
    }

    #[test]
    fn keyed_restore_rejects_state_level_and_world_differences() {
        let (chain, snapshot) = keyed_chain_with_snapshot();
        // A State-level field outside World, which no LtHash root ever covered.
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        {
            let mut topology = restored.commit_topology.block();
            topology.pop().expect("the fixture committee");
            topology.commit();
        }
        let tip = restored.view().native_execution_tip().unwrap();
        assert!(matches!(
            restored.authenticate_restored_keyed_state(),
            Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 2, .. })
        ));
        // A refused claim stays a claim: no version, no execution.
        assert!(restored.keyed_versions.lock().published_at(tip).is_none());
        assert!(restored.try_block(header_after(&chain, 2)).is_err());

        // A policy cell the node installs from its configuration.
        let mut restored = decode(&chain, snapshot.as_json()).unwrap();
        let mut governance = restored.gov.clone();
        governance.citizenship_bond_amount = iroha_primitives::numeric::Numeric::from(7_u32)
            .try_into()
            .expect("fixture bond quantity");
        restored.set_gov(governance);
        assert!(matches!(
            restored.authenticate_restored_keyed_state(),
            Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 2, .. })
        ));

        // A World row.
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        {
            let mut world = restored.world.block();
            let (id, value) = iroha_data_model::IntoKeyValue::into_key_value(
                iroha_data_model::account::Account::new(iroha_test_samples::ALICE_ID.clone())
                    .build(&iroha_test_samples::ALICE_ID),
            );
            world.accounts.insert(id, value);
            world.commit();
        }
        assert!(matches!(
            restored.authenticate_restored_keyed_state(),
            Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 2, .. })
        ));
    }

    /// An altered copy of a snapshot, the member it changes and how.
    struct Alteration {
        member: String,
        change: &'static str,
        text: String,
    }

    /// For each member of the canonical snapshot `text`, of its World, runtime and membership: one
    /// copy per kind of scalar with one scalar changed, and one copy without the first row.
    /// Undo images are skipped: no root binds them, and a restored node never reads them. Its
    /// tip has a certified successor, so no block replaces it, and an election refuses a
    /// predecessor that this process did not execute.
    fn alterations(text: &str) -> Vec<Alteration> {
        type Edits =
            std::collections::BTreeMap<(String, &'static str), (std::ops::Range<usize>, String)>;

        fn string_end(bytes: &[u8], start: usize) -> usize {
            let mut at = start + 1;
            while bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            at + 1
        }

        /// Visit the value at `start` and return its end. Without `edits` it is only skipped.
        fn visit<'a>(
            text: &'a str,
            start: usize,
            path: &mut Vec<&'a str>,
            mut edits: Option<&mut Edits>,
        ) -> usize {
            let bytes = text.as_bytes();
            let depth = match path.first() {
                Some(&("world" | "nexus_runtime" | "transactions" | "sccp")) => 2,
                _ => 1,
            };
            let member = path
                .iter()
                .take(depth)
                .copied()
                .collect::<Vec<_>>()
                .join(".");
            if matches!(bytes[start], b'{' | b'[') {
                let object = bytes[start] == b'{';
                let mut at = start + 1;
                let mut first = None;
                while !matches!(bytes[at], b'}' | b']') {
                    if bytes[at] == b',' {
                        at += 1;
                    }
                    let row = at;
                    let mut key = "";
                    if object {
                        let end = string_end(bytes, at);
                        key = &text[row + 1..end - 1];
                        at = end + 1;
                    }
                    // A table or cell keeps its value in `blocks`. The transaction membership
                    // is one level higher: its older rows are in `blocks`, its newest in
                    // `latest_block`.
                    let wrapper = (key == "blocks" && path.len() == depth)
                        || (key == "latest_block" && path.as_slice() == ["transactions"]);
                    if object && key == "revert" {
                        at = visit(text, at, path, None);
                    } else if object && !wrapper {
                        path.push(key);
                        at = visit(text, at, path, edits.as_deref_mut());
                        path.pop();
                    } else {
                        at = visit(text, at, path, edits.as_deref_mut());
                    }
                    first.get_or_insert_with(|| row..at + usize::from(bytes[at] == b','));
                }
                // Children come first, so a table loses a row and not its undo image.
                if let (Some(edits), Some(row)) = (edits, first)
                    && path.len() == depth
                {
                    edits
                        .entry((member, "first row"))
                        .or_insert((row, String::new()));
                }
                return at + 1;
            }
            let end = if bytes[start] == b'"' {
                string_end(bytes, start)
            } else {
                start
                    + bytes[start..]
                        .iter()
                        .position(|byte| matches!(byte, b',' | b'}' | b']'))
                        .expect("a scalar inside the snapshot object")
            };
            let raw = &text[start..end];
            let altered = match raw {
                "null" => None,
                "true" => Some(("flag", "false".to_owned())),
                "false" => Some(("flag", "true".to_owned())),
                _ if bytes[start] == b'"' => raw
                    .rfind(|symbol: char| symbol.is_ascii_alphanumeric())
                    .map(|index| {
                        let symbol = if raw.as_bytes()[index] == b'0' {
                            "1"
                        } else {
                            "0"
                        };
                        let mut altered = raw.to_owned();
                        altered.replace_range(index..=index, symbol);
                        ("text", altered)
                    }),
                _ => raw
                    .parse::<u128>()
                    .ok()
                    .map(|number| ("number", number.checked_sub(1).unwrap_or(1).to_string())),
            };
            if let (Some(edits), Some((kind, altered))) = (edits, altered) {
                edits.entry((member, kind)).or_insert((start..end, altered));
            }
            end
        }

        let mut edits = Edits::new();
        assert_eq!(
            visit(text, 0, &mut Vec::new(), Some(&mut edits)),
            text.len()
        );
        edits
            .into_iter()
            .map(|((member, change), (range, altered))| {
                let mut text = text.to_owned();
                text.replace_range(range, &altered);
                Alteration {
                    member,
                    change,
                    text,
                }
            })
            .collect()
    }

    /// Every member of a snapshot: an altered copy is refused, by the decoder or by the
    /// certified root, or restores exactly the original State.
    #[test]
    fn keyed_restore_refuses_an_altered_value_of_every_snapshot_member() {
        // No root binds these two and nothing executes from them: the accumulator of the
        // predecessor profile (G1-D5) and the delivery buffer, which publication leaves empty.
        const UNBOUND: [&str; 2] = ["world.external_event_buf", "world.state_accumulator"];
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let mut refused_by_root = std::collections::BTreeSet::new();
        for altered in alterations(snapshot.as_json()) {
            let Alteration {
                member,
                change,
                text,
            } = altered;
            assert!(text != snapshot.as_json(), "{member}: {change}");
            if UNBOUND.contains(&member.as_str()) {
                continue;
            }
            let Ok(restored) = decode(&chain, &text) else {
                continue;
            };
            match restored.authenticate_restored_keyed_state() {
                Ok(authenticated) => {
                    assert!(authenticated, "lost claim after {member}: {change}");
                    assert!(
                        CapturedStateSnapshot::capture(&restored).unwrap().as_json()
                            == snapshot.as_json(),
                        "authenticated another State after {member}: {change}"
                    );
                }
                Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 2, .. }) => {
                    refused_by_root.insert(member);
                }
                Err(WorldStateVerificationError::Capture(_)) => {}
                Err(other) => panic!("local failure after {member}: {change}: {other}"),
            }
        }
        // Well-formed differences that only the certified root can refuse.
        for member in [
            "commit_topology",
            "transactions.blocks",
            "transactions.transactions",
        ] {
            assert!(
                refused_by_root.contains(member),
                "{member}: {refused_by_root:?}"
            );
        }
        assert!(
            refused_by_root
                .iter()
                .any(|member| member.starts_with("world."))
        );
    }

    #[test]
    fn keyed_restore_rechecks_retained_prefix_and_successor_after_decode() {
        use std::num::NonZeroUsize;

        for damaged in 1..=4 {
            let mut world = World::new();
            runtime::keyed_state::install_for_test(&mut world);
            let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
            chain.commit(Vec::new());
            chain.commit(Vec::new());
            let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
            chain.commit(Vec::new());
            let restored = decode(&chain, snapshot.as_json()).unwrap();
            let tip = restored.view().native_execution_tip().unwrap();
            assert_eq!(tip.height(), 3);
            // Decode already verified the original prefix. Leave both its pinned header
            // hashes and its decoded Kura cache untouched and damage only durable bytes.
            chain
                .kura()
                .corrupt_native_frame_for_test(NonZeroUsize::new(damaged).unwrap());
            assert!(
                matches!(
                    restored.authenticate_restored_keyed_state(),
                    Err(WorldStateVerificationError::Capture(_))
                ),
                "corrupt retained frame at {damaged}"
            );
            let versions = restored.keyed_versions.lock();
            assert!(versions.restored_claim().is_some());
            assert!(versions.published_at(tip).is_none());
        }
    }

    #[test]
    fn keyed_restore_rejects_missing_hot_and_historical_membership() {
        let (mut chain, _) = keyed_chain_with_snapshot();
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        chain.commit(Vec::new());
        let original = decode(&chain, snapshot.as_json()).unwrap();
        let membership = norito::json::to_json(&original.transactions).unwrap();
        assert_eq!(snapshot.as_json().matches(&membership).count(), 1);
        // Keep the frontier and canonical syntax intact. Both the freshly committed
        // transaction and the promoted height-two transaction own authenticated rows.
        let (prefix, entries) = membership.split_once(r#""transactions":["#).unwrap();
        let (hot, suffix) = entries.split_once(']').unwrap();
        assert!(!hot.is_empty());
        let (latest, history) = membership.split_once(r#""blocks":{"#).unwrap();
        assert_ne!(history, "}}");
        for changed in [
            format!(r#"{prefix}"transactions":[]{suffix}"#),
            format!(r#"{latest}"blocks":{{}}}}"#),
        ] {
            let raw = snapshot.as_json().replacen(&membership, &changed, 1);
            let restored = decode(&chain, &raw).expect("well-formed subset of membership");
            assert!(matches!(
                restored.authenticate_restored_keyed_state(),
                Err(WorldStateVerificationError::RestoredKeyedMismatch { height: 3, .. })
            ));
            assert!(restored.keyed_versions.lock().current.is_none());
        }
    }

    #[test]
    fn retired_version_stays_funded_until_its_last_reader_releases_it() {
        let (mut chain, _) = keyed_chain_with_snapshot();
        let state = Arc::clone(chain.state());
        let tip = state.view().native_execution_tip().unwrap();
        let budget = state.world.sccp_committee_generations.allocation_budget();
        let (ready, pinned) = std::sync::mpsc::sync_channel(0);
        let (release, retired) = std::sync::mpsc::sync_channel(0);
        let reader = Arc::clone(&state);
        let handle = std::thread::spawn(move || {
            let cut = reader
                .keyed_versions
                .lock()
                .published_at(tip)
                .unwrap()
                .clone();
            ready.send(()).unwrap();
            let expected = retired.recv().unwrap();
            assert_eq!(cut.published.root(), expected);
            assert!(cut.execution.is_some());
            assert!(!cut.published.is_empty());
        });
        pinned.recv().unwrap();
        chain.commit(Vec::new());
        let certified = chain
            .committed(4)
            .commitment()
            .execution
            .parent_world_state_root;
        assert!(state.keyed_versions.lock().published_at(tip).is_some());
        chain.commit(Vec::new());
        assert!(state.keyed_versions.lock().published_at(tip).is_none());
        let before = budget.reserved_bytes();
        release.send(certified.0).unwrap();
        handle.join().unwrap();
        assert!(budget.reserved_bytes() < before);
        state.verify_replayed_state_commitment().unwrap();
    }

    #[test]
    fn every_selected_table_and_cell_opens_against_the_certified_publication() {
        use iroha_data_model::sumeragi_finality::keyed_schema::TableShape;
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        assert!(restored.authenticate_restored_keyed_state().unwrap());
        let tip = restored.view().native_execution_tip().unwrap();
        let cut = restored
            .keyed_versions
            .lock()
            .published_at(tip)
            .unwrap()
            .clone();
        let source = chain
            .state()
            .keyed_versions
            .lock()
            .published_at(tip)
            .unwrap()
            .clone();
        let certified = chain
            .committed(3)
            .commitment()
            .execution
            .parent_world_state_root;
        let mut total = 0;
        for table in source.schema.schema.tables() {
            let id = table.id();
            let mut values = Vec::new();
            total += source
                .published
                .visit_table(id, source.published.len(), |key, value| {
                    values.push((key.to_vec(), value.to_vec()));
                    Ok::<_, ()>(())
                })
                .unwrap();
            if table.shape() == TableShape::Cell {
                assert_eq!(values.len(), 1, "{id}");
                assert!(values[0].0.is_empty(), "{id}");
            }
            let rows: Vec<_> = values
                .iter()
                .map(|(k, v)| (k.as_slice(), v.as_slice()))
                .collect();
            let proof = cut
                .published
                .prove_range(id, &[], None, rows.len())
                .unwrap();
            let verify = |rows: &[(&[u8], &[u8])]| {
                proof.verify(
                    &source.schema.digest,
                    certified.payload(),
                    id,
                    &[],
                    None,
                    rows,
                )
            };
            assert!(verify(&rows), "{id}");
            if let Some((first, rest)) = rows.split_first() {
                assert!(!verify(rest), "omitted {id}");
                let mut altered = first.1.to_vec();
                altered.push(0);
                let mut replaced = rows.clone();
                replaced[0].1 = &altered;
                assert!(!verify(&replaced), "substituted {id}");
            } else {
                assert!(!verify(&[(b"extra", b"")]), "extra {id}");
            }
        }
        assert_eq!(total, source.published.len());
        assert_eq!(total, cut.published.len());
    }

    #[test]
    fn keyed_restore_local_refusal_keeps_the_claim_for_the_same_source() {
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        let budget = restored.ivm_execution_budget();
        let claim = restored.keyed_versions.lock().restored_claim().unwrap();
        let blocker = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        let result = restored.authenticate_restored_keyed_state();
        drop(blocker);
        assert!(
            matches!(
                result,
                Err(WorldStateVerificationError::KeyedDeferred(_)
                    | WorldStateVerificationError::KeyedAdmission(_))
            ),
            "{result:?}"
        );
        assert!(restored.keyed_versions.lock().restored_claim() == Some(claim));
        assert!(restored.authenticate_restored_keyed_state().unwrap());
        assert!(!restored.authenticate_restored_keyed_state().unwrap());
    }

    /// The archived-history reader authenticates the block pair. This comparison alone ties
    /// that pair to the snapshot's claim, so each claimed field must be refused by itself.
    #[test]
    fn taira_snapshot_claim_matches_every_field_of_its_certified_pair() {
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        let claim = restored.keyed_versions.lock().restored_claim().unwrap();
        let view = chain.state().view();
        let block = chain.committed(2);
        let successor = CertifiedChain::new(&view).unwrap().certified(3).unwrap();
        assert_eq!(
            State::taira_snapshot_header(claim, &block, &successor).unwrap(),
            block.block().header()
        );

        let refused = |claim, expected: &str| {
            assert!(matches!(
                State::taira_snapshot_header(claim, &block, &successor),
                Err(WorldStateVerificationError::Capture(reason)) if reason.contains(expected)
            ));
        };
        let foreign = chain.committed(3);
        refused(
            RestoredKeyedClaim {
                certified: foreign.commitment().execution.world_state_root,
                ..claim
            },
            "certified successor",
        );
        let altered =
            |alter: fn(&mut NativeExecutionTipRecord, &CommittedBlock)| RestoredKeyedClaim {
                tip: claim.tip.altered_for_test(|tip| alter(tip, &foreign)),
                ..claim
            };
        refused(altered(|tip, _| tip.height += 1), "certified tip");
        refused(
            altered(|tip, foreign| tip.iroha_hash = foreign.block_hash()),
            "certified tip",
        );
        refused(
            altered(|tip, foreign| tip.core_hash = foreign.core_hash().0),
            "certified tip",
        );
        refused(
            altered(|tip, foreign| tip.result = foreign.result().0),
            "certified tip",
        );
        refused(
            altered(|tip, _| {
                tip.root_scope = SumeragiRootScope::Dataspace {
                    parent_network_id: NetworkId::from_genesis_hash(tip.iroha_hash),
                    dataspace_id: DataSpaceId::new(7),
                };
            }),
            "certified tip",
        );
    }

    #[test]
    fn keyed_restore_requires_the_exact_stored_tip() {
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        let claim = restored.keyed_versions.lock().restored_claim().unwrap();
        // The claim names the certified root of another height.
        let foreign = chain.committed(3).commitment().execution.world_state_root;
        assert_ne!(foreign, claim.certified);
        restored
            .keyed_versions
            .lock()
            .claim_restored(RestoredKeyedClaim {
                tip: claim.tip,
                certified: foreign,
            });
        assert!(matches!(
            restored.authenticate_restored_keyed_state(),
            Err(WorldStateVerificationError::Capture(reason))
                if reason.contains("certified successor")
        ));
        // An LtHash State carries no claim and is left untouched.
        let lthash = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1000)).unwrap();
        assert!(!lthash.state().authenticate_restored_keyed_state().unwrap());
    }

    #[test]
    fn rejected_snapshot_claim_cannot_advance_the_durable_runtime_floor() {
        use iroha_data_model::runtime::{
            checkpoint::{RuntimeAdoptionAnchorV1, RuntimeBoundaryV1},
            lifecycle::AdoptionRecordV1,
        };

        let (chain, snapshot) = keyed_chain_with_snapshot();
        let restored = decode(&chain, snapshot.as_json()).unwrap();
        let hash = chain.committed(1).block_hash();
        runtime::activate_additions_for_testing(
            &restored.world,
            runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
        )
        .unwrap();
        {
            // The local snapshot signature cannot authorize a fabricated history
            // boundary. Change a selected State field too, so its complete claim
            // necessarily fails independently of the boundary table's profile.
            let mut topology = restored.commit_topology.block();
            topology.pop().expect("the fixture committee");
            topology.commit();
            let mut world = restored.world.block();
            world.runtime_boundaries.insert(
                1,
                RuntimeBoundaryV1::AdoptionAnchor(RuntimeAdoptionAnchorV1 {
                    record: AdoptionRecordV1 {
                        network: chain.network_id(),
                        height: 1,
                        block_hash: *<HashOf<BlockHeader> as AsRef<[u8; 32]>>::as_ref(&hash),
                        predecessor_world_root: [0; 32],
                        imported_state_root: [0; 32],
                        committee: [0; 32],
                        selection: runtime::release_catalog().unwrap().baseline_id,
                        authorization: [0; 32],
                    },
                    attestations: Vec::new(),
                }),
            );
            world.commit();
        }
        assert!(runtime::checkpoint::history_boundary(&restored.world_view(), 0).is_some());
        assert!(chain.kura().history_boundary().is_none());
        let result = crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
            state: Arc::from(restored),
            events: tokio::sync::broadcast::channel(1).0,
            genesis: None,
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        });
        assert!(matches!(
            result,
            Err(crate::sumeragi::node::NodeError::Replay { height: 2, .. })
        ));
        assert!(chain.kura().history_boundary().is_none());
        assert!(
            !chain
                .kura()
                .store_root()
                .join("runtime-history-boundary.norito")
                .exists()
        );
    }

    #[test]
    fn restart_defers_when_the_pool_cannot_hold_the_cold_state_image() {
        use crate::sumeragi::node::{NodeError, PrepareInputs};
        use iroha_allocation::AllocationRefusal;
        // Keep earlier EBR retirement from refunding the occupied pool mid-check.
        let _epoch = crossbeam_epoch::pin();
        let (chain, snapshot) = keyed_chain_with_snapshot();
        let capacity = |deferred: &crate::execution_attempt::ExecutionDeferred| {
            matches!(
                deferred.allocation_refusal(),
                Some(AllocationRefusal::Capacity { .. })
            )
        };

        // The terminal audit after replay (§16.5 P6): an occupied pool says nothing about
        // the State, so startup defers instead of failing replay.
        let budget = chain.state().ivm_execution_budget();
        let occupied = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        let refused = chain
            .state()
            .verify_replayed_state_commitment()
            .expect_err("the cold image does not fit an occupied pool");
        let deferred = refused
            .into_local_deferral()
            .unwrap_or_else(|error| panic!("a pool refusal is local, not {error}"));
        assert!(capacity(&deferred), "{deferred:?}");
        drop(occupied);
        // The same check passes once the pool frees: the refusal was local.
        chain.state().verify_replayed_state_commitment().unwrap();

        // Authentication of a restored snapshot claim, through node preparation.
        let restored: Arc<State> = Arc::from(decode(&chain, snapshot.as_json()).unwrap());
        let budget = restored.ivm_execution_budget();
        let occupied = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        match crate::sumeragi::node::prepare(PrepareInputs {
            state: Arc::clone(&restored),
            events: tokio::sync::broadcast::channel(1).0,
            genesis: None,
            genesis_account: chain.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        }) {
            Err(NodeError::Deferred(deferred)) => assert!(capacity(&deferred), "{deferred:?}"),
            Err(other) => panic!("an occupied pool defers restart, not {other:?}"),
            Ok(_) => panic!("the cold image cannot be built in an occupied pool"),
        }
        drop(occupied);
        // The claim was not discharged by the refusal; it authenticates once the pool frees.
        assert!(restored.authenticate_restored_keyed_state().unwrap());
        assert!(!restored.authenticate_restored_keyed_state().unwrap());
    }
}
