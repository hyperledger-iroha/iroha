//! Replay the SCCP records of the original Taira archive onto the converted State at A.
//!
//! A node compares the SCCP tables of a restored State with every original execution record.
//! Its reader needs a current block after the archive, so it cannot answer at A. This one ends
//! at A and compares the same tables of the World at A and at A-1. Without it a wrong SCCP row
//! would first show at the start of the nodes, after the cut. This module sits below the SCCP
//! history reader, because only that module can hand records to the comparison.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

use super::*;
use crate::{
    smartcontracts::isi::sccp::forgery::SccpRestore, sumeragi::evidence::EvidenceAdmissionError,
};
use iroha_data_model::sumeragi_finality::taira_history::TairaSourceAnchorV1;

fn refused(error: impl std::fmt::Display) -> EvidenceAdmissionError {
    EvidenceAdmissionError::Source(invalid(error).into())
}

impl SccpHistoryRead {
    /// Compare the SCCP tables of `state` at A and A-1 with the original records of 1 to A.
    ///
    /// The private block store must hold `native-contexts`, the records that the seat's node
    /// wrote when it executed these blocks. Each record is checked against the archived
    /// decision of its block before it is used.
    ///
    /// # Errors
    /// Refuses a store that was not opened at the cut, a State whose execution tip is not A, a
    /// missing or changed record, and every table that the records do not explain.
    pub(crate) fn replay_taira_source(state: &State) -> Result<(), EvidenceAdmissionError> {
        let generation = state.state_view_generation();
        let capture = HistoryCapture::for_sccp(state, &state.view(), generation)
            .map_err(EvidenceAdmissionError::Source)?
            .ok_or_else(|| refused("the converted State has no execution tip"))?;
        let kura = Arc::clone(&capture.kura);
        let archived = kura.taira_cut_tip().map(TairaSourceAnchorV1::height);
        let (Some(origin), Some(&boundary)) = (kura.taira_origin(), kura.taira_encoding_boundary())
        else {
            return Err(refused("the block store has no Taira archive"));
        };
        if archived != Some(capture.original_tip.height()) {
            return Err(refused("the State does not end at the last archived block"));
        }
        let budget = &capture.budget;
        let mut archive = NativeContextArchive::open_existing(
            &kura,
            budget.clone(),
            kura.native_context_archive_max_bytes(),
        )
        .map_err(archive_error)
        .map_err(EvidenceAdmissionError::Source)?;
        let mut history = taira::LaneHistory {
            boundary,
            walk: None,
        };
        let mut tables = SccpRestore::new(state, boundary.last_archived, budget)?;
        for height in 1..=boundary.last_archived {
            let (returned, bytes) =
                read_record(archive, &kura, height).map_err(EvidenceAdmissionError::Source)?;
            archive = returned;
            let (carrier, next) = join_record(&capture, &history, height, bytes)
                .map_err(EvidenceAdmissionError::Source)?;
            tables.consume(&carrier, origin.instance(), capture.network, budget, state)?;
            history = next;
        }
        archive
            .recheck_namespace()
            .map_err(archive_error)
            .map_err(EvidenceAdmissionError::Source)?;
        if !tables.is_complete() {
            return Err(refused("the SCCP records do not reach the converted State"));
        }
        Ok(())
    }
}

fn read_record(
    archive: NativeContextArchive,
    kura: &Kura,
    height: u64,
) -> Result<(NativeContextArchive, ChargedBuffer<u8>), Attempt<io::Error>> {
    let hash = usize::try_from(height)
        .ok()
        .and_then(NonZeroUsize::new)
        .and_then(|index| kura.get_durable_block_hash(index))
        .ok_or_else(|| invalid("missing archived SCCP journal slot"))?;
    let mut read = archive.read_job(height, hash);
    loop {
        match read.poll() {
            Ok(Some(bytes)) => return Ok((read.into_archive(), bytes)),
            Ok(None) => {}
            Err(NativeContextArchiveError::Io(error))
                if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(archive_error(error)),
        }
    }
}

/// Join one record to its archived decision, exactly as the reader of a node does below A.
fn join_record(
    capture: &HistoryCapture,
    history: &taira::LaneHistory,
    height: u64,
    bytes: ChargedBuffer<u8>,
) -> Result<(SccpCarrier, taira::LaneHistory), Attempt<io::Error>> {
    let budget = &capture.budget;
    let origin = capture
        .kura
        .taira_origin()
        .ok_or_else(|| invalid("missing signed Taira SCCP genesis"))?;
    let proof = capture
        .kura
        .staged_taira_proof(height, budget)
        .map_err(|error| error.map_rejection(invalid))?;
    let context = taira::LaneContext::read(&bytes, budget)?;
    if context.carrier_height != height || context.carrier_hash != proof.block_header.hash() {
        return Err(invalid("Taira SCCP context differs from original journal slot").into());
    }
    let (next, source, _) = history.archived(&proof, &context, false)?;
    let walk = next
        .walk
        .as_ref()
        .ok_or_else(|| invalid("Taira SCCP archive has no verified prefix"))?;
    let input = Input::archived(origin, walk, &proof)?;
    let (source, ()) = source.validate(|_| Ok(()))?;
    // At A this also compares the block, the core hash and the result with the State's tip.
    next.require_cut(&source, capture.original_tip, None)?;
    let (_, core, result) = next.tip()?;
    let payload = LanePayloadRead::from_taira(bytes, budget.clone(), &source)
        .authenticate()
        .map_err(|(_, error)| payload_error(error))?;
    Ok((
        SccpCarrier {
            source: input,
            core: Hash32(core),
            result: Hash32(result),
            payload,
        },
        next,
    ))
}

#[cfg(test)]
#[path = "source_sccp_tests.rs"]
mod tests;
