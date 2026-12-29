//! Tests for the `client` module's tx confirmation stream tests surface.

use std::{future, time::Duration};

use eyre::eyre;
use futures_util::stream;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::UnboundedReceiverStream;

use super::{
    listen_for_tx_confirmation_stream, listen_for_tx_confirmation_stream_with_status_check,
};
use crate::{
    crypto::{Hash, HashOf},
    data_model::{
        ValidationFail,
        block::BlockHeader,
        events::{
            EventBox,
            pipeline::{
                BlockEvent, BlockStatus, PipelineEventBox, TransactionEvent, TransactionStatus,
            },
        },
        nexus::{DataSpaceId, LaneId},
        transaction::SignedTransaction,
        transaction::error::TransactionRejectionReason,
    },
};

#[tokio::test]
async fn close_tx_confirmation_stream_timeout_is_bounded() {
    let closed = super::Client::close_tx_confirmation_stream_with_timeout(
        Duration::from_millis(1),
        future::pending::<()>(),
    )
    .await;
    assert!(!closed);
}

#[tokio::test]
async fn close_tx_confirmation_stream_reports_completed_close() {
    let closed = super::Client::close_tx_confirmation_stream_with_timeout(
        Duration::from_millis(1),
        future::ready(()),
    )
    .await;
    assert!(closed);
}

#[tokio::test]
async fn queued_timeout_honors_max_duration() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([7_u8; Hash::LENGTH]));
    let queued_event = EventBox::Pipeline(PipelineEventBox::Transaction(TransactionEvent {
        hash,
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }));
    let (tx, rx) = mpsc::unbounded_channel::<Result<EventBox, eyre::Report>>();
    let mut events = UnboundedReceiverStream::new(rx);
    tokio::spawn(async move {
        let _ = tx.send(Ok(queued_event.clone()));
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = tx.send(Ok(queued_event));
    });

    let err = listen_for_tx_confirmation_stream(&mut events, hash, Duration::from_millis(1))
        .await
        .expect_err("queued timeout should error");
    assert!(err.to_string().contains("transaction queued for too long"));
}

#[tokio::test]
async fn polling_confirms_after_stream_close() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([9_u8; Hash::LENGTH]));
    let mut events = stream::empty::<Result<EventBox, eyre::Report>>();
    let mut checks = 0u8;
    let result = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_secs(1),
        Duration::from_millis(1),
        None,
        || {
            checks = checks.saturating_add(1);
            if checks > 0 {
                Ok(Some(super::TxConfirmationStatus::Applied))
            } else {
                Ok(None)
            }
        },
    )
    .await;
    assert_eq!(result.unwrap(), hash);
}

#[tokio::test]
async fn polling_committed_waits_for_applied() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([13_u8; Hash::LENGTH]));
    let mut events = stream::empty::<Result<EventBox, eyre::Report>>();
    let mut checks = 0u8;
    let result = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_secs(1),
        Duration::from_millis(1),
        None,
        || {
            checks = checks.saturating_add(1);
            if checks < 3 {
                Ok(Some(super::TxConfirmationStatus::Committed))
            } else {
                Ok(Some(super::TxConfirmationStatus::Applied))
            }
        },
    )
    .await;
    assert_eq!(result.unwrap(), hash);
    assert!(checks >= 3);
}

