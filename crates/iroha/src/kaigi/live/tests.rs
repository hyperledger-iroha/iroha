//! Running calls over a hub in memory, with certified rows from a real State tree.

use std::sync::Mutex;

use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
use tokio::sync::mpsc;

use super::*;
use crate::kaigi::{
    certified::tests::{Evidence, Gateway, Reply, client, evidence, private_room, schema},
    tests::{Room, account, identity, key},
};

/// Why the test cut a connection.
#[derive(Debug, thiserror::Error)]
#[error("cut")]
struct Cut;

type Event = KaigiLiveEvent<Cut>;
type Line = mpsc::UnboundedSender<KaigiChannelEvent<Cut>>;

/// Sessions and fan-out, like a real hub.
#[derive(Default)]
struct Hub {
    lines: Mutex<BTreeMap<u32, Line>>,
    last: Mutex<u32>,
}

struct Wire {
    hub: Arc<Hub>,
    line: Line,
    events: tokio::sync::Mutex<mpsc::UnboundedReceiver<KaigiChannelEvent<Cut>>>,
    label: Mutex<Option<u32>>,
    /// Certified reads the channel has heard of.
    reads: Mutex<usize>,
}

impl Wire {
    fn new(hub: &Arc<Hub>) -> Self {
        let (line, events) = mpsc::unbounded_channel();
        let wire = Self {
            hub: Arc::clone(hub),
            line,
            events: tokio::sync::Mutex::new(events),
            label: Mutex::default(),
            reads: Mutex::default(),
        };
        wire.connect();
        wire
    }

    fn connect(&self) {
        let mut last = self.hub.last.lock().unwrap();
        *last += 1;
        let mut lines = self.hub.lines.lock().unwrap();
        for line in lines.values() {
            line.send(KaigiChannelEvent::PeerJoined(*last)).unwrap();
        }
        let peers = lines.keys().copied().collect();
        self.line
            .send(KaigiChannelEvent::Joined {
                label: *last,
                peers,
            })
            .unwrap();
        lines.insert(*last, self.line.clone());
        *self.label.lock().unwrap() = Some(*last);
    }

    fn cut(&self) {
        let label = self.label.lock().unwrap().take().unwrap();
        let mut lines = self.hub.lines.lock().unwrap();
        lines.remove(&label);
        for line in lines.values() {
            line.send(KaigiChannelEvent::PeerLeft(label)).unwrap();
        }
        self.line.send(KaigiChannelEvent::Interrupted(Cut)).unwrap();
    }
}

impl KaigiChannel for Wire {
    type Error = Cut;

    async fn recv(&self) -> Option<KaigiChannelEvent<Cut>> {
        self.events.lock().await.recv().await
    }

    async fn send(&self, outgoing: &KaigiOutgoing) {
        let Some(from) = *self.label.lock().unwrap() else {
            return;
        };
        for (label, line) in self.hub.lines.lock().unwrap().iter() {
            if *label != from && outgoing.to.is_none_or(|to| to == *label) {
                // The other side may have ended its call.
                let _ = line.send(KaigiChannelEvent::Payload {
                    from,
                    payload: outgoing.payload.clone(),
                });
            }
        }
    }

    async fn roster_read(&self) {
        *self.reads.lock().unwrap() += 1;
    }
}

struct Party {
    live: KaigiLive<Wire>,
    gateway: Arc<Gateway>,
    events: Vec<Event>,
}

impl Party {
    fn heard(&self) -> Vec<&[u8]> {
        self.events
            .iter()
            .filter_map(|event| match event {
                KaigiLiveEvent::Heard(heard) => Some(heard.media.as_slice()),
                _ => None,
            })
            .collect()
    }

    fn has(&self, kind: impl Fn(&Event) -> bool) -> bool {
        self.events.iter().any(kind)
    }

    fn read(&mut self, evidence: &Evidence, schema: &Arc<SelectedStateSchemaV1>) {
        self.follow(evidence, schema);
        evidence.deliver(&self.gateway);
    }

    /// As [`Self::read`], if the header shows a new roster and the pages take a second request.
    fn read_change(&mut self, evidence: &Evidence, schema: &Arc<SelectedStateSchemaV1>) {
        self.read(evidence, schema);
        evidence.deliver(&self.gateway);
    }

    fn follow(&mut self, evidence: &Evidence, schema: &Arc<SelectedStateSchemaV1>) {
        self.live
            .follow(Arc::new((*evidence.tip).clone()), Arc::clone(schema));
    }

