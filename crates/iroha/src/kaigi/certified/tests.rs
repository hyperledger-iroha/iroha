//! Signed transport and keyed World proofs for media admission.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use iroha_data_model::{
    kaigi::{KaigiPrivacyMode, KaigiStatus, session::KaigiAdmissionV1},
    runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionId, ProjectionV1, RootSelectionV1, SchemaV1,
            StorageDescriptorV1, StorageShapeV1,
        },
        keyed_state::profile_id,
    },
    sumeragi_finality::{
        KeyedStateRowV1, KeyedStateRowsV1, keyed_state::KeyedStateTreeV1,
        test_fixtures::NativeFinalityFixture,
    },
};
use iroha_primitives::numeric::Quantity;
use iroha_service_model::soranet::{AnonymityPolicy, RolloutPhase};

use super::*;
use crate::{
    client::Client,
    config::{Config, HttpTransportPolicy},
    http::{HttpTransport, Response, TransportFuture, TransportRequest},
    kaigi::{
        KaigiMediaOffer, KaigiMediaSession, NetworkId,
        group::{KaigiGroupPublisher, KaigiGroupReceiver},
        tests::{CREATED, Room, account, call_id, connect, empty_room, identity, key, network},
    },
};

pub(crate) fn schema() -> SelectedStateSchemaV1 {
    let definitions: BTreeMap<_, _> = [
        (CALLS, codec::<KaigiId>(), codec::<KaigiCallV1>()),
        (
            PAGES,
            codec::<KaigiRosterPageKeyV1>(),
            codec::<KaigiRosterPageV1>(),
        ),
        (SEATS, codec::<KaigiSeatKeyV1>(), codec::<KaigiSeatV1>()),
        (
            DEPOSITS,
            codec::<KaigiSeatKeyV1>(),
            codec::<KaigiDepositV1>(),
        ),
    ]
    .into_iter()
    .map(|(namespace, key, value)| {
        let descriptor = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            namespace: namespace.into(),
            shape: StorageShapeV1::Table {
                key: SchemaV1::Codec(key),
            },
            value: SchemaV1::Codec(value),
            initial: None,
            invariants: [1; 32],
            projection: ProjectionV1::BareNorito,
        });
        (descriptor.id().unwrap(), descriptor)
    })
    .collect();
    let selection = RootSelectionV1 {
        kernel: DefinitionId([1; 32]),
        commitment_profile: profile_id(),
        services_profile: DefinitionId([2; 32]),
        installed_storage: definitions.keys().copied().collect(),
        active: vec![],
        bindings: vec![],
        restrictions: vec![],
        completion_closures: vec![],
    };
    SelectedStateSchemaV1::from_selection(&selection, &definitions).unwrap()
}

/// A private room of the host and one member on the network of `chain`.
pub(crate) fn private_room(chain: &NativeFinalityFixture) -> Room {
    private_room_since(chain, CREATED)
}

/// Such a room that began at another ledger time.
pub(crate) fn private_room_since(chain: &NativeFinalityFixture, created_at_ms: u64) -> Room {
    let mut room = empty_room(&key(1), KaigiPrivacyMode::ZkRosterV1).created(
        chain.network_id(),
        call_id("meeting"),
        created_at_ms,
    );
    room.join(account(&key(2)), Some(key(2).public_key()));
    room
}

pub(crate) struct Evidence {
    pub(crate) tip: Box<VerifiedSumeragiBlock>,
    call: KeyedStateRowsV1,
    /// Absent for a room without members, which needs no second request.
    pages: Option<KeyedStateRowsV1>,
    extra: Vec<KeyedStateRowsV1>,
}

impl Evidence {
    fn pages(&self) -> &KeyedStateRowsV1 {
        self.pages.as_ref().expect("the room has members")
    }

    pub(crate) fn deliver(&self, gateway: &Gateway) {
        gateway.push(&self.call);
        if let Some(pages) = &self.pages {
            gateway.push(pages);
        }
    }
}

