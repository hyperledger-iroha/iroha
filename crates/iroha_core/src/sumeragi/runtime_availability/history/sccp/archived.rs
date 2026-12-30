//! Original Taira SCCP recovery. The archive is usable only if every original
//! Network envelope excludes Submit. The reducer still consumes every committed
//! SCCP delta and checks the current and predecessor State images.

use super::*;
use crate::state::native_execution_tip::taira_proof_error;
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof,
    taira_history::{TairaHistoryV1, TairaOriginV1},
};

#[cfg(feature = "taira-cut")]
#[path = "../../../../state/taira_successor/source_sccp.rs"]
mod source;

impl Input {
    fn archived(
        origin: &TairaOriginV1,
        walk: &TairaHistoryV1,
        proof: &SumeragiFinalityProof,
    ) -> Result<Self, Attempt<io::Error>> {
        let refusal = |error| taira_proof_error(error).map_rejection(invalid);
        walk.require_no_sccp_submit(proof).map_err(refusal)?;
        let genesis_delay = if proof.height() == 1 {
            if proof.block_header != origin.header() {
                return Err(invalid("Taira SCCP origin differs").into());
            }
            Some(origin.sccp_slashing_delay_blocks().map_err(refusal)?)
        } else {
            None
        };
        Ok(Self::ArchivedWithoutSubmissions {
            header: proof.block_header,
            genesis_delay,
        })
    }
}

impl SccpHistoryRead {
    // Retain both the original context bytes and input across local refusal.
    // Advance the provisional history only after the slot and all references
    // match. A subsequent payload refusal retains that original pending read.
    #[inline(never)]
    pub(super) fn prepare_taira(
        &mut self,
        hash: HashOf<BlockHeader>,
    ) -> Result<(), Attempt<io::Error>> {
        let history = self
            .taira
            .as_ref()
            .ok_or_else(|| invalid("SCCP recovery has no Taira history"))?;
        let bytes = self
            .bytes
            .as_ref()
            .ok_or_else(|| invalid("Taira SCCP context unavailable"))?;
        let context = taira::LaneContext::read(bytes, &self.capture.budget)?;
        if context.carrier_height != self.next || context.carrier_hash != hash {
            return Err(invalid("Taira SCCP context differs from original journal slot").into());
        }
        let capture = &self.capture;
        let (candidate, source, input) = if self.next <= history.boundary.last_archived {
            if self.archived_proof.is_none() {
                self.archived_proof = Some(
                    capture
                        .kura
                        .staged_taira_proof(self.next, &capture.budget)
                        .map_err(|error| error.map_rejection(invalid))?,
                );
            }
            let proof = self
                .archived_proof
                .as_ref()
                .expect("original Taira SCCP proof");
            let (candidate, source, _) = history.archived(proof, &context, false)?;
            let origin = capture
                .kura
                .taira_origin()
                .ok_or_else(|| invalid("missing signed Taira SCCP genesis"))?;
            let walk = candidate
                .walk
                .as_ref()
                .ok_or_else(|| invalid("Taira SCCP archive has no verified prefix"))?;
            let input = Input::archived(origin, walk, proof)?;
            (candidate, source, input)
        } else {
            let block = self
                .current
                .as_ref()
                .ok_or_else(|| invalid("missing native SCCP carrier"))?;
            let (candidate, source) = history.current(block, &context)?;
            (candidate, source, Input::Current(block.clone()))
        };
        let (source, ()) = source.validate(|_| Ok(()))?;
        candidate.require_cut(&source, capture.original_tip, None)?;
        let (height, core, result) = candidate.tip()?;
        let (network, observed, ledger, _) = source.inputs();
        if height != self.next || observed != height || ledger != hash || network != capture.network
        {
            return Err(invalid("Taira SCCP carrier identity differs").into());
        }
        if height == capture.original_tip.height() {
            let time = match &input {
                Input::Current(block) => block.header().creation_time_ms,
                Input::ArchivedWithoutSubmissions { .. } => {
                    return Err(invalid("Taira tip must be native").into());
                }
            };
            if time != capture.original_tip.creation_time_ms() {
                return Err(invalid("Taira SCCP tip time differs from the captured State").into());
            }
        }
        let read = LanePayloadRead::from_taira(
            self.bytes.take().expect("original Taira SCCP context"),
            capture.budget.clone(),
            &source,
        );
        self.pending[0] = Some(Pending {
            source: input,
            core: Hash32(core),
            result: Hash32(result),
            read,
        });
        self.archived_proof = None;
        self.taira = Some(candidate);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };

    fn proof(height: u64) -> SumeragiFinalityProof {
        let bytes = crate::archive_fixture::proof(height);
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn archived_input_needs_the_exact_authenticated_tip_and_original_delay() {
        let first = proof(1);
        let second = proof(2);
        let origin = TairaOriginV1::authenticate(&first).unwrap();
        let mut walk = origin.clone().into_history();
        assert!(matches!(
            Input::archived(&origin, &walk, &first).unwrap(),
            Input::ArchivedWithoutSubmissions { header, genesis_delay: Some(3600) } if header == first.block_header
        ));
        assert!(Input::archived(&origin, &walk, &second).is_err());
        walk.advance(&second).unwrap();
        assert!(Input::archived(&origin, &walk, &first).is_err());
        assert!(matches!(
            Input::archived(&origin, &walk, &second).unwrap(),
            Input::ArchivedWithoutSubmissions { header, genesis_delay: None } if header == second.block_header
        ));
        let mut corrupt = second;
        *corrupt.block_wire.last_mut().unwrap() ^= 1;
        assert!(Input::archived(&origin, &walk, &corrupt).is_err());
    }

    #[test]
    fn uncommissioned_history_cannot_select_archived_sccp_inputs() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit(Vec::new());
        let mut reader = SccpHistoryRead::from_original_state_for_test(chain.state());
        // No history is commissioned. The pinned genesis hash alone is sufficient.
        let genesis = iroha_crypto::Hash::from_marked_bytes(
            iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
        )
        .unwrap();
        assert!(matches!(
            reader.prepare_taira(HashOf::from_untyped_unchecked(genesis)),
            Err(Attempt::Rejected(_))
        ));
        assert_eq!(reader.consumed_for_test(), 0);
        assert_eq!(reader.retained_carriers_for_test(), 0);
        assert!(!reader.sealed_for_test());
    }
}
