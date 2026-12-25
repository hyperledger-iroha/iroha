//! A running call: certified membership, keys and transport in one place.
//!
//! [`KaigiLive`] drives a [`KaigiRoom`] from a [`CertifiedKaigiMediaRoster`] and a
//! [`KaigiChannel`]. The application does three things.
//!
//! - It awaits [`KaigiLive::next`] again and again. Nothing moves without that.
//! - It hands over every new block it has verified, with [`KaigiLive::follow`].
//! - It seals its own media with [`KaigiLive::speak`].
//!
//! ```text
//! loop {
//!     tokio::select! {
//!         event = live.next() => match event { Some(event) => show(event), None => break },
//!         Some((block, schema)) = finality.recv() => live.follow(block, schema),
//!         Some(frame) = microphone.recv() => live.speak(&frame)?,
//!     }
//! }
//! ```
//!
//! # Membership while media runs
//!
//! Every block starts a certified read of the roster, and media goes on under the previous roster
//! meanwhile. That lasts ten seconds at most, counted from the first block that the present roster
//! does not cover. While nobody comes or goes, a read is one request for the call's header.
//!
//! A node serves rows only at its own height, so a read can miss the block. The next read then
//! takes the newest block, and again needs one request, even if the roster has changed. It is an
//! ordinary delay and costs no handshake.
//!
//! A proof that does not verify, a refusal, or ten seconds without an answer ends the view at once:
//! [`KaigiLiveEvent::Unverified`]. Nothing is heard or said until a later read succeeds, and all
//! keys are made anew then. A node that hides blocks from the application is outside this module's
//! sight. Take finality from more than one node if that matters.