/// Certify the actual tree root. Only the HTTP delivery of the witnesses is mocked. Each of the
/// `extra` rows gets a proof of its own, of absence if it has no value.
#[inline(never)]
pub(crate) fn evidence_with(
    chain: &mut NativeFinalityFixture,
    schema: &SelectedStateSchemaV1,
    room: &Room,
    extra: &[(StateKeyV1, Option<Vec<u8>>)],
) -> Evidence {
    let mut tree = KeyedStateTreeV1::new(
        schema.digest(),
        &iroha_allocation::AllocationBudget::new(4 * 1024 * 1024),
    );
    let call = state_key(CALLS, &room.call.id);
    tree.replace(&call, Some(&room.call.encode())).unwrap();
    // The reader asks for every page the header counts, whether or not the ledger has it.
    let mut pages = Vec::new();
    for (page, seats) in (0_u16..).zip(&room.call.pages) {
        if *seats == 0 {
            continue;
        }
        let key = state_key(
            PAGES,
            &KaigiRosterPageKeyV1 {
                call: room.call.id.clone(),
                page,
            },
        );
        if let Some(row) = room.pages.get(&page) {
            tree.replace(&key, Some(&row.encode())).unwrap();
        }
        pages.push(key);
    }
    pages.sort_unstable();
    for (key, value) in extra {
        if let Some(value) = value {
            tree.replace(key, Some(value)).unwrap();
        }
    }
    let block = chain.block_with_submitted_work(chain.next_header());
    let cert = chain.certify_with_world_root(block, tree.root());
    let tip = Box::new(chain.verifier().verify_retained_decision(&cert).unwrap());
    let proof = |keys: &[StateKeyV1]| KeyedStateRowsV1 {
        height: tip.height(),
        block_hash: tip.header().hash(),
        schema_hash: schema.digest(),
        rows: keys
            .iter()
            .map(|k| KeyedStateRowV1 {
                position: k.clone(),
                value: tree.get(k).map(<[u8]>::to_vec),
                witness: tree.prove(k).unwrap(),
            })
            .collect(),
    };
    Evidence {
        call: proof(&[call]),
        pages: (!pages.is_empty()).then(|| proof(&pages)),
        extra: extra
            .iter()
            .map(|(key, _)| proof(std::slice::from_ref(key)))
            .collect(),
        tip,
    }
}

pub(crate) fn evidence(
    chain: &mut NativeFinalityFixture,
    schema: &SelectedStateSchemaV1,
    room: &Room,
) -> Evidence {
    evidence_with(chain, schema, room, &[])
}

/// What the node answers next.
#[derive(Debug)]
pub(crate) enum Reply {
    Rows(Vec<u8>),
    /// The answer never arrives.
    Silence,
    Refusal(u16),
}

#[derive(Debug, Default)]
pub(crate) struct Gateway(pub(crate) Mutex<VecDeque<Reply>>);

impl Gateway {
    fn push(&self, rows: &KeyedStateRowsV1) {
        self.reply(Reply::Rows(norito::encode_canonical(rows).unwrap()));
    }

    pub(crate) fn reply(&self, reply: Reply) {
        self.0.lock().unwrap().push_back(reply);
    }
}

impl HttpTransport for Gateway {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("the reader must use the asynchronous account transport")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(k, _)| k.as_str() == "x-iroha-signature")
            );
            let reply = self.0.lock().unwrap().pop_front();
            let (status, payload) = match reply.expect("unexpected proof request") {
                Reply::Rows(payload) => (200, payload),
                Reply::Refusal(status) => (status, Vec::new()),
                Reply::Silence => return std::future::pending().await,
            };
            Ok(Response::builder()
                .status(status)
                .header("content-type", "application/x-norito")
                .body(payload)
                .unwrap())
        })
    }
}

