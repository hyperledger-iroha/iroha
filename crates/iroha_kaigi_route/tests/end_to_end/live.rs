//! Whole calls: the SDK's [`KaigiLive`] over its own relay channel, with certified rosters.
use crate::{
    call::HOST,
    ledger::{Ledger, issuer, random_key, secret, session_config},
    local::Network,
    node::{Block, Node},
};
use futures::future::select_all;
use iroha::kaigi::{
    KaigiMediaIdentity,
    certified::{CertifiedKaigiMediaRoster, CertifiedRosterError},
    live::{KaigiChannel as _, KaigiChannelEvent, KaigiLive, KaigiLiveEnd, KaigiLiveEvent},
    room::KaigiHeard,
    soranet::{KaigiRelayChannel, KaigiRouteDesk},
};
use iroha_data_model::{account::AccountId, soranet::kaigi_route::KaigiRouteCloseV1 as Close};
use iroha_kaigi_route::client::{RelayTarget, RouteError, SessionError, TicketError};
use std::{sync::Arc, time::Duration};
use tokio::time::MissedTickBehavior;

type Event = KaigiLiveEvent<SessionError>;

/// One member's application.
struct Party {
    live: KaigiLive<KaigiRelayChannel>,
    owner: AccountId,
    /// Everything the application was told, in order.
    events: Vec<Event>,
    /// Whether the ledger still has this member.
    seated: bool,
}

impl Party {
    fn follow(&mut self, block: &Block) {
        self.live
            .follow(Arc::clone(&block.block), Arc::clone(&block.schema));
    }

    fn entered(&self) -> usize {
        self.count(|event| matches!(event, KaigiLiveEvent::Connected))
    }

    fn count(&self, kind: impl Fn(&Event) -> bool) -> usize {
        self.events.iter().filter(|event| kind(event)).count()
    }

    fn heard(&self) -> impl Iterator<Item = &KaigiHeard> {
        self.events.iter().filter_map(|event| match event {
            KaigiLiveEvent::Heard(heard) => Some(heard),
            _ => None,
        })
    }

    /// Whether the application knows that the call has ended.
    fn over(&self) -> bool {
        matches!(
            self.events.last(),
            Some(KaigiLiveEvent::Ended(KaigiLiveEnd::Over))
        )
    }

    fn members(&self) -> usize {
        self.live.view().map_or(0, |view| view.members().len())
    }

    /// What this member was told since the hub ended its session, if it did.
    fn since_revoked(&self) -> Option<&[Event]> {
        let revoked = self.events.iter().position(|event| {
            matches!(
                event,
                KaigiLiveEvent::Interrupted(SessionError::Route(
                    RouteError::Closed(Close::Revoked) | RouteError::HubClosed(Close::Revoked)
                ))
            )
        })?;
        Some(&self.events[revoked + 1..])
    }
}

/// A call over the network. The first member is its host.
pub(crate) struct LiveCall {
    node: Node,
    ledger: Ledger,
    desk: Arc<KaigiRouteDesk>,
    parties: Vec<Party>,
    said: Vec<KaigiHeard>,
    /// Private keys, spoken media and account IDs.
    secrets: Vec<Vec<u8>>,
}

impl LiveCall {
    /// Bring the host and one member for every further list of relays into the channel.
    pub(crate) async fn start(network: &Network, name: &str, relays: &[&[RelayTarget]]) -> Self {
        let (account, media) = (random_key(), random_key());
        let owner = AccountId::new(account.public_key().clone());
        let identity = KaigiMediaIdentity::new(owner.clone(), media.clone());
        let mut node = Node::start(name);
        let ledger = Ledger::new(&node.network_id(), node.created_at_ms, &identity);
        let block = node.certify(&ledger);
        let mut reader =
            CertifiedKaigiMediaRoster::new(&node.client(&account), ledger.call.id.clone());
        reader
            .refresh(&block.block, &block.schema)
            .await
            .expect("a certified roster");
        let (issuer, route_key) = issuer(network);
        let desk = Arc::new(KaigiRouteDesk::new(
            reader.membership(),
            identity.clone(),
            issuer,
        ));
        let config = session_config(network, relays[HOST]);
        let channel = KaigiRelayChannel::host(config, Arc::clone(&desk)).expect("channel");
        let secrets = vec![
            secret(&account),
            secret(&media),
            route_key,
            owner.id_bytes().as_bytes().to_vec(),
        ];
        let mut call = Self {
            node,
            ledger,
            desk,
            parties: vec![Party {
                live: KaigiLive::new(reader, identity, channel),
                owner,
                events: Vec::new(),
                seated: true,
            }],
            said: Vec::new(),
            secrets,
        };
        call.enters(HOST).await;
        for relays in &relays[HOST + 1..] {
            call.admit(network, relays).await;
        }
        call
    }

