#[test]
fn wait_for_transaction_terminal_status_uses_local_scope_for_mixed_targets() {
    let hash = HashOf::<crate::data_model::transaction::SignedTransaction>::from_untyped_unchecked(
        Hash::prehashed([0x34; Hash::LENGTH]),
    );
    let expected_hash = hash.to_string();
    let payload = norito::json!({
        "hash": expected_hash,
        "status": { "kind": "Approved", "block_height": 7 },
        "scope": "local",
        "resolved_from": "cache",
    });
    let body = norito::json::to_string(&payload).expect("status payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let outcome = with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, &body)),
        || {
            let client = client_with_base_url(base_url());
            client.wait_for_transaction_terminal_status(
                hash,
                TransactionWaitOptions {
                    timeout: Duration::from_millis(50),
                    poll_interval: Duration::from_millis(1),
                    terminal_statuses: vec![
                        TransactionWaitTerminalStatus::Rejected,
                        TransactionWaitTerminalStatus::Approved,
                    ],
                },
            )
        },
    )
    .expect("mixed targets should stop on approved status");

    assert_eq!(outcome.hash, expected_hash);
    assert_eq!(outcome.terminal_kind, "Approved");
    assert_eq!(outcome.block_height, Some(7));
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .first()
        .cloned()
        .expect("status snapshot");
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn wait_for_transaction_terminal_status_scope_is_global_for_terminal_only_targets() {
    assert_eq!(
        transaction_wait_status_scope(&[
            TransactionWaitTerminalStatus::Applied,
            TransactionWaitTerminalStatus::Rejected,
            TransactionWaitTerminalStatus::Expired,
        ]),
        "global"
    );
    assert_eq!(
        transaction_wait_status_scope(&[TransactionWaitTerminalStatus::Committed]),
        "local"
    );
    assert_eq!(
        transaction_wait_status_scope(&[
            TransactionWaitTerminalStatus::Expired,
            TransactionWaitTerminalStatus::Queued,
        ]),
        "local"
    );
}

fn assert_transaction_status_response(
    seed: u8,
    kind: &str,
    block_height: Option<u64>,
    response_scope: &str,
    resolved_from: &str,
    request_scope: Option<&str>,
    request: impl FnOnce(
        &Client,
        HashOf<crate::data_model::transaction::SignedTransaction>,
    ) -> Result<Option<iroha_torii_shared::PipelineTransactionStatusResponse>>,
) {
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

    let hash = HashOf::from_untyped_unchecked(Hash::prehashed([seed; Hash::LENGTH]));
    let payload = PipelineTransactionStatusResponse::new(
        hash.to_string(),
        PipelineTransactionStatus {
            kind: kind.to_owned(),
            block_height,
            rejection_reason: None,
        },
        response_scope.to_owned(),
        resolved_from.to_owned(),
    );
    let body =
        norito::json::to_string(&norito::json::to_value(&payload).expect("status payload value"))
            .expect("status payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let decoded = with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, &body)),
        || request(&client_with_base_url(base_url()), hash),
    )
    .expect("transaction status response")
    .expect("status payload");

    assert_eq!(decoded, payload);
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .pop()
        .expect("status snapshot");
    assert_eq!(snapshot.url.path(), "/v1/pipeline/transactions/status");
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        request_scope.map(str::to_owned),
    );
}

#[test]
fn get_transaction_status_response_requests_json_and_decodes_typed_payload() {
    assert_transaction_status_response(
        0x44,
        "Queued",
        None,
        "global",
        "queue",
        None,
        |client, hash| client.get_transaction_status_response(hash),
    );
}

#[test]
fn get_transaction_status_response_local_sets_local_scope() {
    assert_transaction_status_response(
        0x46,
        "Committed",
        Some(7),
        "local",
        "state",
        Some("local"),
        |client, hash| client.get_transaction_status_response_local(hash),
    );
}

#[test]
fn get_transaction_status_response_auto_sets_global_scope() {
    assert_transaction_status_response(
        0x45,
        "Committed",
        Some(7),
        "global",
        "state",
        Some("global"),
        |client, hash| client.get_transaction_status_response_auto(hash),
    );
}

#[test]
fn get_account_read_requests_json_and_decodes_typed_payload() {
    use iroha_torii_shared::AccountReadResponse;

    let account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let payload = AccountReadResponse {
        account_id: account_id.clone(),
        label: None,
        uaid: None,
        opaque_ids: Vec::new(),
    };
    let body =
        norito::json::to_string(&norito::json::to_value(&payload).expect("account payload value"))
            .expect("account payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, &body);

    let decoded = with_mock_http(respond_with(&store, response), || {
        let client = client_with_base_url(base_url());
        client.get_account_read(&account_id)
    })
    .expect("account read response");

    assert_eq!(decoded, payload);
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .first()
        .cloned()
        .expect("account snapshot");
    let expected_url = join_torii_url(
        &client_with_base_url(base_url()).torii_url,
        &format!("v1/accounts/{account_id}"),
    );
    assert_eq!(snapshot.url.path(), expected_url.path());
    assert!(
        snapshot.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON
        }),
        "request should set Accept: application/json"
    );
}

