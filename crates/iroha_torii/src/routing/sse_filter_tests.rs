use super::*;
use iroha_crypto::Hash;
use iroha_data_model::{
    block::BlockHeader,
    events::{
        EventBox, SharedDataEvent,
        data::prelude::DataEvent,
        pipeline::{BlockEvent, BlockStatus, TransactionEvent, TransactionStatus},
    },
    nexus::{DataSpaceId, LaneId},
};
use nonzero_ext::nonzero;
#[test]
fn tx_status_eq_builds_matching_filter() {
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("tx_status".into()),
        norito::json::Value::String("Approved".into()),
    );
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let h0 = Hash::prehashed([0_u8; Hash::LENGTH]);
    let h1 = Hash::prehashed([1_u8; Hash::LENGTH]);
    let ev_ok: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(h0),
        block_height: Some(nonzero!(1_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_no: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(h1),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_ok)));
    assert!(!filters.iter().any(|f| f.matches(&ev_no)));
}
#[test]
fn tx_status_in_builds_union_filters() {
    let expr = crate::filter::FilterExpr::In(
        crate::filter::FieldPath("tx_status".into()),
        vec![
            norito::json::Value::String("Approved".into()),
            norito::json::Value::String("Rejected".into()),
        ],
    );
    let filters = event_filters_from_expr(&expr);
    assert!(filters.len() >= 2);
    let ev_approved: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([2_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_rejected: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([3_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Rejected(Box::new(
            iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::InternalError("filtered".into()),
            ),
        )),
    }
    .into();
    let ev_queued: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([4_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_approved)));
    assert!(filters.iter().any(|f| f.matches(&ev_rejected)));
    assert!(!filters.iter().any(|f| f.matches(&ev_queued)));
}
#[test]
fn tx_lane_id_eq_builds_matching_filter() {
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("tx_lane_id".into()),
        norito::json::Value::from(5u64),
    );
    let filters = event_filters_from_expr(&expr);
    assert_eq!(filters.len(), 1);
    let ev_lane_match: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([5_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::new(5),
        dataspace_id: DataSpaceId::new(99),
        status: TransactionStatus::Queued,
    }
    .into();
    let ev_lane_other: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([6_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::new(3),
        dataspace_id: DataSpaceId::new(99),
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_lane_match)));
    assert!(!filters.iter().any(|f| f.matches(&ev_lane_other)));
}
#[test]
fn tx_dataspace_id_eq_builds_matching_filter() {
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("tx_dataspace_id".into()),
        norito::json::Value::from(42u64),
    );
    let filters = event_filters_from_expr(&expr);
    assert_eq!(filters.len(), 1);
    let ev_ds_match: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([7_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::new(5),
        dataspace_id: DataSpaceId::new(42),
        status: TransactionStatus::Queued,
    }
    .into();
    let ev_ds_other: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([8_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::new(5),
        dataspace_id: DataSpaceId::new(99),
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_ds_match)));
    assert!(!filters.iter().any(|f| f.matches(&ev_ds_other)));
}
#[test]
fn event_to_json_value_includes_lane_metadata() {
    let ev: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x9Fu8; Hash::LENGTH])),
        block_height: Some(nonzero!(64_u64)),
        lane_id: LaneId::new(11),
        dataspace_id: DataSpaceId::new(4096),
        status: TransactionStatus::Approved,
    }
    .into();
    let json = event_to_json_value(&ev);
    assert_eq!(
        json.get("lane_id").and_then(norito::json::Value::as_u64),
        Some(u64::from(LaneId::new(11).as_u32()))
    );
    assert_eq!(
        json.get("dataspace_id")
            .and_then(norito::json::Value::as_u64),
        Some(DataSpaceId::new(4096).as_u64())
    );
    assert_eq!(
        json.get("block_height")
            .and_then(norito::json::Value::as_u64),
        Some(64)
    );
}
#[test]
fn block_status_eq_builds_matching_filter() {
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("block_status".into()),
        norito::json::Value::String("Committed".into()),
    );
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let header = BlockHeader::new(nonzero!(7_u64), None, None, None, 0, 0);
    let ev_block_committed: EventBox = BlockEvent {
        header,
        status: BlockStatus::Committed,
    }
    .into();
    let ev_block_created: EventBox = BlockEvent {
        header: BlockHeader::new(nonzero!(8_u64), None, None, None, 0, 0),
        status: BlockStatus::Created,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_block_committed)));
    assert!(!filters.iter().any(|f| f.matches(&ev_block_created)));
}
#[test]
fn tx_hash_eq_builds_matching_filter() {
    let h_match = HashOf::from_untyped_unchecked(Hash::prehashed([0xAB; Hash::LENGTH]));
    let h_other = HashOf::from_untyped_unchecked(Hash::prehashed([0xCD; Hash::LENGTH]));
    let h_match_str = format!("{}", h_match);
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("tx_hash".into()),
        norito::json::Value::String(h_match_str),
    );
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let ev_ok: EventBox = TransactionEvent {
        hash: h_match,
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    let ev_no: EventBox = TransactionEvent {
        hash: h_other,
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_ok)));
    assert!(!filters.iter().any(|f| f.matches(&ev_no)));
}
#[test]
fn tx_hash_invalid_rejected() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr = FilterExpr::Eq(
        FieldPath("tx_hash".into()),
        norito::json::Value::String("not-a-hex".into()),
    );
    let filters = event_filters_from_expr(&expr);
    assert!(filters.is_empty());
    let expr2 = FilterExpr::Eq(
        FieldPath("tx_hash".into()),
        norito::json::Value::String("abcd".into()),
    );
    let filters2 = event_filters_from_expr(&expr2);
    assert!(filters2.is_empty());
}
#[test]
fn tx_status_and_block_height_and_combination() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr = FilterExpr::And(vec![
        FilterExpr::Eq(
            FieldPath("tx_status".into()),
            norito::json::Value::String("Approved".into()),
        ),
        FilterExpr::Eq(FieldPath("tx_block_height".into()), json_value(&777u64)),
    ]);
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let ev_match: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x11; Hash::LENGTH])),
        block_height: Some(nonzero!(777_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_wrong_height: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x22; Hash::LENGTH])),
        block_height: Some(nonzero!(778_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_wrong_status: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x33; Hash::LENGTH])),
        block_height: Some(nonzero!(777_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_match)));
    assert!(!filters.iter().any(|f| f.matches(&ev_wrong_height)));
    assert!(!filters.iter().any(|f| f.matches(&ev_wrong_status)));
}
#[test]
fn tx_status_or_block_status_or_combination() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr = FilterExpr::Or(vec![
        FilterExpr::Eq(
            FieldPath("tx_status".into()),
            norito::json::Value::String("Approved".into()),
        ),
        FilterExpr::Eq(
            FieldPath("block_status".into()),
            norito::json::Value::String("Committed".into()),
        ),
    ]);
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let ev_tx_approved: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x44; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_tx_queued: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x55; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    let ev_block_committed: EventBox = BlockEvent {
        header: BlockHeader::new(nonzero!(9_u64), None, None, None, 0, 0),
        status: BlockStatus::Committed,
    }
    .into();
    let ev_block_created: EventBox = BlockEvent {
        header: BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0),
        status: BlockStatus::Created,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_tx_approved)));
    assert!(filters.iter().any(|f| f.matches(&ev_block_committed)));
    assert!(!filters.iter().any(|f| f.matches(&ev_tx_queued)));
    assert!(!filters.iter().any(|f| f.matches(&ev_block_created)));
}
#[test]
fn not_tx_status_and_block_height_combination() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr = FilterExpr::And(vec![
        FilterExpr::Not(Box::new(FilterExpr::Eq(
            FieldPath("tx_status".into()),
            norito::json::Value::String("Rejected".into()),
        ))),
        FilterExpr::Eq(FieldPath("tx_block_height".into()), json_value(&9u64)),
    ]);
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let ev_approved_h9: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x66; Hash::LENGTH])),
        block_height: Some(nonzero!(9_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_rejected_h9: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x77; Hash::LENGTH])),
        block_height: Some(nonzero!(9_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Rejected(Box::new(
            iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::InternalError("filtered".into()),
            ),
        )),
    }
    .into();
    let ev_approved_h10: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x88; Hash::LENGTH])),
        block_height: Some(nonzero!(10_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_approved_h9)));
    assert!(!filters.iter().any(|f| f.matches(&ev_rejected_h9)));
    assert!(!filters.iter().any(|f| f.matches(&ev_approved_h10)));
}
#[test]
fn not_block_status_or_tx_status_combination() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr = FilterExpr::Or(vec![
        FilterExpr::Not(Box::new(FilterExpr::Eq(
            FieldPath("block_status".into()),
            norito::json::Value::String("Committed".into()),
        ))),
        FilterExpr::Eq(
            FieldPath("tx_status".into()),
            norito::json::Value::String("Approved".into()),
        ),
    ]);
    let filters = event_filters_from_expr(&expr);
    assert!(!filters.is_empty());
    let ev_block_created: EventBox = BlockEvent {
        header: BlockHeader::new(nonzero!(11_u64), None, None, None, 0, 0),
        status: BlockStatus::Created,
    }
    .into();
    let ev_block_committed: EventBox = BlockEvent {
        header: BlockHeader::new(nonzero!(12_u64), None, None, None, 0, 0),
        status: BlockStatus::Committed,
    }
    .into();
    let ev_tx_approved: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x99; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    assert!(filters.iter().any(|f| f.matches(&ev_block_created)));
    assert!(!filters.iter().any(|f| f.matches(&ev_block_committed)));
    assert!(filters.iter().any(|f| f.matches(&ev_tx_approved)));
}
#[test]
fn tx_block_height_matchers_work() {
    use crate::filter::{FieldPath, FilterExpr};
    let expr_eq = FilterExpr::Eq(FieldPath("tx_block_height".into()), json_value(&123u64));
    let filters_eq = event_filters_from_expr(&expr_eq);
    assert!(!filters_eq.is_empty());
    let ev_123: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([5_u8; Hash::LENGTH])),
        block_height: Some(nonzero!(123_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    let ev_124: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([6_u8; Hash::LENGTH])),
        block_height: Some(nonzero!(124_u64)),
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Approved,
    }
    .into();
    assert!(filters_eq.iter().any(|f| f.matches(&ev_123)));
    assert!(!filters_eq.iter().any(|f| f.matches(&ev_124)));
    let expr_null = FilterExpr::IsNull(FieldPath("tx_block_height".into()));
    let filters_null = event_filters_from_expr(&expr_null);
    assert!(!filters_null.is_empty());
    let ev_none: EventBox = TransactionEvent {
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([7_u8; Hash::LENGTH])),
        block_height: None,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        status: TransactionStatus::Queued,
    }
    .into();
    assert!(filters_null.iter().any(|f| f.matches(&ev_none)));
    assert!(!filters_null.iter().any(|f| f.matches(&ev_123)));
}
