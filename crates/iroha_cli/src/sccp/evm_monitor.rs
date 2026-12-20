//! Bounded destination observations and certificate discovery from configured EVM transports.

use super::*;
use crate::sccp::monitor::{Discovery, EvmCursor, Observation as MonitorObservation};
use iroha_sccp::light_client::proof::SccpRotationObservationV1;
use iroha_sccp::v1::{
    destination_abi::{TOPIC_CERTIFICATE, TOPIC_CHECKPOINTED, TOPIC_COMMITTEE_ROTATED},
    evm_abi::decode_rotation_logs,
};
use iroha_sccp_rpc::evm::{
    DestinationLogDirection, DestinationLogPage, EvmLog, EvmReceipt, MAX_DESTINATION_LOG_BLOCKS,
    decode_certificate,
};

const DISCOVERY_TOPICS: [[u8; 32]; 3] = [
    TOPIC_CERTIFICATE,
    TOPIC_CHECKPOINTED,
    TOPIC_COMMITTEE_ROTATED,
];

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

// Keep the tip on a first read. A resumed page must keep its starting block
// even if the RPC can return only one block at a time.
fn discovery_range(
    latest: u64,
    after: Option<EvmCursor>,
) -> Result<(u64, u64, DestinationLogDirection)> {
    let span = MAX_DESTINATION_LOG_BLOCKS - 1;
    let Some(cursor) = after else {
        return Ok((
            latest.saturating_sub(span),
            latest,
            DestinationLogDirection::Backward,
        ));
    };
    ensure!(
        cursor.block <= latest,
        "certificate cursor is ahead of destination"
    );
    // Reopen a certificate to verify its position. Only a fully consumed
    // block can be skipped, and an idle poll stays at the tip.
    let from = if cursor.log_index == u64::MAX && cursor.block < latest {
        cursor.block + 1
    } else {
        cursor.block
    };
    Ok((
        from,
        from.saturating_add(span).min(latest),
        DestinationLogDirection::Forward,
    ))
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
            log.topics.first() == Some(&TOPIC_CERTIFICATE)
                && log.block_number == Some(cursor.block)
                && log.log_index == Some(cursor.log_index)
        });
        previous = Some(log);
    }
    ensure!(
        resume_seen,
        "missing destination certificate at resume cursor"
    );
    Ok(())
}

// Filtered RPC logs can omit intervening events. Recheck the two actual
// neighbours in the successful receipt before observing an installation.
fn check_receipt(
    receipt: &EvmReceipt,
    history: &[EvmLog],
    checkpoint: &EvmLog,
    rotation: &EvmLog,
) -> Result<()> {
    // A matching window cannot excuse a second, conflicting window or an
    // omitted certificate in this transaction's filtered log history.
    let events = receipt.logs.iter().filter(|log| {
        log.address == rotation.address
            && log
                .topics
                .first()
                .is_some_and(|topic| DISCOVERY_TOPICS.contains(topic))
    });
    let reported = history
        .iter()
        .filter(|log| log.transaction_hash == rotation.transaction_hash);
    ensure!(
        receipt.status == Some(1)
            && Some(receipt.block_hash) == rotation.block_hash
            && Some(receipt.block_number) == rotation.block_number
            && Some(receipt.transaction_hash) == rotation.transaction_hash
            && Some(receipt.transaction_index) == rotation.transaction_index
            && events.eq(reported)
            && receipt
                .logs
                .windows(2)
                .any(|logs| &logs[0] == checkpoint && &logs[1] == rotation),
        "missing or conflicting successful rotation receipt"
    );
    Ok(())
}

