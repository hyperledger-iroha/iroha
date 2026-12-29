//! Tests for the `client` module's tx hash tests surface.

use std::time::Duration;

use eyre::eyre;

use super::hashes_match;
use crate::{
    crypto::{Hash, HashOf},
    data_model::transaction::{SignedTransaction, TransactionEntrypoint},
};

#[test]
fn hashes_match_compares_bytes() {
    let tx_hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([1_u8; Hash::LENGTH]));
    let entry_match: HashOf<TransactionEntrypoint> =
        HashOf::from_untyped_unchecked(Hash::prehashed([1_u8; Hash::LENGTH]));
    let entry_other: HashOf<TransactionEntrypoint> =
        HashOf::from_untyped_unchecked(Hash::prehashed([2_u8; Hash::LENGTH]));
    let entry_bytes = [1_u8; Hash::LENGTH];

    assert!(hashes_match(&tx_hash, entry_match.as_ref()));
    assert!(!hashes_match(&tx_hash, entry_other.as_ref()));
    assert!(hashes_match(&tx_hash, entry_bytes));
}

#[tokio::test]
async fn retry_transaction_committed_retries_and_succeeds() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    // First attempt fails, second succeeds
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let result = super::Client::retry_transaction_committed(
        move || {
            let count = attempts_clone.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                Err(eyre!("injected failure"))
            } else if count == 1 {
                Ok(Some(super::TxConfirmationStatus::Committed))
            } else {
                Ok(Some(super::TxConfirmationStatus::Applied))
            }
        },
        Duration::from_millis(0),
        3,
    )
    .await;

    let outcome = result
        .unwrap()
        .expect("expected committed transaction outcome");
    assert!(matches!(outcome, super::TxConfirmationStatus::Applied));
    assert!(attempts.load(Ordering::SeqCst) >= 3);
}

#[tokio::test]
async fn retry_transaction_committed_retries_on_empty_status() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let result = super::Client::retry_transaction_committed(
        move || {
            let count = attempts_clone.fetch_add(1, Ordering::SeqCst);
            match count {
                0 | 1 => Ok(None),
                2 => Ok(Some(super::TxConfirmationStatus::Committed)),
                _ => Ok(Some(super::TxConfirmationStatus::Applied)),
            }
        },
        Duration::from_millis(0),
        3,
    )
    .await;

    let outcome = result
        .unwrap()
        .expect("expected committed transaction outcome");
    assert!(matches!(outcome, super::TxConfirmationStatus::Applied));
    assert!(attempts.load(Ordering::SeqCst) >= 4);
}

#[tokio::test]
async fn retry_transaction_committed_ignores_non_terminal_statuses() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let result = super::Client::retry_transaction_committed(
        move || {
            let count = attempts_clone.fetch_add(1, Ordering::SeqCst);
            match count {
                0 => Ok(Some(super::TxConfirmationStatus::Queued)),
                1 => Ok(Some(super::TxConfirmationStatus::Approved(None))),
                2 => Ok(Some(super::TxConfirmationStatus::Committed)),
                _ => Ok(Some(super::TxConfirmationStatus::Applied)),
            }
        },
        Duration::from_millis(0),
        3,
    )
    .await;

    let outcome = result
        .unwrap()
        .expect("expected committed transaction outcome");
    assert!(matches!(outcome, super::TxConfirmationStatus::Applied));
    assert!(attempts.load(Ordering::SeqCst) >= 4);
}

#[tokio::test]
async fn retry_transaction_committed_propagates_failure() {
    let result = super::Client::retry_transaction_committed(
        || Err(eyre!("always fails")),
        Duration::from_millis(0),
        1,
    )
    .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn retry_transaction_committed_stops_on_final_error() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);
    let result = super::Client::retry_transaction_committed(
        move || {
            attempts_clone.fetch_add(1, Ordering::SeqCst);
            Err(super::tx_confirmation_final_report(eyre!(
                "torii confirmation transport failure"
            )))
        },
        Duration::from_millis(0),
        3,
    )
    .await;

    let err = result.expect_err("final error should stop retries");
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert!(
        err.to_string()
            .contains("torii confirmation transport failure"),
        "unexpected error: {err:?}"
    );
}

#[tokio::test]
async fn retry_transaction_committed_returns_rejection() {
    use crate::data_model::{ValidationFail, transaction::error::TransactionRejectionReason};

    let result = super::Client::retry_transaction_committed(
        || {
            let reason = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "nope".to_string(),
            ));
            Ok(Some(super::TxConfirmationStatus::Rejected(Some(reason))))
        },
        Duration::from_millis(0),
        0,
    )
    .await;

    let outcome = result
        .unwrap()
        .expect("expected committed transaction outcome");
    assert!(matches!(
        outcome,
        super::TxConfirmationStatus::Rejected(Some(_))
    ));
}

