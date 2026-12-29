//! A call's members: the SDK's rooms, tickets and media over this crate's sessions.
use crate::{
    ledger::{Ledger, issuer, random_key, secret, session_config},
    local::Network,
    network::now_ms,
};
use futures::future::select_all;
use iroha::kaigi::{
    KaigiMediaError, KaigiMediaIdentity, KaigiMediaRoster, KaigiMediaView,
    room::{KaigiHeard, KaigiOutgoing, KaigiRoom},
    route::{KaigiRouteIssuer, KaigiTicketRequest},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    soranet::{Digest32, RelayId, kaigi_route::KaigiRouteClassV1 as Class},
};
use iroha_kaigi_route::client::{
    IssuedTicket, KaigiSession, RelayTarget, RouteEvent, SessionError, SessionEvent, TicketError,
    TicketRequest, TicketSource,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};

/// Index of the member who created the call.
pub(crate) const HOST: usize = 0;

/// One read of the ledger. Its clock stands still, so no key ages in these tests.
struct Roster {
    rows: KaigiMediaRoster,
    ledger_ms: u64,
}

impl Roster {
    fn read(network: &NetworkId, ledger: &Ledger) -> Arc<Self> {
        let pages = BTreeMap::from([(0, ledger.page.clone())]);
        Arc::new(Self {
            rows: KaigiMediaRoster::from_call(network, &ledger.call, &pages).expect("roster"),
            ledger_ms: ledger.call.created_at_ms,
        })
    }

    fn view(&self) -> KaigiMediaView<'_> {
        self.rows.at(self.ledger_ms)
    }
}

/// The call host's side of the channel.
struct Desk {
    host: KaigiMediaIdentity,
    issuer: Mutex<KaigiRouteIssuer>,
    roster: Mutex<Arc<Roster>>,
    hub_public_key: [u8; 32],
    /// Session IDs and holder keys, which no log may name.
    pseudonyms: Mutex<BTreeSet<Digest32>>,
}

/// A member's line to the host.
struct Line {
    desk: Arc<Desk>,
    member: KaigiMediaIdentity,
}

impl TicketSource for Line {
    async fn ticket(&self, request: TicketRequest) -> Result<IssuedTicket, TicketError> {
        let desk = &self.desk;
        let roster = Arc::clone(&desk.roster.lock().expect("roster"));
        let (view, now_ms) = (roster.view(), now_ms());
        let asked = KaigiTicketRequest::new(
            view,
            &self.member,
            request.relay_id,
            request.holder_public_key,
            request.renews,
            now_ms,
        )
        .map_err(|_| TicketError::Denied)?;
        let answer = desk
            .issuer
            .lock()
            .expect("issuer")
            .answer(view, &desk.host, asked.wire(), now_ms)
            .map_err(|_| TicketError::Denied)?;
        let (grant, ticket) = asked
            .finish(view, &desk.hub_public_key, &answer)
            .expect("the host's answer");
        desk.pseudonyms
            .lock()
            .expect("pseudonyms")
            .extend([ticket.body.session_id, request.holder_public_key]);
        Ok(IssuedTicket { grant, ticket })
    }
}

/// One member's application.
pub(crate) struct Member {
    identity: KaigiMediaIdentity,
    session: KaigiSession,
    room: KaigiRoom,
    /// The roster as this member last read it.
    roster: Arc<Roster>,
    pub(crate) relay_id: RelayId,
    pub(crate) label: u32,
    peers: BTreeSet<u32>,
    /// Times this member has entered the channel.
    joins: u32,
    pub(crate) heard: Vec<KaigiHeard>,
    pub(crate) refused: Vec<KaigiMediaError>,
    /// Why the last route ended.
    pub(crate) interruption: Option<SessionError>,
    pub(crate) end: Option<SessionError>,
}

