//! Verify original Taira lane carriers without decoding archived transactions as current blocks.
//! Every observation remains provisional until the whole prefix reaches this State publication.

use super::*;
use crate::query::native_receipts::lane_payload::lane_context_fields;
use crate::state::{
    native_execution_tip::{advance_taira_current, taira_proof_error},
    validate_sumeragi_lane_state,
};
use iroha_allocation::{AllocatorRefusal, PrepaidSharedError};
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    sumeragi_finality::{
        ExecutionResultCommitment, SumeragiFinalityProof,
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::{TairaEncodingBoundaryV1, TairaHistoryV1, TairaOriginV1},
    },
    sumeragi_lanes::{SumeragiLaneFrontier, SumeragiLaneMergeSection, SumeragiLaneState},
};
use norito::core as ncore;

pub(super) struct LaneHistory {
    pub(super) boundary: TairaEncodingBoundaryV1,
    pub(super) walk: Option<TairaHistoryV1>,
}

/// The archive read job retains these original bytes and the same pool on refusal.
#[derive(Clone, Copy)]
pub(super) struct LaneContext<'a> {
    pub(super) carrier_height: u64,
    pub(super) carrier_hash: HashOf<BlockHeader>,
    payload: &'a [u8],
    budget: &'a AllocationBudget,
}

impl<'a> LaneContext<'a> {
    pub(super) fn read(
        bytes: &'a ChargedBuffer<u8>,
        budget: &'a AllocationBudget,
    ) -> Result<Self, Attempt<io::Error>> {
        if !bytes.belongs_to(budget) {
            return Err(invalid("Taira lane context belongs to another pool").into());
        }
        let (carrier_height, carrier_hash, payload) =
            ncore::classify_decode_attempt(|| lane_context_fields(bytes.as_slice()))
                .map_err(|error| canonical_decode_attempt_error(error, invalid))?;
        Ok(Self {
            carrier_height,
            carrier_hash,
            payload,
            budget,
        })
    }
}

// The pending source borrows the exact field checked against R. Only validation
// under the original pool can release a source for LanePayloadRead.
pub(super) struct PendingLaneSource<'a> {
    context: LaneContext<'a>,
    source: TairaLaneSource,
}

/// Pinned input for the same funded lane-payload reader used by ordinary carriers.
/// Only this module can select it, after joining the original result and complete lane state.
pub(crate) struct TairaLaneSource {
    network: NetworkId,
    height: u64,
    hash: HashOf<BlockHeader>,
    ordinary_root: iroha_crypto::Hash,
}

impl TairaLaneSource {
    pub(crate) fn inputs(&self) -> (NetworkId, u64, HashOf<BlockHeader>, iroha_crypto::Hash) {
        (self.network, self.height, self.hash, self.ordinary_root)
    }
}

impl<'a> PendingLaneSource<'a> {
    fn checked(
        network: NetworkId,
        header: BlockHeader,
        commitment: &ExecutionResultCommitment,
        context: &LaneContext<'a>,
    ) -> io::Result<Self> {
        let height = header.height().get();
        let hash = header.hash();
        let ordinary_root = commitment.execution.ordinary_writes_root;
        if context.carrier_height != height
            || context.carrier_hash != hash
            || commitment.height != height
            || commitment.schedule.current.network_id != network
            || !commitment
                .native_lanes
                .verify(network, height, ordinary_root)
            || !commitment
                .native_lanes
                .matches_state_payload(network, height, context.payload)
                .map_err(invalid)?
        {
            return Err(invalid(format!(
                "Taira lane context differs from its certified carrier at height {height}"
            )));
        }
        Ok(Self {
            context: *context,
            source: TairaLaneSource {
                network,
                height,
                hash,
                ordinary_root,
            },
        })
    }

