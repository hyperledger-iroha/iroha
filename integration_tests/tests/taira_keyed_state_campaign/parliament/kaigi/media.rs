//! Certified SDK rooms over out-of-process SoraNet relays and the Kaigi operator hub.
//!
//! Only credential requests go straight to the host's desk. All room messages, including
//! every pairwise handshake and group key, go through the SDK's authenticated transport.
use std::{collections::BTreeSet, sync::Arc, time::Duration};

use eyre::{Result, WrapErr as _, bail, ensure, eyre};
use futures::future::select_all;
use iroha::kaigi::{
    KaigiMediaError, KaigiMediaIdentity,
    certified::{CertifiedRosterError, KaigiMembership},
    live::{KaigiChannel as _, KaigiChannelEvent as Event},
    room::{KaigiHeard, KaigiRoom},
    route::KaigiTicketRequest,
    soranet::{KaigiRelayChannel, KaigiRouteDesk, RouteError, SessionError, TicketError},
};
use iroha_data_model::{
    account::AccountId,
    soranet::RelayId,
    soranet::kaigi_route::{
        KaigiHubOpenV1, KaigiRouteCloseV1 as Close, KaigiRouteRecordKindV1 as Kind,
        route_public_key,
    },
};
use tokio::time::{MissedTickBehavior, timeout};

use super::Member;
pub(super) use disclosure::validators;
use network::JoinedRoute;
use processes::Processes;
pub(super) use processes::{Profile, Programs};

// The process campaign and the in-process tests use the same authority, TLS tap,
// issuer and ticket parameters. Only the short control uses the fixture ledger and node.
#[path = "disclosure.rs"]
mod disclosure;
#[path = "../../../../../crates/iroha_kaigi_route/tests/end_to_end/ledger.rs"]
mod ledger;
#[path = "../../../../../crates/iroha_kaigi_route/tests/end_to_end/network.rs"]
mod network;
#[path = "../../../../../crates/iroha_kaigi_route/tests/end_to_end/node.rs"]
mod node;
#[path = "processes.rs"]
mod processes;

const WAIT: Duration = Duration::from_secs(120);
const HOST: usize = 0;

/// A handle into the reader's current authenticated cut, never a copy of the ledger.
pub(super) struct Seat {
    identity: KaigiMediaIdentity,
    membership: KaigiMembership,
}

impl From<&Member> for Seat {
    fn from(member: &Member) -> Self {
        Self {
            identity: member.identity.clone(),
            membership: member.reader.membership(),
        }
    }
}

struct Party {
    seat: Seat,
    room: KaigiRoom,
    channel: KaigiRelayChannel,
    label: Option<u32>,
    shutdown: HubShutdown,
    peers: BTreeSet<u32>,
    heard: Vec<KaigiHeard>,
}

/// Remember which joined session authenticated a graceful hub shutdown. A failed
/// reconnect has no session label and cannot supply or erase this evidence.
#[derive(Clone, Copy, Default)]
struct HubShutdown(Option<u32>);

impl HubShutdown {
    fn observe(&mut self, label: Option<u32>, error: &SessionError) {
        if let (Some(label), SessionError::Route(RouteError::HubClosed(Close::Unavailable))) =
            (label, error)
        {
            self.0 = Some(label);
        }
    }

    fn verified(self, label: Option<u32>) -> bool {
        self.0.is_some() && self.0 == label
    }
}

#[test]
fn only_a_verified_hub_shutdown_counts() {
    let mut shutdown = HubShutdown::default();
    let signed = SessionError::Route(RouteError::HubClosed(Close::Unavailable));
    let local = SessionError::Route(RouteError::Closed(Close::Unavailable));
    let revoked = SessionError::Route(RouteError::HubClosed(Close::Revoked));
    shutdown.observe(None, &signed);
    shutdown.observe(Some(7), &local);
    shutdown.observe(Some(7), &revoked);
    assert!(!shutdown.verified(None));
    assert!(!shutdown.verified(Some(7)));
    shutdown.observe(Some(7), &signed);
    shutdown.observe(None, &local);
    assert!(shutdown.verified(Some(7)));
    assert!(!shutdown.verified(Some(8)));
}

/// A sealed payload handed to the SDK transport. A broadcast also records how many
/// listeners must receive the identical bytes at the tap.
struct Sent {
    from: u32,
    listeners: Option<usize>,
    payload: Vec<u8>,
}

