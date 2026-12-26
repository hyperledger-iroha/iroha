// The SDK signs its own HTTP requests. Torii reads each proof from Core's published
// keyed State. The call and its roster are made by signed instructions. Only the accounts, the
// domain and the choice of test root are fixture inputs.
mod kaigi_membership_http {
    use std::{net::SocketAddr, sync::Arc, time::Duration};

    use iroha::{
        client::Client,
        config::{AliasCache, Config, HttpTransportPolicy},
        kaigi::{
            KaigiMediaError, KaigiMediaIdentity, KaigiMediaOffer, KaigiMediaSession,
            KaigiMediaView,
            certified::{CertifiedKaigiMediaRoster, CertifiedRosterError},
            group::{KaigiGroupPublisher, KaigiGroupReceiver},
            room::KaigiRoom,
        },
    };
    use iroha_core::{
        runtime::{activate_additions_for_testing, keyed_state, release_catalog},
        state::{World, WorldReadOnly},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Account, NetworkId, Registrable,
        account::AccountId,
        domain::Domain,
        isi::{
            Grant, InstructionBox, Revoke,
            kaigi::{CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi},
        },
        kaigi::{KaigiId, NewKaigi, session::KaigiRosterPageKeyV1},
        sumeragi_finality::{
            FinalityValidator, SelectedStateSchemaV1, SumeragiFinalityVerifier,
            VerifiedSumeragiBlock,
        },
    };
    use iroha_executor_data_model::permission::query::{CanReadAllLedgerData, CanReadStateRow};
    use iroha_model_base::domain::DomainId;
    use iroha_test_samples::{
        ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, CARPENTER_ID, CARPENTER_KEYPAIR,
    };
    use norito::codec::Encode;

    use super::{RuntimeApiRouterFixture, ToriiRuntimeDeps};

    const CHAIN: &str = "kaigi-membership";

    /// Registered, but in nobody's call.
    fn outsider() -> KeyPair {
        KeyPair::try_from_seed(vec![77; 32], Algorithm::Ed25519).unwrap()
    }

    fn id(key: &KeyPair) -> AccountId {
        AccountId::new(key.public_key().clone())
    }

