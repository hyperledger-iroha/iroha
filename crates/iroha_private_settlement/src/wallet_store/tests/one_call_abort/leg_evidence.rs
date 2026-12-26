//! Leg certificates that one public call of the one-call wallet verified stay usable by its
//! next call on the same live operation, after their reporting member stopped reporting them.
//!
//! Each public call reopens the prepared settlement operation. Leg 0 completes a round phase
//! before the coordinator stops and leg 1 does not; leg 0's window then closes, so its members
//! reject votes and QC handoffs, and one of its members reports its QC only once more.
//!
//! The same prepared operation also runs once against Commit voters that see the applied
//! Register late.
use super::*;
use iroha::client::PrivateSettlementResult;

/// One prepared native one-call operation over two legs and its simulated chain and committees.
struct Native {
    operation: OneCallPrivateSettlementOperation,
    wallet: FilePrivateSettlementWallet,
    transport: Arc<Transport>,
    options: PrivateSettlementRunOptions,
    // Dropped last: every durable store above lives in it.
    _path: tempfile::TempDir,
}

impl Native {
    async fn prepared() -> Self {
        let path = tempfile::tempdir().unwrap();
        let wallet = open_wallet(path.path());
        let mut chain = NativeFinalityFixture::start("native-leg-evidence");
        let genesis = chain.verifier();
        let mut builder =
            client_with_base_url(&"http://sponsor.invalid/".parse().unwrap()).to_builder();
        builder.key_pair = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
        builder.account = AccountId::new(builder.key_pair.public_key().clone());
        builder.network_id = chain.network_id();
        builder.chain = chain.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (contexts, request) = funded_context(&client, &wallet);
        let block = chain.block_with_submitted_work(chain.next_header());
        let cut =
            chain.certify_with_world_root(block, contexts.contexts[0].pool.world.root().unwrap());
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
        let operation = OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request,
            Arc::new(FileWorkflowStorage::open_or_create(path.path().join("journal")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(path.path().join("artifacts"), &[47; 32])
                    .unwrap(),
            ),
            crate::cold_context_tests::fixed_source(contexts),
            Arc::new(open_wallet(path.path())),
            genesis,
        )
        .unwrap();
        let mut options = PrivateSettlementRunOptions::default();
        options.workflow.observation_timeout = Duration::from_millis(100);
        options.workflow.poll_interval = Duration::from_millis(10);
        let prepared = operation
            .prepare(&options)
            .await
            .expect("native prover and file wallet prepare both original legs");
        assert_eq!(prepared.materials().len(), 2);
        assert_reserved(&wallet);
        Self {
            operation,
            wallet,
            transport,
            options,
            _path: path,
        }
    }

    fn committees<T>(&self, change: impl FnOnce(&mut committee::Committees) -> T) -> T {
        change(&mut self.transport.0.lock().unwrap().committees)
    }

    /// Every request sent to one leg's members from request number `first` on.
    fn leg_stages_from(&self, first: usize, leg: u8) -> Vec<(&'static str, usize)> {
        self.committees(|committees| committees.leg_stages_from(first, leg))
    }

    fn request_count(&self) -> usize {
        self.committees(|committees| committees.requests.len())
    }

    /// Whether each carrier on the chain is a Finalize, in inclusion order.
    fn carriers(&self) -> Vec<bool> {
        let ledger = self.transport.0.lock().unwrap();
        assert!(
            ledger
                .carriers
                .iter()
                .all(|carrier| !carrier.rejected && carrier.reason.is_none())
        );
        ledger
            .carriers
            .iter()
            .map(|carrier| carrier.finalize)
            .collect()
    }