pub(crate) fn client(chain: &str, network_id: NetworkId, gateway: Arc<Gateway>) -> AccountClient {
    Client::builder(Config {
        chain: chain.parse().unwrap(),
        network_id,
        account: account(&key(1)),
        key_pair: key(1),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        basic_auth: None,
        api_token: None,
        torii_api_url: "http://127.0.0.1:8080/".parse().unwrap(),
        torii_request_timeout: crate::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(5),
        transaction_add_nonce: false,
        sorafs_alias_cache: crate::client::default_alias_policy(),
        sorafs_anonymity_policy: AnonymityPolicy::GuardPq,
        http_transport_policy: HttpTransportPolicy::Ordinary,
        sorafs_rollout_phase: RolloutPhase::Default,
    })
    .http_transport(gateway)
    .build()
    .unwrap()
    .account_client()
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn certified_seats_allow_media_and_any_failed_refresh_revokes_the_view() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-certified", 10));
    let schema = schema();
    let mut room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    let first = evidence(&mut chain, &schema, &room);
    let foreign = client(chain.chain_id(), network(9), gateway.clone());
    let mut wrong_network = CertifiedKaigiMediaRoster::new(&foreign, room.call.id.clone());
    assert!(matches!(
        wrong_network.refresh(&first.tip, &schema).await,
        Err(CertifiedRosterError::Scope)
    ));
    let mut forged_call = first.call.clone();
    forged_call.rows[0].value.as_mut().unwrap().push(0);
    gateway.push(&forged_call);
    assert!(matches!(
        reader.refresh(&first.tip, &schema).await,
        Err(CertifiedRosterError::Proof(_))
    ));
    first.deliver(&gateway);
    let view = reader.refresh(&first.tip, &schema).await.unwrap();
    assert_eq!(view.ledger_ms(), first.tip.header().creation_time_ms);
    let (host, member) = (key(1), key(2));
    assert_eq!(view.host(), &account(&host));
    assert_eq!(view.members().len(), 2);
    assert!(view.parties().any(|owner| owner == &account(&member)));
    let (mut tx, mut rx) = connect(view, &host, &member);
    let (host_id, member_id) = (identity(&host), identity(&member));
    let (pending, offer) = KaigiMediaOffer::start(view, &host_id, member_id.owner()).unwrap();
    let (_, answer) = KaigiMediaSession::accept(view, &member_id, host_id.owner(), &offer).unwrap();
    let packet = tx.seal(view, b"verified").unwrap();
    assert_eq!(
        rx.open(reader.view().unwrap(), &packet).unwrap(),
        b"verified"
    );
    assert_eq!(reader.call().unwrap(), &room.call);

    let mut forged = first.pages().clone();
    forged.rows[0].value = None;
    gateway.push(&first.call);
    gateway.push(&forged);
    assert!(matches!(
        reader.refresh(&first.tip, &schema).await,
        Err(CertifiedRosterError::Proof(_))
    ));
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    assert!(matches!(
        reader.call(),
        Err(CertifiedRosterError::Unavailable)
    ));

    first.deliver(&gateway);
    let recovered = reader.refresh(&first.tip, &schema).await.unwrap();
    assert_eq!(tx.seal(recovered, b"old"), Err(KaigiMediaError::Rekey));
    assert_eq!(rx.open(recovered, &packet), Err(KaigiMediaError::Rekey));
    assert!(matches!(
        pending.finish(recovered, &answer),
        Err(KaigiMediaError::Rekey)
    ));
    // The certified header still counts the member, but its page is certainly absent.
    room.pages.clear();
    let second = evidence(&mut chain, &schema, &room);
    second.deliver(&gateway);
    assert!(matches!(
        reader.refresh(&second.tip, &schema).await,
        Err(CertifiedRosterError::Record)
    ));
    assert!(matches!(
        reader.refresh(&first.tip, &schema).await,
        Err(CertifiedRosterError::Stale)
    ));
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn roster_pages_must_match_the_same_decision_as_the_header() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-pages", 10));
    let schema = schema();
    let mut room = private_room(&chain);
    // One seat more than a page holds. The seats need no key of their own here.
    for seed in 0..256_u16 {
        let mut bytes = [77; 32];
        bytes[..2].copy_from_slice(&seed.to_le_bytes());
        let owner =
            iroha_crypto::KeyPair::try_from_seed(bytes.to_vec(), iroha_crypto::Algorithm::Ed25519)
                .unwrap();
        room.join(account(&owner), None);
    }
    assert_eq!(room.call.pages, [256, 1]);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let first = evidence(&mut chain, &schema, &room);
    first.deliver(&gateway);
    let view = reader.refresh(&first.tip, &schema).await.unwrap();
    assert_eq!(view.members().len(), 258);
    assert_eq!(view.parties().count(), 2);
    let (mut tx, _) = connect(view, &key(1), &key(2));

    let next = evidence(&mut chain, &schema, &room);
    // Even when both roots match, relabelling the old pages' height cannot
    // make their old certified block hash belong to the new decision.
    let mut old = first.pages().clone();
    old.height = next.tip.height();
    gateway.push(&next.call);
    gateway.push(&old);
    assert!(matches!(
        reader.refresh(&next.tip, &schema).await,
        Err(CertifiedRosterError::Proof(_))
    ));
    // A reply that leaves a page out does not even parse as an answer to the request.
    let mut short = next.pages().clone();
    short.rows.pop();
    gateway.push(&next.call);
    gateway.push(&short);
    assert!(matches!(
        reader.refresh(&next.tip, &schema).await,
        Err(CertifiedRosterError::Read(_))
    ));
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    next.deliver(&gateway);
    let restored = reader.refresh(&next.tip, &schema).await.unwrap();
    assert_eq!(tx.seal(restored, b"old"), Err(KaigiMediaError::Rekey));
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_page_read_breaks_group_continuity_even_at_the_same_tip() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-cancel", 10));
    let schema = schema();
    let room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let first = evidence(&mut chain, &schema, &room);
    first.deliver(&gateway);
    let view = reader.refresh(&first.tip, &schema).await.unwrap();
    let (host, member) = (key(1), key(2));
    let (tx, mut rx) = connect(view, &host, &member);
    let (mut speaker, updates) =
        KaigiGroupPublisher::start(view, &identity(&host), vec![tx], &[]).unwrap();
    let mut listener =
        KaigiGroupReceiver::accept(view, &account(&host), &mut rx, &updates[0].wire).unwrap();

    // An ordinary height change with an identical roster preserves the stream.
    let next = evidence(&mut chain, &schema, &room);
    next.deliver(&gateway);
    let view = reader.refresh(&next.tip, &schema).await.unwrap();
    let frame = speaker.seal(view, b"continuous").unwrap();
    assert_eq!(listener.open(view, &frame).unwrap(), b"continuous");
    let delayed = speaker.seal(view, b"queued").unwrap();

    gateway.push(&next.call);
    gateway.0.lock().unwrap().push_back(Reply::Silence);
    tokio::select! {
        biased;
        _ = reader.refresh(&next.tip, &schema) => panic!("missing roster proof returned"),
        () = std::future::ready(()) => {}
    }
    assert!(gateway.0.lock().unwrap().is_empty());
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    next.deliver(&gateway);
    let view = reader.refresh(&next.tip, &schema).await.unwrap();
    assert_eq!(speaker.seal(view, b"old"), Err(KaigiMediaError::Rekey));
    assert_eq!(listener.open(view, &delayed), Err(KaigiMediaError::Rekey));
    // The gap ends the links as well, so the old speaker cannot simply send a new key.
    assert_eq!(
        speaker.unlinked(view, Duration::MAX).unwrap(),
        [account(&member)]
    );
    assert!(speaker.rekey(view, &identity(&host), vec![], &[]).is_err());
    assert_eq!(
        listener.rekey(view, &updates[0].wire),
        Err(KaigiMediaError::Rekey)
    );
    let (mut fresh, mut receiver) = connect(view, &host, &member);
    let frame = fresh.seal(view, b"fresh").unwrap();
    assert_eq!(receiver.open(view, &frame).unwrap(), b"fresh");
}