    // Prepay the entire canonical lane-subtree allocation ceiling plus its counter.
    // No write/casting graph or second projection frame is decoded here. Only fixed
    // observations can leave the scope. The lane graph drops before its reservation.
    pub(super) fn validate<T: Copy>(
        self,
        visit: impl FnOnce(&SumeragiLaneState) -> io::Result<T>,
    ) -> Result<(TairaLaneSource, T), Attempt<io::Error>> {
        let payload = self.context.payload;
        let limits = norito::canonical_decode_limits(payload.len());
        let total = limits
            .max_total_allocated_bytes()
            .checked_add(ncore::DecodeBudgetContext::allocation_layout().size())
            .ok_or_else(|| invalid("Taira lane decode plan overflow"))?;
        let mut reservation = self
            .context
            .budget
            .try_reserve_bytes(total)
            .map_err(|error| payload_error(LanePayloadError::Admission(error)))?;
        let mut control_failure = None;
        let mut observed = None;
        let decoded = ncore::classify_decode_attempt(|| {
            let counter = ncore::DecodeBudgetContext::from_reservation(limits, &mut reservation)
                .map_err(|error| {
                    control_failure = Some(error);
                    norito::Error::LengthMismatch
                })?;
            ncore::with_prepaid_validation(&reservation, &counter, || {
                let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
                let (lanes, used) = ncore::decode_field_canonical::<SumeragiLaneState>(payload)?;
                if used != payload.len() {
                    return Err(norito::Error::LengthMismatch);
                }
                norito::codec::verify_exact_payload(&lanes, payload)?;
                validate_sumeragi_lane_state(self.source.network, self.source.height, &lanes)
                    .map_err(|_| norito::Error::InvalidValue {
                        context: "invalid Taira lane state",
                    })?;
                observed = Some(visit(&lanes));
                Ok(())
            })
        });
        if let Some(error) = control_failure {
            return Err(match error {
                original @ PrepaidSharedError::Allocator { .. } => Attempt::Deferred(
                    AllocatorRefusal::try_from(original)
                        .expect("physical decoder control refusal")
                        .into(),
                ),
                PrepaidSharedError::Reservation(_) => {
                    invalid("Taira lane decode plan changed").into()
                }
            });
        }
        decoded.map_err(|error| canonical_decode_attempt_error(error, invalid))?;
        Ok((
            self.source,
            observed.expect("validated complete lane state")?,
        ))
    }
}

impl LaneHistory {
    pub(super) fn open(capture: &HistoryCapture) -> io::Result<Option<Self>> {
        let kura = &capture.kura;
        if !kura.has_taira_archive() {
            return Ok(None);
        }
        let missing = || invalid("Taira lane history requires the commissioned archive");
        let origin = kura.taira_origin().ok_or_else(missing)?;
        let parent = kura.taira_archived_parent().ok_or_else(missing)?;
        let boundary = *kura.taira_encoding_boundary().ok_or_else(missing)?;
        let cut = kura.upgrade_checkpoint().ok_or_else(missing)?;
        boundary
            .validate(capture.network, cut.height, cut.block_hash)
            .map_err(invalid)?;
        if capture.chain_id.as_str() != TAIRA_CHAIN_ID_V1
            || origin.initial_epoch().network_id != capture.network
            || parent.genesis_hash() != origin.header().hash()
            || parent.network_id() != capture.network
            || parent.height() != boundary.last_archived
            || parent.block_hash() != boundary.archived_block
            || parent.result() != boundary.archived_result
            || kura.checkpoint_prefix_height().is_some()
            || capture.original_tip.root_scope() != SumeragiRootScope::Global
            || capture.original_tip.height() <= boundary.last_archived
        {
            return Err(invalid(
                "Taira lane archive differs from the captured global State",
            ));
        }
        Ok(Some(Self {
            boundary,
            walk: None,
        }))
    }

