// One node with a public and a restricted data space, read over its mounted routes with and
// without a request signature. The tests of what a caller without a grant sees share it.
#[cfg(feature = "app_api")]
mod visibility_http {
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };

    use axum::{
        body::{Body, Bytes},
        http::{HeaderMap, Method, Request, StatusCode, Uri},
    };
    use iroha_core::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_crypto::KeyPair;
    use iroha_data_model::{account::AccountId, permission::Permission};
    use iroha_executor_data_model::permission::query::CanReadRestrictedDataspace;
    use iroha_model_base::topology::DataSpaceId;
    use norito::json::Value;
    use tower::ServiceExt as _;

    use super::{
        RuntimeApiRouterFixture, ToriiRuntimeDeps, private_ingress_nexus_for_test,
        signed_network_app_headers,
    };
    use crate::routing::MaybeTelemetry;

    /// The restricted data space of the node, with the alias `restricted`. Domains of the data
    /// space `governance` are public.
    pub(super) const RESTRICTED: DataSpaceId = DataSpaceId::new(10);

    pub(super) fn id(key: &KeyPair) -> AccountId {
        AccountId::new(key.public_key().clone())
    }

    /// Allow `account` to read the restricted data space.
    pub(super) fn grant_restricted_read(world: &mut World, account: &AccountId) {
        world.account_permissions_mut_for_testing().insert(
            account.clone(),
            BTreeSet::from([Permission::from(CanReadRestrictedDataspace {
                dataspace: RESTRICTED,
            })]),
        );
    }

    pub(super) struct Site {
        chain: CertifiedTestChain,
        http: RuntimeApiRouterFixture,
    }

    impl Site {
        /// Start a node whose signed genesis applies to `world`, let `commit` add blocks to it,
        /// and mount the routes.
        pub(super) fn start(
            chain_id: &'static str,
            world: World,
            commit: impl FnOnce(&mut CertifiedTestChain),
        ) -> Self {
            let mut config = TestChainConfig::new(world, 1_000);
            config.chain_id = chain_id.into();
            config.nexus = Some(private_ingress_nexus_for_test());
            let mut chain = CertifiedTestChain::start(config).expect("signed genesis");
            commit(&mut chain);
            let http = RuntimeApiRouterFixture::with_configured_runtime(
                chain_id,
                Arc::clone(chain.kura()),
                Arc::clone(chain.state()),
                ToriiRuntimeDeps::new(
                    crate::build_identity_test_fixture::build_identity(),
                    MaybeTelemetry::disabled(),
                ),
                |_| {},
            );
            Self { chain, http }
        }

        pub(super) async fn shutdown(self) {
            self.http.shutdown().await;
        }

        /// Send one request through the mounted router, signed if `signer` is given.
        async fn send(
            &self,
            method: Method,
            target: &str,
            body: Vec<u8>,
            signer: Option<&KeyPair>,
        ) -> (StatusCode, Bytes) {
            let uri: Uri = target.parse().expect("request target");
            let headers = signer.map_or_else(HeaderMap::new, |key| {
                let network = self.chain.network_id();
                signed_network_app_headers(&network, &id(key), key, &method, &uri, &body)
            });
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .header(axum::http::header::ACCEPT, "application/json")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .expect("request");
            request.headers_mut().extend(headers);
            request
                .extensions_mut()
                .insert(crate::loopback_connect_info());
            let response = self
                .http
                .router
                .clone()
                .oneshot(request)
                .await
                .expect("response");
            let status = response.status();
            assert_eq!(
                response.headers()["cache-control"],
                "private, no-store",
                "{target}: an answer that depends on the caller must not be cached"
            );
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("response body");
            (status, body)
        }

        pub(super) async fn get(
            &self,
            target: &str,
            signer: Option<&KeyPair>,
        ) -> (StatusCode, Bytes) {
            self.send(Method::GET, target, Vec::new(), signer).await
        }

        /// Walk a collection one row at a time, by `GET` or by `POST .../query`. Every page must
        /// carry the same total, and the continuation must end with the last visible row.
        pub(super) async fn walk(
            &self,
            path: &str,
            method: &Method,
            signer: Option<&KeyPair>,
        ) -> BTreeMap<String, Value> {
            let mut rows = BTreeMap::new();
            let mut cursor: Option<String> = None;
            let mut first_total = None;
            loop {
                let (target, body) = if method == Method::POST {
                    let mut body = norito::json!({"limit": 1, "include_total": true});
                    if let Some(cursor) = &cursor {
                        body.as_object_mut()
                            .expect("query object")
                            .insert("cursor".into(), Value::from(cursor.clone()));
                    }
                    (
                        format!("{path}/query"),
                        norito::json::to_vec(&body).expect("query body"),
                    )
                } else {
                    let cursor = cursor.as_ref().map_or_else(String::new, |cursor| {
                        let cursor: String =
                            url::form_urlencoded::byte_serialize(cursor.as_bytes()).collect();
                        format!("&cursor={cursor}")
                    });
                    (
                        format!("{path}?limit=1&include_total=true{cursor}"),
                        Vec::new(),
                    )
                };
                let (status, body) = self.send(method.clone(), &target, body, signer).await;
                assert_eq!(status, StatusCode::OK, "{target}: {body:?}");
                let page: Value = norito::json::from_slice(&body).expect("page");
                let total = page["total"].as_u64().expect("total");
                assert_eq!(*first_total.get_or_insert(total), total, "{target}");
                let items = page["items"].as_array().expect("items");
                assert_eq!(
                    items.len(),
                    1,
                    "{target}: no page may be short for a hidden row"
                );
                let row = items[0].clone();
                let row_id = row["id"].as_str().expect("row ID").to_owned();
                assert!(rows.insert(row_id, row).is_none(), "{target}: repeated row");
                cursor = page["next_cursor"].as_str().map(ToOwned::to_owned);
                assert_eq!(
                    cursor.is_some(),
                    (rows.len() as u64) < total,
                    "{target}: the total and the continuation cover visible rows only"
                );
                if cursor.is_none() {
                    return rows;
                }
            }
        }
    }

    pub(super) fn ids<const N: usize>(ids: [&dyn std::fmt::Display; N]) -> BTreeSet<String> {
        ids.into_iter().map(ToString::to_string).collect()
    }

    pub(super) fn keys(rows: &BTreeMap<String, Value>) -> BTreeSet<String> {
        rows.keys().cloned().collect()
    }
}