#[test]
fn tx_confirmation_filters_match_expected() {
    use crate::data_model::events::pipeline::{
        BlockEventFilter, BlockStatus, PipelineEventFilterBox, TransactionEventFilter,
    };

    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([3_u8; Hash::LENGTH]));
    let filters = super::Client::tx_confirmation_filters(hash);
    let expected = vec![
        PipelineEventFilterBox::from(TransactionEventFilter::default().for_hash(hash)),
        PipelineEventFilterBox::from(BlockEventFilter::default().for_status(BlockStatus::Applied)),
        PipelineEventFilterBox::from(
            BlockEventFilter::default().for_status(BlockStatus::Committed),
        ),
    ];

    assert_eq!(filters, expected);
}

#[tokio::test]
async fn resolve_committed_fallback_returns_hash_or_fallback_error() {
    let hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([4_u8; Hash::LENGTH]));
    let resolved = super::Client::resolve_committed_fallback(
        || Ok(Some(super::TxConfirmationStatus::Applied)),
        hash,
        Duration::from_millis(0),
        0,
        "fallback context",
        eyre!("fallback error"),
    )
    .await
    .expect("expected fallback to resolve");
    assert_eq!(resolved, hash);

    let err = super::Client::resolve_committed_fallback(
        || Ok(None),
        hash,
        Duration::from_millis(0),
        0,
        "fallback context",
        eyre!("fallback error"),
    )
    .await
    .expect_err("expected fallback error");
    assert!(
        err.to_string().contains("fallback error"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn tx_confirmation_status_from_pipeline_response_decodes_rejection_reason() {
    use crate::data_model::{ValidationFail, transaction::error::TransactionRejectionReason};
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

    let reason =
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted("nope".to_string()));
    let payload = PipelineTransactionStatusResponse::new(
        "deadbeef".to_owned(),
        PipelineTransactionStatus {
            kind: "Rejected".to_owned(),
            block_height: None,
            rejection_reason: Some(reason.clone()),
        },
        "auto".to_owned(),
        "state".to_owned(),
    );

    let status = super::tx_confirmation_status_from_pipeline_response(&payload);
    assert_eq!(
        status,
        Some(super::TxConfirmationStatus::Rejected(Some(reason)))
    );
}

#[test]
fn tx_confirmation_status_from_pipeline_response_accepts_terminal_kinds() {
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

    let committed_payload = PipelineTransactionStatusResponse::new(
        "deadbeef".to_owned(),
        PipelineTransactionStatus {
            kind: "Committed".to_owned(),
            block_height: None,
            rejection_reason: None,
        },
        "auto".to_owned(),
        "state".to_owned(),
    );
    let applied_payload = PipelineTransactionStatusResponse::new(
        "deadbeef".to_owned(),
        PipelineTransactionStatus {
            kind: "Applied".to_owned(),
            block_height: None,
            rejection_reason: None,
        },
        "auto".to_owned(),
        "state".to_owned(),
    );

    assert_eq!(
        super::tx_confirmation_status_from_pipeline_response(&committed_payload),
        Some(super::TxConfirmationStatus::Committed)
    );
    assert_eq!(
        super::tx_confirmation_status_from_pipeline_response(&applied_payload),
        Some(super::TxConfirmationStatus::Applied)
    );
}

#[test]
fn tx_confirmation_status_from_pipeline_response_accepts_non_terminal_kinds() {
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

    let queued_payload = PipelineTransactionStatusResponse::new(
        "deadbeef".to_owned(),
        PipelineTransactionStatus {
            kind: "Queued".to_owned(),
            block_height: None,
            rejection_reason: None,
        },
        "auto".to_owned(),
        "queue".to_owned(),
    );
    let approved_payload = PipelineTransactionStatusResponse::new(
        "deadbeef".to_owned(),
        PipelineTransactionStatus {
            kind: "Approved".to_owned(),
            block_height: Some(7),
            rejection_reason: None,
        },
        "auto".to_owned(),
        "state".to_owned(),
    );

    assert_eq!(
        super::tx_confirmation_status_from_pipeline_response(&queued_payload),
        Some(super::TxConfirmationStatus::Queued)
    );
    assert_eq!(
        super::tx_confirmation_status_from_pipeline_response(&approved_payload),
        Some(super::TxConfirmationStatus::Approved(
            std::num::NonZeroU64::new(7)
        ))
    );
}

#[test]
fn tx_confirmation_status_from_committed_result_maps_outcomes() {
    use crate::data_model::{
        ValidationFail,
        transaction::{TransactionResult, error::TransactionRejectionReason},
        trigger::DataTriggerSequence,
    };

    let ok_result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    assert_eq!(
        super::tx_confirmation_status_from_committed_result(&ok_result),
        super::TxConfirmationStatus::Applied
    );

    let reason =
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted("nope".to_string()));
    let err_result = TransactionResult::new(Err(reason.clone()));
    assert_eq!(
        super::tx_confirmation_status_from_committed_result(&err_result),
        super::TxConfirmationStatus::Rejected(Some(reason))
    );
}