    /// Stop a run after leg 0 completed `phase` and before any leg-1 QC of the phase arrived,
    /// then close leg 0's window and let one member of leg 0 report its QC only once more.
    ///
    /// Prepare: leg 0's QC reaches members 0 to 2, and member 2 will report it only once, so
    /// two honest holders remain. Commit: leg 0's QC reaches member 0 alone, which will report
    /// it only once. Returns the number of leg-0 holders and leg 0's QC.
    ///
    /// This run is a public call of the same one-call operation as the calls after it. For
    /// Prepare its collector completes leg 0 (three acknowledgements) before leg 1's handoff
    /// fails, so this run already keeps leg 0. For Commit leg 0's collector fails (one
    /// acknowledgement), so the next probe is the first call to verify leg 0.
    async fn withhold_a_completed_leg(
        &self,
        phase: PrivateSettlementPhaseV1,
    ) -> (usize, PrivateSettlementPhaseCertificateV1) {
        let (vote, handoff) = stages(phase);
        let (holders, reporter) = match phase {
            PrivateSettlementPhaseV1::Prepare => (3, 2),
            PrivateSettlementPhaseV1::Commit => (1, 0),
        };
        self.committees(|committees| {
            committees
                .cut
                .extend((holders..4).map(|member| (handoff, 0, member)));
            committees
                .cut
                .extend((0..4).map(|member| (handoff, 1, member)));
        });
        assert!(self.operation.run(&self.options).await.is_err());
        // Prepare stops before Register; Commit stops after the Register it needs.
        assert_eq!(
            self.carriers(),
            match phase {
                PrivateSettlementPhaseV1::Prepare => Vec::new(),
                PrivateSettlementPhaseV1::Commit => vec![false],
            }
        );
        let completed = self.committees(|committees| {
            let completed = committees.held(phase, 0, 0).expect("leg 0 holds its QC");
            for member in 0..4 {
                assert_eq!(
                    committees.held(phase, 0, member).as_ref(),
                    (member < holders).then_some(&completed)
                );
                assert!(committees.held(phase, 1, member).is_none());
            }
            committees.cut.clear();
            // The next read-only probe finds leg 0 complete (three Prepare reports; three
            // Commit answers with one QC) and leg 1 pending. Every later read of `reporter`
            // omits leg 0's QC, and leg 0's window has closed.
            committees.fickle.insert((0, reporter), (phase, 0));
            committees.closed.extend([(vote, 0), (handoff, 0)]);
            completed
        });
        (holders, completed)
    }

    /// The last call settled; from request number `before` on, leg 0's committee was only read
    /// (for Commit: by one probe, never again) and leg 1 completed `phase` on every member.
    fn assert_withheld_leg_settled(
        &self,
        phase: PrivateSettlementPhaseV1,
        settled: &PrivateSettlementResult,
        before: usize,
        (holders, completed): (usize, &PrivateSettlementPhaseCertificateV1),
    ) {
        settled
            .outcome
            .settled_receipt()
            .expect("verified settlement");
        assert_eq!(
            self.carriers(),
            vec![false, true],
            "Register, then Finalize"
        );
        let rows = self.wallet.load().unwrap().0.inputs.reservations;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| matches!(row.completion, Some(Completion::Consumed(_))))
        );
        let mut completed_committee = self.leg_stages_from(before, 0);
        match phase {
            // Leg 0 is neither promoted nor asked for a Prepare vote again.
            PrivateSettlementPhaseV1::Prepare => assert!(
                completed_committee
                    .iter()
                    .all(|(stage, _)| !["promotion", "prepare-vote"].contains(stage)),
                "{completed_committee:?}"
            ),
            // Leg 0 is read once, by the probe, and never again. The four reads are
            // concurrent, so they arrive in any order.
            PrivateSettlementPhaseV1::Commit => {
                completed_committee.sort_unstable();
                assert_eq!(
                    completed_committee,
                    (0..4).map(|member| ("recover", member)).collect::<Vec<_>>()
                );
            }
        }
        self.committees(|committees| {
            let certified = committees
                .held(phase, 1, 0)
                .expect("leg 1 completes the phase");
            for member in 0..4 {
                assert_eq!(
                    committees.held(phase, 0, member).as_ref(),
                    (member < holders).then_some(completed)
                );
                assert_eq!(committees.held(phase, 1, member).as_ref(), Some(&certified));
            }
        });
    }
}

/// The stages of `phase`'s vote and QC handoff.
fn stages(phase: PrivateSettlementPhaseV1) -> (&'static str, &'static str) {
    match phase {
        PrivateSettlementPhaseV1::Prepare => ("prepare-vote", "prepare-handoff"),
        PrivateSettlementPhaseV1::Commit => ("commit-vote", "commit-handoff"),
    }
}

