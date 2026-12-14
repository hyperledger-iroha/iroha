//! Bounded destination observations and certificate discovery from configured EVM transports.

use super::*;
use crate::sccp::monitor::{Discovery, EvmCursor, Observation as MonitorObservation};
use iroha::data_model::isi::sccp::SubmitSccpForgeryEvidenceV1;
use iroha_sccp::v1::{
    committee::signature_from_evm192, destination_abi::TOPIC_CERTIFICATE, evm_abi::CertificateLogV1,
};
use iroha_sccp_rpc::evm::EvmLog;

fn checkpoint_heights(
    committee: &CommitteeStateV1,
    pin_generation: Option<u64>,
) -> impl Iterator<Item = u64> {
    let high = (committee.high >= committee.start).then_some(committee.high);
    let installation = pin_generation
        .filter(|pin| committee.generation > *pin)
        .and_then(|_| committee.start.checked_sub(1))
        .filter(|height| *height > 0);
    high.into_iter().chain(installation)
}

// Validate the entire bounded response before moving the cursor, including
// rows preceding a resumed position. Sorting could hide a reorg or a missing
// continuation. A range-end cursor has no corresponding certificate.
fn check_log_history(logs: &[EvmLog], after: Option<EvmCursor>) -> Result<()> {
    let mut resume_seen = after.is_none_or(|cursor| cursor.log_index == u64::MAX);
    let mut previous: Option<&EvmLog> = None;
    // A transaction or block cannot reappear at another position, even
    // separated by intervening rows. Borrow hashes from the bounded RPC page.
    let mut blocks = BTreeMap::new();
    let mut transactions = BTreeMap::new();
    for log in logs {
        ensure!(
            !log.removed
                && log.block_number.is_some()
                && log.block_hash.is_some()
                && log.log_index.is_some_and(|index| index != u64::MAX)
                && log.transaction_index.is_some()
                && log.transaction_hash.is_some(),
            "removed or incomplete destination certificate log"
        );
        let position = (log.block_number, log.transaction_index);
        ensure!(
            *blocks.entry(&log.block_hash).or_insert(log.block_number) == log.block_number
                && *transactions
                    .entry(&log.transaction_hash)
                    .or_insert(position)
                    == position,
            "reused destination block or transaction hash"
        );
        if let Some(prior) = previous {
            ensure!(
                (prior.block_number, prior.log_index) < (log.block_number, log.log_index),
                "duplicate or reordered destination certificate logs"
            );
            if prior.block_number == log.block_number {
                ensure!(
                    prior.block_hash == log.block_hash
                        && prior.transaction_index <= log.transaction_index
                        && (prior.transaction_index == log.transaction_index)
                            == (prior.transaction_hash == log.transaction_hash),
                    "conflicting destination block or transaction"
                );
            }
        }
        resume_seen |= after.is_some_and(|cursor| {
            log.block_number == Some(cursor.block) && log.log_index == Some(cursor.log_index)
        });
        previous = Some(log);
    }
    ensure!(
        resume_seen,
        "missing destination certificate at resume cursor"
    );
    Ok(())
}

impl EvmDestination {
    pub(crate) fn monitor_connect(
        config: &iroha_sccp_wallet::config::SccpClientConfig,
        network: SccpNetworkV1,
        contract: [u8; 20],
        destination: DestinationV1,
        code_hash: [u8; 32],
    ) -> Result<Self> {
        Self::connect(config, "", network, contract, destination, code_hash)
    }

    pub(crate) fn monitor_observe(&self) -> Result<MonitorObservation> {
        self.monitor_observe_with_pin(None)
    }

    pub(crate) fn monitor_observe_with_pin(
        &self,
        pin_generation: Option<u64>,
    ) -> Result<MonitorObservation> {
        // Read the high checkpoint, any installing handoff and all scalars at one block.
        let first = self.observe([])?;
        let observed = self.observe(checkpoint_heights(&first.committee, pin_generation))?;
        ensure!(
            observed.committee == first.committee,
            "destination committee changed during checkpoint selection; retry observation"
        );
        Ok(MonitorObservation {
            network: observed.network,
            instance: observed.instance,
            committee: observed.committee,
            checkpoints: observed.checkpoints,
            now_ms: observed.now_ms,
            pause: observed.pause,
        })
    }