    // The physical frame and durable slot are joined by Kura::staged_taira_proof.
    // A local proof refusal leaves the cursor at the same predecessor.
    #[inline(never)]
    pub(super) fn archived<'a>(
        &self,
        proof: &SumeragiFinalityProof,
        context: &LaneContext<'a>,
        merges: bool,
    ) -> Result<
        (
            Self,
            PendingLaneSource<'a>,
            Option<SumeragiLaneMergeSection>,
        ),
        Attempt<io::Error>,
    > {
        let height = proof.height();
        let hash = proof.block_header.hash();
        if height > self.boundary.last_archived
            || (height == self.boundary.foundation_height && hash != self.boundary.foundation_block)
            || (height == self.boundary.last_archived && hash != self.boundary.archived_block)
        {
            return Err(invalid("Taira lane carrier differs from the commissioned archive").into());
        }
        let refusal = |error| taira_proof_error(error).map_rejection(invalid);
        let Some(mut walk) = self.walk.clone() else {
            let (origin, section) = if merges {
                TairaOriginV1::authenticate_with_lane_merge(proof)
            } else {
                TairaOriginV1::authenticate(proof).map(|origin| (origin, None))
            }
            .map_err(refusal)?;
            let source = PendingLaneSource::checked(
                self.boundary.network,
                origin.header(),
                origin.commitment(),
                context,
            )?;
            return Ok((
                Self {
                    boundary: self.boundary,
                    walk: Some(origin.into_history()),
                },
                source,
                section,
            ));
        };
        let (anchor, section) = if merges {
            walk.advance_with_lane_merge(proof)
        } else {
            walk.advance_with_source_anchor(proof)
                .map(|anchor| (anchor, None))
        }
        .map_err(refusal)?;
        if height == self.boundary.last_archived && anchor.result() != self.boundary.archived_result
        {
            return Err(invalid("Taira lane archive ends on a different result").into());
        }
        let source = PendingLaneSource::checked(
            self.boundary.network,
            anchor.header(),
            anchor.commitment(),
            context,
        )?;
        Ok((
            Self {
                boundary: self.boundary,
                walk: Some(walk),
            },
            source,
            section,
        ))
    }

    // As for an archive edge, return a provisional cursor. The original owner
    // cannot advance until the caller has accepted this exact historical read.
    #[inline(never)]
    pub(super) fn current<'a>(
        &self,
        block: &iroha_data_model::block::SignedBlock,
        context: &LaneContext<'a>,
    ) -> Result<(Self, PendingLaneSource<'a>), Attempt<io::Error>> {
        if block.header().height().get() <= self.boundary.last_archived {
            return Err(invalid("Taira archived carrier requires its original proof").into());
        }
        block.validate_output_merkle_cache().map_err(invalid)?;
        let mut walk = self
            .walk
            .clone()
            .ok_or_else(|| invalid("missing original Taira prefix"))?;
        let verified = advance_taira_current(&mut walk, &self.boundary, block)
            .map_err(|error| error.map_rejection(invalid))?;
        verified
            .verify_global_scope(self.boundary.network, TAIRA_CHAIN_ID_V1)
            .map_err(invalid)?;
        let source = PendingLaneSource::checked(
            self.boundary.network,
            verified.header(),
            verified.commitment(),
            context,
        )?;
        Ok((
            Self {
                boundary: self.boundary,
                walk: Some(walk),
            },
            source,
        ))
    }

    pub(super) fn tip(&self) -> io::Result<(u64, [u8; 32], [u8; 32])> {
        self.walk
            .as_ref()
            .map(TairaHistoryV1::tip)
            .ok_or_else(|| invalid("missing Taira lane history"))
    }

    pub(super) fn require_cut(
        &self,
        source: &TairaLaneSource,
        tip: crate::state::NativeExecutionTip,
        scope: Option<LaneEvidenceScope>,
    ) -> io::Result<()> {
        let (height, core, result) = self.tip()?;
        if height != source.height
            || (height == tip.height()
                && (source.hash != tip.iroha_hash()
                    || core != tip.core_hash().0
                    || result != tip.result().0))
            || scope.is_some_and(|scope| {
                height == scope.admission_parent_height
                    && (source.hash != scope.admission_parent_hash
                        || core != scope.admission_parent_core_hash
                        || result != scope.admission_parent_result)
            })
        {
            return Err(invalid(
                "Taira lane carrier differs from its original execution cut",
            ));
        }
        Ok(())
    }
}