#[tokio::test(flavor = "current_thread")]
async fn an_unbroken_series_of_reads_carries_links_across_a_changed_roster() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-links", 10));
    let schema = schema();
    let mut room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let first = evidence(&mut chain, &schema, &room);
    first.deliver(&gateway);
    let view = reader.refresh(&first.tip, &schema).await.unwrap();
    let (host, member, newcomer) = (key(1), key(2), key(3));
    let (tx, mut rx) = connect(view, &host, &member);
    let (mut speaker, updates) =
        KaigiGroupPublisher::start(view, &identity(&host), vec![tx], &[]).unwrap();
    let mut listener =
        KaigiGroupReceiver::accept(view, &account(&host), &mut rx, &updates[0].wire).unwrap();

    room.join(account(&newcomer), Some(newcomer.public_key()));
    let next = evidence(&mut chain, &schema, &room);
    next.deliver(&gateway);
    let view = reader.refresh(&next.tip, &schema).await.unwrap();
    assert_eq!(speaker.seal(view, b"old key"), Err(KaigiMediaError::Rekey));
    assert_eq!(
        speaker.unlinked(view, Duration::MAX).unwrap(),
        [account(&newcomer)]
    );
    let (fresh, _) = connect(view, &host, &newcomer);
    let updates = speaker
        .rekey(view, &identity(&host), vec![fresh], &[])
        .unwrap();
    let own = updates
        .iter()
        .find(|update| update.recipient == account(&member))
        .unwrap();
    listener.rekey(view, &own.wire).unwrap();
    let frame = speaker.seal(view, b"new key").unwrap();
    assert_eq!(listener.open(view, &frame).unwrap(), b"new key");
}