/// A public `recover()` and then `run()` on the same one-call handle reuse leg 0 as verified by
/// an earlier call: the withholding run for Prepare, the recovery for Commit.
async fn recover_then_run(phase: PrivateSettlementPhaseV1) {
    let native = Native::prepared().await;
    let withheld = native.withhold_a_completed_leg(phase).await;
    let before = native.request_count();
    // The public read-only recovery probes the round: leg 0 complete, leg 1 pending.
    let recovered = native
        .operation
        .recover(&native.options)
        .await
        .expect("read-only recovery reports the phase as pending");
    assert!(recovered.outcome.is_none());
    let read = native.committees(|committees| committees.requests[before..].to_vec());
    assert!(
        read.iter().all(|(stage, _, _)| *stage == "recover"),
        "read-only recovery only reads: {read:?}"
    );
    // The next public call probes the round again, after leg 0's reporter stopped reporting
    // it, and continues it.
    let settled = match native.operation.run(&native.options).await {
        Ok(settled) => settled,
        Err(error) => panic!(
            "{phase:?}: run after recover on one one-call handle must keep the leg an \
             earlier call verified: {error:?}"
        ),
    };
    native.assert_withheld_leg_settled(phase, &settled, before, (withheld.0, &withheld.1));
}

async fn retry_after_a_sibling_failed(phase: PrivateSettlementPhaseV1) {
    let native = Native::prepared().await;
    let withheld = native.withhold_a_completed_leg(phase).await;
    let before = native.request_count();
    // The call's probe verifies leg 0; every leg-1 vote of its continuation fails.
    let (vote, _) = stages(phase);
    native.committees(|committees| {
        committees
            .cut
            .extend((0..4).map(|member| (vote, 1, member)));
    });
    assert!(
        native.operation.run(&native.options).await.is_err(),
        "{phase:?}: every leg-1 vote fails"
    );
    native.committees(|committees| committees.cut.clear());
    let settled = match native.operation.run(&native.options).await {
        Ok(settled) => settled,
        Err(error) => panic!(
            "{phase:?}: a retry after leg 1's vote failed must keep the leg verified beside \
             it: {error:?}"
        ),
    };
    native.assert_withheld_leg_settled(phase, &settled, before, (withheld.0, &withheld.1));
}

#[tokio::test(flavor = "current_thread")]
async fn native_recover_then_run_keeps_a_prepare_leg_an_earlier_call_verified() {
    recover_then_run(PrivateSettlementPhaseV1::Prepare).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_recover_then_run_keeps_a_commit_leg_an_earlier_call_verified() {
    recover_then_run(PrivateSettlementPhaseV1::Commit).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_retry_keeps_a_prepare_leg_verified_before_its_sibling_failed() {
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Prepare).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_retry_keeps_a_commit_leg_verified_before_its_sibling_failed() {
    retry_after_a_sibling_failed(PrivateSettlementPhaseV1::Commit).await;
}

/// The Register is Applied, but two of the four voters of leg 0 do not see it yet: each refuses
/// its first two Commit votes with the uniform phase rejection, then votes. One public call of
/// the one-call wallet settles.
#[tokio::test(flavor = "current_thread")]
async fn native_run_waits_for_commit_voters_that_do_not_yet_see_the_registration() {
    let native = Native::prepared().await;
    native.committees(|committees| {
        committees
            .lagging
            .extend((2..4).map(|member| ((0, member), 2)));
    });
    let before = native.request_count();
    let mut options = native.options;
    options.workflow.observation_timeout = Duration::from_secs(20);
    let settled = match native.operation.run(&options).await {
        Ok(settled) => settled,
        Err(error) => {
            panic!("two voters that see the applied Register late must not end the call: {error:?}")
        }
    };
    settled
        .outcome
        .settled_receipt()
        .expect("verified settlement");
    assert_eq!(
        native.carriers(),
        vec![false, true],
        "Register, then Finalize"
    );
    let rows = native.wallet.load().unwrap().0.inputs.reservations;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| matches!(row.completion, Some(Completion::Consumed(_))))
    );
    for member in 0..4 {
        let votes = |leg| {
            native
                .leg_stages_from(before, leg)
                .into_iter()
                .filter(|sent| *sent == ("commit-vote", member))
                .count()
        };
        // Leg 0 was collected three times: two refused passes and the one that formed the QC.
        assert_eq!(votes(0), 3, "member {member}");
        // Leg 1 completed in the first pass and was kept: its committee voted once.
        assert_eq!(votes(1), 1, "member {member}");
    }
    native.committees(|committees| {
        for leg in 0..2 {
            let certified = committees
                .held(PrivateSettlementPhaseV1::Commit, leg, 0)
                .expect("each leg completes Commit");
            for member in 0..4 {
                assert_eq!(
                    committees
                        .held(PrivateSettlementPhaseV1::Commit, leg, member)
                        .as_ref(),
                    Some(&certified)
                );
            }
        }
    });
}