#[test]
fn tx_confirmation_timeout_report_mentions_config_key() {
    let report = super::Client::tx_confirmation_timeout_report(Duration::from_millis(1500));
    assert!(
        report.to_string().contains("transaction.status_timeout_ms"),
        "unexpected timeout report: {report:?}"
    );
}

#[test]
fn tx_confirmation_error_wraps_timeout_report() {
    let err = eyre!("confirmation stream failed");
    let wrapped = err.wrap_err(super::Client::tx_confirmation_timeout_report(
        Duration::from_secs(1),
    ));
    let messages: Vec<String> = wrapped.chain().map(ToString::to_string).collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("confirmation stream failed")),
        "missing inner confirmation error: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("transaction.status_timeout_ms")),
        "missing timeout context: {messages:?}"
    );
}

#[test]
fn committed_transaction_matches_signed_hash_for_external_entrypoint() {
    use iroha_primitives::const_vec::ConstVec;

    use crate::{
        crypto::MerkleProof,
        data_model::{
            prelude::{AccountId, ChainId, DomainId, InstructionBox, TransactionBuilder},
            query::CommittedTransaction,
            transaction::{ExecutionStep, TransactionEntrypoint, TransactionResult},
            trigger::DataTriggerSequence,
        },
    };

    let chain: ChainId = "hash-chain".parse().unwrap();
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let public_key: crate::crypto::PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .unwrap();
    let authority = AccountId::new(public_key);
    let private_key: crate::crypto::PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();

    let tx = TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .try_sign(&private_key)
    .expect("external entrypoint fixture transaction should sign");
    let entry = TransactionEntrypoint::External(tx.clone());
    let entry_hash = entry.hash();
    let result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    let committed = CommittedTransaction {
        block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([1_u8; Hash::LENGTH])),
        entrypoint_hash: entry_hash,
        entrypoint_proof: MerkleProof::from_audit_path(0, Vec::new()),
        entrypoint: entry,
        result_hash: result.hash(),
        result_proof: MerkleProof::from_audit_path(0, Vec::new()),
        result,
        merge_inclusion: None,
    };

    assert!(super::Client::committed_transaction_matches_hash(
        &committed,
        tx.hash(),
        entry_hash
    ));
    let other_hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([9_u8; Hash::LENGTH]));
    assert!(super::Client::committed_transaction_matches_hash(
        &committed, other_hash, entry_hash
    ));

    let time_entry = crate::data_model::trigger::TimeTriggerEntrypoint {
        id: "trigger".parse().unwrap(),
        instructions: ExecutionStep(ConstVec::<InstructionBox>::from(vec![])),
        authority,
    };
    let time_entry_hash = time_entry.hash_as_entrypoint();
    let time_result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    let time_committed = CommittedTransaction {
        block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([2_u8; Hash::LENGTH])),
        entrypoint_hash: time_entry_hash,
        entrypoint_proof: MerkleProof::from_audit_path(0, Vec::new()),
        entrypoint: TransactionEntrypoint::Time(time_entry),
        result_hash: time_result.hash(),
        result_proof: MerkleProof::from_audit_path(0, Vec::new()),
        result: time_result,
        merge_inclusion: None,
    };

    assert!(super::Client::committed_transaction_matches_hash(
        &time_committed,
        tx.hash(),
        time_entry_hash
    ));
    let mismatched_entry_hash: HashOf<TransactionEntrypoint> =
        HashOf::from_untyped_unchecked(Hash::prehashed([0xAB; Hash::LENGTH]));
    assert!(!super::Client::committed_transaction_matches_hash(
        &time_committed,
        tx.hash(),
        mismatched_entry_hash
    ));
}