#[tokio::test(flavor = "current_thread")]
async fn certified_channels_cannot_switch_readers_or_use_an_unchecked_view() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-reader", 10));
    let schema = schema();
    let room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut publisher = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let mut listener = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let first = evidence(&mut chain, &schema, &room);
    for reader in [&mut publisher, &mut listener] {
        first.deliver(&gateway);
        reader.refresh(&first.tip, &schema).await.unwrap();
    }
    let a = publisher.view().unwrap();
    let b = listener.view().unwrap();
    let (host, member) = (identity(&key(1)), identity(&key(2)));
    let (pending, offer) = KaigiMediaOffer::start(a, &host, member.owner()).unwrap();
    let (mut rx, answer) = KaigiMediaSession::accept(b, &member, host.owner(), &offer).unwrap();
    let mut tx = pending.finish(a, &answer).unwrap();
    let frame = tx.seal(a, b"separate endpoints").unwrap();
    assert_eq!(rx.open(b, &frame).unwrap(), b"separate endpoints");
    assert_eq!(tx.seal(b, b"wrong reader"), Err(KaigiMediaError::Rekey));
    let other = room.roster();
    assert_eq!(
        rx.open(other.at(b.ledger_ms()), &frame),
        Err(KaigiMediaError::Rekey)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_view_serves_during_the_next_read_for_a_limited_time() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-overlap", 10));
    let schema = schema();
    let mut room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let membership = reader.membership();
    let members = |membership: &KaigiMembership| membership.with(|view| view.members().len());
    assert!(members(&membership).is_err());
    let first = evidence(&mut chain, &schema, &room);
    first.deliver(&gateway);
    reader.refresh(&first.tip, &schema).await.unwrap();
    let (host, member) = (key(1), key(2));
    let (mut tx, mut rx) = connect(reader.view().unwrap(), &host, &member);

    // The old roster serves while the new one is read, at the new block's time.
    room.join(account(&key(3)), Some(key(3).public_key()));
    let second = evidence(&mut chain, &schema, &room);
    second.deliver(&gateway);
    let guard = reader.begin(Instant::now());
    reader.advance(&second.tip).unwrap();
    let view = reader.view().unwrap();
    assert_eq!(view.members().len(), 2);
    assert_eq!(view.ledger_ms(), second.tip.header().creation_time_ms);
    let packet = tx.seal(view, b"meanwhile").unwrap();
    assert_eq!(rx.open(view, &packet).unwrap(), b"meanwhile");
    assert_eq!(members(&membership).unwrap(), 2);
    let read = reader.rows().snapshot(&second.tip, &schema).await;
    let series = reader.view().unwrap().roster.continuity.clone().unwrap();
    let view = reader.finish(&guard, read).unwrap();
    assert_eq!(view.members().len(), 3);
    assert!(Arc::ptr_eq(
        &series,
        view.roster.continuity.as_ref().unwrap()
    ));
    assert_eq!(members(&membership).unwrap(), 3);

    // Announcing the same read again does not extend the time.
    let first_guard = reader.begin(Instant::now());
    let until = reader.standing.reading.as_ref().unwrap().until;
    let guard = reader.begin(Instant::now());
    assert_eq!(reader.standing.reading.as_ref().unwrap().until, until);
    drop(first_guard);
    assert!(reader.view().is_ok());
    reader.standing.reading.as_mut().unwrap().until = Instant::now();
    reader.publish();
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    assert!(members(&membership).is_err());

    // A late answer still counts, because nobody gave the read up. The keys ended with the view.
    second.deliver(&gateway);
    let read = reader.rows().snapshot(&second.tip, &schema).await;
    let view = reader.finish(&guard, read).unwrap();
    let late = view.roster.continuity.clone().unwrap();
    assert!(!Arc::ptr_eq(&series, &late));
    assert!(tx.seal(view, b"too late").is_err());

    // Giving it up ends the view and the series, although the rows did not change.
    drop(reader.begin(Instant::now()));
    assert!(reader.view().is_err() && reader.call().is_err() && members(&membership).is_err());
    second.deliver(&gateway);
    let view = reader.refresh(&second.tip, &schema).await.unwrap();
    assert!(!Arc::ptr_eq(
        &late,
        view.roster.continuity.as_ref().unwrap()
    ));

    // So does an answer to a read that was announced again since.
    let old = reader.begin(Instant::now());
    let _guard = reader.begin(Instant::now());
    second.deliver(&gateway);
    let read = reader.rows().snapshot(&second.tip, &schema).await;
    assert!(matches!(
        reader.finish(&old, read),
        Err(CertifiedRosterError::Unavailable)
    ));
    second.deliver(&gateway);
    reader.refresh(&second.tip, &schema).await.unwrap();
    assert_eq!(members(&membership).unwrap(), 3);
    drop(reader);
    assert!(members(&membership).is_err());
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_header_must_name_the_call_and_be_whole() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-header", CREATED));
    let schema = schema();
    let room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let elsewhere = room.moved(room.network, call_id("elsewhere"));
    let mut other_run = elsewhere.clone();
    other_run.call.id = room.call.id.clone();
    let mut unpriced = room.clone();
    unpriced.call.total_billed_gas = 1;
    let mut miscounted = room.clone();
    miscounted.call.pages = vec![0];
    for broken in [
        other_run,
        room.moved(network(9), room.call.id.clone()),
        unpriced,
        miscounted,
    ] {
        let rows = evidence(&mut chain, &schema, &broken);
        gateway.push(&rows.call);
        assert!(matches!(
            reader.refresh(&rows.tip, &schema).await,
            Err(CertifiedRosterError::Record)
        ));
    }
    // A sound header of another call under this call's key.
    let key = state_key(CALLS, &room.call.id);
    let misplaced = [(key, Some(elsewhere.call.encode()))];
    let rows = evidence_with(&mut chain, &schema, &room, &misplaced);
    gateway.push(&rows.call);
    assert!(matches!(
        reader.refresh(&rows.tip, &schema).await,
        Err(CertifiedRosterError::Record)
    ));
    // Without a row there is no call. The proof of absence says so.
    let mut absent = CertifiedKaigiMediaRoster::new(&bound, call_id("nowhere"));
    let missing = [(state_key(CALLS, &call_id("nowhere")), None)];
    let rows = evidence_with(&mut chain, &schema, &room, &missing);
    gateway.push(&rows.extra[0]);
    assert!(matches!(
        absent.refresh(&rows.tip, &schema).await,
        Err(CertifiedRosterError::Record)
    ));
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_call_is_read_only_while_it_is_open_at_ledger_time() {
    let expiry = CREATED + iroha_data_model::kaigi::KAIGI_CALL_LIFETIME_MS_V1;
    for (genesis_ms, end) in [(CREATED, true), (CREATED - 5, false), (expiry, false)] {
        let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-time", genesis_ms));
        let schema = schema();
        let mut room = private_room(&chain);
        if end {
            room.leave(&account(&key(2)));
            room.call.status = KaigiStatus::Ended;
            room.call.ended_at_ms = Some(CREATED);
        }
        let gateway = Arc::new(Gateway::default());
        let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
        let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
        let rows = evidence(&mut chain, &schema, &room);
        let now = rows.tip.header().creation_time_ms;
        assert!(end || !(CREATED..expiry).contains(&now), "block time {now}");
        gateway.push(&rows.call);
        assert!(matches!(
            reader.refresh(&rows.tip, &schema).await,
            Err(CertifiedRosterError::Media(KaigiMediaError::Inactive))
        ));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_room_without_members_needs_one_request_and_a_transparent_room_works() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-open", 10));
    let schema = schema();
    let mut room = empty_room(&key(1), KaigiPrivacyMode::Transparent)
        .moved(chain.network_id(), call_id("meeting"));
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let alone = evidence(&mut chain, &schema, &room);
    assert!(alone.pages.is_none());
    alone.deliver(&gateway);
    let view = reader.refresh(&alone.tip, &schema).await.unwrap();
    assert_eq!(view.members().len(), 1);
    room.join(account(&key(2)), Some(key(2).public_key()));
    let joined = evidence(&mut chain, &schema, &room);
    joined.deliver(&gateway);
    let view = reader.refresh(&joined.tip, &schema).await.unwrap();
    let (mut tx, mut rx) = connect(view, &key(1), &key(2));
    let frame = tx.seal(view, b"no private proof needed").unwrap();
    assert_eq!(rx.open(view, &frame).unwrap(), b"no private proof needed");
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_member_reads_its_own_deposit_and_seat_without_touching_the_view() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-deposit", 10));
    let schema = schema();
    let room = private_room(&chain);
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    let (payer, stranger) = (account(&key(2)), account(&key(5)));
    let deposit = KaigiDepositV1 {
        serial: 0,
        voucher_key: [5; 32],
        funded: Quantity::one(),
        paid: Quantity::zero(),
        claimed_ms: 0,
        metered_ms: 0,
        present_since_ms: Some(10),
        departed_at_ms: None,
    };
    let seat = KaigiSeatV1 {
        sequence: 3,
        page: Some(0),
        admission: KaigiAdmissionV1::Undecided,
    };
    let rows = [
        (
            state_key(DEPOSITS, &reader.rows.seat_key(&payer)),
            Some(deposit.encode()),
        ),
        (
            state_key(SEATS, &reader.rows.seat_key(&payer)),
            Some(seat.encode()),
        ),
        (state_key(DEPOSITS, &reader.rows.seat_key(&stranger)), None),
    ];
    let first = evidence_with(&mut chain, &schema, &room, &rows);
    first.deliver(&gateway);
    reader.refresh(&first.tip, &schema).await.unwrap();
    for row in &first.extra {
        gateway.push(row);
    }
    assert_eq!(
        reader.deposit(&first.tip, &schema, &payer).await.unwrap(),
        Some(deposit)
    );
    assert_eq!(
        reader.seat(&first.tip, &schema, &payer).await.unwrap(),
        Some(seat)
    );
    assert_eq!(
        reader
            .deposit(&first.tip, &schema, &stranger)
            .await
            .unwrap(),
        None
    );
    // The answer for one account is no answer for another.
    gateway.push(&first.extra[2]);
    assert!(matches!(
        reader.deposit(&first.tip, &schema, &payer).await,
        Err(CertifiedRosterError::Read(_) | CertifiedRosterError::Proof(_))
    ));
    assert!(reader.view().is_ok());
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[test]
fn exact_codecs_are_enforced() {
    let schema = schema();
    check_table::<KaigiId, KaigiCallV1>(&schema, CALLS).unwrap();
    assert!(matches!(
        check_table::<KaigiId, KaigiRosterPageV1>(&schema, CALLS),
        Err(CertifiedRosterError::Schema)
    ));
    assert!(matches!(
        check_table::<KaigiSeatKeyV1, KaigiCallV1>(&schema, CALLS),
        Err(CertifiedRosterError::Schema)
    ));
    assert!(matches!(
        check_table::<KaigiId, KaigiCallV1>(&schema, "world.domains"),
        Err(CertifiedRosterError::Schema)
    ));
}