    pub(crate) fn monitor_certificates(&self, after: Option<EvmCursor>) -> Result<Discovery> {
        let latest = self
            .client
            .block_by_number(BlockTag::Latest)?
            .ok_or_else(|| eyre!("no latest destination block"))?
            .header
            .number;
        let from = after.map_or_else(|| latest.saturating_sub(2047), |cursor| cursor.block);
        ensure!(from <= latest, "certificate cursor is ahead of destination");
        let through = from.saturating_add(2047).min(latest);
        let logs =
            self.client
                .destination_logs(self.contract, from, through, &[TOPIC_CERTIFICATE])?;
        check_log_history(&logs, after)?;
        let mut result = Discovery::default();
        for log in logs {
            let cursor = EvmCursor {
                block: log.block_number.ok_or_else(|| eyre!("missing log block"))?,
                log_index: log.log_index.ok_or_else(|| eyre!("missing log index"))?,
            };
            if after.is_some_and(|after| cursor <= after) {
                continue;
            }
            if result.certificates.len() == 16 {
                return Ok(result);
            }
            let cert = CertificateLogV1::decode(&log.topics, &log.data)?;
            result.certificates.push(SubmitSccpForgeryEvidenceV1 {
                qc: cert.qc,
                header: cert.header,
                aggregate_signature: signature_from_evm192(&cert.signature)?,
                anchor: None,
            });
            result.next_evm = Some(cursor);
        }
        // The exclusive cursor covers the complete queried range, even an empty range.
        result.next_evm = Some(EvmCursor {
            block: through,
            log_index: u64::MAX,
        });
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_history_refuses_missing_removed_reordered_or_conflicting_rows() {
        let first = EvmLog {
            address: [1; 20],
            topics: vec![TOPIC_CERTIFICATE],
            data: Vec::new(),
            log_index: Some(4),
            transaction_index: Some(2),
            transaction_hash: Some([2; 32]),
            block_hash: Some([3; 32]),
            block_number: Some(20),
            removed: false,
        };
        let next = EvmLog {
            log_index: Some(7),
            ..first.clone()
        };
        let cursor = EvmCursor {
            block: 20,
            log_index: 4,
        };
        let logs = [first.clone(), next.clone()];
        check_log_history(&logs, Some(cursor)).unwrap();
        check_log_history(
            &[],
            Some(EvmCursor {
                log_index: u64::MAX,
                ..cursor
            }),
        )
        .unwrap();
        assert!(check_log_history(&logs[1..], Some(cursor)).is_err());
        assert!(check_log_history(&[next.clone(), first.clone()], None).is_err());
        let middle = EvmLog {
            transaction_index: Some(3),
            transaction_hash: Some([4; 32]),
            ..next.clone()
        };
        let later = EvmLog {
            block_number: Some(21),
            block_hash: Some([5; 32]),
            transaction_hash: Some([6; 32]),
            ..first.clone()
        };
        let mut page = [first.clone(), middle, later];
        check_log_history(&page, Some(cursor)).unwrap();
        page[2].transaction_hash = first.transaction_hash;
        assert!(check_log_history(&page, Some(cursor)).is_err());
        page[2].transaction_hash = Some([6; 32]);
        page[2].block_hash = first.block_hash;
        assert!(check_log_history(&page, Some(cursor)).is_err());
        for field in 0..8 {
            let mut row = next.clone();
            match field {
                0 => row.removed = true,
                1 => row.log_index = first.log_index,
                2 => row.transaction_index = None,
                3 => row.transaction_index = Some(1),
                4 => row.transaction_hash = Some([9; 32]),
                5 => row.block_hash = Some([9; 32]),
                6 => row.transaction_index = Some(3),
                _ => row.log_index = Some(u64::MAX),
            }
            assert!(check_log_history(&[first.clone(), row], Some(cursor)).is_err());
        }
    }

    #[test]
    fn a_rotated_monitor_also_reads_the_handoff_before_the_first_checkpoint() {
        let mut current = CommitteeStateV1::from_pin(3, [1; 32], 20, 100).unwrap();
        assert_eq!(checkpoint_heights(&current, Some(3)).count(), 0);
        assert!(checkpoint_heights(&current, Some(1)).eq([19]));
        current.high = 24;
        assert!(checkpoint_heights(&current, Some(1)).eq([24, 19]));
        assert!(checkpoint_heights(&current, Some(3)).eq([24]));
        assert!(checkpoint_heights(&current, None).eq([24]));
    }
}
