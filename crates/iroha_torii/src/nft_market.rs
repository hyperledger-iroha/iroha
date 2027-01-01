//! Bounded reads of native one-shot NFT sale offers. An offer belongs to the data space of its
//! NFT's domain, and only readers of that data space see it.
use crate::{Error, SharedAppState, routing::DataspaceReadVisibility};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use iroha_core::state::{StateReadOnly, WorldReadOnly};
use iroha_crypto::Hash;
use iroha_data_model::{
    nft::NftId,
    nft_market::{NftSaleRecordV1, NftSaleStatusV1},
};
use mv::storage::StorageReadOnly;

/// Offers a page may return, and offers of this reader it may pass over to find them.
const PAGE_ROWS: usize = 32;
const PAGE_CANDIDATES: usize = 128;
/// State keys one page may read, hidden offers included: the scan budget of the collections.
const PAGE_SCAN: usize = 1 << 16;

#[derive(Default, Debug, crate::json_macros::JsonDeserialize)]
pub struct NftOfferListParams {
    /// Exclusive exact native offer hash; scans remain bounded even with filters.
    pub cursor: Option<Hash>,
    /// Optional exact NFT filter.
    pub nft_id: Option<NftId>,
}
pub fn capabilities(app: &SharedAppState) -> Response {
    let view = app.state.view();
    crate::utils::JsonBody(norito::json!({
        "version": 1, "network_id": (view.network_id()),
        "protocol_id": (iroha_core::smartcontracts::isi::nft_market::nft_market_profile_id_v1()),
        "qualified": (iroha_core::smartcontracts::isi::nft_market::nft_market_qualified_v1()),
        "native_nft_market": true,
    }))
    .into_response()
}
pub fn get(
    app: &SharedAppState,
    id: &str,
    visibility: &DataspaceReadVisibility,
) -> Result<Response, Error> {
    let id: Hash = id
        .parse()
        .map_err(|_| crate::routing::conversion_error("invalid NFT offer hash".into()))?;
    let view = app.state.view();
    let world = view.world();
    let Some(record) = world
        .nft_sale_offers()
        .get(&id)
        .filter(|record| visibility.allows_nft(world, &record.offer.nft_id))
    else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(crate::utils::JsonBody(record.clone()).into_response())
}
pub fn list(
    app: &SharedAppState,
    params: &NftOfferListParams,
    visibility: &DataspaceReadVisibility,
) -> Result<Response, Error> {
    let view = app.state.view();
    let world = view.world();
    let offers = world.nft_sale_offers().range((
        params
            .cursor
            .map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded),
        std::ops::Bound::Unbounded,
    ));
    let (rows, next) = page(offers, params.nft_id.as_ref(), PAGE_SCAN, |record| {
        visibility.allows_nft(world, &record.offer.nft_id)
    })?;
    Ok(crate::utils::JsonBody(norito::json!({
        "version": 1, "network_id": (view.network_id()), "items": rows,
        "next_cursor": next, "has_more": (next.is_some()),
    }))
    .into_response())
}

