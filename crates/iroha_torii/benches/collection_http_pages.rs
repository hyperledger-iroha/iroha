//! First and continuation JSON pages through the complete Torii HTTP router.
//!
//! The fixture has 20,000 account balances of one asset and 64 certified blocks.
//! Single-page timings exclude fixture construction, client-side parsing and cursor
//! discovery. The four-page account walk includes parsing each response and following
//! its cursor. Block summaries are warm, as on repeated reads of a stable tip.
//! Isolated cases time parsing decoded GET controls, acquiring a State world view,
//! repeated account ID and holder identity formatting over 16 pre-parsed rows
//! from the router, and resolving the committed root scope that ordinary
//! account and asset visibility checks read.
//! Set `TORII_COLLECTION_BATCH=32` and run the binary with a case filter and
//! `--test` for fixed-work process CPU, allocation, phase timing and wire fingerprints.

#[path = "../src/build_identity_test_fixture.rs"]
mod build_identity_test_fixture;
#[path = "../tests/fixtures.rs"]
mod fixtures;
#[path = "collection_http_pages/measure.rs"]
mod measure;

use std::{
    cell::{LazyCell, OnceCell},
    collections::BTreeSet,
    hint::black_box,
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{Request, StatusCode, Uri, header},
};
use criterion::{BenchmarkId, Criterion};
use iroha_config::parameters::actual::TelemetryProfile;
use iroha_core::{queue::Queue, state::World, sumeragi::test_chain::CertifiedTestChain};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Level,
    asset::AssetBalancePolicy,
    isi::Log,
    prelude::{
        Account, AccountId, Asset, AssetDefinition, AssetDefinitionId, AssetId, Domain, Quantity,
        Registrable,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_torii::test_utils::{TestDataDirGuard, mk_minimal_root_cfg, percent_encode};
use iroha_torii_shared::list_query::ListQuery;
use norito::json::Value;
use tower::ServiceExt as _;

const ACCOUNTS: u32 = 20_000;
const BLOCKS: u64 = 64;
const GENESIS_MS: u64 = 1_710_000_000_000;
const PAGE_SIZE: usize = 16;
const WALK_PAGES: usize = 4;

fn balance_world(authority: &AccountId, domain: DomainId, definition: &AssetDefinitionId) -> World {
    let mut accounts = Vec::with_capacity(ACCOUNTS as usize + 1);
    accounts.push(Account::new(authority.clone()).build(authority));
    let mut assets = Vec::with_capacity(ACCOUNTS as usize);
    for index in 0..ACCOUNTS {
        let mut seed = vec![0xc7; 32];
        seed[..4].copy_from_slice(&index.to_le_bytes());
        let key = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("fixture account key");
        let id = AccountId::new(key.public_key().clone());
        accounts.push(Account::new(id.clone()).build(authority));
        assets.push(Asset::new(
            AssetId::new(definition.clone(), id),
            Quantity::from(index % 97 + 1),
        ));
    }
    World::with_assets(
        [Domain::new(domain).build(authority)],
        accounts,
        [
            AssetDefinition::numeric(definition.clone(), "Coin", AssetBalancePolicy::Global, None)
                .build(authority),
        ],
        assets,
        [],
    )
}

fn router_fixture(
    domain: DomainId,
    definition: &AssetDefinitionId,
) -> (
    iroha_torii::TestApiRouterRuntime,
    fixtures::ToriiHarness,
    CertifiedTestChain,
) {
    let mut cfg = mk_minimal_root_cfg();
    cfg.common.key_pair =
        KeyPair::try_from_seed(vec![0xc8; 32], Algorithm::Ed25519).expect("fixture genesis key");
    let authority = AccountId::new(cfg.common.key_pair.public_key().clone());
    let world = balance_world(&authority, domain, definition);
    let mut chain = fixtures::commit_signed_genesis_with(&mut cfg, world, |config| {
        config.genesis_time_ms = GENESIS_MS;
    });
    for height in 2..=BLOCKS {
        let tx = chain.sign(
            &cfg.common.key_pair,
            [Log::new(
                Level::INFO,
                format!("collection page benchmark height {height}"),
            )
            .into()],
            chain.committed(height - 1).block_time_ms() + 1,
        );
        assert_eq!(chain.commit(vec![tx]), [true], "block {height} transaction");
    }
    assert_eq!(chain.height(), BLOCKS);
    let events = tokio::sync::broadcast::channel(1).0;
    let queue = Arc::new(Queue::from_config(Default::default(), events.clone()));
    let harness = fixtures::ToriiHarness::new(
        &cfg,
        chain.kura(),
        chain.state(),
        &queue,
        &chain.validators()[0].0,
        events,
        TelemetryProfile::Disabled,
    );
    (harness.router(), harness, chain)
}

async fn request_page(router: &Router, uri: &Uri) -> axum::response::Response {
    let request = Request::get(uri.clone())
        .header(header::ACCEPT, "application/json")
        .header("x-request-id", "collection-page-benchmark")
        .body(Body::empty())
        .expect("valid collection request");
    router
        .clone()
        .oneshot(request)
        .await
        .expect("in-process HTTP")
}

async fn page_bytes(router: &Router, uri: &Uri) -> Bytes {
    collect_page(request_page(router, uri).await, uri).await
}

async fn collect_page(response: axum::response::Response, uri: &Uri) -> Bytes {
    let status = response.status();
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"application/json"));
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("complete bounded response body");
    assert_eq!(
        status,
        StatusCode::OK,
        "GET {uri}: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(is_json, "GET {uri}: expected JSON");
    bytes
}