#[test]
fn runtime_and_node_json_requests_set_accept_json() {
    fn assert_json_accept(expected_path: &str, request: impl FnOnce(&Client)) {
        let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        with_mock_http(
            respond_with(&store, json_response(StatusCode::OK, "{}")),
            || request(&client_with_base_url(base_url())),
        );
        let snapshot = store
            .lock()
            .expect("snapshot lock")
            .pop()
            .expect("request snapshot");
        assert_eq!(snapshot.url.path(), expected_path);
        assert_single_accept_header(&snapshot, APPLICATION_JSON);
    }

    assert_json_accept("/v1/runtime/abi/active", |client| {
        client
            .get_runtime_abi_active_json()
            .expect("runtime ABI active JSON");
    });
    assert_json_accept("/v1/runtime/abi/hash", |client| {
        client
            .get_runtime_abi_hash_json()
            .expect("runtime ABI hash JSON");
    });
    assert_json_accept("/v1/node/capabilities", |client| {
        client
            .get_node_capabilities_json_for_compatibility()
            .expect("compatibility node capabilities JSON");
    });
    assert_json_accept("/v1/node/capabilities", |client| {
        client
            .get_node_capabilities_json()
            .expect("node capabilities JSON");
    });
    assert_json_accept("/v1/sumeragi/evidence/count", |client| {
        client
            .get_sumeragi_evidence_count_json()
            .expect("Sumeragi evidence count JSON");
    });
    assert_json_accept("/v1/sumeragi/evidence", |client| {
        let filter = SumeragiEvidenceListFilter::default();
        client
            .get_sumeragi_evidence_list_json(&filter)
            .expect("Sumeragi evidence list JSON");
    });
}

#[test]
fn transaction_committed_limits_query_params() {
    use iroha_data_model::query::{
        QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryRequest, QueryResponse,
        SignedQuery,
    };
    use iroha_version::codec::DecodeVersioned;

    use crate::{
        crypto::{MerkleProof, PrivateKey, PublicKey},
        data_model::{
            prelude::{AccountId, ChainId, DomainId, TransactionBuilder},
            query::CommittedTransaction,
            transaction::{DataTriggerSequence, TransactionEntrypoint, TransactionResult},
        },
    };

    let chain: ChainId = "hash-chain".parse().unwrap();
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let public_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .unwrap();
    let authority = AccountId::new(public_key);
    let private_key: PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let tx = TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .try_sign(&private_key)
    .expect("committed transaction fixture should sign");
    let hash = tx.hash();
    let entry = TransactionEntrypoint::External(tx);
    let entry_hash = entry.hash();
    let result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    let committed = CommittedTransaction {
        block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x44; Hash::LENGTH])),
        entrypoint_hash: entry_hash,
        entrypoint_proof: MerkleProof::from_audit_path(0, Vec::new()),
        entrypoint: entry,
        result_hash: result.hash(),
        result_proof: MerkleProof::from_audit_path(0, Vec::new()),
        result,
        merge_inclusion: None,
    };

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                p if p == torii_uri::QUERY => {
                    let response = QueryResponse::Iterable(QueryOutput {
                        batch: QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::CommittedTransaction(vec![committed.clone()]),
                        ),
                        remaining_items: Some(0),
                        has_more: false,
                        continue_cursor: None,
                    });
                    Ok(norito_response(StatusCode::OK, &response))
                }
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        client.transaction_committed(hash, entry_hash)
    });

    assert_eq!(
        result.expect("committed query"),
        Some(super::TxConfirmationStatus::Applied)
    );

    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    let signed =
        SignedQuery::decode_all_versioned(&snapshots[0].body).expect("decode signed query");
    match signed.payload.request {
        QueryRequest::Start(start) => {
            let one = NonZeroU64::new(1).expect("nonzero");
            assert_eq!(start.params.pagination.limit_value(), Some(one));
            assert_eq!(start.params.pagination.offset_value(), 0);
            assert_eq!(start.params.fetch_size.fetch_size, Some(one));
        }
        _ => panic!("expected start query"),
    }
}

#[test]
fn transaction_confirmation_status_stops_on_connection_refused_pipeline_lookup() {
    use std::io::{Error, ErrorKind};

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            store.lock().expect("lock snapshot store").push(snapshot);
            Err(eyre::Report::from(Error::new(
                ErrorKind::ConnectionRefused,
                "torii down",
            )))
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        let (hash, entry_hash) = confirmation_hashes(0x45);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    let err = result.expect_err("connection refusal should fail fast");
    assert!(
        err.to_string().contains("Torii is unreachable"),
        "unexpected error: {err:?}"
    );
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(
        snapshots.len(),
        1,
        "should not fall back to committed query"
    );
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn transaction_confirmation_status_stops_on_connection_refused_committed_fallback() {
    use std::io::{Error, ErrorKind};

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => Ok(empty_response(StatusCode::NOT_FOUND)),
                p if p == torii_uri::QUERY => Err(eyre::Report::from(Error::new(
                    ErrorKind::ConnectionRefused,
                    "torii down",
                ))),
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        let (hash, entry_hash) = confirmation_hashes(0x46);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    let err = result.expect_err("connection refusal should fail fast");
    assert!(
        err.to_string().contains("Torii is unreachable"),
        "unexpected error: {err:?}"
    );
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(snapshots[1].url.path(), torii_uri::QUERY);
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}