/// The merged frontier of one incarnation in a certified lane State: its live record, or its
/// custody row after retirement.
pub(super) fn frontier_of(
    lanes: &SumeragiLaneState,
    incarnation: &[u8; 32],
) -> Option<SumeragiLaneFrontier> {
    lanes
        .lanes
        .iter()
        .find(|record| &record.incarnation == incarnation)
        .map(|record| record.merged)
        .or_else(|| {
            lanes
                .custody
                .iter()
                .find(|row| &row.incarnation == incarnation)
                .map(|row| row.merged)
        })
}

impl HistoryScan {
    #[inline(never)]
    pub(super) fn observe_taira(
        &mut self,
        hash: HashOf<BlockHeader>,
        lookup: Option<&mut retired::Lookup>,
    ) -> Result<(), Attempt<io::Error>> {
        let history = self.taira.as_ref().expect("selected Taira lane history");
        let bytes = self
            .current_bytes
            .as_ref()
            .expect("original Taira lane context");
        let context = LaneContext::read(bytes, &self.budget)?;
        if context.carrier_height != self.next || context.carrier_hash != hash {
            return Err(invalid("Taira lane context changed its original journal identity").into());
        }
        let archived = self.next <= history.boundary.last_archived;
        let archived_merge;
        let (candidate, source, section) = if archived {
            if self.archived_proof.is_none() {
                self.archived_proof = Some(
                    self.kura
                        .staged_taira_proof(self.next, &self.budget)
                        .map_err(|error| error.map_rejection(invalid))?,
                );
            }
            let proof = self
                .archived_proof
                .as_ref()
                .expect("original archived proof");
            let (candidate, source, merge) = history.archived(proof, &context, lookup.is_some())?;
            archived_merge = merge;
            (candidate, source, archived_merge.as_ref())
        } else {
            let block = self.current.as_ref().expect("current Taira carrier");
            let (candidate, source) = history.current(block, &context)?;
            (candidate, source, block.lane_merge())
        };
        candidate.require_cut(&source.source, self.original_tip, self.evidence_cut)?;
        let carrier = LaneCarrier::taira(&source.source);
        let (source, (creation, frontier)) = source.validate(|lanes| {
            if let Some(followed) = self.followed.as_mut() {
                followed.observe(carrier, lanes, &self.selected);
                if archived {
                    followed.bind_cut_tips(lanes);
                }
            }
            let mut incarnation = Some(self.incarnation);
            let creation = if let Some(lookup) = lookup {
                let creation =
                    lookup.observe_parts(self.next, lanes, section, &mut self.selected)?;
                incarnation = lookup.incarnation();
                creation
            } else {
                self.selected.observe(self.next, lanes)?
            };
            Ok((creation, incarnation.and_then(|id| frontier_of(lanes, &id))))
        })?;
        // The archived State names each incarnation's last original block. A State that has
        // already forgotten the incarnation keeps the value it certified before.
        if archived && let Some(frontier) = frontier {
            self.lane_cut_tip = LaneCutTip::from_frontier(&frontier);
        }
        let bytes = self
            .current_bytes
            .take()
            .expect("authenticated original context");
        self.last = Some(carrier);
        if creation {
            self.created = Some(carrier);
            self.authority = Some(AuthorityRead::Payload(LanePayloadRead::from_taira(
                bytes,
                self.budget.clone(),
                &source,
            )));
        } else if self.next == self.selected_height() {
            self.tip_payload = Some(TipPayloadRead::Pending(LanePayloadRead::from_taira(
                bytes,
                self.budget.clone(),
                &source,
            )));
        }
        self.taira = Some(candidate);
        self.archived_proof = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::NativeExecutionProjectionV1,
        sumeragi::{
            certified_chain::{taira_suffix_fixture::SuffixAuthor, taira_test_committee},
            lanes::{lane_genesis_hash, lane_genesis_result},
            runtime_availability::tests::{fixed_lane_chain, fixed_lane_chain_at},
            test_chain::fixture_keys,
        },
    };
    use iroha_data_model::{
        sumeragi_finality::FinalityValidator,
        sumeragi_lanes::{SumeragiLaneCustody, SumeragiLaneCustodySigners, SumeragiLaneRecord},
    };
    use iroha_sumeragi::types::Hash32;