fn discovery_page(
    logs: &[EvmLog],
    after: Option<EvmCursor>,
    through: u64,
    result: &mut Discovery,
    mut receipt_time: impl FnMut(&EvmLog, &EvmLog) -> Result<u64>,
) -> Result<()> {
    check_log_history(logs, after)?;
    // Keep the signatures for independent evidence inspection even when an
    // earlier or later installation in the page has no usable receipt.
    let mut page = 0..logs.len();
    let mut next = None;
    let mut slots = 0;
    let mut decode_error = None;
    for (index, log) in logs.iter().enumerate() {
        let cursor = EvmCursor {
            block: log.block_number.ok_or_else(|| eyre!("missing log block"))?,
            log_index: log.log_index.ok_or_else(|| eyre!("missing log index"))?,
        };
        let resume = after == Some(cursor);
        if after.is_some_and(|after| cursor <= after) {
            page.start = index + 1;
            if !resume {
                continue;
            }
        }
        if slots == 16 {
            // Resume from the certificate itself. Its paired logs, if present,
            // are consumed together at the start of the next page.
            page.end = index;
            break;
        }
        if log.topics.first() == Some(&TOPIC_CERTIFICATE) {
            // Recheck the exclusive resume position separately. Every new
            // position consumes a slot, including an undecodable certificate.
            if !resume {
                slots += 1;
                next = Some(cursor);
            }
            match decode_certificate(log) {
                Ok(cert) if !resume => result.certificates.push(cert),
                Ok(_) => {}
                Err(error) => {
                    decode_error.get_or_insert_with(|| {
                        eyre!(
                            "invalid destination certificate at {}:{}: {error}",
                            cursor.block,
                            cursor.log_index
                        )
                    });
                }
            }
        }
    }
    // Retain every decodable certificate for independent evidence inspection.
    // A malformed row prevents publication of any new position.
    if let Some(error) = decode_error {
        return Err(error);
    }
    // The exclusive cursor covers the complete queried range, even an empty range.
    if page.end == logs.len() {
        next = Some(EvmCursor {
            block: through,
            log_index: u64::MAX,
        });
    }
    let events = &logs[page];
    for (index, log) in events.iter().enumerate() {
        if log.topics.first() != Some(&TOPIC_COMMITTEE_ROTATED) {
            continue;
        }
        let checkpoint = index
            .checked_sub(1)
            .and_then(|i| events.get(i))
            .ok_or_else(|| eyre!("rotation has no preceding checkpoint"))?;
        ensure!(
            result.rotations.len() < 16
                && checkpoint.address == log.address
                && checkpoint.transaction_hash == log.transaction_hash
                && checkpoint.log_index.and_then(|i| i.checked_add(1)) == log.log_index,
            "unpaired or excessive rotations in destination history"
        );
        let (installed, checkpoint_id) =
            decode_rotation_logs(&checkpoint.topics, &checkpoint.data, &log.topics, &log.data)?;
        result.rotations.push(SccpRotationObservationV1 {
            installed,
            checkpoint_id,
            source_time_ms: receipt_time(checkpoint, log)?,
        });
    }
    result.next_evm = next;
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

    pub(crate) fn monitor_certificates(
        &self,
        after: Option<EvmCursor>,
        page: &mut Discovery,
    ) -> Result<()> {
        let latest = self
            .client
            .block_by_number(BlockTag::Latest)?
            .ok_or_else(|| eyre!("no latest destination block"))?
            .header
            .number;
        let (first, last, direction) = discovery_range(latest, after)?;
        let DestinationLogPage {
            from,
            through,
            logs,
        } = self.client.destination_log_page(
            self.contract,
            first,
            last,
            &DISCOVERY_TOPICS,
            direction,
        )?;
        discovery_page(&logs, after, through, page, |checkpoint, rotation| {
            let hash = rotation
                .transaction_hash
                .ok_or_else(|| eyre!("missing rotation hash"))?;
            let receipt = self
                .client
                .transaction_receipt(&hash)?
                .ok_or_else(|| eyre!("rotation receipt unavailable"))?;
            check_receipt(&receipt, &logs, checkpoint, rotation)?;
            let block = self
                .client
                .block_by_number(BlockTag::Number(receipt.block_number))?
                .ok_or_else(|| eyre!("rotation block unavailable"))?;
            ensure!(
                block.header.hash == receipt.block_hash
                    && block.header.number == receipt.block_number
                    && block
                        .transactions
                        .get(usize::try_from(receipt.transaction_index)?)
                        == Some(&hash),
                "rotation receipt differs from its block"
            );
            block
                .header
                .timestamp
                .checked_mul(1000)
                .ok_or_else(|| eyre!("rotation time overflows"))
        })?;
        page.includes_deployment = from == 0 && after.is_none();
        page.includes_tip = through == latest
            && page
                .next_evm
                .is_some_and(|cursor| cursor.log_index == u64::MAX);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_sccp::v1::{evm_abi::CertificateLogV1, finality::SccpFinalityHeaderV1};

    #[test]
    fn dense_ranges_preserve_the_tip_or_the_exact_resume_position() {
        use DestinationLogDirection::{Backward, Forward};
        assert_eq!(discovery_range(0, None).unwrap(), (0, 0, Backward));
        assert_eq!(discovery_range(5000, None).unwrap(), (2953, 5000, Backward));
        let certificate = EvmCursor {
            block: 15,
            log_index: 4,
        };
        assert_eq!(
            discovery_range(5000, Some(certificate)).unwrap(),
            (15, 2062, Forward)
        );
        assert!(discovery_range(14, Some(certificate)).is_err());

        // A narrowed page covering just the resume block advances past it,
        // even when a subsequent one-block page is empty.
        let (mut log, _) = rotation_certificate();
        log.log_index = Some(certificate.log_index);
        let mut page = Discovery::default();
        discovery_page(
            &[log],
            Some(certificate),
            15,
            &mut page,
            |_, _| unreachable!(),
        )
        .unwrap();
        assert!(page.certificates.is_empty());
        assert_eq!(
            discovery_range(5000, page.next_evm).unwrap(),
            (16, 2063, Forward)
        );
        let mut empty = Discovery::default();
        discovery_page(&[], page.next_evm, 16, &mut empty, |_, _| unreachable!()).unwrap();
        assert_eq!(
            discovery_range(5000, empty.next_evm).unwrap(),
            (17, 2064, Forward)
        );
        assert_eq!(
            discovery_range(16, empty.next_evm).unwrap(),
            (16, 16, Forward)
        );
        assert!(discovery_range(15, empty.next_evm).is_err());
        for block in [u64::MAX - 1, u64::MAX] {
            let cursor = EvmCursor {
                block,
                log_index: u64::MAX,
            };
            assert_eq!(
                discovery_range(u64::MAX, Some(cursor)).unwrap(),
                (u64::MAX, u64::MAX, Forward)
            );
        }
    }

    fn rotation_certificate() -> (EvmLog, SccpFinalityHeaderV1) {
        use iroha_sccp::v1::{
            evm_abi::{AbiToken, encode_tokens},
            hashes::word_u64,
        };
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../../fixtures/sccp/evm_calldata_v1.json"
        ))
        .unwrap();
        let row = &fixture["scenario"]["certificate_150_rotation"];
        let bytes = |field: &str| {
            hex::decode(row[field].as_str().unwrap().strip_prefix("0x").unwrap()).unwrap()
        };
        let x = SccpFinalityHeaderV1::parse(&bytes("header")).unwrap();
        let cert = EvmLog {
            address: [2; 20],
            topics: vec![
                TOPIC_CERTIFICATE,
                word_u64(x.height()),
                word_u64(x.generation()),
            ],
            data: encode_tokens(
                &["qc", "header", "signature_evm"].map(|field| AbiToken::Bytes(bytes(field))),
            ),
            log_index: Some(0),
            transaction_index: Some(0),
            transaction_hash: Some([3; 32]),
            block_hash: Some([4; 32]),
            block_number: Some(15),
            removed: false,
        };
        (cert, x)
    }

    #[test]
    fn malformed_certificate_holds_the_cursor_without_hiding_its_neighbours() {
        let (cert, _) = rotation_certificate();
        let mut logs: Vec<_> = (0..17)
            .map(|index| EvmLog {
                log_index: Some(index),
                ..cert.clone()
            })
            .collect();
        let inspect = |logs: &[EvmLog], after, expected: usize| {
            let mut page = Discovery::default();
            let error = discovery_page(logs, after, 15, &mut page, |_, _| {
                panic!("certificate-only page")
            })
            .unwrap_err();
            assert!(error.to_string().contains("15:1"));
            assert_eq!(page.certificates.len(), expected);
            assert!(page.next_evm.is_none());
        };
        // A malformed ABI row, then a well-formed ABI row with invalid G2 limbs.
        logs[1].data.clear();
        inspect(&logs[..3], None, 2);
        logs[1].data.clone_from(&cert.data);
        logs[1].data.last_chunk_mut::<192>().unwrap().fill(0xff);
        assert!(CertificateLogV1::decode(&logs[1].topics, &logs[1].data).is_ok());
        assert!(decode_certificate(&logs[1]).is_err());
        inspect(&logs[..3], None, 2);
        // Slot 17 stays outside this pass even when an earlier slot failed.
        inspect(&logs, None, 15);
        // A changed resume row still permits inspecting the later signatures.
        inspect(
            &logs,
            Some(EvmCursor {
                block: 15,
                log_index: 1,
            }),
            15,
        );
        logs[5].data.clear();
        inspect(&logs, None, 14);
    }

    #[test]
    fn fresh_and_cached_installations_require_adjacent_successful_receipt_logs() {
        use iroha_sccp::{test_support::ethereum::rotation_logs, v1::finality::checkpoint_id};
        let (cert, x) = rotation_certificate();
        let pin = SccpCommitteePinV1 {
            generation: x.generation() + 1,
            committee_root: x.next_committee_root(),
            start_height: x.height() + 1,
            until_ms: x.timestamp_ms() + x.validity_ms(),
        };
        let mut logs = vec![cert.clone()];
        for event in rotation_logs(cert.address, &pin, checkpoint_id(x.as_bytes())) {
            logs.push(EvmLog {
                topics: event.topics,
                data: event.data,
                log_index: Some(logs.len() as u64),
                ..cert.clone()
            });
        }
        let receipt = EvmReceipt {
            tx_type: 2,
            status: Some(1),
            state_root: None,
            cumulative_gas_used: 1,
            logs_bloom: [0; 256],
            logs: logs.clone(),
            transaction_hash: [3; 32],
            transaction_index: 0,
            block_hash: [4; 32],
            block_number: 15,
            gas_used: 1,
            effective_gas_price: None,
            from: None,
            to: Some(cert.address),
            contract_address: None,
            blob_gas_used: None,
            blob_gas_price: None,
        };
        let read = |events: &[EvmLog], receipt: &EvmReceipt, after| -> Result<Discovery> {
            let mut page = Discovery::default();
            discovery_page(events, after, 15, &mut page, |checkpoint, rotation| {
                check_receipt(receipt, events, checkpoint, rotation)?;
                Ok(x.timestamp_ms())
            })?;
            Ok(page)
        };
        let fresh = read(&logs, &receipt, None).unwrap();
        assert_eq!(fresh.certificates.len(), 1);
        assert_eq!(fresh.rotations.len(), 1);
        assert!(fresh.rotations[0].matches_handoff(&x));
        let cursor = EvmCursor {
            block: 15,
            log_index: 0,
        };
        let resumed = read(&logs, &receipt, Some(cursor)).unwrap();
        assert!(resumed.certificates.is_empty());
        assert_eq!(resumed.rotations, fresh.rotations);
        let mut malformed_cursor = logs.clone();
        malformed_cursor[0].data.clear();
        assert!(read(&malformed_cursor, &receipt, Some(cursor)).is_err());
        assert!(
            read(
                &logs,
                &receipt,
                Some(EvmCursor {
                    log_index: 1,
                    ..cursor
                })
            )
            .is_err()
        );
        let mut cached = receipt.clone();
        cached.logs.remove(0);
        let page = read(&cached.logs, &cached, None).unwrap();
        assert!(page.certificates.is_empty());
        assert_eq!(page.rotations, fresh.rotations);
        assert_eq!(page.next_evm.unwrap().log_index, u64::MAX);
        assert!(read(&logs[2..], &cached, None).is_err());
        assert!(read(&cached.logs, &receipt, None).is_err());
        for field in 0..8 {
            let mut changed = cached.clone();
            match field {
                0 => changed.status = Some(0),
                1 => changed.block_hash[0] ^= 1,
                2 => changed.logs.swap(0, 1),
                3 => changed.logs.insert(1, cert.clone()),
                4 => changed.logs[1].log_index = Some(3),
                5 => changed.logs[0].address[0] ^= 1,
                6 => {
                    changed.logs[1].transaction_index = Some(1);
                    changed.logs[1].transaction_hash = Some([7; 32]);
                }
                _ => changed.logs.extend(cached.logs.clone()),
            }
            assert!(read(&changed.logs, &changed, None).is_err());
            assert!(read(&cached.logs, &changed, None).is_err());
        }

        // The sixteenth certificate can precede an installation. Its pair
        // belongs to the next page, never half to each page.
        let mut full = receipt.clone();
        full.logs.splice(0..1, vec![cert; 16]);
        for (index, log) in full.logs.iter_mut().enumerate() {
            log.log_index = Some(index as u64);
        }
        let first = read(&full.logs, &full, None).unwrap();
        assert_eq!(first.certificates.len(), 16);
        assert!(first.rotations.is_empty());
        assert_eq!(first.next_evm.unwrap().log_index, 15);
        let next = read(&full.logs, &full, first.next_evm).unwrap();
        assert!(next.certificates.is_empty());
        assert_eq!(next.rotations, fresh.rotations);
        assert_eq!(next.next_evm.unwrap().log_index, u64::MAX);

        let mut surrounding = logs.clone();
        surrounding.push(EvmLog {
            log_index: Some(3),
            ..logs[0].clone()
        });
        let mut failed = Discovery::default();
        assert!(
            discovery_page(&surrounding, None, 15, &mut failed, |_, _| {
                Err(eyre!("missing receipt"))
            })
            .is_err()
        );
        assert_eq!(failed.certificates.len(), 2);
        assert!(failed.next_evm.is_none());
    }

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