impl Member {
    fn new(
        network: &Network,
        desk: &Arc<Desk>,
        identity: &KaigiMediaIdentity,
        relays: &[RelayTarget],
    ) -> Self {
        let session = KaigiSession::start(
            session_config(network, relays),
            Line {
                desk: Arc::clone(desk),
                member: identity.clone(),
            },
        )
        .expect("session");
        Self {
            identity: identity.clone(),
            session,
            room: KaigiRoom::new(identity.clone()),
            roster: Arc::clone(&desk.roster.lock().expect("roster")),
            relay_id: [0; 32],
            label: 0,
            peers: BTreeSet::new(),
            joins: 0,
            heard: Vec::new(),
            refused: Vec::new(),
            interruption: None,
            end: None,
        }
    }

    /// Pass one event to the room, and what the room answers to the session.
    async fn handle(&mut self, event: SessionEvent, wires: &mut BTreeSet<Vec<u8>>) {
        let roster = Arc::clone(&self.roster);
        let view = roster.view();
        match event {
            SessionEvent::Joined {
                relay_id,
                label,
                peers,
            } => {
                self.room.joined(view, label, &peers).expect("a seat");
                self.relay_id = relay_id;
                self.label = label;
                self.peers = peers.into_iter().collect();
                self.joins += 1;
            }
            SessionEvent::Route(RouteEvent::PeerJoined(label)) => {
                self.room.peer_joined(view, label).expect("a seat");
                self.peers.insert(label);
            }
            SessionEvent::Route(RouteEvent::PeerLeft(label)) => {
                self.room.peer_left(label);
                self.peers.remove(&label);
            }
            SessionEvent::Route(RouteEvent::Payload { from, payload, .. }) => {
                match self.room.receive(view, from, &payload) {
                    Ok(heard) => self.heard.extend(heard),
                    Err(error) => self.refused.push(error),
                }
            }
            SessionEvent::Interrupted { error, .. } => self.interruption = Some(error),
            SessionEvent::Ended(error) => self.end = Some(error),
            other => panic!("unexpected {other:?}"),
        }
        self.flush(wires).await;
    }

    async fn flush(&mut self, wires: &mut BTreeSet<Vec<u8>>) {
        while let Some(KaigiOutgoing { to, media, payload }) = self.room.next_outgoing() {
            wires.insert(payload.clone());
            let class = if media { Class::Media } else { Class::Control };
            // A route that has just ended loses the payload, and the room starts over on the next.
            let _ = self.session.send(class, to, payload).await;
        }
    }

    /// Whether `listener` can open and will get what this member says next.
    fn reaches(&self, listener: &Self) -> bool {
        let owner = listener.identity.owner();
        self.room.present().any(|present| present == owner)
            && self
                .room
                .listeners(self.roster.view())
                .expect("a seat")
                .contains(owner)
            && listener
                .room
                .speakers(listener.roster.view())
                .any(|speaker| speaker == self.identity.owner())
    }
}

/// A call over the network. The first member is its host.
pub(crate) struct Call {
    network: NetworkId,
    ledger: Ledger,
    desk: Arc<Desk>,
    pub(crate) members: Vec<Member>,
    /// What the rooms handed over for transport.
    wires: BTreeSet<Vec<u8>>,
    secrets: Vec<Vec<u8>>,
    accounts: Vec<Vec<u8>>,
}