#[tokio::test]
async fn committed_block_event_waits_for_applied() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([14_u8; Hash::LENGTH]));
    let height = std::num::NonZeroU64::new(15).expect("nonzero height");
    let committed_event = EventBox::Pipeline(PipelineEventBox::Block(BlockEvent {
        header: BlockHeader {
            height,
            prev_block_hash: None,
            merkle_root: None,
            result_merkle_root: None,
            da_proof_policies_hash: None,
            da_commitments_hash: None,
            da_pin_intents_hash: None,
            prev_roster_evidence_hash: None,
            npos_effects_hash: None,
            sccp_commitment_root: None,
            execution_context_hash: None,
            creation_time_ms: 0,
            view_change_index: 0,
            confidential_features: None,
        },
        status: BlockStatus::Committed,
    }));
    let applied_event = EventBox::Pipeline(PipelineEventBox::Block(BlockEvent {
        header: BlockHeader {
            height,
            prev_block_hash: None,
            merkle_root: None,
            result_merkle_root: None,
            da_proof_policies_hash: None,
            da_commitments_hash: None,
            da_pin_intents_hash: None,
            prev_roster_evidence_hash: None,
            npos_effects_hash: None,
            sccp_commitment_root: None,
            execution_context_hash: None,
            creation_time_ms: 0,
            view_change_index: 0,
            confidential_features: None,
        },
        status: BlockStatus::Applied,
    }));
    let (tx, rx) = mpsc::unbounded_channel::<Result<EventBox, eyre::Report>>();
    let mut events = UnboundedReceiverStream::new(rx);
    let status_is_applied = Arc::new(AtomicBool::new(false));
    let status_is_applied_in_task = Arc::clone(&status_is_applied);
    let mut handle = tokio::spawn(async move {
        listen_for_tx_confirmation_stream_with_status_check(
            &mut events,
            hash,
            Duration::from_secs(1),
            Duration::from_millis(1),
            None,
            || {
                if status_is_applied_in_task.load(Ordering::SeqCst) {
                    Ok(Some(super::TxConfirmationStatus::Applied))
                } else {
                    Ok(Some(super::TxConfirmationStatus::Approved(Some(height))))
                }
            },
        )
        .await
    });

    let _ = tx.send(Ok(committed_event));
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut handle)
            .await
            .is_err(),
        "confirmation should wait for applied"
    );

    let _ = tx.send(Ok(applied_event.clone()));
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut handle)
            .await
            .is_err(),
        "applied block event should still wait for the transaction's Applied status"
    );

    status_is_applied.store(true, Ordering::SeqCst);
    let _ = tx.send(Ok(applied_event));
    let result = tokio::time::timeout(Duration::from_secs(1), &mut handle)
        .await
        .expect("confirmation should finish")
        .expect("join handle")
        .expect("confirmation ok");
    assert_eq!(result, hash);
}

#[tokio::test]
async fn committed_block_event_confirms_without_polling() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([15_u8; Hash::LENGTH]));
    let height = std::num::NonZeroU64::new(16).expect("nonzero height");
    let events = vec![
        Ok::<_, eyre::Report>(EventBox::Pipeline(PipelineEventBox::Transaction(
            TransactionEvent {
                hash,
                block_height: None,
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
                status: TransactionStatus::Queued,
            },
        ))),
        Ok(EventBox::Pipeline(PipelineEventBox::Transaction(
            TransactionEvent {
                hash,
                block_height: Some(height),
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
                status: TransactionStatus::Approved,
            },
        ))),
        Ok(EventBox::Pipeline(PipelineEventBox::Block(BlockEvent {
            header: BlockHeader {
                height,
                prev_block_hash: None,
                merkle_root: None,
                result_merkle_root: None,
                da_proof_policies_hash: None,
                da_commitments_hash: None,
                da_pin_intents_hash: None,
                prev_roster_evidence_hash: None,
                npos_effects_hash: None,
                sccp_commitment_root: None,
                execution_context_hash: None,
                creation_time_ms: 0,
                view_change_index: 0,
                confidential_features: None,
            },
            status: BlockStatus::Committed,
        }))),
    ];
    let mut stream = stream::iter(events);
    let result = listen_for_tx_confirmation_stream(&mut stream, hash, Duration::from_secs(1)).await;
    assert_eq!(result.unwrap(), hash);
}

#[tokio::test]
async fn polling_block_event_waits_for_final_status() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([10_u8; Hash::LENGTH]));
    let height = std::num::NonZeroU64::new(12).expect("nonzero height");
    let block_event = EventBox::Pipeline(PipelineEventBox::Block(BlockEvent {
        header: BlockHeader {
            height,
            prev_block_hash: None,
            merkle_root: None,
            result_merkle_root: None,
            da_proof_policies_hash: None,
            da_commitments_hash: None,
            da_pin_intents_hash: None,
            prev_roster_evidence_hash: None,
            npos_effects_hash: None,
            sccp_commitment_root: None,
            execution_context_hash: None,
            creation_time_ms: 0,
            view_change_index: 0,
            confidential_features: None,
        },
        status: BlockStatus::Applied,
    }));
    let (tx, rx) = mpsc::unbounded_channel::<Result<EventBox, eyre::Report>>();
    let mut events = UnboundedReceiverStream::new(rx);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = tx.send(Ok(block_event));
    });

    let mut checks = 0u8;
    let result = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_secs(1),
        Duration::from_millis(1),
        None,
        || {
            checks = checks.saturating_add(1);
            if checks > 1 {
                Ok(Some(super::TxConfirmationStatus::Applied))
            } else {
                Ok(Some(super::TxConfirmationStatus::Approved(Some(height))))
            }
        },
    )
    .await;

    assert_eq!(result.unwrap(), hash);
    assert!(checks > 1);
}