use std::{
    collections::{BTreeSet, VecDeque},
    future::pending,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use super::{
    certified::{
        CertifiedKaigiMediaRoster, CertifiedRosterError, READ_TIME, ReadGuard, RosterRead, Snapshot,
    },
    room::{KaigiHeard, KaigiOutgoing, KaigiRoom, MAX_LABELS},
    *,
};
use iroha_data_model::sumeragi_finality::{SelectedStateSchemaV1, VerifiedSumeragiBlock};
use tokio::time::{Instant, sleep_until, timeout};

/// How often the room renews keys and repeats what got lost.
const TICK: Duration = Duration::from_secs(1);
/// Pause before the same block is read again.
const RETRY_PAUSE: Duration = Duration::from_millis(500);
/// Sealed frames that wait for the transport. Late media is worthless, so the oldest goes first.
const MAX_WAITING_MEDIA: usize = 64;
/// Other payloads that wait: two for every seat of the largest call. The room repeats a lost one.
const MAX_WAITING_CONTROL: usize = 2 * iroha_data_model::kaigi::KAIGI_MAX_PARTICIPANTS_V1;

/// What a [`KaigiChannel`] reports.
#[derive(Debug)]
pub enum KaigiChannelEvent<E> {
    /// This member is in the channel, for the first time or again.
    Joined {
        /// This member's session.
        label: u32,
        /// The other sessions.
        peers: Vec<u32>,
    },
    /// Another session entered.
    PeerJoined(u32),
    /// Another session left.
    PeerLeft(u32),
    /// A session sent something.
    Payload {
        /// Session that sent it.
        from: u32,
        /// What its [`KaigiRoom`] produced.
        payload: Vec<u8>,
    },
    /// The connection was lost, and the channel is making another.
    Interrupted(E),
    /// The channel is closed for good.
    Ended(E),
}

/// The transport between the members of one call.
///
/// It names sessions by numbers and carries opaque payloads. `KaigiRelayChannel` (feature
/// `kaigi-soranet`) is the one over a `SoraNet` relay and a Kaigi hub. A call shares its channel
/// between the futures it waits for, and an application can run the call in a task of its own.
pub trait KaigiChannel: Send + Sync {
    /// Why a connection or the channel ended.
    type Error: std::error::Error + Send;

    /// Wait for the next event. Nothing follows [`KaigiChannelEvent::Ended`]. Must be cancel-safe.
    fn recv(&self) -> impl Future<Output = Option<KaigiChannelEvent<Self::Error>>> + Send;

    /// Send one payload, or lose it if there is no connection. Must be cancel-safe.
    fn send(&self, outgoing: &KaigiOutgoing) -> impl Future<Output = ()> + Send;

    /// The certified roster was read again. The channel of a call's host ends the sessions of
    /// members who left. A dropped future is repeated.
    fn roster_read(&self) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
}

/// What happened in a running call.
#[derive(Debug)]
pub enum KaigiLiveEvent<E> {
    /// A member said something.
    Heard(KaigiHeard),
    /// The certified roster differs from the last one. See [`KaigiLive::view`].
    Roster,
    /// Media stands still until a certified read succeeds. HTTP status 403 usually means that this
    /// account has lost its place in the call.
    Unverified(CertifiedRosterError),
    /// This member is in the media channel.
    Connected,
    /// The connection was lost. The channel is making another, and keys are kept.
    Interrupted(E),
    /// The call is over for this member. No event follows.
    Ended(KaigiLiveEnd<E>),
}

/// Why a call is over for a member.
#[derive(Debug)]
pub enum KaigiLiveEnd<E> {
    /// The ledger has closed the call, or its time is up.
    Over,
    /// The certified roster has no seat for this member.
    Removed,
    /// The seat names another media key. The account uses another device now.
    Replaced,
    /// The channel closed for good.
    Channel(Option<E>),
}

#[derive(Clone)]
struct Tip {
    block: Arc<VerifiedSumeragiBlock>,
    schema: Arc<SelectedStateSchemaV1>,
}

impl Tip {
    async fn read(self, read: RosterRead) -> std::result::Result<Snapshot, CertifiedRosterError> {
        timeout(READ_TIME, read.snapshot(&self.block, &self.schema))
            .await
            .unwrap_or_else(|_| {
                Err(CertifiedRosterError::Read(Box::new(
                    crate::Error::Timeout {
                        operation: "kaigi.roster",
                    },
                )))
            })
    }
}

type RowsFuture =
    Pin<Box<dyn Future<Output = std::result::Result<Snapshot, CertifiedRosterError>> + Send>>;

/// The certified read under way.
struct Read {
    guard: ReadGuard,
    height: u64,
    /// The request, or when to repeat it.
    step: Step,
}

enum Step {
    Rows(RowsFuture),
    Pause(Instant),
}

/// Payloads that wait for the transport, in order.
#[derive(Default)]
struct Outbox {
    queue: VecDeque<KaigiOutgoing>,
    media: usize,
    dropped: u64,
}

impl Outbox {
    fn push(&mut self, outgoing: KaigiOutgoing) {
        let media = outgoing.media;
        self.media += usize::from(media);
        self.queue.push_back(outgoing);
        let (waiting, most) = if media {
            (self.media, MAX_WAITING_MEDIA)
        } else {
            (self.queue.len() - self.media, MAX_WAITING_CONTROL)
        };
        if waiting > most
            && let Some(oldest) = self.queue.iter().position(|other| other.media == media)
        {
            self.remove(oldest);
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    fn remove(&mut self, index: usize) {
        if let Some(removed) = self.queue.remove(index) {
            self.media -= usize::from(removed.media);
        }
    }

    fn clear(&mut self) {
        self.queue.clear();
        self.media = 0;
    }
}

enum Wake<E> {
    Channel(Option<KaigiChannelEvent<E>>),
    Sent,
    Rows(std::result::Result<Snapshot, CertifiedRosterError>),
    Repeat,
    RosterRead,
    Tick,
}

/// One member's running call. See the [module documentation](self).
pub struct KaigiLive<C: KaigiChannel> {
    identity: KaigiMediaIdentity,
    reader: CertifiedKaigiMediaRoster,
    room: KaigiRoom,
    channel: C,
    tip: Option<Tip>,
    read: Option<Read>,
    /// When the first block arrived that the read under way does not cover.
    uncovered: Option<Instant>,
    /// This member's session and the others.
    session: Option<(u32, BTreeSet<u32>)>,
    /// Whether the room ever knew the session.
    entered: bool,
    /// Whether the room knows what happened in it since. It cannot without a view.
    attached: bool,
    /// Whether the application believes that there is a view.
    verified: bool,
    /// Whether the channel has yet to act on the latest roster.
    unattended: bool,
    epoch: Option<u64>,
    outbox: Outbox,
    refused: u64,
    events: VecDeque<KaigiLiveEvent<C::Error>>,
    tick: Instant,
    over: bool,
}

impl<C: KaigiChannel> KaigiLive<C> {
    /// Start a call for the member with this identity.
    ///
    /// The reader needs a view that shows this member's seat with this media key, because a call
    /// without the seat ends at once. So wait until the join is certified.
    #[must_use]
    pub fn new(
        reader: CertifiedKaigiMediaRoster,
        identity: KaigiMediaIdentity,
        channel: C,
    ) -> Self {
        let mut live = Self {
            room: KaigiRoom::new(identity.clone()),
            identity,
            reader,
            channel,
            tip: None,
            read: None,
            uncovered: None,
            session: None,
            entered: false,
            attached: false,
            verified: true,
            unattended: false,
            epoch: None,
            outbox: Outbox::default(),
            refused: 0,
            events: VecDeque::new(),
            tick: Instant::now(),
            over: false,
        };
        live.settle();
        live
    }

    /// Hand over a newer verified block and the State schema selected at it.
    ///
    /// Blocks of the network and chain only move forward. One that does not is an error of the
    /// application's own finality source, and ends the view.
    pub fn follow(
        &mut self,
        block: Arc<VerifiedSumeragiBlock>,
        schema: Arc<SelectedStateSchemaV1>,
    ) {
        if self.over {
            return;
        }
        let now = Instant::now();
        if let Err(error) = self.reader.advance(&block) {
            self.read = None;
            drop(self.reader.begin(now));
            return self.lose(error);
        }
        self.tip = Some(Tip { block, schema });
        match self.read.take() {
            // Let it finish. Starting anew with every block could go on for ever.
            Some(read) if matches!(read.step, Step::Rows(_)) => {
                self.uncovered.get_or_insert(now);
                self.read = Some(read);
            }
            Some(read) => self.start(read.guard),
            None => {
                let guard = self.reader.begin(now);
                self.start(guard);
            }
        }
    }

    /// Read the newest block.
    fn start(&mut self, guard: ReadGuard) {
        self.uncovered = None;
        self.read = self.tip.clone().map(|tip| Read {
            guard,
            height: tip.block.height(),
            step: Step::Rows(Box::pin(tip.read(self.reader.next_read()))),
        });
    }

    /// Wait for the next event, and do the call's work meanwhile. Returns nothing after
    /// [`KaigiLiveEvent::Ended`].
    ///
    /// Cancel-safe: a dropped future loses no event and no payload.
    pub async fn next(&mut self) -> Option<KaigiLiveEvent<C::Error>> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            if self.over {
                return None;
            }
            let wake = self.wake().await;
            self.handle(wake);
        }
    }

    async fn wake(&mut self) -> Wake<C::Error> {
        let Self {
            channel,
            outbox,
            read,
            unattended,
            tick,
            ..
        } = self;
        let channel = &*channel;
        let send = async {
            match outbox.queue.front() {
                Some(outgoing) => channel.send(outgoing).await,
                None => pending().await,
            }
        };
        let rows = async {
            match read.as_mut().map(|read| &mut read.step) {
                Some(Step::Rows(rows)) => Wake::Rows(rows.await),
                Some(Step::Pause(until)) => {
                    sleep_until(*until).await;
                    Wake::Repeat
                }
                None => pending().await,
            }
        };
        tokio::select! {
            event = channel.recv() => Wake::Channel(event),
            () = send => Wake::Sent,
            rows = rows => rows,
            () = channel.roster_read(), if *unattended => Wake::RosterRead,
            () = sleep_until(*tick) => Wake::Tick,
        }
    }

    fn handle(&mut self, wake: Wake<C::Error>) {
        match wake {
            Wake::Channel(Some(event)) => self.channel_event(event),
            Wake::Channel(None) => self.end(KaigiLiveEnd::Channel(None)),
            Wake::Sent => self.outbox.remove(0),
            Wake::Rows(rows) => self.read_ended(rows),
            Wake::Repeat => {
                if let Some(read) = self.read.take() {
                    self.start(read.guard);
                }
            }
            Wake::RosterRead => self.unattended = false,
            Wake::Tick => {
                self.tick = Instant::now() + TICK;
                // Sessions also end without a change of the roster.
                self.unattended = self.verified;
                self.settle();
            }
        }
    }

    fn channel_event(&mut self, event: KaigiChannelEvent<C::Error>) {
        match event {
            KaigiChannelEvent::Joined { label, peers } => {
                self.session = Some((label, peers.into_iter().collect()));
                self.entered = false;
                self.attached = false;
                self.outbox.clear();
                self.events.push_back(KaigiLiveEvent::Connected);
                self.settle();
            }
            KaigiChannelEvent::PeerJoined(peer) => {
                if let Some((_, peers)) = &mut self.session {
                    // No call has more sessions, so the hub is at fault. The room refuses the
                    // label too, but only while it is attached.
                    if peers.len() >= MAX_LABELS && !peers.contains(&peer) {
                        self.refused = self.refused.saturating_add(1);
                        return;
                    }
                    peers.insert(peer);
                }
                self.in_room(|room, view| room.peer_joined(view, peer));
            }
            KaigiChannelEvent::PeerLeft(peer) => {
                if let Some((_, peers)) = &mut self.session {
                    peers.remove(&peer);
                }
                self.room.peer_left(peer);
            }
            KaigiChannelEvent::Payload { from, payload } => {
                if let Some(heard) = self
                    .in_room(|room, view| room.receive(view, from, &payload))
                    .flatten()
                {
                    self.events.push_back(KaigiLiveEvent::Heard(heard));
                }
            }
            KaigiChannelEvent::Interrupted(error) => {
                self.session = None;
                self.attached = false;
                self.outbox.clear();
                self.events.push_back(KaigiLiveEvent::Interrupted(error));
            }
            KaigiChannelEvent::Ended(error) => self.end(KaigiLiveEnd::Channel(Some(error))),
        }
    }

    /// Let the attached room process something, and count it if the room refuses.
    fn in_room<R>(
        &mut self,
        work: impl FnOnce(&mut KaigiRoom, KaigiMediaView<'_>) -> Result<R>,
    ) -> Option<R> {
        let view = self.reader.view().ok().filter(|_| self.attached)?;
        let result = work(&mut self.room, view);
        self.collect();
        if result.is_err() {
            self.refused = self.refused.saturating_add(1);
        }
        result.ok()
    }

    fn read_ended(&mut self, rows: std::result::Result<Snapshot, CertifiedRosterError>) {
        let Some(read) = self.read.take() else {
            return;
        };
        let newer = self
            .tip
            .as_ref()
            .is_some_and(|tip| tip.block.height() > read.height);
        if rows.as_ref().is_err_and(passing) && self.reader.in_time() {
            // The node is not at this height, or did not answer. The guard keeps its first deadline.
            if newer {
                self.start(read.guard);
            } else {
                self.read = Some(Read {
                    step: Step::Pause(Instant::now() + RETRY_PAUSE),
                    ..read
                });
            }
            return;
        }
        let result = self.reader.finish(&read.guard, rows).map(|_| ());
        let repeat = result.as_ref().is_err_and(passing);
        match result {
            Ok(()) => {
                self.verified = true;
                self.unattended = true;
                self.settle();
            }
            Err(CertifiedRosterError::Media(KaigiMediaError::Inactive)) => {
                self.end(KaigiLiveEnd::Over);
            }
            Err(error) => self.lose(error),
        }
        if self.over {
            return;
        }
        if newer {
            let since = self.uncovered.take().unwrap_or_else(Instant::now);
            let guard = self.reader.begin(since);
            self.start(guard);
        } else if repeat {
            self.read = Some(Read {
                guard: self.reader.begin(Instant::now()),
                height: read.height,
                step: Step::Pause(Instant::now() + RETRY_PAUSE),
            });
        }
    }

    /// Bring the room in line with the view and the clock.
    fn settle(&mut self) {
        let Ok(view) = self.reader.view() else {
            return self.lose(CertifiedRosterError::Unavailable);
        };
        match view.local(&self.identity) {
            Ok(()) => {}
            Err(KaigiMediaError::Membership) => return self.end(KaigiLiveEnd::Removed),
            Err(KaigiMediaError::MediaKey) => return self.end(KaigiLiveEnd::Replaced),
            Err(_) => return self.end(KaigiLiveEnd::Over),
        }
        if self.epoch.replace(view.roster.epoch) != Some(view.roster.epoch) {
            self.events.push_back(KaigiLiveEvent::Roster);
        }
        match &self.session {
            Some((label, peers)) if !self.attached => {
                let (label, peers) = (*label, peers.iter().copied().collect::<Vec<_>>());
                self.attached = true;
                if std::mem::replace(&mut self.entered, true) {
                    self.in_room(|room, view| room.resumed(view, &peers));
                } else {
                    self.in_room(|room, view| room.joined(view, label, &peers));
                }
            }
            _ => {
                self.in_room(|room, view| room.update(view));
            }
        }
    }

    /// There is no view, and all keys end with it.
    fn lose(&mut self, error: CertifiedRosterError) {
        self.attached = false;
        self.outbox.clear();
        if std::mem::take(&mut self.verified) {
            self.events.push_back(KaigiLiveEvent::Unverified(error));
        }
    }

    fn end(&mut self, end: KaigiLiveEnd<C::Error>) {
        self.over = true;
        self.attached = false;
        self.read = None;
        self.outbox.clear();
        self.room.stop_speaking();
        self.events.push_back(KaigiLiveEvent::Ended(end));
    }

    /// Take over what the room wants to send.
    fn collect(&mut self) {
        while let Some(outgoing) = self.room.next_outgoing() {
            self.outbox.push(outgoing);
        }
    }

    /// Start this member's own stream. Peers get its key as they answer, so the first frames can be
    /// lost on them.
    ///
    /// # Errors
    /// Fails while there is no certified view, and as [`KaigiRoom::start_speaking`].
    pub fn start_speaking(&mut self) -> std::result::Result<(), CertifiedRosterError> {
        self.room.start_speaking(self.reader.view()?)?;
        self.collect();
        Ok(())
    }

    /// End this member's own stream and destroy its keys.
    pub fn stop_speaking(&mut self) {
        self.room.stop_speaking();
    }

    /// Seal one frame for everybody. It waits for [`Self::next`] to send it.
    ///
    /// The oldest waiting frame is dropped when the transport is slower than the speaker. Lower the
    /// media rate when [`Self::dropped`] grows.
    ///
    /// # Errors
    /// Fails while there is no certified view, and as [`KaigiRoom::speak`].
    pub fn speak(&mut self, media: &[u8]) -> std::result::Result<(), CertifiedRosterError> {
        self.room.speak(self.reader.view()?, media)?;
        self.collect();
        Ok(())
    }

    /// The current certified view.
    ///
    /// # Errors
    /// As [`CertifiedKaigiMediaRoster::view`].
    pub fn view(&self) -> std::result::Result<KaigiMediaView<'_>, CertifiedRosterError> {
        self.reader.view()
    }

    /// The certified reader, for the call's header and for this member's seat and deposit.
    #[must_use]
    pub const fn reader(&self) -> &CertifiedKaigiMediaRoster {
        &self.reader
    }

    /// Who is present, who can be heard and who listens.
    #[must_use]
    pub const fn room(&self) -> &KaigiRoom {
        &self.room
    }

    /// The transport.
    #[must_use]
    pub const fn channel(&self) -> &C {
        &self.channel
    }

    /// Payloads this member could not send in time.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.outbox.dropped
    }

    /// Payloads from others that this member refused. Anybody on the transport can cause them.
    #[must_use]
    pub const fn refused(&self) -> u64 {
        self.refused
    }

    /// Stop, and give the transport back so that it can close in good order.
    #[must_use]
    pub fn into_channel(self) -> C {
        self.channel
    }
}

/// Whether the same read can succeed a moment later. That covers a node at another height.
fn passing(error: &CertifiedRosterError) -> bool {
    match error {
        CertifiedRosterError::Read(error) => match error.http_status() {
            Some(status) => matches!(status, 408 | 429 | 502..=504),
            None => matches!(
                **error,
                crate::Error::Transport { .. } | crate::Error::Timeout { .. }
            ),
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests;
