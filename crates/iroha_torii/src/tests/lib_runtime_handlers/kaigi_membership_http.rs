// The SDK signs its own HTTP requests. Torii reads each proof from Core's published
// keyed State. Only the initial roster and choice of test root are fixture inputs.
mod kaigi_membership_http {
    use std::{net::SocketAddr, sync::Arc, time::Duration};

    use iroha::{
        client::Client,
        config::{AliasCache, Config, HttpTransportPolicy},
        kaigi::{
            KaigiMediaError, KaigiMediaOffer, KaigiMediaSession, KaigiMediaView,
            certified::{CertifiedKaigiMediaRoster, CertifiedRosterError},
            group::{KaigiGroupPublisher, KaigiGroupReceiver},
        },
    };
    use iroha_core::{
        runtime::{keyed_state, release_catalog},
        state::{World, WorldReadOnly},
        sumeragi::{
            finality::build_proof,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_crypto::KeyPair;
    use iroha_data_model::{
        Account, NetworkId, Registrable,
        account::AccountId,
        domain::Domain,
        isi::{Grant, InstructionBox, Revoke, kaigi::LeaveKaigi},
        kaigi::{
            KaigiId, KaigiParticipantCommitment, KaigiParticipantNullifier, KaigiPrivacyMode,
            KaigiRecord, KaigiRoomPolicy, NewKaigi, kaigi_metadata_key,
            scalar::KaigiAuthorizationScalarV1,
        },
        prelude::Json,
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

    fn private_room(id: &KaigiId) -> Domain {
        let mut template = NewKaigi::with_defaults(id.clone(), ALICE_ID.clone());
        template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
        template.room_policy = KaigiRoomPolicy::Authenticated;
        let mut call = KaigiRecord::from_new(&template, 1_000);
        let scalar = |n| KaigiAuthorizationScalarV1::from_le_bytes([n; 32]).unwrap();
        call.host_commitment = Some(KaigiParticipantCommitment {
            commitment: scalar(1),
        });
        for (owner, n) in [(&*BOB_ID, 2), (&*CARPENTER_ID, 3)] {
            let commitment = scalar(n);
            call.private_participation
                .commit_join(owner, 1, commitment)
                .unwrap();
            call.push_commitment(KaigiParticipantCommitment { commitment });
        }
        for n in 4..=6 {
            call.push_nullifier(KaigiParticipantNullifier { digest: scalar(n) });
        }
        iroha_core::smartcontracts::isi::kaigi::validate_kaigi_record_v1(&call).unwrap();
        let mut domain = Domain::new(id.domain_id.clone()).build(&ALICE_ID);
        domain.metadata_mut().insert(
            kaigi_metadata_key(&id.call_name).unwrap(),
            Json::try_new(&call).unwrap(),
        );
        domain
    }

    struct Ledger {
        chain: CertifiedTestChain,
        verifier: SumeragiFinalityVerifier,
        schema: SelectedStateSchemaV1,
    }

    impl Ledger {
        fn new(id: &KaigiId) -> Self {
            let accounts = [ALICE_ID.clone(), BOB_ID.clone(), CARPENTER_ID.clone()]
                .map(|owner| Account::new(owner).build(&ALICE_ID));
            let mut world = World::with([private_room(id)], accounts, []);
            keyed_state::install_for_test(&mut world);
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

        fn apply(&mut self, instructions: Vec<InstructionBox>) -> VerifiedSumeragiBlock {
            let chain = &mut self.chain;
            let now = chain
                .committed(chain.height())
                .block()
                .header()
                .creation_time_ms
                + 1;
            let tx = chain.sign(&ALICE_KEYPAIR, instructions, now);
            assert_eq!(chain.commit(vec![tx]), [true]);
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
        host: KaigiMediaView<'_>,
        listeners: &[(&KeyPair, KaigiMediaView<'_>)],
    ) -> (KaigiGroupPublisher, Vec<KaigiGroupReceiver>) {
        let mut channels = Vec::new();
        let mut viewers = Vec::new();
        let host_key = ALICE_KEYPAIR.public_key();
        for &(key, view) in listeners {
            let (pending, offer) =
                KaigiMediaOffer::start(host, &ALICE_KEYPAIR, key.public_key()).unwrap();
            let publisher = view.host_signer().bind_signer_key(host_key).unwrap();
            let (session, answer) =
                KaigiMediaSession::accept(view, key, publisher, &offer).unwrap();
            channels.push((
                key.public_key().clone(),
                pending.finish(host, &answer).unwrap(),
            ));
            viewers.push(session);
        }
        let (sender, packets) = KaigiGroupPublisher::start(host, &ALICE_KEYPAIR, channels).unwrap();
        let receivers = listeners
            .iter()
            .zip(viewers)
            .zip(packets)
            .map(|((&(key, view), mut session), packet)| {
                assert_eq!(&packet.recipient, key.public_key());
                KaigiGroupReceiver::accept(
                    view,
                    host_key,
                    key.public_key(),
                    &mut session,
                    &packet.wire,
                )
                .unwrap()
            })
            .collect();
        (sender, receivers)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn signed_roster_grants_revocation_and_eviction_over_http() {
        let call = KaigiId::new(
            DomainId::try_new("kaigi", "universal").unwrap(),
            "membership".parse().unwrap(),
        );
        let mut ledger = Ledger::new(&call);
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
        let server = tokio::spawn(async move {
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
        let endpoint = |key| reader(address, ledger.chain.network_id(), &call, key);
        let mut host = endpoint(&ALICE_KEYPAIR);
        let mut bob = endpoint(&BOB_KEYPAIR);
        let mut guest = endpoint(&CARPENTER_KEYPAIR);
        let domain = CanReadStateRow {
            table: "world.domains".into(),
            key_hex: hex::encode(call.domain_id.encode()),
        };
        let account = |id: &AccountId| CanReadStateRow {
            table: "world.accounts".into(),
            key_hex: hex::encode(id.encode()),
        };
        let grant = |row, who: &AccountId| Grant::account_permission(row, who.clone()).into();
        let revoke = |row, who: &AccountId| Revoke::account_permission(row, who.clone()).into();

        // A seat alone conveys no read grants. A missing key in the second
        // batch prevents the entire roster from being used.
        let partial = ledger.apply(vec![
            grant(domain.clone(), &BOB_ID),
            grant(account(&ALICE_ID), &BOB_ID),
            grant(account(&BOB_ID), &BOB_ID),
        ]);
        refused(&mut guest, &partial, &ledger.schema, 403).await;
        refused(&mut bob, &partial, &ledger.schema, 403).await;
        let full = ledger.apply(vec![
            grant(account(&CARPENTER_ID), &BOB_ID),
            grant(domain.clone(), &CARPENTER_ID),
            grant(account(&ALICE_ID), &CARPENTER_ID),
            grant(account(&BOB_ID), &CARPENTER_ID),
            grant(account(&CARPENTER_ID), &CARPENTER_ID),
        ]);
        refused(&mut host, &partial, &ledger.schema, 503).await;
        let a = host.refresh(&full, &ledger.schema).await.unwrap();
        let b = bob.refresh(&full, &ledger.schema).await.unwrap();
        let c = guest.refresh(&full, &ledger.schema).await.unwrap();
        assert_eq!(a.signers().len(), 3);
        let (mut sender, mut receivers) = group(a, &[(&BOB_KEYPAIR, b), (&CARPENTER_KEYPAIR, c)]);
        let frame = sender.seal(a, b"before").unwrap();
        assert_eq!(receivers[0].open(b, &frame).unwrap(), b"before");
        assert_eq!(receivers[1].open(c, &frame).unwrap(), b"before");

        // Access disappears, then returns with no change to membership.
        let revoked = ledger.apply(vec![revoke(account(&ALICE_ID), &BOB_ID)]);
        refused(&mut bob, &revoked, &ledger.schema, 403).await;
        let restored = ledger.apply(vec![grant(account(&ALICE_ID), &BOB_ID)]);
        let a = host.refresh(&restored, &ledger.schema).await.unwrap();
        let b = bob.refresh(&restored, &ledger.schema).await.unwrap();
        let c = guest.refresh(&restored, &ledger.schema).await.unwrap();
        let frame = sender.seal(a, b"after grant").unwrap();
        assert_eq!(receivers[1].open(c, &frame).unwrap(), b"after grant");
        assert_eq!(receivers[0].open(b, &frame), Err(KaigiMediaError::Rekey));

        // Eviction and permission revocation are separate operations.
        let evicted = ledger.apply(vec![
            LeaveKaigi {
                call_id: call.clone(),
                participant: CARPENTER_ID.clone(),
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .into(),
            revoke(account(&CARPENTER_ID), &BOB_ID),
            revoke(domain, &CARPENTER_ID),
            revoke(account(&ALICE_ID), &CARPENTER_ID),
            revoke(account(&BOB_ID), &CARPENTER_ID),
            revoke(account(&CARPENTER_ID), &CARPENTER_ID),
        ]);
        let a = host.refresh(&evicted, &ledger.schema).await.unwrap();
        let b = bob.refresh(&evicted, &ledger.schema).await.unwrap();
        assert_eq!(a.signers().len(), 2);
        assert!(b.signers().all(|id| id != &*CARPENTER_ID));
        assert!(matches!(
            KaigiMediaOffer::start(a, &ALICE_KEYPAIR, CARPENTER_KEYPAIR.public_key()),
            Err(KaigiMediaError::Membership)
        ));
        assert_eq!(sender.seal(a, b"old"), Err(KaigiMediaError::Rekey));
        let (mut fresh, mut active) = group(a, &[(&BOB_KEYPAIR, b)]);
        let after = fresh.seal(a, b"after eviction").unwrap();
        assert_eq!(active[0].open(b, &after).unwrap(), b"after eviction");
        // Even a listener retaining the old view cannot open the new stream.
        assert_eq!(
            receivers[1].open(c, &after),
            Err(KaigiMediaError::Authentication)
        );
        refused(&mut guest, &evicted, &ledger.schema, 403).await;

        stop.send(()).unwrap();
        server.await.unwrap();
        fixture.shutdown().await;
    }
}