impl Call {
    /// Bring one member for every list of relays into the channel.
    pub(crate) async fn open(network: &Network, relays: &[&[RelayTarget]]) -> Self {
        let keys: Vec<_> = relays.iter().map(|_| random_key()).collect();
        let identities: Vec<_> = keys
            .iter()
            .map(|key| {
                let owner = AccountId::new(random_key().public_key().clone());
                KaigiMediaIdentity::new(owner, key.clone())
            })
            .collect();
        let network_id =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([1; 32])));
        let mut ledger = Ledger::new(&network_id, now_ms(), &identities[HOST]);
        for member in &identities[HOST + 1..] {
            ledger.join(member);
        }
        let (issuer, route_key) = issuer(network);
        let secrets = keys.iter().map(secret).chain([route_key]).collect();
        let desk = Arc::new(Desk {
            host: identities[HOST].clone(),
            issuer: Mutex::new(issuer),
            roster: Mutex::new(Roster::read(&network_id, &ledger)),
            hub_public_key: *network.identity.public_key(),
            pseudonyms: Mutex::default(),
        });
        let members: Vec<_> = identities
            .iter()
            .zip(relays)
            .map(|(identity, relays)| Member::new(network, &desk, identity, relays))
            .collect();
        let everyone: Vec<_> = (0..members.len()).collect();
        let mut call = Self {
            network: network_id,
            ledger,
            desk,
            members,
            wires: BTreeSet::new(),
            secrets,
            accounts: identities
                .iter()
                .map(|identity| identity.owner().id_bytes().as_bytes().to_vec())
                .collect(),
        };
        call.returned(&everyone).await;
        call
    }

    /// Carry events between sessions and rooms until `done`. Nothing takes this long on success.
    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool + Send + Sync) {
        let carried = async {
            while !done(self) {
                let next = self
                    .members
                    .iter()
                    .enumerate()
                    .filter(|(_, member)| member.end.is_none())
                    .map(|(index, member)| {
                        Box::pin(async move { (index, member.session.recv().await) })
                    });
                let ((index, event), ..) = select_all(next).await;
                let event = event.expect("a session that has not ended");
                self.members[index].handle(event, &mut self.wires).await;
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(120), carried).await;
        assert!(in_time.is_ok(), "still waiting for {what}");
    }

    fn present(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|member| member.end.is_none())
    }

    /// Whether every member who is present knows exactly the others.
    fn assembled(&self) -> bool {
        self.present().all(|member| {
            let others = self.present().map(|other| other.label);
            member.peers == others.filter(|label| *label != member.label).collect()
        })
    }

    /// Wait until these members have entered the channel once more and everybody knows it.
    ///
    /// Events wait in their queues between two calls, so what the test did before is still ahead.
    pub(crate) async fn returned(&mut self, members: &[usize]) {
        let joins: Vec<_> = members
            .iter()
            .map(|index| (*index, self.members[*index].joins))
            .collect();
        self.until("members to enter the channel", |call| {
            joins
                .iter()
                .all(|(index, joins)| call.members[*index].joins > *joins)
                && call.assembled()
        })
        .await;
    }

    pub(crate) fn labels(&self) -> Vec<u32> {
        self.members.iter().map(|member| member.label).collect()
    }

    pub(crate) async fn start_speaking(&mut self, speaker: usize) {
        let member = &mut self.members[speaker];
        let roster = Arc::clone(&member.roster);
        member
            .room
            .start_speaking(roster.view())
            .expect("a seat with a media key");
        member.flush(&mut self.wires).await;
    }

    /// Say something once. Everyone else who is present must hear exactly that.
    pub(crate) async fn speak(&mut self, speaker: usize, media: &[u8]) {
        self.until("everyone to have the speaker's key", |call| {
            call.assembled()
                && call.present().all(|listener| {
                    let speaker = &call.members[speaker];
                    listener.label == speaker.label || speaker.reaches(listener)
                })
        })
        .await;
        for member in &mut self.members {
            member.heard.clear();
        }
        let member = &mut self.members[speaker];
        let (roster, label) = (Arc::clone(&member.roster), member.label);
        member
            .room
            .speak(roster.view(), media)
            .expect("a sealed frame");
        member.flush(&mut self.wires).await;
        self.until("everyone to hear the speaker", |call| {
            call.present()
                .all(|listener| listener.label == label || !listener.heard.is_empty())
        })
        .await;
        let heard = KaigiHeard {
            speaker: self.members[speaker].identity.owner().clone(),
            media: media.to_vec(),
        };
        for (index, member) in self.members.iter().enumerate() {
            if index == speaker || member.end.is_some() {
                assert!(member.heard.is_empty());
            } else {
                assert_eq!(member.heard, [heard.clone()]);
            }
        }
        // A long run of one byte is found by any part of it.
        self.secrets.push(media[..media.len().min(48)].to_vec());
    }

    /// Take a member's seat away on the ledger, and let the host end its session.
    ///
    /// The member's own application does not co-operate: it goes on with the roster it has, and its
    /// session asks for another ticket.
    pub(crate) async fn evict(&mut self, evicted: usize) {
        self.ledger.remove(self.members[evicted].identity.owner());
        let roster = Roster::read(&self.network, &self.ledger);
        *self.desk.roster.lock().expect("roster") = Arc::clone(&roster);
        for (index, member) in self.members.iter_mut().enumerate() {
            if index != evicted {
                member.roster = Arc::clone(&roster);
                member.room.update(roster.view()).expect("a seat");
                member.flush(&mut self.wires).await;
            }
        }
        let revocation = self
            .desk
            .issuer
            .lock()
            .expect("issuer")
            .update(roster.view(), now_ms())
            .expect("a signature")
            .expect("a session to end")
            .clone();
        self.members[HOST]
            .session
            .revoke(revocation)
            .await
            .expect("an open route");
        self.until("the eviction", |call| {
            call.members[evicted].end.is_some() && call.assembled()
        })
        .await;
    }

    /// Everyone leaves. Returns what must not have reached a relay or the hub.
    pub(crate) async fn close(self) -> Secrets {
        for member in self.members {
            tokio::time::timeout(Duration::from_secs(120), member.session.close())
                .await
                .expect("an orderly end");
        }
        let pseudonyms = self.desk.pseudonyms.lock().expect("pseudonyms").clone();
        Secrets {
            wires: self.wires,
            secrets: self.secrets,
            accounts: self.accounts,
            pseudonyms,
        }
    }
}