    fn hears(&self, speaker: &KeyPair) -> bool {
        self.live.view().is_ok_and(|view| {
            let mut speakers = self.live.room().speakers(view);
            speakers.any(|owner| *owner == account(speaker))
        })
    }
}

/// A call of the host and one member, both reading certified rows.
struct Call {
    chain: Box<NativeFinalityFixture>,
    schema: Arc<SelectedStateSchemaV1>,
    room: Room,
    host: Party,
    member: Party,
}

const HOST: u8 = 1;
const MEMBER: u8 = 2;

async fn party(
    chain: &NativeFinalityFixture,
    schema: &SelectedStateSchemaV1,
    room: &Room,
    first: &Evidence,
    hub: &Arc<Hub>,
    seed: u8,
) -> Party {
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone());
    first.deliver(&gateway);
    reader.refresh(&first.tip, schema).await.unwrap();
    Party {
        live: KaigiLive::new(reader, identity(&key(seed)), Wire::new(hub)),
        gateway,
        events: Vec::new(),
    }
}

impl Call {
    async fn start(name: &str) -> Self {
        let mut chain = Box::new(NativeFinalityFixture::start_at(name, 10));
        let schema = Arc::new(schema());
        let room = private_room(&chain);
        let first = evidence(&mut chain, &schema, &room);
        let hub = Arc::new(Hub::default());
        let host = party(&chain, &schema, &room, &first, &hub, HOST).await;
        let member = party(&chain, &schema, &room, &first, &hub, MEMBER).await;
        let mut call = Self {
            chain,
            schema,
            room,
            host,
            member,
        };
        call.host.live.start_speaking().unwrap();
        call.until(|call| call.member.hears(&key(HOST))).await;
        call.repeat(b"first").await;
        call
    }

    fn next_block(&mut self) -> Evidence {
        evidence(&mut self.chain, &self.schema, &self.room)
    }