impl Party {
    fn connect(
        services: &Processes,
        desk: &Arc<KaigiRouteDesk>,
        seat: Seat,
        index: usize,
    ) -> Result<Self> {
        let relays = services.relays(index == 2)?;
        let config = ledger::session_config(&services.fixture, &relays);
        let channel = if index == HOST {
            KaigiRelayChannel::host(config, Arc::clone(desk))?
        } else {
            KaigiRelayChannel::member(
                config,
                seat.membership.clone(),
                seat.identity.clone(),
                Arc::clone(desk),
            )?
        };
        Ok(Self {
            room: KaigiRoom::new(seat.identity.clone()),
            channel,
            seat,
            label: None,
            shutdown: HubShutdown::default(),
            peers: BTreeSet::new(),
            heard: Vec::new(),
        })
    }

    fn owner(&self) -> &AccountId {
        self.seat.identity.owner()
    }

    fn ready(&self, parties: &[Party]) -> Result<bool> {
        let owner = self.owner();
        self.seat.membership.with(|view| {
            let listeners = self.room.listeners(view)?;
            Ok(self.label.is_some()
                && self.peers.len() == parties.len() - 1
                && parties.iter().all(|other| {
                    other.owner() == owner
                        || (other.label.is_some_and(|label| self.peers.contains(&label))
                            && self.room.present().any(|peer| peer == other.owner())
                            && listeners.contains(other.owner())
                            && self
                                .room
                                .speakers(view)
                                .any(|speaker| speaker == other.owner()))
                }))
        })?
    }

    /// Handle a real transport event with this member's own view.
    fn event(&mut self, event: Event<SessionError>, wire: &[Sent]) -> Result<()> {
        self.seat.membership.with(|view| -> Result<()> {
            match event {
                Event::Joined { label, peers } => {
                    self.room.joined(view, label, &peers)?;
                    self.label = Some(label);
                    self.peers = peers.into_iter().collect();
                }
                Event::PeerJoined(label) => {
                    self.room.peer_joined(view, label)?;
                    self.peers.insert(label);
                }
                Event::PeerLeft(label) => {
                    self.room.peer_left(label);
                    self.peers.remove(&label);
                }
                Event::Payload { from, payload } => {
                    match self.room.receive(view, from, &payload) {
                        // A slow or interrupted certified read may have ended our old keys.
                        // Another member can still have a key package for that link in flight.
                        // Discard only that SDK control. A media rejection always fails the test.
                        Err(KaigiMediaError::Rekey)
                            if wire.iter().any(|sent| {
                                sent.from == from
                                    && sent.listeners.is_none()
                                    && sent.payload == payload
                            }) =>
                        {
                            eprintln!("KAIGI_MEDIA stale_control_rejected=1");
                        }
                        result => self.heard.extend(result?),
                    }
                }
                Event::Interrupted(error) => {
                    self.shutdown.observe(self.label.take(), &error);
                    self.peers.clear();
                    eprintln!("KAIGI_TRANSPORT interrupted={error}");
                }
                Event::Ended(error) => bail!("a certified seat lost its session: {error}"),
            }
            Ok(())
        })?
    }

    async fn flush(&mut self, listeners: usize, wire: &mut Vec<Sent>) -> Result<()> {
        while let Some(message) = self.room.next_outgoing() {
            if let Some(from) = self.label {
                timeout(WAIT, self.channel.send(&message)).await?;
                wire.push(Sent {
                    from,
                    listeners: message.media.then_some(listeners),
                    payload: message.payload,
                });
            }
        }
        Ok(())
    }

    /// Neither a timeout nor a generic interruption proves revocation.
    async fn revoked(&self, expect_retry: bool) -> Result<()> {
        timeout(WAIT, async {
            let mut revoked = false;
            loop {
                match self.channel.recv().await {
                    Some(Event::Interrupted(SessionError::Route(
                        RouteError::Closed(Close::Revoked) | RouteError::HubClosed(Close::Revoked),
                    ))) if !revoked => {
                        revoked = true;
                        if !expect_retry {
                            return Ok(());
                        }
                    }
                    Some(Event::Interrupted(SessionError::Ticket(TicketError::Unavailable)))
                        if revoked =>
                    {
                        return Ok(());
                    }
                    Some(Event::PeerLeft(_)) => {}
                    Some(Event::Payload { .. }) if !revoked => {}
                    Some(Event::Interrupted(error)) => {
                        bail!("expected explicit revocation, got {error}")
                    }
                    _ => bail!("a session rejoined or ended without the expected revocation"),
                }
            }
        })
        .await
        .wrap_err("waiting for signed roster revocation to reach the route")?
    }
}

