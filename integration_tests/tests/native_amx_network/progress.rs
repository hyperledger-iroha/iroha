//! Read-only diagnostics for a failed AMX settlement. A journal supplies only
//! candidates. The genesis pins, finality verifier and execution proofs decide
//! which entries count, including rejected carriers.

use super::*;
use iroha_core::kura::{BlockIndex, BlockStore, Kura};
use iroha_data_model::{
    sumeragi_amx::AmxCertifiedBlockV1,
    sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof, VerifiedSumeragiBlock},
};

// A Decision carries the outcome but no vote list. Count only the first successful
// relay per participant in the independently verified Global prefix. Duplicates
// (including a successful replay after decision) cannot add a vote.
#[derive(Default)]
struct CarrierProgress {
    prepared: usize,
    settled: usize,
    rejected: usize,
    votes: std::collections::BTreeMap<DataSpaceId, bool>,
    expired_at: Option<(u64, u64)>,
}

impl CarrierProgress {
    fn record_vote(&mut self, participant: DataSpaceId, yes: bool) {
        self.votes.entry(participant).or_insert(yes);
    }

    fn observe(&mut self, root: &Root, tx: [u8; 32], block: &VerifiedSumeragiBlock) -> Result<()> {
        use iroha_data_model::{
            isi::sumeragi_amx::{ExpireAmxV1, PrepareAmxV1, RelayAmxPreparedV1},
            sumeragi_amx::{AmxRecordV1, AmxVoteV1},
            transaction::Executable,
        };
        for (index, entry) in block.block().network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(signed) = entry else {
                continue;
            };
            let Executable::Instructions(instructions) = signed.instructions() else {
                continue;
            };
            for instruction in instructions {
                let vote = instruction
                    .as_any()
                    .downcast_ref::<RelayAmxPreparedV1>()
                    .and_then(|relay| match &relay.proof.record {
                        AmxRecordV1::Prepared(vote) if vote.tx == tx => Some(vote),
                        _ => None,
                    });
                let expiry = instruction
                    .as_any()
                    .downcast_ref::<ExpireAmxV1>()
                    .is_some_and(|expire| expire.tx == tx);
                let prepare = instruction
                    .as_any()
                    .downcast_ref::<PrepareAmxV1>()
                    .is_some_and(|prepare| prepare.begin.record.tx() == tx);
                let settle = instruction
                    .as_any()
                    .downcast_ref::<SettleAmxV1>()
                    .is_some_and(|settle| settle.decision.record.tx() == tx);
                if vote.is_none() && !expiry && !prepare && !settle {
                    continue;
                }
                let carrier = proofs::evidence(block.block(), index.try_into()?)?;
                block.verify_transaction_execution(&root.network.network_id(), &carrier)?;
                if !carrier.output.result().is_ok() {
                    self.rejected += 1;
                    continue;
                }
                if let Some(vote) = vote {
                    self.record_vote(vote.participant, matches!(vote.vote, AmxVoteV1::Yes(_)));
                }
                self.prepared += usize::from(prepare);
                self.settled += usize::from(settle);
                if expiry {
                    self.expired_at
                        .get_or_insert_with(|| (block.height(), block.header().creation_time_ms));
                }
            }
        }
        Ok(())
    }
    fn report(&self, root: usize, height: u64, time: u64) {
        let yes = self.votes.values().filter(|&&vote| vote).count();
        eprintln!(
            "verified AMX root={root} height={height} time_ms={time} prepared={} settled={} rejected={} yes={yes} no={} expiry_height_time_ms={:?}",
            self.prepared,
            self.settled,
            self.rejected,
            self.votes.len() - yes,
            self.expired_at
        );
    }
    fn abort_reason(&self, due: bool) -> &'static str {
        if self.expired_at.is_some() {
            "expiry"
        } else if self.votes.values().any(|yes| !yes) {
            "participant No"
        } else if due {
            "deadline elapsed"
        } else {
            "pre-deadline Abort without observed No"
        }
    }
}