/// One page of open offers and, if this reader has more offers to pass, the key to go on from.
///
/// Hidden offers count for the `scan` budget only. They never end a page and never become a
/// cursor, so neither tells that they exist.
fn page<'a>(
    offers: impl Iterator<Item = (&'a Hash, &'a NftSaleRecordV1)>,
    nft_id: Option<&NftId>,
    scan: usize,
    visible: impl Fn(&NftSaleRecordV1) -> bool,
) -> Result<(Vec<NftSaleRecordV1>, Option<Hash>), Error> {
    let mut rows = Vec::new();
    let mut last = None;
    let mut candidates = 0;
    for (scanned, (id, record)) in offers.enumerate() {
        if scanned == scan {
            return if last.is_some() {
                Ok((rows, last))
            } else {
                Err(crate::routing::conversion_error(
                    "the scan budget ended before a visible NFT offer".into(),
                ))
            };
        }
        if !visible(record) {
            continue;
        }
        if candidates == PAGE_CANDIDATES || rows.len() == PAGE_ROWS {
            return Ok((rows, last));
        }
        candidates += 1;
        last = Some(*id);
        if record.status == NftSaleStatusV1::Open
            && nft_id.is_none_or(|nft| nft == &record.offer.nft_id)
        {
            rows.push(record.clone());
        }
    }
    Ok((rows, None))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use iroha_data_model::{
        NetworkId, account::AccountId, asset::AssetDefinitionId, nft_market::NftSaleOfferV1,
    };
    use iroha_primitives::numeric::Quantity;

    use super::*;

    const HIDDEN: &str = "hidden$vault.restricted";
    const OPEN: &str = "open$treasury.governance";

    /// Offers in key order; each entry is the NFT and whether its offer is still open.
    fn offers(
        entries: impl IntoIterator<Item = (&'static str, bool)>,
    ) -> BTreeMap<Hash, NftSaleRecordV1> {
        let account = AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        entries
            .into_iter()
            .enumerate()
            .map(|(index, (nft, open))| {
                let mut key = [0; Hash::LENGTH];
                key[..8].copy_from_slice(&(index as u64).to_be_bytes());
                let offer_id = Hash::prehashed(key);
                let nft_id: NftId = nft.parse().expect("NFT ID");
                let offer = NftSaleOfferV1 {
                    network_id: NetworkId::from_genesis_hash(
                        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"offers")),
                    ),
                    offer_id,
                    payment_asset: AssetDefinitionId::derive_from_components(
                        nft_id.domain().clone(),
                        "coin".parse().expect("asset name"),
                    ),
                    nft_id,
                    seller: account.clone(),
                    price: Quantity::from(1_u32),
                    expires_at_height: 10,
                    reserved_buyer: None,
                    metadata_hash: Hash::new(b"metadata"),
                };
                let record = NftSaleRecordV1 {
                    version: 1,
                    offer_hash: offer.commitment(),
                    offer,
                    custody: account.clone(),
                    status: if open {
                        NftSaleStatusV1::Open
                    } else {
                        NftSaleStatusV1::Cancelled
                    },
                    created_at_height: 1,
                    closed_at_height: (!open).then_some(2),
                };
                (offer_id, record)
            })
            .collect()
    }

    fn public(record: &NftSaleRecordV1) -> bool {
        record.offer.nft_id.to_string() == OPEN
    }

    /// Page through `offers` like a client that follows `next_cursor`.
    fn walk(
        offers: &BTreeMap<Hash, NftSaleRecordV1>,
        visible: fn(&NftSaleRecordV1) -> bool,
    ) -> Vec<(Vec<Hash>, Option<Hash>)> {
        let mut pages = Vec::new();
        let mut after = std::ops::Bound::Unbounded;
        loop {
            let rows = offers.range((after, std::ops::Bound::Unbounded));
            let (rows, next) = page(rows, None, PAGE_SCAN, visible).expect("page");
            pages.push((rows.iter().map(|row| row.offer.offer_id).collect(), next));
            let Some(next) = next else { return pages };
            after = std::ops::Bound::Excluded(next);
        }
    }

    #[test]
    fn hidden_offers_change_neither_pages_nor_cursors() {
        for (public_offers, open) in [(0, true), (1, true), (32, true), (33, true), (300, false)] {
            // One hidden offer before, between and after the public ones.
            let mixed = offers(
                (0..public_offers)
                    .flat_map(|_| [(HIDDEN, true), (OPEN, open)])
                    .chain([(HIDDEN, true)]),
            );
            let mut alone = mixed.clone();
            alone.retain(|_, record| public(record));
            assert_eq!(walk(&mixed, public), walk(&alone, |_| true));
        }
    }

    #[test]
    fn a_page_reads_a_bounded_number_of_hidden_offers() {
        let offers = offers([(OPEN, true), (HIDDEN, true), (HIDDEN, true), (OPEN, true)]);
        let first = *offers.keys().next().expect("offer");
        let (rows, next) = page(offers.iter(), None, 2, public).expect("page");
        assert_eq!((rows.len(), next), (1, Some(first)));
        // No visible offer can carry a continuation here, and a hidden one must not.
        assert!(page(offers.iter().skip(1), None, 2, public).is_err());
        let (rows, next) = page(offers.iter(), None, 4, public).expect("page");
        assert_eq!((rows.len(), next), (2, None));
    }

    #[test]
    fn a_page_keeps_its_row_and_candidate_bounds_and_its_filter() {
        let closed = offers((0..=PAGE_CANDIDATES).map(|_| (OPEN, false)));
        let (rows, next) = page(closed.iter(), None, PAGE_SCAN, public).expect("page");
        assert!(rows.is_empty());
        assert_eq!(next.as_ref(), closed.keys().nth(PAGE_CANDIDATES - 1));

        let open = offers((0..=PAGE_ROWS).map(|_| (OPEN, true)));
        let (rows, next) = page(open.iter(), None, PAGE_SCAN, public).expect("page");
        assert_eq!(rows.len(), PAGE_ROWS);
        assert_eq!(next.as_ref(), open.keys().nth(PAGE_ROWS - 1));

        let other: NftId = "other$treasury.governance".parse().expect("NFT ID");
        let (rows, next) = page(open.iter(), Some(&other), PAGE_SCAN, public).expect("page");
        assert!(rows.is_empty() && next.is_none());
    }

    #[tokio::test]
    async fn a_page_scan_needs_a_free_query_worker() {
        // Access checks require an authenticated root before a scan can request a worker.
        let mut app = crate::tests_runtime_handlers::mk_native_app_state_for_tests();
        let state = std::sync::Arc::get_mut(&mut app).expect("unique app state");
        state.query_queue_timeout = std::time::Duration::ZERO;
        state.query_inflight = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let list = async || {
            crate::handler_nft_offer_list(
                axum::extract::State(app.clone()),
                axum::http::Method::GET,
                axum::http::Uri::from_static("/v1/nft-offers"),
                axum::http::HeaderMap::new(),
                axum::extract::ConnectInfo(([127, 0, 0, 1], 8080).into()),
                crate::NoritoQuery(NftOfferListParams::default()),
            )
            .await
        };
        let worker = app
            .query_inflight
            .clone()
            .try_acquire_owned()
            .expect("sole query worker");
        assert!(matches!(
            list().await,
            Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                iroha_data_model::query::error::QueryExecutionFail::CapacityLimit
            )))
        ));
        drop(worker);
        assert_eq!(list().await.expect("page").status(), StatusCode::OK);
        assert_eq!(app.query_inflight.available_permits(), 1);
    }
}
