// Version and status visibility helpers and regressions.

#[cfg(test)]
mod version_tests {
    use http_body_util::BodyExt as _;
    use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};

    use super::*;

    routing_logical_case_v2!(async; #[tokio::test] routing_case_v2_0458, "handle_version_reports_unavailable_without_genesis", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "2026b802b13eb2f7d6a256a4c25972d9a050064cd49fa8168d126bc8fc1852b2", "4ba69d151a3d85646f50f6639c79fceea6dde03ffb75419c82db0f87e3bf7f0d" => { let state = Arc::new(CoreState::new_for_testing( World::default(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), )); let response = handle_version(state).await; let (parts, body) = response.into_parts(); assert_eq!(parts.status, StatusCode::SERVICE_UNAVAILABLE); assert_eq!( parts .headers .get(header::CONTENT_TYPE) .and_then(|value| value.to_str().ok()), Some("text/plain; charset=utf-8"), ); let body_bytes = body.collect().await.expect("collect body").to_bytes(); assert_eq!( std::str::from_utf8(&body_bytes).expect("utf8"), "genesis not applied" ); });
}

#[cfg(feature = "telemetry")]
fn ensure_status_metrics_match_authoritative_height(
    status: &Status,
    authoritative_block_height: Option<u64>,
) -> std::result::Result<(), Error> {
    let Some(authoritative_block_height) = authoritative_block_height else {
        return Ok(());
    };
    if status.blocks != authoritative_block_height {
        return Err(Error::AppServiceUnavailable {
            code: "status_metrics_stale",
            message: format!(
                "status metrics classified height {} while applied state is at height {authoritative_block_height}; retry",
                status.blocks
            ),
        });
    }
    Ok(())
}

#[cfg(feature = "telemetry")]
/// Anchor the public chain-height field to applied state.
///
/// The Prometheus block counter is populated by a lazy Kura scan and can trail
/// while a peer applies a catch-up batch. Kura is also persisted before the WSV
/// commit boundary, so that counter can briefly lead query-visible state. The
/// state block-hash journal publishes query-visible committed height on the
/// apply path, so `/status.blocks` must use that height exactly whenever the
/// handler provides it. Direct callers without a state anchor retain the legacy
/// monotonic CommitQC fallback.
fn normalize_status_block_visibility(status: &mut Status, authoritative_block_height: Option<u64>) {
    let telemetry_commit_height = status
        .sumeragi
        .as_ref()
        .map_or(0, |sumeragi| sumeragi.commit_qc_height);
    status.blocks =
        authoritative_block_height.unwrap_or_else(|| status.blocks.max(telemetry_commit_height));
}

#[cfg(all(test, feature = "telemetry"))]
mod status_block_visibility_tests {
    use iroha_telemetry::metrics::SumeragiConsensusStatus;

    use super::{
        Error, Status, ensure_status_metrics_match_authoritative_height,
        normalize_status_block_visibility,
    };

    routing_logical_case_v2!(plain; #[test] routing_case_v2_0459, "stale_classified_height_is_retriable_instead_of_publishing_a_false_empty_gap", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6422454b3dea7723ff2845b57ff94ade7fc2b673eec632600bbab49fc641009c", "328f5698a7b2820200d00559557a85838f6a080d3a533763adabf0f98527bd50" => { let status = Status { blocks: 2, blocks_non_empty: 2, ..Status::default() }; let error = ensure_status_metrics_match_authoritative_height(&status, Some(3)) .expect_err("an authoritative height ahead of classification must be retriable"); assert!(matches!( error, Error::AppServiceUnavailable { code: "status_metrics_stale", .. } )); });

    routing_logical_case_v2!(plain; #[test] routing_case_v2_0460, "matching_classified_and_authoritative_heights_are_publishable", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4912530073dd51b3dd1039592d6bcb7a5feadedd004d6afae89113dc53218eab", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" => { let status = Status { blocks: 3, blocks_non_empty: 3, ..Status::default() }; ensure_status_metrics_match_authoritative_height(&status, Some(3)) .expect("a single classified frontier is publishable"); });

    routing_logical_case_v2!(plain; #[test] routing_case_v2_0461, "authoritative_state_height_replaces_lagging_and_leading_counters", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f208ef9dcc8a4f9862539f6cd6707cd58766eb6aba0d07715d0822d768852651", "49f72fa7f451f9484a124654c54fb4f83d9fa89784d9551b0d9563e72ebd13b9" => { for telemetry_height in [3, 19] { let mut sumeragi = SumeragiConsensusStatus::default(); sumeragi.commit_qc_height = telemetry_height; let mut status = Status { blocks: telemetry_height, sumeragi: Some(sumeragi), ..Status::default() }; normalize_status_block_visibility(&mut status, Some(11)); assert_eq!(status.blocks, 11); } });

    routing_logical_case_v2!(plain; #[test] routing_case_v2_0462, "missing_state_anchor_keeps_monotonic_commit_qc_fallback", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "84015c948ce76167caea878fd4cb58f02f418b4c89c9915c12c30049b241ccdd", "dc139dfe0a8642e472bc0b400be27467df953bc7dc1d26f089bbae19e2300e17" => { let mut sumeragi = SumeragiConsensusStatus::default(); sumeragi.commit_qc_height = 8; let mut status = Status { blocks: 5, sumeragi: Some(sumeragi), ..Status::default() }; normalize_status_block_visibility(&mut status, None); assert_eq!(status.blocks, 8); });
}