/// What the members said and hold.
pub(crate) struct Secrets {
    wires: BTreeSet<Vec<u8>>,
    /// Private keys and spoken media.
    secrets: Vec<Vec<u8>>,
    accounts: Vec<Vec<u8>>,
    pseudonyms: BTreeSet<Digest32>,
}

impl Secrets {
    /// Check everything a relay or the hub was sent, stored or logged.
    pub(crate) fn assert_absent(&self, network: &Network) {
        // Payloads are exactly what the rooms sealed. Nothing added a key or cleartext to them.
        let payloads = network.payloads();
        assert!(!payloads.is_empty());
        for payload in &payloads {
            assert!(self.wires.contains(payload), "an unknown payload");
        }

        assert_unnamed(network, self.secrets.iter().chain(&self.accounts));

        // Session IDs and holder keys pass through both, but nobody writes them down as text.
        let records = network
            .files()
            .into_iter()
            .filter(|(path, _)| path.to_string_lossy().contains("compliance.log"))
            .map(|(path, contents)| (path.display().to_string(), contents))
            .chain([("the log".to_owned(), Network::log())]);
        for (place, contents) in records {
            for pseudonym in &self.pseudonyms {
                assert!(!names(&contents, pseudonym), "a pseudonym in {place}");
            }
        }
    }
}

/// Check that no relay and no hub was sent, stored or logged any of these.
pub(crate) fn assert_unnamed<'a>(
    network: &Network,
    secrets: impl IntoIterator<Item = &'a Vec<u8>>,
) {
    let log = Network::log();
    assert!(!log.is_empty(), "the log was not captured");
    let messages = network.messages();
    assert!(!messages.is_empty(), "the messages were not captured");
    let handled: Vec<_> = network
        .files()
        .into_iter()
        .map(|(path, contents)| (path.display().to_string(), contents))
        .chain([("the log".to_owned(), log)])
        .chain(
            messages
                .into_iter()
                .map(|message| ("a hub message".to_owned(), message)),
        )
        .collect();
    for secret in secrets {
        for (place, contents) in &handled {
            assert!(!names(contents, secret), "a secret in {place}");
        }
    }
}

/// Whether `contents` hold these bytes, as they are or as hexadecimal text.
fn names(contents: &[u8], bytes: &[u8]) -> bool {
    let holds = |needle: &[u8]| {
        contents
            .windows(needle.len())
            .any(|window| window == needle)
    };
    holds(bytes) || holds(hex::encode(bytes).as_bytes())
}
