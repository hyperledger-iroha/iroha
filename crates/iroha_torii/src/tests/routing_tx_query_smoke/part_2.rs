#[tokio::test]
async fn or_multi_field_with_ties_and_sorting() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_b = checked_smoke_keypair(0x6F, iroha_crypto::Algorithm::Ed25519);
    let dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_b = dm::AccountId::new(kp_b.public_key().clone());
    commit_smoke_setup(
        &state,
        0x70,
        &acc_b,
        vec![
            SmokeSetupStep::IgnoreError(dm::Register::domain(dm::Domain::new(dom.clone())).into()),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(acc_b.account().clone())).into(),
            ),
        ],
    );
    let tx_success = accepted_smoke_transaction(&chain_id, &acc_b, &kp_b, 1500, log_instruction());
    let tx_fail_c = accepted_smoke_transaction(
        &chain_id,
        &acc_b,
        &kp_b,
        1500,
        dm::Register::domain(dm::Domain::new(dom.clone())).into(),
    );
    let tx_fail_d = accepted_smoke_transaction(
        &chain_id,
        &acc_b,
        &kp_b,
        1500,
        dm::Unregister::domain(DomainId::try_new("void", "universal").unwrap()).into(),
    );
    let tx_fail_e = accepted_smoke_transaction(
        &chain_id,
        &acc_b,
        &kp_b,
        1500,
        dm::Register::domain(dm::Domain::new(dom.clone())).into(),
    );
    commit_smoke_transactions(
        &state,
        0x71,
        vec![tx_success, tx_fail_c, tx_fail_d, tx_fail_e],
    );
    let expr = crate::filter::FilterExpr::And(vec![
        crate::filter::FilterExpr::Or(vec![
            crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("result_ok".into()),
                norito::json::Value::Bool(true),
            ),
            crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("result_ok".into()),
                norito::json::Value::Bool(false),
            ),
        ]),
        crate::filter::FilterExpr::Gte(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(1500u64),
        ),
    ]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(expr),
        sort: vec![
            crate::filter::SortKey {
                key: crate::filter::FieldPath("result_ok".into()),
                order: crate::filter::Order::Desc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("entrypoint_hash".into()),
                order: crate::filter::Order::Asc,
            },
        ],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_b.account().to_string(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    let mut seen_false = false;
    let mut prev_hash: Option<&str> = None;
    for item in items {
        let ok_flag = item["result_ok"].as_bool().unwrap_or(false);
        if !ok_flag {
            let hash = item["entrypoint_hash"].as_str().unwrap();
            if let Some(prev) = prev_hash {
                assert!(prev <= hash);
            }
            prev_hash = Some(hash);
            seen_false = true;
        } else {
            assert!(!seen_false);
        }
    }
}
#[tokio::test]
async fn stable_ordering_with_multiple_keys() {
    use iroha_data_model::prelude as dm;
    let (state, _) = smoke_state();
    let chain_id: dm::ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let kp_a = checked_smoke_keypair(0x72, iroha_crypto::Algorithm::Ed25519);
    let dom: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let acc_a = dm::AccountId::new(kp_a.public_key().clone());
    commit_smoke_setup(
        &state,
        0x73,
        &acc_a,
        vec![
            SmokeSetupStep::IgnoreError(dm::Register::domain(dm::Domain::new(dom.clone())).into()),
            SmokeSetupStep::IgnoreError(
                dm::Register::account(dm::Account::new(acc_a.account().clone())).into(),
            ),
        ],
    );
    let signed_a = signed_smoke_transaction(&chain_id, &acc_a, &kp_a, 1000, log_instruction());
    let entry_hash_a = format!("{}", signed_a.hash_as_entrypoint());
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Owned(signed_a));
    let signed_b = signed_smoke_transaction(
        &chain_id,
        &acc_a,
        &kp_a,
        2000,
        dm::Unregister::domain(DomainId::try_new("nope", "universal").unwrap()).into(),
    );
    let entry_hash_b = format!("{}", signed_b.hash_as_entrypoint());
    let tx2 = AcceptedTransaction::new_unchecked(Cow::Owned(signed_b));
    let signed_c = signed_smoke_transaction(
        &chain_id,
        &acc_a,
        &kp_a,
        2000,
        dm::Unregister::domain(DomainId::try_new("nada", "universal").unwrap()).into(),
    );
    let entry_hash_c = format!("{}", signed_c.hash_as_entrypoint());
    let tx3 = AcceptedTransaction::new_unchecked(Cow::Owned(signed_c));
    commit_smoke_transactions(&state, 0x74, vec![tx1, tx2, tx3]);
    let env = crate::filter::QueryEnvelope {
        filter: Some(crate::filter::FilterExpr::Gte(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(1000u64),
        )),
        sort: vec![
            crate::filter::SortKey {
                key: crate::filter::FieldPath("result_ok".into()),
                order: crate::filter::Order::Desc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("timestamp_ms".into()),
                order: crate::filter::Order::Asc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("entrypoint_hash".into()),
                order: crate::filter::Order::Asc,
            },
            crate::filter::SortKey {
                key: crate::filter::FieldPath("authority".into()),
                order: crate::filter::Order::Asc,
            },
        ],
        pagination: crate::filter::Pagination {
            limit: Some(10),
            offset: 0,
        },
        ..Default::default()
    };
    let v = account_transactions_value(state.clone(), acc_a.account().to_string(), env).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let bools: Vec<bool> = items
        .iter()
        .map(|it| it["result_ok"].as_bool().unwrap())
        .collect();
    let timestamps: Vec<u64> = items
        .iter()
        .map(|it| it["timestamp_ms"].as_u64().unwrap())
        .collect();
    assert!(bools.windows(2).all(|w| w[0] >= w[1]));
    assert_eq!(bools.first(), Some(&true));
    assert_eq!(bools.last(), Some(&false));
    assert!(timestamps.windows(2).all(|w| w[0] <= w[1]));
    let mut actual_hashes: Vec<String> = items
        .iter()
        .map(|it| it["entrypoint_hash"].as_str().unwrap().to_owned())
        .collect();
    actual_hashes.sort();
    let mut expected_hashes = vec![entry_hash_a, entry_hash_b.clone(), entry_hash_c.clone()];
    expected_hashes.sort();
    assert_eq!(actual_hashes, expected_hashes);
}