#[tokio::test]
async fn polling_block_event_respects_rejection_status() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([10_u8; Hash::LENGTH]));
    let height = std::num::NonZeroU64::new(12).expect("nonzero height");
    let block_event = EventBox::Pipeline(PipelineEventBox::Block(BlockEvent {
        header: BlockHeader {
            height,
            prev_block_hash: None,
            merkle_root: None,
            result_merkle_root: None,
            da_proof_policies_hash: None,
            da_commitments_hash: None,
            da_pin_intents_hash: None,
            prev_roster_evidence_hash: None,
            npos_effects_hash: None,
            sccp_commitment_root: None,
            execution_context_hash: None,
            creation_time_ms: 0,
            view_change_index: 0,
            confidential_features: None,
        },
        status: BlockStatus::Applied,
    }));
    let rejection = TransactionRejectionReason::Validation(ValidationFail::InternalError(
        "rejected".to_string(),
    ));
    let (tx, rx) = mpsc::unbounded_channel::<Result<EventBox, eyre::Report>>();
    let mut events = UnboundedReceiverStream::new(rx);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = tx.send(Ok(block_event));
    });

    let mut checks = 0u8;
    let err = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_secs(1),
        Duration::from_millis(1),
        None,
        || {
            checks = checks.saturating_add(1);
            if checks > 1 {
                Ok(Some(super::TxConfirmationStatus::Rejected(Some(
                    rejection.clone(),
                ))))
            } else {
                Ok(Some(super::TxConfirmationStatus::Approved(Some(height))))
            }
        },
    )
    .await
    .expect_err("rejection should win over applied block event");

    assert!(err.to_string().contains("Transaction rejected"));
    assert!(checks > 1);
}

#[tokio::test]
async fn polling_queued_honors_max_duration() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([11_u8; Hash::LENGTH]));
    let mut events = stream::empty::<Result<EventBox, eyre::Report>>();

    let err = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_millis(20),
        Duration::from_millis(5),
        None,
        || Ok(Some(super::TxConfirmationStatus::Queued)),
    )
    .await
    .expect_err("queued timeout should error");
    assert!(err.to_string().contains("transaction queued for too long"));
}

#[tokio::test]
async fn polling_rejects_even_with_busy_stream() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([12_u8; Hash::LENGTH]));
    let queued_event = EventBox::Pipeline(PipelineEventBox::Transaction(TransactionEvent {
        hash,
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }));
    let (tx, rx) = mpsc::unbounded_channel::<Result<EventBox, eyre::Report>>();
    let mut events = UnboundedReceiverStream::new(rx);
    for _ in 0..128 {
        let _ = tx.send(Ok(queued_event.clone()));
    }
    let mut checks = 0u8;
    let rejection = TransactionRejectionReason::Validation(ValidationFail::InternalError(
        "rejected".to_string(),
    ));

    let err = listen_for_tx_confirmation_stream_with_status_check(
        &mut events,
        hash,
        Duration::from_secs(1),
        Duration::from_millis(1),
        None,
        || {
            checks = checks.saturating_add(1);
            Ok(Some(super::TxConfirmationStatus::Rejected(Some(
                rejection.clone(),
            ))))
        },
    )
    .await
    .expect_err("expected rejection from status polling");
    assert!(err.to_string().contains("Transaction rejected"));
    assert!(checks > 0);
}