    /// Give a new member a seat, and bring it into the channel. Returns its index.
    pub(crate) async fn admit(&mut self, network: &Network, relays: &[RelayTarget]) -> usize {
        let (account, media) = (random_key(), random_key());
        let owner = AccountId::new(account.public_key().clone());
        let identity = KaigiMediaIdentity::new(owner.clone(), media.clone());
        self.ledger.join(&identity);
        let block = self.next_block().await;
        // The join is certified, so this member can ask the host for a ticket.
        let client = self.node.client(&account);
        let mut reader = CertifiedKaigiMediaRoster::new(&client, self.ledger.call.id.clone());
        reader
            .refresh(&block.block, &block.schema)
            .await
            .expect("a certified roster");
        let channel = KaigiRelayChannel::member(
            session_config(network, relays),
            reader.membership(),
            identity.clone(),
            Arc::clone(&self.desk),
        )
        .expect("channel");
        self.secrets.extend([
            secret(&account),
            secret(&media),
            owner.id_bytes().as_bytes().to_vec(),
        ]);
        self.parties.push(Party {
            live: KaigiLive::new(reader, identity, channel),
            owner,
            events: Vec::new(),
            seated: true,
        });
        let newcomer = self.parties.len() - 1;
        self.enters(newcomer).await;
        newcomer
    }

    /// Certify the ledger as it is. Every member with a seat follows, and reads the new roster.
    async fn next_block(&mut self) -> Block {
        let block = self.node.certify(&self.ledger);
        let members = self.ledger.page.seats.len() + 1;
        for party in self.parties.iter_mut().filter(|party| party.seated) {
            party.follow(&block);
        }
        self.run("the new roster", None, |parties| {
            seated(parties).all(|party| party.members() == members)
        })
        .await;
        block
    }

    /// Run every member's application until `done`, which can only change with an event.
    ///
    /// Each event of one member drops the futures of all others, as an application does that waits
    /// for several things at once. A speaker repeats its frame like a microphone, because a
    /// listener without the key loses the first ones.
    async fn run(
        &mut self,
        what: &str,
        speaker: Option<(usize, &[u8])>,
        done: impl Fn(&[Party]) -> bool + Send + Sync,
    ) {
        let ended = self.ledger.call.ended_at_ms.is_some();
        let mut microphone = tokio::time::interval(Duration::from_millis(50));
        microphone.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let running = async {
            while !done(&self.parties) {
                let parties = &mut self.parties;
                let next = async {
                    let going_on = parties.iter_mut().enumerate();
                    let next = going_on
                        .filter(|(_, party)| !party.over())
                        .map(|(index, party)| {
                            Box::pin(async move { (index, party.live.next().await) })
                        });
                    let (first, ..) = select_all(next).await;
                    first
                };
                tokio::select! {
                    (index, event) = next => {
                        let event = event.expect("a call that goes on");
                        let goes_on = match &event {
                            KaigiLiveEvent::Ended(end) => {
                                ended && matches!(end, KaigiLiveEnd::Over)
                            }
                            _ => true,
                        };
                        assert!(goes_on, "member {index}: {event:?}");
                        self.parties[index].events.push(event);
                    }
                    _ = microphone.tick(), if speaker.is_some() => {
                        let (index, media) = speaker.expect("a speaker");
                        self.parties[index].live.speak(media).expect("a certified seat");
                    }
                }
            }
        };
        in_time(what, running).await;
    }

    async fn enters(&mut self, member: usize) {
        self.run("a member to enter", None, |parties| {
            parties[member].entered() > 0
        })
        .await;
    }

    pub(crate) fn start_speaking(&mut self, speaker: usize) {
        let live = &mut self.parties[speaker].live;
        live.start_speaking().expect("a certified seat");
    }

    /// Say something until every other member with a seat has heard exactly that.
    pub(crate) async fn say(&mut self, speaker: usize, media: &[u8]) {
        let heard = KaigiHeard {
            speaker: self.parties[speaker].owner.clone(),
            media: media.to_vec(),
        };
        assert!(!self.said.contains(&heard), "each sentence is new");
        self.said.push(heard.clone());
        self.secrets.push(media.to_vec());
        self.run(
            "everyone to hear the speaker",
            Some((speaker, media)),
            |parties| {
                seated(parties).all(|party| {
                    party.owner == heard.speaker || party.heard().any(|other| *other == heard)
                })
            },
        )
        .await;
    }