    /// Run both sides until `done`. The clock is paused, so it jumps when both only wait.
    async fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(120);
        while !done(self) {
            assert!(Instant::now() < limit, "the call does not get there");
            let Self { host, member, .. } = self;
            tokio::select! {
                Some(event) = host.live.next() => host.events.push(event),
                Some(event) = member.live.next() => member.events.push(event),
                // Shorter than a reader's pause, so that `done` is checked before it asks again.
                () = sleep_until(Instant::now() + RETRY_PAUSE / 2) => {}
            }
        }
    }

    /// The host says something once, and the member hears exactly that.
    async fn say(&mut self, media: &[u8]) {
        self.member.events.clear();
        self.host.live.speak(media).unwrap();
        self.until(|call| !call.member.heard().is_empty()).await;
        assert_eq!(self.member.heard(), [media]);
    }

    /// The host repeats something until the member has the key for it.
    async fn repeat(&mut self, media: &[u8]) {
        self.member.events.clear();
        for _ in 0..200 {
            if !self.member.heard().is_empty() {
                break;
            }
            self.host.live.speak(media).unwrap();
            let wait = Instant::now() + RETRY_PAUSE;
            self.until(|call| !call.member.heard().is_empty() || Instant::now() >= wait)
                .await;
        }
        let heard = self.member.heard();
        assert!(!heard.is_empty() && heard.iter().all(|heard| *heard == media));
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn media_goes_on_during_a_read_and_stops_when_it_takes_too_long() {
    let mut call = Call::start("kaigi-live-read").await;
    // The member's node does not answer, so the member keeps the roster it has.
    let second = call.next_block();
    let schema = Arc::clone(&call.schema);
    call.member.gateway.reply(Reply::Silence);
    call.member.follow(&second, &schema);
    call.until(|call| call.member.gateway.0.lock().unwrap().is_empty())
        .await;
    call.say(b"while the member reads").await;
    // A newer block does not start another read before the first has ended.
    let third = call.next_block();
    call.member.follow(&third, &schema);
    call.say(b"and still").await;

    let started = Instant::now();
    call.member.events.clear();
    third.deliver(&call.member.gateway);
    call.until(|call| {
        call.member
            .has(|event| matches!(event, KaigiLiveEvent::Unverified(_)))
    })
    .await;
    assert!(started.elapsed() <= READ_TIME + TICK);
    // The next read succeeds. All keys are new, and nobody had to do anything about it.
    call.until(|call| call.member.live.view().is_ok() && call.member.hears(&key(HOST)))
        .await;
    call.repeat(b"after a new handshake").await;
    assert!(call.member.gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_node_at_another_height_costs_no_handshake() {
    let mut call = Call::start("kaigi-live-height").await;
    let schema = Arc::clone(&call.schema);
    let (second, third) = (call.next_block(), call.next_block());
    // The node has not executed the block yet, and later it is past it.
    for status in [503, 429] {
        call.member.gateway.reply(Reply::Refusal(status));
    }
    call.member.follow(&second, &schema);
    call.until(|call| call.member.gateway.0.lock().unwrap().is_empty())
        .await;
    call.member.read(&third, &schema);
    call.until(|call| call.member.gateway.0.lock().unwrap().is_empty())
        .await;
    let ledger_ms = third.tip.header().creation_time_ms;
    call.until(|call| call.member.live.view().unwrap().ledger_ms() == ledger_ms)
        .await;
    call.say(b"with the same keys").await;
    for party in [&call.host, &call.member] {
        assert!(!party.has(|event| matches!(event, KaigiLiveEvent::Unverified(_))));
        assert_eq!(party.live.refused(), 0);
    }

    // A block that goes back is a defect of the application's finality, and ends the view.
    call.member.events.clear();
    call.member.follow(&second, &schema);
    assert!(call.member.live.view().is_err());
    call.until(|call| {
        call.member.has(|event| {
            matches!(
                event,
                KaigiLiveEvent::Unverified(CertifiedRosterError::Stale)
            )
        })
    })
    .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_changed_roster_arrives_from_a_node_that_is_always_one_block_ahead() {
    let mut call = Call::start("kaigi-live-fast").await;
    let schema = Arc::clone(&call.schema);
    call.host.gateway.requests();
    for seed in 3..6 {
        call.room
            .join(account(&key(seed)), Some(key(seed).public_key()));
        // The node answers one request at each height. The one for the pages comes too late.
        let (missed, next) = (call.next_block(), call.next_block());
        call.host.read(&missed, &schema);
        call.host.gateway.reply(Reply::Refusal(503));
        call.host.read(&next, &schema);
        call.until(|call| {
            let view = call.host.live.view().unwrap();
            view.members().len() == usize::from(seed)
        })
        .await;
        assert_eq!(call.host.gateway.requests(), [1, 2, 2]);
    }
    for party in [&call.host, &call.member] {
        assert!(!party.has(|event| matches!(event, KaigiLiveEvent::Unverified(_))));
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn members_come_and_go_while_the_others_keep_talking() {
    let mut call = Call::start("kaigi-live-roster").await;
    let schema = Arc::clone(&call.schema);
    call.room.join(account(&key(3)), Some(key(3).public_key()));
    let second = call.next_block();
    call.host.events.clear();
    call.host.read_change(&second, &schema);
    call.member.read_change(&second, &schema);
    let changed = |party: &Party| party.has(|event| matches!(event, KaigiLiveEvent::Roster));
    call.until(|call| changed(&call.host) && changed(&call.member))
        .await;
    assert_eq!(call.host.live.view().unwrap().members().len(), 3);
    call.repeat(b"to the larger call").await;
    assert!(*call.host.live.channel().reads.lock().unwrap() > 0);

    // A lost connection keeps the keys.
    call.member.events.clear();
    call.member.live.channel().cut();
    call.until(|call| {
        call.member
            .has(|event| matches!(event, KaigiLiveEvent::Interrupted(Cut)))
    })
    .await;
    call.member.live.channel().connect();
    call.until(|call| {
        call.member
            .has(|event| matches!(event, KaigiLiveEvent::Connected))
    })
    .await;
    let back = |call: &Call| {
        let view = call.host.live.view().unwrap();
        call.host.live.room().listeners(view).unwrap() == [account(&key(MEMBER))]
            && call.host.live.room().present().count() == 1
    };
    call.until(back).await;
    call.repeat(b"welcome back").await;

    // The member's seat is gone, so its call is over, and the host goes on.
    call.room.leave(&account(&key(MEMBER)));
    let third = call.next_block();
    call.host.read_change(&third, &schema);
    call.member.read_change(&third, &schema);
    let ended =
        |event: &Event| matches!(event, KaigiLiveEvent::Ended(KaigiLiveEnd::<Cut>::Removed));
    call.until(|call| {
        call.member.has(ended) && call.host.live.view().unwrap().members().len() == 2
    })
    .await;
    assert!(call.member.live.next().await.is_none());
    call.host.live.speak(b"without the member").unwrap();
    assert!(!call.host.has(ended));
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_refused_reader_a_closed_call_and_a_new_key_end_the_media() {
    // A node that refuses proves nothing, so the member waits without a view.
    let mut call = Call::start("kaigi-live-refused").await;
    let schema = Arc::clone(&call.schema);
    let second = call.next_block();
    call.member.gateway.reply(Reply::Refusal(403));
    call.member.follow(&second, &schema);
    call.until(|call| {
        call.member.has(|event| {
            matches!(event, KaigiLiveEvent::Unverified(CertifiedRosterError::Read(error))
                if error.http_status() == Some(403))
        })
    })
    .await;
    assert!(call.member.live.speak(b"nobody hears this").is_err());

    // The seat names another key after the next block.
    call.room
        .set_key(&account(&key(MEMBER)), Some(key(9).public_key()));
    let third = call.next_block();
    call.member.read(&third, &schema);
    call.until(|call| {
        call.member
            .has(|event| matches!(event, KaigiLiveEvent::Ended(KaigiLiveEnd::Replaced)))
    })
    .await;

    call.room.leave(&account(&key(MEMBER)));
    call.room.call.status = iroha_data_model::kaigi::KaigiStatus::Ended;
    call.room.call.ended_at_ms = Some(call.room.call.created_at_ms);
    let last = call.next_block();
    call.host.read(&last, &schema);
    call.until(|call| {
        call.host
            .has(|event| matches!(event, KaigiLiveEvent::Ended(KaigiLiveEnd::Over)))
    })
    .await;
    assert!(call.host.gateway.0.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_hub_cannot_name_more_sessions_than_a_call_has() {
    let mut call = Call::start("labels").await;
    let live = &mut call.host.live;
    // Without a view the room hears nothing, and only the session itself keeps the labels.
    live.attached = false;
    let refused = live.refused;
    let first = 1_000;
    let known = live.session.as_ref().unwrap().1.len();
    let extra = 5;
    for label in first..first + u32::try_from(MAX_LABELS + extra).unwrap() {
        live.channel_event(KaigiChannelEvent::PeerJoined(label));
    }
    let peers = |live: &KaigiLive<Wire>| live.session.as_ref().unwrap().1.len();
    assert_eq!(peers(live), MAX_LABELS);
    assert_eq!(
        live.refused - refused,
        u64::try_from(known + extra).unwrap()
    );
    // A known label is no new session, and one that leaves makes room for another.
    live.channel_event(KaigiChannelEvent::PeerJoined(first));
    live.channel_event(KaigiChannelEvent::PeerLeft(first));
    live.channel_event(KaigiChannelEvent::PeerJoined(u32::MAX));
    assert_eq!(peers(live), MAX_LABELS);
    assert_eq!(
        live.refused - refused,
        u64::try_from(known + extra).unwrap()
    );
    // The call is full again, so the next new label is refused.
    live.channel_event(KaigiChannelEvent::PeerJoined(u32::MAX - 1));
    assert_eq!(peers(live), MAX_LABELS);
    assert_eq!(
        live.refused - refused,
        u64::try_from(known + extra + 1).unwrap()
    );
}

/// `tokio::spawn` takes only futures and results that can move to another thread.
#[test]
fn a_call_over_any_channel_can_run_in_a_task_of_its_own() {
    fn next<C: KaigiChannel>(live: &mut KaigiLive<C>) -> impl Future<Output: Send> + Send {
        live.next()
    }
    let _ = next::<Wire>;
}

#[test]
fn a_slow_transport_loses_the_oldest_media_and_keeps_the_order() {
    let payload = |media, number: usize| KaigiOutgoing {
        to: None,
        media,
        payload: number.to_le_bytes().to_vec(),
    };
    let mut outbox = Outbox::default();
    outbox.push(payload(false, 0));
    for number in 0..MAX_WAITING_MEDIA + 3 {
        outbox.push(payload(true, number));
    }
    outbox.push(payload(false, 1));
    assert_eq!((outbox.media, outbox.dropped), (MAX_WAITING_MEDIA, 3));
    assert_eq!(outbox.queue.front(), Some(&payload(false, 0)));
    assert_eq!(outbox.queue[1], payload(true, 3));
    assert_eq!(outbox.queue.back(), Some(&payload(false, 1)));
    for number in 0..MAX_WAITING_CONTROL {
        outbox.push(payload(false, number));
    }
    assert_eq!(outbox.queue.len(), MAX_WAITING_MEDIA + MAX_WAITING_CONTROL);
    assert_eq!(outbox.dropped, 5);
    // Everything before the first control payload that is left went out in order.
    outbox.remove(0);
    assert_eq!(outbox.media, MAX_WAITING_MEDIA - 1);
    outbox.clear();
    assert_eq!((outbox.queue.len(), outbox.media), (0, 0));
}