#[tokio::test]
async fn submit_failure_short_circuits_confirmation_wait() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([16_u8; Hash::LENGTH]));
    let mut events = stream::pending::<Result<EventBox, eyre::Report>>();
    let (submit_result_sender, submit_result_receiver) = oneshot::channel();
    submit_result_sender
            .send(Err(eyre!(
                "Unexpected transaction response: 400 Bad Request failed to accept transaction: missing gas limit in fee payment intent"
            )))
            .expect("submit result receiver should be open");

    let err = tokio::time::timeout(
        Duration::from_millis(50),
        listen_for_tx_confirmation_stream_with_status_check(
            &mut events,
            hash,
            Duration::from_secs(1),
            Duration::from_secs(1),
            Some(submit_result_receiver),
            || Ok(None),
        ),
    )
    .await
    .expect("submission failure should stop confirmation without hanging")
    .expect_err("submission failure should surface as an error");

    assert!(
        err.to_string()
            .contains("missing gas limit in fee payment intent")
    );
}

#[tokio::test]
async fn pending_submit_failure_preempts_first_status_poll() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([18_u8; Hash::LENGTH]));
    let mut events = stream::pending::<Result<EventBox, eyre::Report>>();
    let (submit_result_sender, submit_result_receiver) = oneshot::channel();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = submit_result_sender.send(Err(eyre!(
            "Unexpected transaction response: 400 Bad Request rejected before polling"
        )));
    });

    let status_polled = Arc::new(AtomicBool::new(false));
    let status_polled_clone = Arc::clone(&status_polled);
    let err = tokio::time::timeout(
        Duration::from_millis(50),
        listen_for_tx_confirmation_stream_with_status_check(
            &mut events,
            hash,
            Duration::from_secs(1),
            Duration::from_millis(100),
            Some(submit_result_receiver),
            || {
                status_polled_clone.store(true, Ordering::SeqCst);
                Ok(None)
            },
        ),
    )
    .await
    .expect("submission failure should beat first status poll")
    .expect_err("submission failure should surface as an error");

    assert!(err.to_string().contains("rejected before polling"));
    assert!(
        !status_polled.load(Ordering::SeqCst),
        "submit failure should be observed before the first status poll"
    );
}

#[tokio::test]
async fn closed_submit_result_channel_short_circuits_confirmation_wait() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([17_u8; Hash::LENGTH]));
    let mut events = stream::pending::<Result<EventBox, eyre::Report>>();
    let (submit_result_sender, submit_result_receiver) = oneshot::channel();
    drop(submit_result_sender);

    let err = tokio::time::timeout(
        Duration::from_millis(50),
        listen_for_tx_confirmation_stream_with_status_check(
            &mut events,
            hash,
            Duration::from_secs(1),
            Duration::from_secs(1),
            Some(submit_result_receiver),
            || Ok(None),
        ),
    )
    .await
    .expect("closed submit result channel should stop confirmation without hanging")
    .expect_err("closed submit result channel should surface as an error");

    assert!(
        err.to_string()
            .contains("submitter thread exited before reporting submit result")
    );
}

#[test]
fn tx_confirmation_poll_interval_bounds() {
    let fast = super::Client::tx_confirmation_poll_interval(Duration::from_secs(1));
    assert_eq!(fast, Duration::from_millis(200));

    let normal = super::Client::tx_confirmation_poll_interval(Duration::from_secs(10));
    assert_eq!(normal, Duration::from_millis(250));

    let slow = super::Client::tx_confirmation_poll_interval(Duration::from_secs(120));
    assert_eq!(slow, Duration::from_secs(2));
}

#[test]
fn tx_confirmation_connect_timeout_bounds() {
    let fast = super::Client::tx_confirmation_connect_timeout(Duration::from_secs(1));
    assert_eq!(fast, Duration::from_millis(200));

    let normal = super::Client::tx_confirmation_connect_timeout(Duration::from_secs(10));
    assert_eq!(normal, Duration::from_secs(1));

    let slow = super::Client::tx_confirmation_connect_timeout(Duration::from_secs(120));
    assert_eq!(slow, Duration::from_secs(5));

    let tiny = super::Client::tx_confirmation_connect_timeout(Duration::from_millis(100));
    assert_eq!(tiny, Duration::from_millis(100));
}

#[test]
fn final_confirmation_errors_skip_fallback() {
    let rejection = TransactionRejectionReason::Validation(ValidationFail::InternalError(
        "rejected".to_string(),
    ));
    let final_err = super::tx_confirmation_final_report(super::tx_rejection_to_report(&rejection));
    assert!(!super::should_fallback_after_confirmation_error(&final_err));

    let transient = eyre!("transient");
    assert!(super::should_fallback_after_confirmation_error(&transient));
}
