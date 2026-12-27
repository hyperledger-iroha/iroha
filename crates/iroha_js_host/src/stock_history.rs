//! Incremental Stock reads use opaque, type-checked N-API handles. There is no
//! constructor from checkpoint data, serialized verifier state or a peer tip.
use std::cell::{RefCell, RefMut};

use iroha_wallet::stock::{StockEvidenceV1, StockFinalityPolicyV1, StockHistoryV1};
use napi::bindgen_prelude::{External, Uint8Array};
use napi_derive::napi;

use super::{
    finalized_source, invalid, network_guard, stock_height, stock_position, stock_session_id,
    stock_transaction,
};

/// A private, process-local history. N-API checks the External's TypeId.
/// Each JS operation is synchronous and performs no cross-thread callbacks.
pub struct JsStockHistoryV1 {
    reader: RefCell<StockHistoryV1>,
    prefix: f64,
}

impl JsStockHistoryV1 {
    fn borrow(&self) -> napi::Result<RefMut<'_, StockHistoryV1>> {
        self.reader
            .try_borrow_mut()
            .map_err(|_| invalid("Stock reader already in use"))
    }
}

/// One opaque history handle and its authenticated witness interval.
#[napi(object, object_from_js = false)]
pub struct JsStockHistoryStartV1 {
    /// Process-local verifier, never reconstructed from JS.
    pub handle: External<JsStockHistoryV1>,
    /// First height at which the pinned witnesses can authorize a row.
    pub first_height: String,
    /// Last height at which they can attest an execution receipt.
    pub last_height: String,
}

/// Start at the locally pinned genesis. A saved position must be reproduced.
#[napi(js_name = "createStockHistoryV1")]
pub fn create_stock_history_v1(
    policy: Uint8Array,
    network: Uint8Array,
    prefix: f64,
    previous_height: String,
    previous_digest: Uint8Array,
) -> napi::Result<JsStockHistoryStartV1> {
    let _guard = super::stock_policy_guard(&policy, prefix)?;
    let network = crate::parse_transaction_network_id_bytes(&network)?;
    let previous = stock_position(&previous_height, &previous_digest)?;
    let reader = StockHistoryV1::new(&policy, network, previous)
        .map_err(|e| invalid(format!("invalid Stock history pins: {e}")))?;
    let heights = reader.witness_heights();
    Ok(JsStockHistoryStartV1 {
        handle: External::new(JsStockHistoryV1 {
            reader: RefCell::new(reader),
            prefix,
        }),
        first_height: heights.start().to_string(),
        last_height: heights.end().to_string(),
    })
}

/// Isolate a read or retry from the calling wallet's accepted prefix.
#[napi(js_name = "forkStockHistoryV1")]
pub fn fork_stock_history_v1(
    history: &External<JsStockHistoryV1>,
) -> napi::Result<External<JsStockHistoryV1>> {
    let reader = history.borrow()?.clone();
    Ok(External::new(JsStockHistoryV1 {
        reader: RefCell::new(reader),
        prefix: history.prefix,
    }))
}

/// Drop any approved row before sharing a verified prefix between sessions.
#[napi(js_name = "clearStockHistoryReviewV1")]
pub fn clear_stock_history_review_v1(history: &External<JsStockHistoryV1>) -> napi::Result<()> {
    history.borrow()?.clear_review();
    Ok(())
}

/// Authenticate a full page or leave the prefix unchanged.
#[napi(js_name = "advanceStockHistoryV1")]
pub fn advance_stock_history_v1(
    history: &External<JsStockHistoryV1>,
    page: Uint8Array,
    through: String,
) -> napi::Result<String> {
    let _guard = network_guard(history.prefix)?;
    let through = stock_height(&through)?;
    history
        .borrow()?
        .advance(&page, through)
        .map(|height| height.to_string())
        .map_err(|e| invalid(format!("rejected Stock history page: {e}")))
}

/// Authenticate the exact session at the verified tip and retain the approval.
#[napi(js_name = "reviewStockHistoryV1")]
pub fn review_stock_history_v1(
    history: &External<JsStockHistoryV1>,
    observation: Uint8Array,
    session_id: String,
) -> napi::Result<String> {
    let _guard = network_guard(history.prefix)?;
    let session = stock_session_id(session_id)?;
    let source = history
        .borrow()?
        .review(&observation, session)
        .map_err(|e| invalid(format!("rejected Stock observation: {e}")))?;
    finalized_source(&source)
}

/// Require the exact executed transaction and the corresponding verified row.
#[napi(js_name = "receiptStockHistoryV1")]
pub fn receipt_stock_history_v1(
    history: &External<JsStockHistoryV1>,
    observation: Uint8Array,
    session_id: String,
    transaction_hash: Uint8Array,
    opening: bool,
) -> napi::Result<String> {
    let _guard = network_guard(history.prefix)?;
    let session = stock_session_id(session_id)?;
    let tx = stock_transaction(&transaction_hash)?;
    let source = history
        .borrow()?
        .receipt(&observation, session, tx, opening)
        .map_err(|e| invalid(format!("rejected Stock history receipt: {e}")))?;
    finalized_source(&source)
}

/// Untrusted mirror frames. Splitting an archive never authenticates it.
#[napi(object, object_from_js = false)]
pub struct JsStockEvidencePartsV1 {
    /// Untrusted height hint for the final observation.
    pub height: String,
    /// Contiguous history pages in ascending order.
    pub pages: Vec<Uint8Array>,
    /// Session, membership and independent witness frames.
    pub observation_bytes: Uint8Array,
}

/// Partition a bounded archive for a mirror or cross-implementation test.
/// Large publishers build individual pages directly from retained decisions.
#[napi(js_name = "splitStockEvidenceV1")]
pub fn split_stock_evidence_v1(
    evidence: Uint8Array,
    max_decisions: f64,
) -> napi::Result<JsStockEvidencePartsV1> {
    if !(1..=StockFinalityPolicyV1::MAX_EVIDENCE_BYTES).contains(&evidence.len())
        || !(1.0..=256.0).contains(&max_decisions)
        || max_decisions.fract() != 0.0
    {
        return Err(invalid("invalid Stock archive or page bound"));
    }
    let archive: StockEvidenceV1 = norito::decode_canonical_with_limits(
        &evidence,
        norito::canonical_decode_limits(evidence.len()),
    )
    .map_err(|_| invalid("invalid Stock archive"))?;
    if archive.successors.is_empty() {
        return Err(invalid("missing Stock archive tip"));
    }
    let pages = archive
        .history_pages(max_decisions as usize)
        .map_err(|e| invalid(format!("invalid Stock history: {e}")))?;
    let row = archive
        .observation_bytes()
        .map_err(|e| invalid(format!("invalid Stock observation: {e}")))?;
    Ok(JsStockEvidencePartsV1 {
        height: (archive.successors.len() + 1).to_string(),
        pages: pages.into_iter().map(Uint8Array::from).collect(),
        observation_bytes: Uint8Array::from(row),
    })
}