    fn proof(height: u64) -> SumeragiFinalityProof {
        let bytes: &[u8] = match height {
            1 => include_bytes!("../../../../../../fixtures/sumeragi/taira-adoption/1.norito"),
            2 => include_bytes!("../../../../../../fixtures/sumeragi/taira-adoption/2.norito"),
            3 => include_bytes!("../../../../../../fixtures/sumeragi/taira-adoption/3.norito"),
            _ => unreachable!(),
        };
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    }

    #[test]
    fn original_lane_context_requires_the_whole_state_and_the_same_funded_payload() {
        // A genuine ordinary execution supplies the context and witness. It exercises
        // the common lane checks but can never select the commissioned archive reader.
        let (chain, record, _epoch) = fixed_lane_chain();
        let mut scan = HistoryScan::open(chain.state(), record.lane, record.incarnation)
            .unwrap()
            .unwrap();
        assert!(scan.taira.is_none());
        let block = chain.committed(2);
        let hash = block.block().hash();
        let budget = chain.state().ivm_execution_budget();
        let archive = scan.archive.as_ref().unwrap();
        let bytes = archive.read_exact(2, hash).unwrap();
        let context = LaneContext::read(&bytes, &budget).unwrap();
        let check = |context: &LaneContext<'_>| {
            PendingLaneSource::checked(
                chain.network_id(),
                block.block().header(),
                block.commitment(),
                context,
            )
            .map(drop)
        };
        let mut altered = context;
        altered.payload = &context.payload[..context.payload.len() - 1];
        assert!(check(&altered).is_err());
        altered = context;
        altered.carrier_hash = chain.committed(3).block().hash();
        assert!(check(&altered).is_err());
        let (source, ()) = PendingLaneSource::checked(
            chain.network_id(),
            block.block().header(),
            block.commitment(),
            &context,
        )
        .unwrap()
        .validate(|_| Ok(()))
        .unwrap();