fn continuation_uri(first: &Uri, page: &Value) -> Uri {
    let cursor = page["next_cursor"].as_str().expect("expected continuation");
    format!("{first}&cursor={}", percent_encode(cursor))
        .parse()
        .expect("continuation URI")
}

/// Follow every server-issued cursor immediately, as a client reading consecutive pages does.
async fn walk_account_pages(
    router: &Router,
    first: &Uri,
    mut visit: impl FnMut(&Value, &[u8]),
) -> usize {
    let mut uri = first.clone();
    let mut bytes_read = 0;
    for page_index in 0..WALK_PAGES {
        let bytes = page_bytes(router, &uri).await;
        bytes_read += bytes.len();
        let page: Value = norito::json::from_slice(&bytes).expect("account JSON page");
        visit(&page, &bytes);
        if page_index + 1 < WALK_PAGES {
            uri = continuation_uri(first, &page);
        }
    }
    bytes_read
}

/// Discover the second URI exactly as a client does and check both page identities.
async fn page_uris(router: &Router, first_uri: Uri, identity: &str) -> [Uri; 2] {
    let first_page: Value =
        norito::json::from_slice(&page_bytes(router, &first_uri).await).expect("first JSON page");
    let second_uri = continuation_uri(&first_uri, &first_page);
    let second_page: Value =
        norito::json::from_slice(&page_bytes(router, &second_uri).await).expect("second JSON page");
    assert_ne!(
        first_page["next_cursor"], second_page["next_cursor"],
        "{first_uri}: continuation did not advance"
    );
    let mut identities = BTreeSet::new();
    for page in [&first_page, &second_page] {
        let rows = page["items"].as_array().expect("items");
        assert!(
            !rows.is_empty() && rows.len() <= PAGE_SIZE,
            "{first_uri}: page cardinality"
        );
        for row in rows {
            assert!(
                identities.insert(row[identity].as_str().expect("row identity")),
                "{first_uri}: repeated row"
            );
        }
    }
    [first_uri, second_uri]
}

fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let batch_size = measure::batch_size();
    let runtime = LazyCell::new(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Tokio runtime")
    });
    let data_dir = LazyCell::new(TestDataDirGuard::new);
    let domain = DomainId::try_new("collectionbench", "universal").expect("domain id");
    let definition = AssetDefinitionId::derive_from_components(
        domain.clone(),
        "coin".parse().expect("asset name"),
    );
    let fixture = OnceCell::new();
    let fixture_value = || {
        fixture.get_or_init(|| {
            let _entered = runtime.enter();
            let _dir = LazyCell::force(&data_dir);
            router_fixture(domain.clone(), &definition)
        })
    };
    let router = || &fixture_value().0;
    let mut group = criterion.benchmark_group("torii_collection_http_pages");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(3));
    let scope = definition.to_string();
    let holder_path = format!("/v1/assets/{}/holders", percent_encode(&scope));
    let absent = (98..=129)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let membership_text = format!("quantity not in [{absent}]");
    let membership = format!("&filter={}", percent_encode(&membership_text));
    for (name, path, controls, identity) in [
        ("accounts", "/v1/accounts".to_owned(), "", "id"),
        (
            "accounts_id_only",
            "/v1/accounts".to_owned(),
            "&select=id",
            "id",
        ),
        ("asset_holders", holder_path.clone(), "", "id"),
        (
            "asset_holders_not_in",
            holder_path.clone(),
            membership.as_str(),
            "id",
        ),
        (
            "explorer_blocks",
            "/v1/explorer/blocks".to_owned(),
            "",
            "hash",
        ),
        (
            "explorer_transactions",
            "/v1/explorer/transactions".to_owned(),
            "",
            "hash",
        ),
    ] {
        let uris = OnceCell::new();
        for (page_index, page_name) in ["first", "continuation"].into_iter().enumerate() {
            let diagnostics = OnceCell::new();
            group.bench_function(BenchmarkId::new(name, page_name), |b| {
                let router = router();
                let uris = uris.get_or_init(|| {
                    let first = format!("{path}?limit={PAGE_SIZE}{controls}")
                        .parse()
                        .expect("first URI");
                    runtime.block_on(async {
                        let pages = page_uris(router, first, identity).await;
                        if name == "asset_holders_not_in" {
                            let control_first = format!("{path}?limit={PAGE_SIZE}")
                                .parse()
                                .expect("holders URI");
                            let control = page_uris(router, control_first, identity).await;
                            for (left, right) in pages.iter().zip(&control) {
                                let matched: Value =
                                    norito::json::from_slice(&page_bytes(router, left).await)
                                        .expect("filtered page");
                                let unfiltered: Value =
                                    norito::json::from_slice(&page_bytes(router, right).await)
                                        .expect("unfiltered page");
                                assert_eq!(matched["items"], unfiltered["items"]);
                            }
                        }
                        pages
                    })
                });
                let uri = &uris[page_index];
                if let Some(n) = batch_size {
                    diagnostics.get_or_init(|| {
                        measure::single_page(
                            &format!("{name}/{page_name}"),
                            n,
                            &runtime,
                            router,
                            uri,
                        )
                    });
                }
                b.iter(|| black_box(runtime.block_on(page_bytes(router, uri))));
            });
        }
    }
    // Domains form a small bounded source in the same large World. Both requests
    // project one row, and only the second requests an exact full-source count.
    for (name, controls) in [("first", ""), ("first_exact_total", "&include_total=true")] {
        let preflight = OnceCell::new();
        let uri = format!("/v1/domains?limit=1{controls}")
            .parse()
            .expect("domain URI");
        group.bench_function(BenchmarkId::new("domains", name), |b| {
            let router = router();
            preflight.get_or_init(|| {
                let page: Value =
                    norito::json::from_slice(&runtime.block_on(page_bytes(router, &uri)))
                        .expect("domain JSON page");
                assert_eq!(page["items"].as_array().expect("domain rows").len(), 1);
                if !controls.is_empty() {
                    assert!(page["total"].as_u64().expect("exact domain count") >= 1);
                }
                if let Some(n) = batch_size {
                    measure::single_page(&format!("domains/{name}"), n, &runtime, router, &uri);
                }
            });
            b.iter(|| black_box(runtime.block_on(page_bytes(router, &uri))));
        });
    }
    let walk_preflight = OnceCell::new();
    let first = format!("/v1/accounts?limit={PAGE_SIZE}")
        .parse()
        .expect("first account URI");
    group.bench_function(BenchmarkId::new("accounts", "four_page_walk"), |b| {
        let router = router();
        walk_preflight.get_or_init(|| {
            let mut seen = BTreeSet::new();
            let mut number = 0;
            runtime.block_on(walk_account_pages(router, &first, |page, raw| {
                number += 1;
                if batch_size.is_some() {
                    eprintln!("collection_walk_wire case=accounts/four_page_walk page={number} bytes={} body_blake3={}", raw.len(), blake3::hash(raw));
                }
                let rows = page["items"].as_array().expect("account rows");
                assert_eq!(rows.len(), PAGE_SIZE);
                for row in rows {
                    assert!(seen.insert(row["id"].as_str().expect("account id").to_owned()));
                }
            }));
            assert_eq!(seen.len(), WALK_PAGES * PAGE_SIZE);
            if let Some(n) = batch_size {
                measure::batch("accounts/four_page_walk", n, "requests", WALK_PAGES, || {
                    black_box(runtime.block_on(walk_account_pages(router, &first, |_, _| {})));
                });
            }
        });
        b.iter(|| black_box(runtime.block_on(walk_account_pages(router, &first, |_, _| {}))));
    });
    group.finish();
    let mut engine = criterion.benchmark_group("torii_collection_holder_engine");
    engine.sample_size(10);
    engine.measurement_time(Duration::from_secs(3));
    let limit_text = PAGE_SIZE.to_string();
    let parse_batch = OnceCell::new();
    engine.bench_function("parse_decoded_controls", |b| {
        // URL percent decoding and control-character rejection precede this parser.
        let parse = || {
            ListQuery::from_query_pairs(black_box([
                ("filter", membership_text.as_str()),
                ("limit", limit_text.as_str()),
            ]))
            .expect("holder query")
        };
        if let Some(n) = batch_size {
            parse_batch.get_or_init(|| {
                measure::batch("engine/parse_decoded_controls", n, "queries", 1, || {
                    drop(black_box(parse()));
                });
            });
        }
        b.iter(parse);
    });
    let view_batch = OnceCell::new();
    engine.bench_function("world_view", |b| {
        let state = fixture_value().2.state();
        let read = || drop(black_box(black_box(state).world_view()));
        if let Some(n) = batch_size {
            view_batch.get_or_init(|| measure::batch("engine/world_view", n, "views", 1, read));
        }
        b.iter(read);
    });
    let page = OnceCell::new();
    let holder_rows = || {
        let page: &Value = page.get_or_init(|| {
            let uri = format!("{holder_path}?limit={PAGE_SIZE}")
                .parse()
                .expect("holders URI");
            let bytes = runtime.block_on(page_bytes(router(), &uri));
            norito::json::from_slice(&bytes).expect("holder JSON page")
        });
        let rows = page["items"].as_array().expect("holder items");
        assert_eq!(rows.len(), PAGE_SIZE);
        rows
    };
    let ids = OnceCell::new();
    let holder_ids = || {
        ids.get_or_init(|| {
            holder_rows()
                .iter()
                .map(|row| {
                    let id = AssetId::parse_literal(row["id"].as_str().expect("partition id"))
                        .expect("holder asset id");
                    assert_eq!(
                        id.account().to_string(),
                        row["account_id"].as_str().expect("holder account id")
                    );
                    assert_eq!(
                        id.canonical_literal(),
                        row["id"].as_str().expect("partition id")
                    );
                    id
                })
                .collect::<Vec<_>>()
        })
    };
    let format_batch = OnceCell::new();
    engine.bench_function("format_account_id_16_rows", |b| {
        let ids = holder_ids();
        let format_ids = || {
            for id in ids {
                drop(black_box(black_box(id).account().to_string()));
            }
        };
        if let Some(n) = batch_size {
            format_batch.get_or_init(|| {
                measure::batch(
                    "engine/format_account_id_16_rows",
                    n,
                    "rows",
                    PAGE_SIZE,
                    format_ids,
                );
            });
        }
        b.iter(format_ids);
    });
    // The identity strings a live holder row derives: the balance-partition literal
    // and the holder's account literal, each formatted from the typed id.
    let literal_batch = OnceCell::new();
    engine.bench_function("holder_identity_literals_16_rows", |b| {
        let ids = holder_ids();
        let literals = || {
            for id in ids {
                drop(black_box(black_box(id).canonical_literal()));
                drop(black_box(black_box(id).account().to_string()));
            }
        };
        if let Some(n) = batch_size {
            literal_batch.get_or_init(|| {
                measure::batch(
                    "engine/holder_identity_literals_16_rows",
                    n,
                    "rows",
                    PAGE_SIZE,
                    literals,
                );
            });
        }
        b.iter(literals);
    });
    // Ordinary (not read-all) account and asset visibility checks resolve the
    // committed root scope from consensus metadata in the same World.
    let root_batch = OnceCell::new();
    engine.bench_function("committed_root_scope", |b| {
        let world = fixture_value().2.state().world_view();
        let read = || {
            let _ = black_box(iroha_core::sumeragi::lanes::routing::committed_root_scope(
                black_box(&world),
            ));
        };
        if let Some(n) = batch_size {
            root_batch.get_or_init(|| {
                eprintln!(
                    "collection_root_scope present={}",
                    iroha_core::sumeragi::lanes::routing::committed_root_scope(&world).is_some()
                );
                measure::batch("engine/committed_root_scope", n, "views", 1, read);
            });
        }
        b.iter(read);
    });
    engine.finish();
    if let Some((router, _harness, _chain)) = fixture.into_inner() {
        runtime.block_on(router.shutdown());
    }
    criterion.final_summary();
}