pub(super) struct Media {
    parties: Vec<Party>,
    desk: Arc<KaigiRouteDesk>,
    wire: Vec<Sent>,
    secrets: Vec<Vec<u8>>,
    serial: u64,
    services: Processes,
}

/// Use the actual joined labels. An admission retry can rotate a seat to its
/// second choice before the first exchange. Renewing a ticket is not a join.
fn joined_paths(labels: [u32; 3], joins: &[JoinedRoute]) -> Result<[&JoinedRoute; 3]> {
    ensure!(
        BTreeSet::from(labels).len() == 3,
        "duplicate live session label"
    );
    let find = |label| -> Result<_> {
        let mut routes = joins.iter().filter(|route| route.label == label);
        let joined = routes
            .next()
            .ok_or_else(|| eyre!("live label has no observed open and join"))?;
        ensure!(routes.next().is_none(), "ambiguous session label");
        Ok(joined)
    };
    Ok([find(labels[0])?, find(labels[1])?, find(labels[2])?])
}

/// Stop the exit carrying two live seats and require traffic on both exits.
fn relay_split(paths: [&JoinedRoute; 3], relays: [RelayId; 2]) -> Result<(usize, [usize; 2])> {
    ensure!(relays[0] != relays[1], "duplicate exit identity");
    let mut seats = [Vec::new(), Vec::new()];
    for (seat, path) in paths.iter().enumerate() {
        let index = relays
            .iter()
            .position(|relay| *relay == path.relay_id)
            .ok_or_else(|| eyre!("unrecognized live relay"))?;
        seats[index].push(seat);
    }
    for (index, members) in seats.iter().enumerate() {
        if let [first, second] = members.as_slice() {
            return Ok((index, [*first, *second]));
        }
    }
    bail!("both relays must carry live sessions before failover")
}

#[test]
fn failover_uses_current_joins_even_after_a_route_retry() -> Result<()> {
    let exits = [[1; 32], [2; 32]];
    let joined = |label, exit: usize, opened_at| JoinedRoute {
        label,
        relay_id: exits[exit],
        opened_at,
    };
    // The host retried through the guest's exit. The guest later left and rejoined.
    let joins = [
        joined(6, 0, 0),
        joined(7, 1, 2),
        joined(8, 0, 4),
        joined(9, 1, 6),
    ];
    let paths = joined_paths([7, 8, 9], &joins)?;
    assert_eq!(relay_split(paths, exits)?, (1, [0, 2]));
    assert_eq!(
        relay_split(joined_paths([6, 8, 9], &joins)?, exits)?,
        (0, [0, 1])
    );
    assert!(joined_paths([7, 7, 8], &joins).is_err());
    assert!(joined_paths([7, 8, 10], &joins).is_err());
    let mut ambiguous = joins.to_vec();
    ambiguous.push(joined(7, 0, 8));
    assert!(joined_paths([7, 8, 9], &ambiguous).is_err());
    assert!(relay_split(paths, [[1; 32], [3; 32]]).is_err());
    let single = [joined(10, 0, 8), joined(11, 0, 10), joined(12, 0, 12)];
    assert!(relay_split(joined_paths([10, 11, 12], &single)?, exits).is_err());
    Ok(())
}