        let read = LanePayloadRead::from_taira(bytes, budget.clone(), &source);
        let occupied = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        let (read, error) = read.authenticate().err().expect("original pool full");
        assert!(error.is_local_refusal());
        drop(occupied);
        let payload = read
            .authenticate()
            .unwrap_or_else(|(_, error)| panic!("{error}"));
        assert_eq!(payload.carrier(), (chain.network_id(), 2, hash));
        assert!(payload.belongs_to(&budget));
        let wrong = archive
            .read_exact(3, chain.committed(3).block().hash())
            .unwrap();
        assert!(
            LanePayloadRead::from_taira(wrong, budget, &source)
                .authenticate()
                .is_err()
        );
        scan.complete().unwrap();
        assert!(scan.finish().is_some());
    }

    #[test]
    fn archived_lane_rejection_never_advances_the_original_cursor_or_accepts_a_foreign_context() {
        let genesis = proof(1);
        let origin = TairaOriginV1::authenticate(&genesis).unwrap();
        let second = proof(2);
        let third = proof(3);
        let mut archive = origin.clone().into_history();
        let foundation = archive.advance_with_source_anchor(&second).unwrap();
        let last = archive.advance_with_source_anchor(&third).unwrap();
        let (chain, record, _epoch) = fixed_lane_chain();
        let mut scan = HistoryScan::open(chain.state(), record.lane, record.incarnation)
            .unwrap()
            .unwrap();
        let block = chain.committed(4);
        let history = LaneHistory {
            boundary: TairaEncodingBoundaryV1 {
                network: origin.initial_epoch().network_id,
                foundation_height: 2,
                foundation_block: foundation.block_hash(),
                last_archived: 3,
                archived_block: last.block_hash(),
                archived_result: last.result(),
                current_block: block.block().hash(),
                current_result: block.result().0,
            },
            walk: Some(origin.into_history()),
        };
        let original = history.tip().unwrap();
        let bytes = scan
            .archive
            .as_ref()
            .unwrap()
            .read_exact(4, block.block().hash())
            .unwrap();
        let mut context = LaneContext::read(&bytes, &scan.budget).unwrap();
        // Even a genuine complete context of a separate chain cannot be relabelled.
        context.carrier_height = 2;
        context.carrier_hash = second.block_header.hash();
        for merges in [false, true] {
            assert!(history.archived(&second, &context, merges).is_err());
            assert_eq!(history.tip().unwrap(), original);
        }
        scan.taira = Some(history);
        scan.next = 2;
        scan.current_bytes = Some(bytes);
        scan.archived_proof = Some(second);
        assert!(scan.observe_taira(foundation.block_hash(), None).is_err());
        let history = scan.taira.as_ref().unwrap();
        assert_eq!(history.tip().unwrap(), original);
        assert!(scan.archived_proof.is_some() && scan.current_bytes.is_some());
        assert!(scan.authority.is_none() && !scan.completed);

        let history = LaneHistory {
            boundary: history.boundary,
            walk: Some(archive),
        };
        let context =
            LaneContext::read(scan.current_bytes.as_ref().unwrap(), &scan.budget).unwrap();
        assert!(history.current(block.block(), &context).is_err());
        assert_eq!(history.tip().unwrap().0, 3);
        let source = TairaLaneSource {
            network: last.network_id(),
            height: last.height(),
            hash: last.block_hash(),
            ordinary_root: last.commitment().execution.ordinary_writes_root,
        };
        let mut scope = LaneEvidenceScope {
            lane: record.lane,
            incarnation: record.incarnation,
            created_at: record.created_at,
            admission_parent_height: last.height(),
            admission_parent_hash: last.block_hash(),
            admission_parent_core_hash: last.core_hash(),
            admission_parent_result: last.result(),
        };
        history
            .require_cut(&source, scan.original_tip, Some(scope))
            .unwrap();
        scope.admission_parent_result[0] ^= 1;
        assert!(
            history
                .require_cut(&source, scan.original_tip, Some(scope))
                .is_err()
        );
        assert!(scan.finish().is_none());
    }

    /// The frontier of a lane whose block `height` was the last to be merged.
    fn frontier(height: u8) -> SumeragiLaneFrontier {
        SumeragiLaneFrontier {
            height: height.into(),
            block_hash: [height; 32],
            result: [height | 0x80; 32],
        }
    }

    /// Let `scan` walk the public originals 1 to 3 and then one block for each of `states`, the
    /// complete lane States from height 4 on. The last block is the first current one, A+1. The
    /// blocks before it are archived and pass the archive reader.
    ///
    /// The keys of the real committee are not available, so test keys sign from height 4 on.
    fn walk(scan: &mut HistoryScan, states: &[SumeragiLaneState]) {
        let [first, second, third] = [1, 2, 3].map(proof);
        let mut history = TairaOriginV1::authenticate(&first).unwrap().into_history();
        let foundation = history.advance_with_source_anchor(&second).unwrap();
        let anchor = history.advance_with_source_anchor(&third).unwrap();
        let mut author = SuffixAuthor::after(&anchor, fixture_keys(), 1_000);
        let committee = author
            .epoch()
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect::<Vec<_>>();
        let blocks = states
            .iter()
            .map(|lanes| {
                author.certify_lanes(lanes.clone());
                let block = author.propose();
                author.commit(block, None, None)
            })
            .collect::<Vec<_>>();
        author.authorize(3, &blocks[0]);
        let [.., last, next] = blocks.as_slice() else {
            unreachable!("an archived and a current block")
        };
        let boundary = TairaEncodingBoundaryV1 {
            network: author.network(),
            foundation_height: 2,
            foundation_block: foundation.block_hash(),
            last_archived: 2 + blocks.len() as u64,
            archived_block: last.block.hash(),
            archived_result: last.result.0,
            current_block: next.block.hash(),
            current_result: next.result.0,
        };
        let handover = TairaEncodingBoundaryV1 {
            last_archived: 3,
            current_block: blocks[0].block.hash(),
            ..boundary
        };
        assert!(taira_test_committee(&mut history, &handover).is_some());
        scan.taira = Some(LaneHistory {
            boundary,
            walk: Some(history),
        });
        for (height, (block, lanes)) in (4..).zip(blocks.iter().zip(states)) {
            let hash = block.block.hash();
            let context = norito::encode_canonical(&NativeExecutionProjectionV1 {
                carrier_height: height,
                carrier_hash: hash,
                lanes: lanes.clone(),
                ordinary_writes: Vec::new(),
                casting_bindings: Vec::new(),
                sccp_delta: Vec::new(),
            })
            .unwrap();
            let mut bytes = ChargedBuffer::new(context.len(), &scan.budget).unwrap();
            bytes.append(&context).unwrap();
            scan.next = height;
            scan.current_bytes = Some(bytes);
            if height <= boundary.last_archived {
                scan.archived_proof = Some(SumeragiFinalityProof {
                    block_header: block.block.header(),
                    block_wire: block.block.encode_wire().unwrap(),
                    committee: committee.clone(),
                });
            } else {
                scan.current =
                    Some(SharedSignedBlock::try_new(block.block.clone(), &scan.budget).unwrap());
            }
            scan.observe_taira(hash, None).unwrap();
            assert_eq!(scan.taira.as_ref().unwrap().tip().unwrap().0, height);
        }
    }

    /// The archive walk is the only source of a cut tip in production. It names the lane's last
    /// merged block of the State of A, neither an earlier one nor one that A+1 merged.
    #[test]
    fn the_cut_tip_is_the_last_merged_block_of_the_last_archived_state() {
        // The tip of this State, 3, is outside the walk from height 4 on.
        let (chain, record, _epoch) = fixed_lane_chain_at(3);
        let network = NetworkId::from_genesis_hash(proof(1).block_header.hash());
        let created = SumeragiLaneRecord {
            created_at: 4,
            active_from: 6,
            merged_at: 6,
            ..record.clone()
        };
        let created = SumeragiLaneRecord {
            merged: SumeragiLaneFrontier {
                height: 0,
                block_hash: lane_genesis_hash(&network, &created).0,
                result: lane_genesis_result(&created).0,
            },
            ..created
        };
        let live = |record: SumeragiLaneRecord| SumeragiLaneState {
            lanes: vec![record],
            incarnations: 1,
            ..SumeragiLaneState::default()
        };
        let merged = |merged_at: u64, block: u8| {
            live(SumeragiLaneRecord {
                merged: frontier(block),
                merged_at,
                ..created.clone()
            })
        };
        let retired = SumeragiLaneState {
            custody: vec![SumeragiLaneCustody {
                lane: record.lane,
                incarnation: record.incarnation,
                instance: [1; 32],
                created_at: 4,
                merged: frontier(10),
                signer_count: 4,
                signers: SumeragiLaneCustodySigners::default(),
                evidence_horizon: 1,
                slashing_delay: 1,
                retired_at: Some(8),
            }],
            incarnations: 1,
            ..SumeragiLaneState::default()
        };
        let forgotten = SumeragiLaneState {
            incarnations: 1,
            ..SumeragiLaneState::default()
        };
        let empty = live(created.clone());
        for (states, expected) in [
            // Nothing was merged up to A = 6. The first merge is in the current block 7.
            (
                vec![empty.clone(), empty.clone(), empty.clone(), merged(7, 9)],
                None,
            ),
            // A = 8 merged up to lane block 10, and the current block 9 up to 12.
            (
                vec![
                    empty.clone(),
                    empty.clone(),
                    empty.clone(),
                    merged(7, 9),
                    merged(8, 10),
                    merged(9, 12),
                ],
                Some(10),
            ),
            // The lane retired at 8, after its block 10, and the State of A = 9 forgot it.
            (
                vec![
                    empty.clone(),
                    empty.clone(),
                    empty,
                    merged(7, 9),
                    retired,
                    forgotten.clone(),
                    forgotten,
                ],
                Some(10),
            ),
        ] {
            let mut scan = HistoryScan::open(chain.state(), record.lane, record.incarnation)
                .unwrap()
                .unwrap();
            walk(&mut scan, &states);
            assert_eq!(scan.lane_cut_tip(), None, "the scan is not complete");
            scan.completed = true;
            assert_eq!(
                scan.lane_cut_tip(),
                expected.map(|height: u8| LaneCutTip {
                    height: height.into(),
                    block_hash: Hash32([height; 32]),
                    result: Hash32([height | 0x80; 32]),
                })
            );
        }
    }

    #[test]
    fn scoped_lane_context_retries_the_same_original_bytes_after_pool_and_decoder_refusal() {
        let (chain, record, _epoch) = fixed_lane_chain();
        let scan = HistoryScan::open(chain.state(), record.lane, record.incarnation)
            .unwrap()
            .unwrap();
        let block = chain.committed(2);
        let bytes = scan
            .archive
            .as_ref()
            .unwrap()
            .read_exact(2, block.block().hash())
            .unwrap();
        let budget = &scan.budget;
        let baseline = budget.reserved_bytes();
        let foreign = AllocationBudget::new(budget.limit_bytes());
        assert!(matches!(
            LaneContext::read(&bytes, &foreign),
            Err(Attempt::Rejected(_))
        ));
        let context = LaneContext::read(&bytes, budget).unwrap();
        let original = context.payload.as_ptr();
        let prepare = || {
            PendingLaneSource::checked(
                chain.network_id(),
                block.block().header(),
                block.commitment(),
                &context,
            )
            .unwrap()
        };
        let expected = norito::canonical_decode_limits(context.payload.len())
            .max_total_allocated_bytes()
            + ncore::DecodeBudgetContext::allocation_layout().size();
        let occupied = budget
            .try_reserve_bytes(budget.limit_bytes() - baseline)
            .unwrap();
        let Err(Attempt::Deferred(refused)) = prepare().validate::<()>(|_| unreachable!()) else {
            panic!("prepay the complete lane subtree before observation");
        };
        assert!(matches!(
            refused.allocation_refusal(),
            Some(iroha_allocation::AllocationRefusal::Capacity { requested_bytes, .. })
                if *requested_bytes == expected
        ));
        drop(occupied);
        assert_eq!(budget.reserved_bytes(), baseline);
        let refused = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            || prepare().validate::<()>(|_| unreachable!()),
        );
        let Err(Attempt::Deferred(cause)) = refused else {
            panic!("caller decoder refusal must remain retryable");
        };
        assert_eq!(
            cause.decode_refusal().unwrap().kind(),
            ncore::DecodeLocalRefusalKind::EnclosingLimit
        );
        // The refusal retains the original decoder counter to identify its
        // scope. Only that control allocation may survive the failed read.
        assert_eq!(
            budget.reserved_bytes(),
            baseline + ncore::DecodeBudgetContext::allocation_layout().size()
        );
        drop(cause);
        assert_eq!(budget.reserved_bytes(), baseline);
        let (_, count) = prepare()
            .validate(|lanes| {
                assert!(ncore::prepaid_validation_active());
                assert_eq!(budget.reserved_bytes(), baseline + expected);
                Ok(lanes.lanes.len())
            })
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(context.payload.as_ptr(), original);
        assert_eq!(budget.reserved_bytes(), baseline);
        assert!(!ncore::prepaid_validation_active());
    }

    #[test]
    fn archived_proof_refusal_keeps_the_original_deferred_cause() {
        let local = iroha_data_model::sumeragi_finality::FinalityReadError::ScratchLimit(
            iroha_allocation::AllocationRefusal::DemandOverflow,
        );
        assert!(matches!(taira_proof_error(local), Attempt::Deferred(_)));
    }
}