    /// The host's invitation if the host signs it, and the member's own join otherwise.
    fn join(call: &KaigiId, participant: &KeyPair) -> InstructionBox {
        JoinKaigi {
            call_id: call.clone(),
            participant: id(participant),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into()
    }

    fn leave(call: &KaigiId, participant: &KeyPair) -> InstructionBox {
        LeaveKaigi {
            call_id: call.clone(),
            participant: id(participant),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into()
    }

    struct Ledger {
        chain: CertifiedTestChain,
        verifier: SumeragiFinalityVerifier,
        schema: SelectedStateSchemaV1,
    }

    impl Ledger {
        fn new(id: &KaigiId) -> Self {
            let accounts = [
                ALICE_ID.clone(),
                BOB_ID.clone(),
                CARPENTER_ID.clone(),
                self::id(&outsider()),
            ]
            .map(|owner| Account::new(owner).build(&ALICE_ID));
            let domain = Domain::new(id.domain_id.clone()).build(&ALICE_ID);
            let mut world = World::with([domain], accounts, []);
            keyed_state::install_for_test(&mut world);
            activate_additions_for_testing(&world, "iroha.kaigi.sessions.v1").unwrap();
            // Resolve the schema from the fixture's selection and compiled storage
            // definitions before starting Torii. Never trust a response-supplied schema.
            let selection = world.view().runtime_selection().clone();
            let schema = SelectedStateSchemaV1::from_selection(
                &selection,
                &release_catalog().unwrap().definitions,
            )
            .unwrap();
            assert_eq!(
                schema.digest(),
                keyed_state::schema_digest(&selection).unwrap()
            );
            let mut config = TestChainConfig::new(world, 1_000);
            config.chain_id = CHAIN.into();
            config
                .genesis_instructions
                .push(Grant::account_permission(CanReadAllLedgerData, ALICE_ID.clone()).into());
            let chain = CertifiedTestChain::start(config).unwrap();
            let validators = chain
                .validators()
                .iter()
                .map(|(peer, pop)| FinalityValidator {
                    public_key: peer.public_key().clone(),
                    proof_of_possession: pop.clone(),
                })
                .collect();
            let mut verifier =
                SumeragiFinalityVerifier::new(chain.genesis(), CHAIN, validators).unwrap();
            verifier
                .verify(&build_proof(&chain.state().view(), 1).unwrap())
                .unwrap();
            Self {
                chain,
                verifier,
                schema,
            }
        }

        /// Commit one block with one signed transaction.
        fn apply(
            &mut self,
            signer: &KeyPair,
            instructions: Vec<InstructionBox>,
        ) -> VerifiedSumeragiBlock {
            self.apply_all(vec![(signer, instructions)])
        }

        /// Commit one block with a transaction of each signer.
        fn apply_all(
            &mut self,
            transactions: Vec<(&KeyPair, Vec<InstructionBox>)>,
        ) -> VerifiedSumeragiBlock {
            let chain = &mut self.chain;
            let now = chain
                .committed(chain.height())
                .block()
                .header()
                .creation_time_ms
                + 1;
            let signed: Vec<_> = transactions
                .into_iter()
                .map(|(signer, instructions)| chain.sign(signer, instructions, now))
                .collect();
            let accepted = vec![true; signed.len()];
            if chain.commit(signed) != accepted {
                let block = chain.committed(chain.height());
                let verdicts: Vec<_> = (0..accepted.len())
                    .filter_map(|at| {
                        let at = u32::try_from(at).unwrap();
                        let (_, output) = block.block().network_execution_output_at(at)?;
                        Some(format!("{:?}", output.result()))
                    })
                    .collect();
                panic!("a transaction was refused: {verdicts:?}");
            }
            let proof = build_proof(&chain.state().view(), chain.height()).unwrap();
            self.verifier.verify(&proof).unwrap()
        }
    }

    fn reader(
        address: SocketAddr,
        network_id: NetworkId,
        call: &KaigiId,
        key: &KeyPair,
    ) -> CertifiedKaigiMediaRoster {
        let client = Client::builder(Config {
            chain: CHAIN.into(),
            network_id,
            account: AccountId::new(key.public_key().clone()),
            key_pair: key.clone(),
            account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
            basic_auth: None,
            api_token: None,
            http_transport_policy: HttpTransportPolicy::DirectLoopback,
            torii_api_url: format!("http://{address}/").parse().unwrap(),
            torii_request_timeout: Duration::from_secs(15),
            transaction_ttl: Duration::from_secs(30),
            transaction_status_timeout: Duration::from_secs(5),
            transaction_add_nonce: false,
            sorafs_alias_cache: AliasCache::default().into_policy(),
            sorafs_anonymity_policy: Default::default(),
            sorafs_rollout_phase: Default::default(),
        })
        .build()
        .unwrap();
        CertifiedKaigiMediaRoster::new(&client.account_client().unwrap(), call.clone())
    }

    async fn refused(
        reader: &mut CertifiedKaigiMediaRoster,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        status: u16,
    ) {
        match reader.refresh(block, schema).await {
            Err(CertifiedRosterError::Read(error)) => assert_eq!(error.http_status(), Some(status)),
            Err(error) => panic!("unexpected verification error: {error}"),
            Ok(_) => panic!("unexpected membership disclosure"),
        }
        assert!(matches!(
            reader.view(),
            Err(CertifiedRosterError::Unavailable)
        ));
    }

    fn group(
        speaker: &KaigiMediaIdentity,
        host: KaigiMediaView<'_>,
        listeners: &[(&KaigiMediaIdentity, KaigiMediaView<'_>)],
    ) -> (KaigiGroupPublisher, Vec<KaigiGroupReceiver>) {
        let mut channels = Vec::new();
        let mut viewers = Vec::new();
        for &(listener, view) in listeners {
            let (pending, offer) = KaigiMediaOffer::start(host, speaker, listener.owner()).unwrap();
            let (session, answer) =
                KaigiMediaSession::accept(view, listener, speaker.owner(), &offer).unwrap();
            channels.push(pending.finish(host, &answer).unwrap());
            viewers.push(session);
        }
        let (sender, packets) = KaigiGroupPublisher::start(host, speaker, channels, &[]).unwrap();
        let receivers = listeners
            .iter()
            .zip(viewers)
            .map(|(&(listener, view), mut session)| {
                let packet = packets
                    .iter()
                    .find(|packet| packet.recipient == *listener.owner())
                    .unwrap();
                KaigiGroupReceiver::accept(view, speaker.owner(), &mut session, &packet.wire)
                    .unwrap()
            })
            .collect();
        (sender, receivers)
    }

    struct Server {
        address: SocketAddr,
        stop: tokio::sync::oneshot::Sender<()>,
        task: tokio::task::JoinHandle<()>,
        fixture: RuntimeApiRouterFixture,
    }

    impl Server {
        async fn start(ledger: &Ledger) -> Self {
            let fixture = RuntimeApiRouterFixture::with_runtime(
                CHAIN,
                Arc::clone(ledger.chain.kura()),
                Arc::clone(ledger.chain.state()),
                ToriiRuntimeDeps::new(
                    crate::build_identity_test_fixture::build_identity(),
                    crate::routing::MaybeTelemetry::disabled(),
                ),
            );
            let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = socket.local_addr().unwrap();
            let router = fixture.router.router();
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let task = tokio::spawn(async move {
                axum::serve(
                    socket,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
            });
            Self {
                address,
                stop,
                task,
                fixture,
            }
        }

        async fn stop(self) {
            self.stop.send(()).unwrap();
            self.task.await.unwrap();
            self.fixture.shutdown().await;
        }
    }

    fn call_id() -> KaigiId {
        KaigiId::new(
            DomainId::try_new("kaigi", "universal").unwrap(),
            "membership".parse().unwrap(),
        )
    }

    fn create(call: &KaigiId) -> InstructionBox {
        CreateKaigi {
            call: NewKaigi::with_defaults(call.clone(), ALICE_ID.clone()),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_seat_opens_the_roster_and_an_eviction_closes_it_over_http() {
        let call = call_id();
        let mut ledger = Ledger::new(&call);
        let server = Server::start(&ledger).await;
        let network = ledger.chain.network_id();
        let endpoint = |key: &KeyPair| reader(server.address, network, &call, key);
        let mut host = endpoint(&ALICE_KEYPAIR);
        let mut bob = endpoint(&BOB_KEYPAIR);
        let mut guest = endpoint(&CARPENTER_KEYPAIR);
        let mut stranger = endpoint(&outsider());
        // The media keys are fresh. No account key takes part in media.
        let [alice_id, bob_id, guest_id] = [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID]
            .map(|owner| KaigiMediaIdentity::generate(owner.clone()).unwrap());
        let install = |identity: &KaigiMediaIdentity| identity.install(call.clone()).into();

        let created = ledger.apply(
            &ALICE_KEYPAIR,
            vec![
                create(&call),
                install(&alice_id),
                join(&call, &BOB_KEYPAIR),
                join(&call, &CARPENTER_KEYPAIR),
            ],
        );
        // An invitation shows the call, and its header still counts no member.
        assert_eq!(
            bob.refresh(&created, &ledger.schema)
                .await
                .unwrap()
                .members()
                .len(),
            1
        );
        refused(&mut stranger, &created, &ledger.schema, 403).await;
        // Two members join through two transactions of one block.
        let full = ledger.apply_all(vec![
            (
                &BOB_KEYPAIR,
                vec![join(&call, &BOB_KEYPAIR), install(&bob_id)],
            ),
            (
                &CARPENTER_KEYPAIR,
                vec![join(&call, &CARPENTER_KEYPAIR), install(&guest_id)],
            ),
        ]);
        refused(&mut host, &created, &ledger.schema, 503).await;
        let a = host.refresh(&full, &ledger.schema).await.unwrap();
        let b = bob.refresh(&full, &ledger.schema).await.unwrap();
        let c = guest.refresh(&full, &ledger.schema).await.unwrap();
        assert_eq!(a.members().len(), 3);
        assert_eq!(a.parties().count(), 3);
        refused(&mut stranger, &full, &ledger.schema, 403).await;
        let (mut sender, mut receivers) = group(&alice_id, a, &[(&bob_id, b), (&guest_id, c)]);
        let frame = sender.seal(a, b"before").unwrap();
        assert_eq!(receivers[0].open(b, &frame).unwrap(), b"before");
        assert_eq!(receivers[1].open(c, &frame).unwrap(), b"before");

        // Unrelated blocks do not disturb a call.
        let header = CanReadStateRow {
            table: "world.kaigi_calls".into(),
            key_hex: hex::encode(call.encode()),
        };
        let later = ledger.apply(
            &ALICE_KEYPAIR,
            vec![Grant::account_permission(header.clone(), BOB_ID.clone()).into()],
        );
        let a = host.refresh(&later, &ledger.schema).await.unwrap();
        let c = guest.refresh(&later, &ledger.schema).await.unwrap();
        let frame = sender.seal(a, b"later block").unwrap();
        assert_eq!(receivers[1].open(c, &frame).unwrap(), b"later block");
        ledger.apply(
            &ALICE_KEYPAIR,
            vec![Revoke::account_permission(header, BOB_ID.clone()).into()],
        );

        // The eviction alone ends the guest's access.
        let evicted = ledger.apply(&ALICE_KEYPAIR, vec![leave(&call, &CARPENTER_KEYPAIR)]);
        let a = host.refresh(&evicted, &ledger.schema).await.unwrap();
        let b = bob.refresh(&evicted, &ledger.schema).await.unwrap();
        assert_eq!(a.members().len(), 2);
        assert!(b.members().all(|owner| owner != &*CARPENTER_ID));
        assert!(matches!(
            KaigiMediaOffer::start(a, &alice_id, &CARPENTER_ID),
            Err(KaigiMediaError::Membership)
        ));
        assert_eq!(sender.seal(a, b"old"), Err(KaigiMediaError::Rekey));
        let (mut fresh, mut active) = group(&alice_id, a, &[(&bob_id, b)]);
        let after = fresh.seal(a, b"after eviction").unwrap();
        assert_eq!(active[0].open(b, &after).unwrap(), b"after eviction");
        // Even a listener retaining the old view cannot open the new stream.
        assert_eq!(
            receivers[1].open(c, &after),
            Err(KaigiMediaError::Authentication)
        );
        refused(&mut guest, &evicted, &ledger.schema, 403).await;

        // The host can change its mind. The guest then needs a new handshake.
        ledger.apply(&ALICE_KEYPAIR, vec![join(&call, &CARPENTER_KEYPAIR)]);
        let returned = ledger.apply(
            &CARPENTER_KEYPAIR,
            vec![join(&call, &CARPENTER_KEYPAIR), install(&guest_id)],
        );
        let a = host.refresh(&returned, &ledger.schema).await.unwrap();
        let c = guest.refresh(&returned, &ledger.schema).await.unwrap();
        assert_eq!(a.members().len(), 3);
        assert_eq!(
            fresh.unlinked(a, Duration::MAX).unwrap(),
            [CARPENTER_ID.clone()]
        );
        assert_eq!(receivers[1].open(c, &after), Err(KaigiMediaError::Rekey));
        server.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_auditor_reads_by_grant_and_never_joins_the_media() {
        let call = call_id();
        let mut ledger = Ledger::new(&call);
        let server = Server::start(&ledger).await;
        let auditor = outsider();
        let mut audit = reader(server.address, ledger.chain.network_id(), &call, &auditor);
        let host = KaigiMediaIdentity::generate(ALICE_ID.clone()).unwrap();
        let bob = KaigiMediaIdentity::generate(BOB_ID.clone()).unwrap();
        ledger.apply(
            &ALICE_KEYPAIR,
            vec![
                create(&call),
                host.install(call.clone()).into(),
                join(&call, &BOB_KEYPAIR),
            ],
        );
        let joined = ledger.apply(
            &BOB_KEYPAIR,
            vec![join(&call, &BOB_KEYPAIR), bob.install(call.clone()).into()],
        );
        refused(&mut audit, &joined, &ledger.schema, 403).await;
        let header = CanReadStateRow {
            table: "world.kaigi_calls".into(),
            key_hex: hex::encode(call.encode()),
        };
        let page = CanReadStateRow {
            table: "world.kaigi_roster_pages".into(),
            key_hex: hex::encode(
                KaigiRosterPageKeyV1 {
                    call: call.clone(),
                    page: 0,
                }
                .encode(),
            ),
        };
        let grant = |row: &CanReadStateRow| -> InstructionBox {
            Grant::account_permission(row.clone(), id(&auditor)).into()
        };
        let revoke = |row: &CanReadStateRow| -> InstructionBox {
            Revoke::account_permission(row.clone(), id(&auditor)).into()
        };
        // The header alone is not a roster.
        let partial = ledger.apply(&ALICE_KEYPAIR, vec![grant(&header)]);
        refused(&mut audit, &partial, &ledger.schema, 403).await;
        let full = ledger.apply(&ALICE_KEYPAIR, vec![grant(&page)]);
        let view = audit.refresh(&full, &ledger.schema).await.unwrap();
        assert_eq!(view.members().len(), 2);
        let identity = KaigiMediaIdentity::generate(id(&auditor)).unwrap();
        assert!(matches!(
            KaigiMediaOffer::start(view, &identity, &ALICE_ID),
            Err(KaigiMediaError::Membership)
        ));
        // Access disappears, then returns with no change to membership.
        let revoked = ledger.apply(&ALICE_KEYPAIR, vec![revoke(&page)]);
        refused(&mut audit, &revoked, &ledger.schema, 403).await;
        let restored = ledger.apply(&ALICE_KEYPAIR, vec![grant(&page)]);
        assert_eq!(
            audit
                .refresh(&restored, &ledger.schema)
                .await
                .unwrap()
                .members()
                .len(),
            2
        );
        server.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rooms_follow_certified_rosters_until_the_call_ends() {
        fn carry(
            from: (&mut KaigiRoom, u32),
            to: &mut KaigiRoom,
            view: KaigiMediaView<'_>,
        ) -> Vec<Vec<u8>> {
            let mut heard = Vec::new();
            while let Some(message) = from.0.next_outgoing() {
                if let Ok(Some(frame)) = to.receive(view, from.1, &message.payload) {
                    heard.push(frame.media);
                }
            }
            heard
        }
        let call = call_id();
        let mut ledger = Ledger::new(&call);
        let server = Server::start(&ledger).await;
        let network = ledger.chain.network_id();
        let mut host = reader(server.address, network, &call, &ALICE_KEYPAIR);
        let mut bob = reader(server.address, network, &call, &BOB_KEYPAIR);
        let alice_id = KaigiMediaIdentity::generate(ALICE_ID.clone()).unwrap();
        let bob_id = KaigiMediaIdentity::generate(BOB_ID.clone()).unwrap();
        ledger.apply(
            &ALICE_KEYPAIR,
            vec![
                create(&call),
                alice_id.install(call.clone()).into(),
                join(&call, &BOB_KEYPAIR),
            ],
        );
        let block = ledger.apply(
            &BOB_KEYPAIR,
            vec![
                join(&call, &BOB_KEYPAIR),
                bob_id.install(call.clone()).into(),
            ],
        );
        let a = host.refresh(&block, &ledger.schema).await.unwrap();
        let b = bob.refresh(&block, &ledger.schema).await.unwrap();
        let (mut speaker, mut listener) = (KaigiRoom::new(alice_id), KaigiRoom::new(bob_id));
        speaker.joined(a, 1, &[2]).unwrap();
        listener.joined(b, 2, &[1]).unwrap();
        speaker.start_speaking(a).unwrap();
        for _ in 0..4 {
            carry((&mut speaker, 1), &mut listener, b);
            carry((&mut listener, 2), &mut speaker, a);
        }
        speaker.speak(a, b"over real proofs").unwrap();
        assert_eq!(
            carry((&mut speaker, 1), &mut listener, b),
            [b"over real proofs"]
        );
        let ended = ledger.apply(
            &ALICE_KEYPAIR,
            vec![
                EndKaigi {
                    call_id: call.clone(),
                    ended_at_ms: None,
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ],
        );
        assert!(matches!(
            host.refresh(&ended, &ledger.schema).await,
            Err(CertifiedRosterError::Media(KaigiMediaError::Inactive))
        ));
        assert!(host.view().is_err());
        server.stop().await;
    }
}