impl Media {
    pub(super) async fn open(programs: &Programs, seats: [Seat; 3]) -> Result<Self> {
        let services = Processes::start(programs).await?;
        let (issuer, key) = ledger::issuer(&services.fixture);
        let desk = Arc::new(KaigiRouteDesk::new(
            seats[HOST].membership.clone(),
            seats[HOST].identity.clone(),
            issuer,
        ));
        let mut secrets = vec![key];
        let parties = seats
            .into_iter()
            .enumerate()
            .map(|(index, seat)| {
                secrets.push(seat.identity.owner().id_bytes().as_bytes().to_vec());
                Party::connect(&services, &desk, seat, index)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut media = Self {
            parties,
            desk,
            wire: Vec::new(),
            secrets,
            serial: 0,
            services,
        };
        media.exchange(3).await?;
        // The SDK rejects a signed profile mismatch. Its room events expose no packet
        // timing, so report the requested setting only after authenticated delivery.
        eprintln!(
            "KAIGI_MEDIA requested_strict={} authenticated_members={}",
            u8::from(matches!(media.services.profile, Profile::Strict)),
            media.parties.len()
        );
        Ok(media)
    }

    /// No assumptions about order of arrival. Keep the SDK's handshake timers running.
    async fn until(
        &mut self,
        what: &str,
        done: impl Fn(&[Party]) -> Result<bool> + Send + Sync,
    ) -> Result<()> {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let listeners = self.parties.len() - 1;
        timeout(WAIT, async {
            while !done(&self.parties)? {
                let next = async {
                    select_all(self.parties.iter().enumerate().map(|(index, party)| {
                        Box::pin(async move { (index, party.channel.recv().await) })
                    }))
                    .await
                    .0
                };
                tokio::select! {
                    (index, event) = next => {
                        let party = &mut self.parties[index];
                        party.event(event.ok_or_else(|| eyre!("media channel ended"))?, &self.wire)?;
                        party.flush(listeners, &mut self.wire).await?;
                    }
                    _ = tick.tick() => {
                        for party in &mut self.parties {
                            if party.label.is_some() {
                                party.seat.membership.with(|view| party.room.update(view))??;
                                party.flush(listeners, &mut self.wire).await?;
                            }
                        }
                    }
                }
            }
            Ok::<_, eyre::Report>(())
        })
        .await
        .wrap_err_with(|| format!("waiting for {what}"))?
    }

    /// Establish all directed links, then queue the speakers' frames before awaiting any
    /// delivery. Every listener must authenticate each other speaker exactly once.
    async fn exchange(&mut self, speakers: usize) -> Result<()> {
        let count = self.parties.len();
        ensure!((1..=count).contains(&speakers), "invalid speaker count");
        for party in &mut self.parties {
            party.channel.roster_read().await;
            party.seat.membership.with(|view| {
                party.room.update(view)?;
                party.room.start_speaking(view)
            })??;
            party.flush(count - 1, &mut self.wire).await?;
        }
        self.until("pairwise links and group keys", |parties| {
            for party in parties {
                if !party.ready(parties)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await?;
        let mut sent = Vec::new();
        for party in self.parties.iter_mut().take(speakers) {
            self.serial += 1;
            let media = disclosure::pcm(self.serial);
            party
                .seat
                .membership
                .with(|view| party.room.speak(view, &media))??;
            sent.push(KaigiHeard {
                speaker: party.owner().clone(),
                media,
            });
        }
        for party in &mut self.parties {
            party.flush(count - 1, &mut self.wire).await?;
        }
        self.until("authenticated group delivery", |parties| {
            Ok(parties.iter().enumerate().all(|(index, party)| {
                party.heard.len() >= speakers - usize::from(index < speakers)
            }))
        })
        .await?;
        for party in &mut self.parties {
            let mut expected = sent.iter().filter(|frame| &frame.speaker != party.owner());
            ensure!(
                expected.clone().count() == party.heard.len()
                    && expected.all(|frame| party.heard.contains(frame)),
                "wrong listener, duplicate frame or wrong authenticated media"
            );
            party.heard.clear();
        }
        eprintln!(
            "KAIGI_MEDIA members={count} speakers={speakers} deliveries={}",
            speakers * (count - 1)
        );
        Ok(())
    }

    /// The last seat lost membership. Keep its old view, keys and live channel until we
    /// have observed revocation and offered it every sealed byte from the new epoch.
    pub(super) async fn remove_guest(&mut self) -> Result<()> {
        ensure!(self.parties.len() == 3, "missing guest");
        let mut outside = self.parties.pop().expect("three members");
        let start = self.wire.len();
        self.parties[HOST].channel.roster_read().await;
        outside.revoked(true).await?;
        // TicketError::Unavailable alone could also mean the desk was unreachable.
        // Ask with a valid signature from the guest's old seat and require a membership denial.
        let relay = *self.services.relays(true)?[0].relay_id();
        let holder = route_public_key(ledger::random_key().private_key())?;
        let request = outside.seat.membership.with(|old| {
            KaigiTicketRequest::new(
                old,
                &outside.seat.identity,
                relay,
                holder,
                None,
                network::now_ms(),
            )
        })??;
        ensure!(
            matches!(
                self.desk.answer(request.wire()),
                Err(CertifiedRosterError::Media(KaigiMediaError::Membership))
            ),
            "the host did not reject a ticket for the departed seat"
        );
        self.exchange(2).await?;
        let mut frames = 0;
        outside.seat.membership.with(|old| -> Result<()> {
            ensure!(
                old.members().len() == 3 && outside.room.speakers(old).count() == 2,
                "the evicted member must retain both pre-eviction speaker links"
            );
            for sent in &self.wire[start..] {
                let result = outside.room.receive(old, sent.from, &sent.payload);
                if sent.listeners.is_some() {
                    frames += 1;
                    ensure!(
                        matches!(
                            result,
                            Err(KaigiMediaError::Authentication | KaigiMediaError::Rekey)
                        ),
                        "the new frame did not fail under the former guest's keys"
                    );
                } else {
                    ensure!(
                        !matches!(result, Ok(Some(_))),
                        "an unexpected media delivery"
                    );
                }
            }
            Ok(())
        })??;
        ensure!(
            frames == 2,
            "did not challenge the former guest with both speakers"
        );
        timeout(WAIT, outside.channel.close()).await?;
        eprintln!("KAIGI_MEDIA revoked=1 ticket_refused=1 stale_frames_denied={frames}");
        Ok(())
    }

    pub(super) async fn rejoin(&mut self, seat: Seat) -> Result<()> {
        ensure!(self.parties.len() == 2, "unexpected guest");
        let party = Party::connect(&self.services, &self.desk, seat, 2)?;
        self.parties.push(party);
        self.exchange(3).await
    }

    /// Run after the real validators have restarted and each member has verified the new tip.
    pub(super) async fn resumed(&mut self) -> Result<()> {
        self.exchange(3).await
    }

    pub(super) async fn paid_frame(&mut self) -> Result<()> {
        self.exchange(1).await
    }

    fn active_labels(&self) -> Result<[u32; 3]> {
        let [host, member, guest] = self.parties.as_slice() else {
            bail!("expected three live seats");
        };
        let live = |party: &Party| party.label.ok_or_else(|| eyre!("missing joined label"));
        Ok([live(host)?, live(member)?, live(guest)?])
    }

    async fn returned(&mut self, affected: &[usize]) -> Result<()> {
        let labels: BTreeSet<_> = self
            .parties
            .iter()
            .filter_map(|party| party.label)
            .collect();
        ensure!(
            labels.len() == self.parties.len(),
            "sessions not live before interruption"
        );
        self.until(
            "affected sessions to reconnect with fresh labels",
            |parties| {
                Ok(affected.iter().all(|&index| {
                    parties[index]
                        .label
                        .is_some_and(|label| !labels.contains(&label))
                }))
            },
        )
        .await?;
        self.exchange(3).await
    }

    pub(super) async fn interruptions(&mut self) -> Result<()> {
        let openings = |fixture: &network::Fixture, from| -> Result<Vec<_>> {
            fixture
                .messages()
                .into_iter()
                .skip(from)
                .filter(|message| message.first() == Some(&(Kind::HubOpen as u8)))
                .map(|message| {
                    Ok(KaigiHubOpenV1::decode_wire(&message[1..])?
                        .ticket
                        .body
                        .relay_id)
                })
                .collect()
        };
        let relays = self.services.relays(false)?;
        ensure!(relays.len() == 2, "expected two relay processes");
        let exits = [*relays[0].relay_id(), *relays[1].relay_id()];
        let current = self.services.fixture.joins();
        let (stopped, affected) =
            relay_split(joined_paths(self.active_labels()?, &current)?, exits)?;
        let survivor = exits[1 - stopped];
        let start = self.services.fixture.message_count();
        self.services.stop_relay(stopped).await?;
        self.returned(&affected).await?;
        let new = openings(&self.services.fixture, start)?;
        let joins = self.services.fixture.joins();
        let paths = joined_paths(self.active_labels()?, &joins)?;
        ensure!(
            new.len() >= 2
                && new.iter().all(|id| *id == survivor)
                && paths.iter().all(|route| route.relay_id == survivor)
                && affected.iter().all(|&seat| paths[seat].opened_at >= start),
            "both affected seats must open fresh sessions through the surviving relay"
        );
        eprintln!(
            "KAIGI_MEDIA stopped_relay={stopped} affected_seats=2 new_sessions=2 survivor_seats=3"
        );
        let before: Vec<_> = self.parties.iter().map(|party| party.label).collect();
        self.services.restart_hub().await?;
        self.returned(&[0, 1, 2]).await?;
        let verified = self
            .parties
            .iter()
            .zip(before)
            .filter(|(party, label)| party.shutdown.verified(*label))
            .count();
        // SIGTERM asks the original hub to sign its final record. A relay may
        // lose a record, but a wholly silent interruption proves no attribution.
        // On other platforms the harness forcibly stops the process.
        if cfg!(unix) {
            ensure!(
                verified > 0,
                "no joined member verified the hub's signed shutdown"
            );
        }
        eprintln!("KAIGI_MEDIA relay_failover=2 hub_reconnected=3 signed_shutdown={verified}");
        Ok(())
    }

    /// This must follow the certified end. No transport ending is an authority to close a call.
    pub(super) async fn end(mut self) -> Result<()> {
        for party in &self.parties {
            ensure!(
                party.seat.membership.with(|_| ()).is_err(),
                "a live view survived the certified end"
            );
        }
        let host = self.parties.remove(HOST);
        timeout(WAIT, host.channel.end_call()).await?;
        for party in self.parties {
            party.revoked(false).await?;
            timeout(WAIT, party.channel.close()).await?;
        }
        let fixture = self.services.stop().await?;
        disclosure::transport(&fixture, &self.wire, &self.secrets)
    }
}

/// Exercise the whole subprocess path before spending a Parliament voting window.
/// This control alone uses fixture finality. The campaign never constructs this node.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the isolated Kaigi operator hub and relay binaries"]
async fn encrypted_process_control() -> Result<()> {
    process_control(Profile::Stream).await
}

/// Run the identical call, including recovery, through constant-rate circuits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the isolated Kaigi operator hub and strict relay binaries"]
async fn strict_encrypted_process_control() -> Result<()> {
    process_control(Profile::Strict).await
}

async fn process_control(profile: Profile) -> Result<()> {
    use iroha::kaigi::certified::CertifiedKaigiMediaRoster;
    let programs = Programs::resolve(profile)?;
    let mut node = node::Node::start("kaigi-process-control");
    let owners = std::array::from_fn::<_, 3, _>(|_| ledger::random_key());
    let mut identities = owners.each_ref().map(|owner| {
        KaigiMediaIdentity::new(
            AccountId::new(owner.public_key().clone()),
            ledger::random_key(),
        )
    });
    let mut ledger = ledger::Ledger::new(&node.network_id(), node.created_at_ms, &identities[HOST]);
    ledger.join(&identities[1]);
    ledger.join(&identities[2]);
    let block = node.certify(&ledger);
    let mut readers = owners
        .each_ref()
        .map(|owner| CertifiedKaigiMediaRoster::new(&node.client(owner), ledger.call.id.clone()));
    for reader in &mut readers {
        reader.refresh(&block.block, &block.schema).await?;
    }
    let mut media = Media::open(
        &programs,
        std::array::from_fn(|index| Seat {
            identity: identities[index].clone(),
            membership: readers[index].membership(),
        }),
    )
    .await?;
    ledger.remove(identities[2].owner());
    let prior = block;
    let block = node.certify(&ledger);
    for reader in &mut readers[..2] {
        reader.refresh(&block.block, &block.schema).await?;
    }
    // Reproduce the loss of one reader's continuity without a timed sleep. The SDK must
    // reject the older cut, withdraw its view, then establish fresh links on the live channel.
    let host = &mut readers[HOST];
    ensure!(
        matches!(
            host.refresh(&prior.block, &prior.schema).await,
            Err(CertifiedRosterError::Stale)
        ) && matches!(
            host.membership().with(|_| ()),
            Err(CertifiedRosterError::Unavailable)
        ),
        "an earlier certified cut survived a failed refresh"
    );
    host.refresh(&block.block, &block.schema).await?;
    media.remove_guest().await?;
    identities[2] = KaigiMediaIdentity::generate(identities[2].owner().clone())?;
    ledger.join(&identities[2]);
    let block = node.certify(&ledger);
    for reader in &mut readers {
        reader.refresh(&block.block, &block.schema).await?;
    }
    media
        .rejoin(Seat {
            identity: identities[2].clone(),
            membership: readers[2].membership(),
        })
        .await?;
    media.interruptions().await?;
    media.resumed().await?;
    media.paid_frame().await?;
    ledger.end();
    let block = node.certify(&ledger);
    for reader in &mut readers {
        ensure!(
            matches!(
                reader.refresh(&block.block, &block.schema).await,
                Err(CertifiedRosterError::Media(KaigiMediaError::Inactive))
            ),
            "the fixture still grants a media view"
        );
    }
    media.end().await
}
