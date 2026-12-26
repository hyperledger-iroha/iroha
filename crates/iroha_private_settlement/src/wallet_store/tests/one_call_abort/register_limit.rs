//! Native preparation keeps the governed Register limit off the one-call wallet's cleanup.
//!
//! The selected cut's governed limit bounds Register, with its continuation reservation.
//! Admission takes Finalize and Abort under the fixed cleanup frame instead, so preparation
//! passes the request's own allowance separately and the Expired close-out of a bundle whose
//! Register never fits stays within that allowance.
use super::*;

// Smaller than any Register of the fixture and than its Expired Abort's canonical frame.
const GOVERNED_REGISTER_LIMIT: u64 = 1024;

#[tokio::test(flavor = "current_thread")]
async fn native_governed_register_limit_bounds_register_but_not_the_expired_close_out() {
    use PrivateSettlementAbortReasonV1::Expired;
    let path = tempfile::tempdir().unwrap();
    let wallet = open_wallet(path.path());
    let mut chain = NativeFinalityFixture::start("native-register-limit");
    let genesis = chain.verifier();
    let mut builder =
        client_with_base_url(&"http://sponsor.invalid/".parse().unwrap()).to_builder();
    builder.key_pair = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
    builder.account = AccountId::new(builder.key_pair.public_key().clone());
    builder.network_id = chain.network_id();
    builder.chain = chain.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (mut contexts, request) = funded_context(&client, &wallet);
    // Governance lowers the Register limit in the selected cut; the request keeps its own
    // allowance of the full receipt ceiling.
    for context in &mut contexts.contexts {
        let mut policy = PrivateSettlementPolicyV1::from_parameters(&context.parameters).unwrap();
        policy.current_limits.max_carrier_bytes = GOVERNED_REGISTER_LIMIT;
        context
            .parameters
            .set_parameter(iroha_data_model::parameter::Parameter::Custom(
                policy.to_custom_parameter().unwrap(),
            ));
    }
    bind_world_rows(&mut contexts.contexts);
    let block = chain.block_with_submitted_work(chain.next_header());
    let cut = chain.certify_with_world_root(block, contexts.contexts[0].pool.world.root().unwrap());
    let transport = Arc::new(Transport(Mutex::new(Ledger {
        chain,
        proofs: BTreeMap::from([(2, cut)]),
        carriers: Vec::new(),
        hide_latest: false,
        delay_ordinary_execution: false,
        reject_register: false,
        committees: Default::default(),
        queries: Vec::new(),
        receipt: None,
    })));
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let open = || {
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(path.path().join("journal")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(path.path().join("artifacts"), &[47; 32])
                    .unwrap(),
            ),
            crate::cold_context_tests::fixed_source(contexts.clone()),
            Arc::new(open_wallet(path.path())),
            genesis.clone(),
        )
        .unwrap()
    };
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_millis(100);
    options.workflow.poll_interval = Duration::from_millis(10);
    let op = open();
    let prepared = op
        .prepare(&options)
        .await
        .expect("native prover and file wallet prepare both original legs");
    assert_eq!(prepared.materials().len(), 2);
    assert_reserved(&wallet);
    // No Register fits the governed limit, so none is signed or submitted.
    assert!(op.run(&options).await.is_err());
    assert!(transport.0.lock().unwrap().carriers.is_empty());
    assert_reserved(&wallet);
    // Strictly past expiry the never-registered bundle closes with Expired. Its carrier is
    // held to the fixed cleanup frame within the allowance, not to the governed limit.
    transport.0.lock().unwrap().advance_to(EXPIRY + 1);
    let outcome = op
        .abort(Expired, &options)
        .await
        .expect("the Expired close-out is not held to the governed Register limit")
        .outcome;
    let receipt = outcome.abort_receipt().unwrap();
    assert_eq!(receipt.receipt().reason, Expired);
    assert_eq!(receipt.receipt().finalized_height, EXPIRY + 2);
    {
        let ledger = transport.0.lock().unwrap();
        assert_eq!(ledger.carriers.len(), 1);
        let carrier = &ledger.carriers[0];
        assert_eq!(
            (carrier.reason, carrier.finalize, carrier.rejected),
            (Some(Expired), false, false)
        );
        assert_eq!(receipt.transaction_hash().to_string(), carrier.hash);
        assert!(
            carrier.frame_bytes > GOVERNED_REGISTER_LIMIT,
            "the governed limit alone would have refused this Expired Abort"
        );
        assert!(
            ledger
                .committees
                .requests
                .iter()
                .all(|(stage, _, _)| *stage != "commit-vote"),
            "an unregistered bundle asks for no Commit vote"
        );
    }
    assert_released(&open_wallet(path.path()));
}