    /// Take a member's seat away. Its own application does not learn of it, and goes on.
    pub(crate) async fn evict(&mut self, member: usize) {
        self.ledger.remove(&self.parties[member].owner);
        self.parties[member].seated = false;
        self.next_block().await;
        // The host's channel passes the revocation on, and nobody else has to act.
        self.run("the end of the evicted member's session", None, |parties| {
            parties[member].since_revoked().is_some_and(|since| {
                since.iter().any(|event| {
                    matches!(
                        event,
                        KaigiLiveEvent::Interrupted(SessionError::Ticket(TicketError::Unavailable))
                    )
                })
            })
        })
        .await;
    }

    /// The evicted member hears nothing after its session ended, and the node refuses its reads.
    pub(crate) async fn stays_out(&mut self, member: usize) {
        let block = self.next_block().await;
        self.parties[member].follow(&block);
        self.run("the node's refusal", None, |parties| {
            parties[member].count(|event| {
                matches!(
                    event,
                    KaigiLiveEvent::Unverified(CertifiedRosterError::Read(error))
                        if error.http_status() == Some(403)
                )
            }) > 0
        })
        .await;
        let since = self.parties[member].since_revoked().expect("a revocation");
        assert!(
            !since
                .iter()
                .any(|event| matches!(event, KaigiLiveEvent::Heard(_) | KaigiLiveEvent::Connected)),
            "{since:?}"
        );
    }

    /// How often each member has entered the channel.
    pub(crate) fn entries(&self) -> Vec<usize> {
        self.parties.iter().map(Party::entered).collect()
    }

    /// Wait until `members` have entered the channel once more than in `before`.
    pub(crate) async fn returned(&mut self, members: &[usize], before: &[usize]) {
        self.run("members to return", None, |parties| {
            members
                .iter()
                .all(|member| parties[*member].entered() > before[*member])
        })
        .await;
    }

    /// The host ends the call, first on the ledger and then in the channel. Returns what must not
    /// have reached a relay or the hub.
    pub(crate) async fn end(mut self, network: &Network) -> Vec<Vec<u8>> {
        self.ledger.end();
        let block = self.node.certify(&self.ledger);
        for party in self.parties.iter_mut().filter(|party| party.seated) {
            party.follow(&block);
        }
        self.run("the end of the call", None, |parties| {
            seated(parties).all(Party::over)
        })
        .await;
        for heard in self.parties.iter().flat_map(Party::heard) {
            assert!(self.said.contains(heard), "nobody said {heard:?}");
        }

        let mut channels = self
            .parties
            .into_iter()
            .map(|party| (party.seated, party.live.into_channel()));
        let (_, host) = channels.next().expect("the host");
        // The other applications keep their sessions, so only the hub can end them.
        let channels: Vec<_> = channels.collect();
        in_time("the host to end the call", host.end_call()).await;
        for (_, channel) in channels.iter().filter(|(seated, _)| *seated) {
            in_time("the hub to end a session", revoked(channel)).await;
        }
        in_time("an empty hub", network.hub_is_empty()).await;
        for (_, channel) in channels {
            in_time("an orderly end", channel.close()).await;
        }
        self.secrets
    }
}

/// Wait far longer than any of this takes.
async fn in_time<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(180), work)
        .await
        .unwrap_or_else(|_| panic!("still waiting for {what}"))
}

/// Follow a channel until its session ends. The reason must be a revocation, not the ticket's end.
async fn revoked(channel: &KaigiRelayChannel) {
    loop {
        match channel.recv().await.expect("a session that goes on") {
            KaigiChannelEvent::Interrupted(error) => {
                assert!(
                    matches!(
                        error,
                        SessionError::Route(
                            RouteError::Closed(Close::Revoked)
                                | RouteError::HubClosed(Close::Revoked)
                        )
                    ),
                    "{error:?}"
                );
                return;
            }
            KaigiChannelEvent::Ended(error) => panic!("the session ended: {error}"),
            _ => {}
        }
    }
}

fn seated(parties: &[Party]) -> impl Iterator<Item = &Party> {
    parties.iter().filter(|party| party.seated)
}