#[test]
fn abort_diagnostics_distinguish_expiry_from_no() {
    let mut progress = CarrierProgress::default();
    progress.record_vote(DATASPACES[0], true);
    progress.record_vote(DATASPACES[0], false);
    assert_eq!(progress.votes.len(), 1);
    assert_eq!(progress.abort_reason(true), "deadline elapsed");
    assert_eq!(
        progress.abort_reason(false),
        "pre-deadline Abort without observed No"
    );
    progress.record_vote(DATASPACES[1], false);
    progress.record_vote(DATASPACES[1], true);
    assert_eq!(progress.abort_reason(false), "participant No");
    assert_eq!(progress.abort_reason(true), "participant No");
    // A later relay can execute as a no-op after a successful Expire.
    progress.expired_at = Some((14, 100));
    assert_eq!(progress.abort_reason(true), "expiry");
}

// A single read-only walk is sufficient while the initial committee is active.
// A missing, changing or rotated prefix can make diagnostics unavailable. It
// cannot alter the already verified settlement or trigger a new network request.
fn read_prefix(
    root: &Root,
    tx: [u8; 32],
    limit: u64,
    decision: Option<(u64, &AmxCertifiedBlockV1)>,
) -> Result<CarrierProgress> {
    let peer = &root.network.validators()[0];
    let mut store =
        BlockStore::open_read_only(Kura::canonical_storage_path(&peer.kura_store_dir()))?;
    let available = store.read_index_count()?;
    let count = decision.map_or(available, |(height, _)| height);
    ensure!((1..=limit).contains(&count) && count <= available);
    let mut slots = vec![BlockIndex::default(); usize::try_from(count)?];
    store.read_block_indices(0, &mut slots)?;
    let selected = authenticate_signed_genesis_v1(&root.genesis_wire, &root.pins)?;
    let mut verifier = root.verifier()?;
    let mut progress = CarrierProgress::default();
    for slot in slots {
        let len = usize::try_from(slot.length)?;
        ensure!((1..=MAX_FINALITY_BLOCK_BYTES).contains(&len));
        let mut block_wire = vec![0; len];
        store.read_block_data(slot.start, &mut block_wire)?;
        let block_header = iroha_data_model::block::decode_framed_signed_block(&block_wire)
            .map_err(|_| eyre!("invalid AMX journal frame"))?
            .header();
        let block = verifier.verify(&SumeragiFinalityProof {
            block_header,
            block_wire,
            committee: selected.validators().to_vec(),
        })?;
        progress.observe(root, tx, &block)?;
        if block.height() == count {
            if let Some((_, source)) = decision {
                let certificate = block
                    .block()
                    .commit_certificate()
                    .ok_or_else(|| eyre!("missing Global certificate"))?;
                // Exact-quorum witnesses may differ for the same signed result.
                ensure!(
                    certificate.consensus_header() == source.consensus_header
                        && certificate.result_preimage() == source.result_preimage
                );
            }
            progress.report(root.index, count, block.header().creation_time_ms);
        }
    }
    ensure!(verifier.authenticated_height() == Some(count));
    Ok(progress)
}

/// Report one local journal following a failed pre-rotation observation.
pub(crate) fn report_epoch_zero(root: &Root, tx: [u8; 32], epoch: u64) -> Result<()> {
    read_prefix(root, tx, epoch.saturating_sub(1), None).map(|_| ())
}

/// Explain an unexpected certified Abort without waiting for another payment or block.
pub(super) fn report_abort(
    root: &Root,
    transaction: &AmxTransactionV1,
    height: u64,
    time: u64,
    source: &AmxCertifiedBlockV1,
) {
    let Ok(begin) = transaction.begin() else {
        return;
    };
    let due = begin.is_due(height, time);
    eprintln!(
        "verified Global Abort height={height} time_ms={time} deadline_height={} expires_at_ms={} due={due}",
        transaction.deadline, transaction.expires_at_ms
    );
    // Match the standalone exchange's finite fee-audit history bound.
    match read_prefix(root, begin.tx, 128, Some((height, source))) {
        Ok(progress) => eprintln!(
            "verified Global Abort reason={}",
            progress.abort_reason(due)
        ),
        Err(error) => eprintln!("verified Global progress unavailable ({error})"),
    }
}
