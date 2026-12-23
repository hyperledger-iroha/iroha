//! Whole calls over a hub that can lose, delay and misdirect payloads.

use super::*;
use crate::kaigi::tests::{Room, account, empty_room, identity, key, room};

/// What a real hub does: labels, fan-out and no understanding of the payloads.
#[derive(Default)]
struct Hub {
    rooms: BTreeMap<u32, KaigiRoom>,
    last: u32,
    heard: Vec<(u32, AccountId, Vec<u8>)>,
    refused: Vec<(u32, u32, KaigiMediaError)>,
    carried: Vec<(u32, KaigiOutgoing)>,
}

impl Hub {
    fn enter(&mut self, view: KaigiMediaView<'_>, member: &KeyPair) -> u32 {
        self.connect(view, KaigiRoom::new(identity(member)))
    }

    fn connect(&mut self, view: KaigiMediaView<'_>, mut room: KaigiRoom) -> u32 {
        self.last += 1;
        let label = self.last;
        let present: Vec<_> = self.rooms.keys().copied().collect();
        room.joined(view, label, &present).unwrap();
        for other in self.rooms.values_mut() {
            other.peer_joined(view, label).unwrap();
        }
        self.rooms.insert(label, room);
        label
    }

    fn drop_connection(&mut self, label: u32) -> KaigiRoom {
        let room = self.rooms.remove(&label).unwrap();
        for other in self.rooms.values_mut() {
            other.peer_left(label);
        }
        room
    }

    fn room(&mut self, label: u32) -> &mut KaigiRoom {
        self.rooms.get_mut(&label).unwrap()
    }

    fn take(&mut self) -> Vec<(u32, KaigiOutgoing)> {
        let mut out = Vec::new();
        for (label, room) in &mut self.rooms {
            while let Some(message) = room.next_outgoing() {
                out.push((*label, message));
            }
        }
        out
    }

    fn deliver(&mut self, view: KaigiMediaView<'_>, from: u32, message: &KaigiOutgoing) {
        for (label, room) in &mut self.rooms {
            if *label == from || message.to.is_some_and(|to| to != *label) {
                continue;
            }
            match room.receive(view, from, &message.payload) {
                Ok(Some(heard)) => self.heard.push((*label, heard.speaker, heard.media)),
                Ok(None) => {}
                Err(error) => self.refused.push((*label, from, error)),
            }
        }
    }

    /// Carry payloads until nobody has anything more to say.
    fn run(&mut self, view: KaigiMediaView<'_>) {
        for _ in 0..100 {
            let messages = self.take();
            if messages.is_empty() {
                return;
            }
            for (from, message) in messages {
                self.deliver(view, from, &message);
                self.carried.push((from, message));
            }
        }
        panic!("the rooms never come to rest");
    }

    fn update(&mut self, view: KaigiMediaView<'_>) {
        for room in self.rooms.values_mut() {
            room.update(view).unwrap();
        }
        self.run(view);
    }

    /// Let one member say something, and return who heard exactly that.
    fn say(&mut self, view: KaigiMediaView<'_>, speaker: u32, media: &[u8]) -> Vec<u32> {
        self.heard.clear();
        self.room(speaker).speak(view, media).unwrap();
        self.run(view);
        let owner = self.rooms[&speaker].identity.owner().clone();
        assert!(
            self.heard
                .iter()
                .all(|(_, from, heard)| *from == owner && heard == media)
        );
        self.heard.iter().map(|(label, ..)| *label).collect()
    }

    /// Handshakes begun since the last call of this function.
    fn offers(&mut self) -> usize {
        std::mem::take(&mut self.carried)
            .iter()
            .filter(|(_, message)| matches!(decode(message), Message::Offer(_)))
            .count()
    }
}

fn decode(message: &KaigiOutgoing) -> Message {
    norito::decode_canonical(&message.payload).unwrap()
}

/// A connected call in which the host speaks.
fn meeting(members: &[&KeyPair]) -> (Room, KaigiMediaRoster, Hub, Vec<u32>) {
    let host = key(1);
    let room = room(&host, members);
    let state = room.roster();
    let mut hub = Hub::default();
    let labels: Vec<_> = std::iter::once(&host)
        .chain(members.iter().copied())
        .map(|member| hub.enter(state.at(20), member))
        .collect();
    hub.run(state.at(20));
    hub.room(labels[0]).start_speaking(state.at(20)).unwrap();
    hub.run(state.at(20));
    (room, state, hub, labels)
}

#[test]
fn everybody_hears_every_speaker_and_the_hub_sees_no_account() {
    let (a, b) = (key(2), key(3));
    let (_, state, mut hub, labels) = meeting(&[&a, &b]);
    let view = state.at(21);
    let [host, a_label, b_label] = labels[..] else {
        panic!("three members")
    };
    assert_eq!(hub.say(view, host, b"welcome"), [a_label, b_label]);
    hub.room(a_label).start_speaking(view).unwrap();
    hub.run(view);
    assert_eq!(hub.say(view, a_label, b"thank you"), [host, b_label]);
    assert_eq!(hub.room(b_label).speakers(view).count(), 2, "two streams");
    let listeners = hub.rooms[&host].listeners(view).unwrap();
    assert_eq!(listeners.len(), 2);
    assert!(!listeners.contains(&account(&key(1))));
    assert!(hub.refused.is_empty(), "{:?}", hub.refused);
    // Two speakers and two listeners each.
    let media = [&b"welcome"[..], b"thank you"];
    for (_, message) in &hub.carried {
        for owner in [account(&key(1)), account(&a), account(&b)] {
            let id = owner.id_bytes();
            assert!(
                !message
                    .payload
                    .windows(id.as_bytes().len())
                    .any(|part| part == id.as_bytes())
            );
        }
        for plain in media {
            assert!(
                !message
                    .payload
                    .windows(plain.len())
                    .any(|part| part == plain)
            );
        }
        assert_eq!(message.media, matches!(decode(message), Message::Frame(_)));
    }
    assert_eq!(hub.offers(), 4);
    // Frames are only for those who take part, and nothing is sent for nothing.
    hub.room(host).stop_speaking();
    assert_eq!(
        hub.room(host).speak(view, b"muted"),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(hub.room(host).speak(view, b""), Err(KaigiMediaError::Frame));
}

#[test]
fn joins_and_departures_cost_one_handshake_and_change_the_key() {
    let (a, b, c) = (key(2), key(3), key(4));
    let (mut room, state, mut hub, labels) = meeting(&[&a, &b]);
    assert_eq!(hub.offers(), 2);
    let host = labels[0];
    hub.say(state.at(21), host, b"before");
    let before = hub.carried.last().unwrap().1.clone();

    room.join(account(&c), Some(c.public_key()));
    let joined = room.roster();
    let view = joined.at(22);
    let newcomer = hub.enter(view, &c);
    hub.run(view);
    assert_eq!(hub.offers(), 1);
    assert_eq!(
        hub.say(view, host, b"hello c"),
        [labels[1], labels[2], newcomer]
    );
    hub.refused.clear();
    hub.deliver(view, host, &before);
    assert!(
        hub.refused
            .contains(&(newcomer, host, KaigiMediaError::Authentication))
    );

    // The host evicts b, whose application goes on listening with what it has.
    room.leave(&account(&b));
    let left = room.roster();
    let view = left.at(23);
    let mut evicted = hub.drop_connection(labels[2]);
    hub.offers();
    hub.update(view);
    assert_eq!(hub.say(view, host, b"without b"), [labels[1], newcomer]);
    assert_eq!(evicted.update(view), Err(KaigiMediaError::Membership));
    for (from, message) in std::mem::take(&mut hub.carried) {
        assert!(!matches!(decode(&message), Message::Offer(_)));
        assert!(!matches!(
            evicted.receive(joined.at(23), from, &message.payload),
            Ok(Some(_))
        ));
    }
}

#[test]
fn members_whose_rosters_differ_for_a_moment_still_find_each_other() {
    let (host, a, b) = (key(1), key(2), key(3));
    for newcomer_first in [true, false] {
        let mut room = room(&host, &[&a]);
        let old = room.roster();
        let mut hub = Hub::default();
        let speaker = hub.enter(old.at(20), &host);
        let listener = hub.enter(old.at(20), &a);
        hub.run(old.at(20));
        hub.room(speaker).start_speaking(old.at(20)).unwrap();
        hub.run(old.at(20));
        room.join(account(&b), Some(b.public_key()));
        let new = room.roster();
        // The newcomer knows the new roster. The others learn about it one after the other.
        let mut fresh = KaigiRoom::new(identity(&b));
        fresh.joined(new.at(21), 9, &[speaker, listener]).unwrap();
        for label in [speaker, listener] {
            hub.room(label).peer_joined(old.at(21), 9).unwrap();
        }
        hub.rooms.insert(9, fresh);
        let order = if newcomer_first {
            [listener, speaker]
        } else {
            [speaker, listener]
        };
        let mut behind = vec![speaker, listener];
        for next in std::iter::once(None).chain(order.map(Some)) {
            if let Some(next) = next {
                behind.retain(|label| *label != next);
                hub.room(next).update(new.at(22)).unwrap();
            }
            loop {
                let messages = hub.take();
                if messages.is_empty() {
                    break;
                }
                for (from, message) in messages {
                    for label in [speaker, listener, 9] {
                        if label == from || message.to.is_some_and(|to| to != label) {
                            continue;
                        }
                        let state = if behind.contains(&label) { &old } else { &new };
                        let _ = hub
                            .room(label)
                            .receive(state.at(22), from, &message.payload);
                    }
                }
            }
        }
        assert_eq!(hub.say(new.at(23), speaker, b"all here"), [listener, 9]);
    }
}

#[test]
fn a_key_from_a_speaker_with_a_later_block_waits_for_the_listener() {
    let (host, a) = (key(1), key(2));
    let state = room(&host, &[&a]).roster();
    let mut hub = Hub::default();
    let speaker = hub.enter(state.at(30), &host);
    let listener = hub.enter(state.at(20), &a);
    // The listener has not seen the block at 30, but the roster is the same.
    hub.run(state.at(30));
    let mut hub = Hub::default();
    let mut tx = KaigiRoom::new(identity(&host));
    let mut rx = KaigiRoom::new(identity(&a));
    tx.joined(state.at(30), speaker, &[listener]).unwrap();
    rx.joined(state.at(20), listener, &[speaker]).unwrap();
    tx.start_speaking(state.at(30)).unwrap();
    for _ in 0..6 {
        while let Some(message) = tx.next_outgoing() {
            let _ = rx.receive(state.at(20), speaker, &message.payload);
        }
        while let Some(message) = rx.next_outgoing() {
            tx.receive(state.at(30), listener, &message.payload)
                .unwrap();
        }
    }
    assert_eq!(rx.speakers(state.at(20)).count(), 0);
    rx.update(state.at(30)).unwrap();
    assert_eq!(
        rx.speakers(state.at(30)).collect::<Vec<_>>(),
        [&account(&host)]
    );
    hub.rooms.insert(speaker, tx);
    hub.rooms.insert(listener, rx);
    assert_eq!(hub.say(state.at(31), speaker, b"in time"), [listener]);
}

#[test]
fn nobody_can_take_anothers_place_or_disturb_the_room() {
    let (a, mallory) = (key(2), key(3));
    let (_, state, mut hub, labels) = meeting(&[&a, &mallory]);
    let view = state.at(21);
    let [host, victim, attacker] = labels[..] else {
        panic!("three members")
    };
    let hello = hub
        .carried
        .iter()
        .find(|(from, message)| *from == victim && matches!(decode(message), Message::Hello(_)))
        .unwrap()
        .1
        .payload
        .clone();
    let wrap = |message: Message| encode(&message).unwrap();
    let Message::Hello(claim) = norito::decode_canonical(&hello).unwrap() else {
        unreachable!()
    };
    let theirs = identity(&mallory)
        .seal(&Hello::message(&claim.seat, attacker, claim.want).unwrap())
        .unwrap();
    let mut signed = claim.clone();
    signed.seal.signature.clone_from(&theirs.signature);
    let mut own = claim.clone();
    own.seal = theirs;
    let mut asking = claim;
    assert_eq!(asking.want, Want::Key, "a new listener has none");
    asking.want = Want::Both;
    for forged in [
        hello,
        wrap(Message::Hello(own)),
        wrap(Message::Hello(signed)),
        wrap(Message::Hello(asking)),
        wrap(Message::Offer(vec![1; 40])),
        wrap(Message::Key(vec![1; 40])),
        wrap(Message::Answer([1; 32], vec![1; 40])),
        wrap(Message::Frame(vec![1; 40])),
        wrap(Message::Offer(vec![1; MAX_CONTROL_BYTES])),
        vec![0; MAX_WIRE_BYTES + 1],
        b"not a message".to_vec(),
    ] {
        assert!(hub.room(host).receive(view, attacker, &forged).is_err());
    }
    assert!(hub.room(host).receive(view, 77, b"nobody").is_err());
    hub.run(view);
    assert_eq!(hub.say(view, host, b"undisturbed"), [victim, attacker]);
    // The host's own claim says nothing when it comes back from somebody else.
    let own = hub
        .carried
        .iter()
        .find(|(from, message)| *from == host && matches!(decode(message), Message::Hello(_)))
        .unwrap()
        .1
        .payload
        .clone();
    assert!(hub.room(host).receive(view, attacker, &own).is_err());
}

#[test]
fn an_interrupted_connection_keeps_its_keys_and_catches_up() {
    let (a, b) = (key(2), key(3));
    let (mut room, state, mut hub, labels) = meeting(&[&a, &b]);
    let [host, a_label, b_label] = labels[..] else {
        panic!("three members")
    };
    hub.offers();
    // The listener is away for a moment, and comes back under another label.
    let away = hub.drop_connection(a_label);
    assert_eq!(hub.say(state.at(21), host, b"missed"), [b_label]);
    let back = hub.connect(state.at(22), away);
    hub.run(state.at(22));
    assert_eq!(hub.say(state.at(22), host, b"again"), [b_label, back]);
    assert_eq!(hub.offers(), 0);
    // The key changes while the listener is away.
    let away = hub.drop_connection(back);
    room.leave(&account(&b));
    hub.drop_connection(b_label);
    let left = room.roster();
    hub.update(left.at(23));
    assert!(hub.say(left.at(23), host, b"to nobody").is_empty());
    let back = hub.connect(left.at(24), away);
    hub.run(left.at(24));
    assert_eq!(hub.say(left.at(24), host, b"new key"), [back]);
    assert_eq!(hub.offers(), 0);
    // The speaker reconnects.
    let away = hub.drop_connection(host);
    let speaker = hub.connect(left.at(25), away);
    hub.run(left.at(25));
    assert_eq!(hub.say(left.at(25), speaker, b"I am back"), [back]);
    assert_eq!(hub.offers(), 0);
}

#[test]
fn only_speakers_ask_who_is_there() {
    let members: Vec<_> = (2..=9).map(key).collect();
    let (_, state, mut hub, labels) = meeting(&members.iter().collect::<Vec<_>>());
    let host = account(&key(1));
    let claims = |hub: &mut Hub| {
        std::mem::take(&mut hub.carried)
            .iter()
            .filter(|(_, message)| matches!(decode(message), Message::Hello(_)))
            .count()
    };
    // One question to all and one answer each. The listeners learn nothing of each other.
    assert_eq!(claims(&mut hub), 1 + members.len());
    assert_eq!(hub.rooms[&labels[0]].present().count(), members.len());
    for label in &labels[1..] {
        assert_eq!(hub.rooms[label].present().collect::<Vec<_>>(), [&host]);
    }
    // One question and one answer for somebody who comes back.
    let view = state.at(21);
    let away = hub.drop_connection(labels[1]);
    let back = hub.connect(view, away);
    hub.run(view);
    assert_eq!(claims(&mut hub), 2);
    // Repeating a question brings no second answer.
    let question = Hello::message(&view.seat_tag(&host).unwrap(), labels[0], Want::Claim).unwrap();
    let question = encode(&Message::Hello(Hello {
        seat: view.seat_tag(&host).unwrap(),
        want: Want::Claim,
        seal: identity(&key(1)).seal(&question).unwrap(),
    }))
    .unwrap();
    for _ in 0..3 {
        let room = hub.room(back);
        assert_eq!(room.receive(view, labels[0], &question), Ok(None));
        assert!(room.next_outgoing().is_none());
    }
    assert_eq!(
        hub.say(view, labels[0], b"all here"),
        [&labels[2..], &[back]].concat()
    );
}

#[test]
fn a_question_that_got_lost_is_made_good_by_the_listener() {
    let a = key(2);
    let (_, state, mut hub, labels) = meeting(&[&a]);
    let (host, view) = (labels[0], state.at(21));
    hub.drop_connection(labels[1]);
    let listener = hub.enter(view, &a);
    assert_eq!(hub.take().len(), 1, "the question, which nobody gets");
    assert!(hub.say(view, host, b"unheard").is_empty());
    assert_eq!(hub.refused, [(listener, host, KaigiMediaError::Membership)]);
    hub.update(view);
    assert_eq!(hub.rooms[&host].present().count(), 0, "not at once");
    *hub.room(listener).deaf.get_mut(&host).unwrap() -= ASK_TIME;
    hub.update(view);
    assert_eq!(hub.say(view, host, b"heard"), [listener]);
    assert!(hub.rooms[&listener].deaf.is_empty());
}

#[test]
fn a_gap_in_one_members_view_needs_no_new_connection() {
    let a = key(2);
    for speaker_had_it in [true, false] {
        let (room, state, mut hub, labels) = meeting(&[&a]);
        let [host, listener] = labels[..] else {
            panic!("two members")
        };
        assert_eq!(hub.say(state.at(21), host, b"before"), [listener]);
        // The certified reads of one member failed for a while. The other knows nothing of it.
        let mut again = room.roster();
        again.continuity = Some(Arc::default());
        let (affected, other) = if speaker_had_it {
            (host, listener)
        } else {
            (listener, host)
        };
        let view = |label| {
            let state = if label == affected { &again } else { &state };
            state.at(22)
        };
        let carry = |hub: &mut Hub| {
            for _ in 0..10 {
                for (from, message) in hub.take() {
                    let to = if from == host { listener } else { host };
                    let heard = hub.room(to).receive(view(to), from, &message.payload);
                    if let Ok(Some(heard)) = heard {
                        hub.heard.push((to, heard.speaker, heard.media));
                    }
                }
            }
        };
        let hears = |hub: &Hub| hub.rooms[&listener].speakers(view(listener)).count() == 1;
        hub.room(affected)
            .resumed(view(affected), &[other])
            .unwrap();
        assert_eq!(hub.rooms[&affected].present().count(), 1, "claims hold");
        if !speaker_had_it {
            // The speaker still counts on the old link, and nobody has to speak to correct it.
            assert!(!hears(&hub));
            *hub.room(listener).deaf.get_mut(&host).unwrap() -= ASK_TIME;
            hub.room(listener).update(view(listener)).unwrap();
            carry(&mut hub);
            assert!(!hears(&hub), "the pause between two offers holds");
            for peer in hub.room(host).peers.values_mut() {
                peer.retry_at -= RETRY_TIME;
            }
            hub.room(host).update(view(host)).unwrap();
        }
        carry(&mut hub);
        assert!(hears(&hub));
        hub.heard.clear();
        hub.room(host).speak(view(host), b"after").unwrap();
        carry(&mut hub);
        assert_eq!(hub.heard, [(listener, account(&key(1)), b"after".to_vec())]);
        assert!(hub.rooms[&listener].deaf.is_empty());
    }
}

#[test]
fn a_member_that_resumes_finds_the_sessions_that_changed_meanwhile() {
    let (a, b) = (key(2), key(3));
    let (_, state, mut hub, labels) = meeting(&[&a, &b]);
    let [host, a_label, b_label] = labels[..] else {
        panic!("three members")
    };
    let view = state.at(21);
    // While the speaker had no view, one listener came back under another label.
    let mut back = hub.rooms.remove(&b_label).unwrap();
    back.joined(view, 9, &[host, a_label]).unwrap();
    hub.rooms.insert(9, back);
    hub.room(a_label).peer_left(b_label);
    hub.room(a_label).peer_joined(view, 9).unwrap();
    hub.room(host).resumed(view, &[a_label, 9]).unwrap();
    hub.run(view);
    assert_eq!(hub.rooms[&host].labels.len(), 2);
    assert_eq!(hub.say(view, host, b"all here"), [a_label, 9]);
    assert_eq!(
        hub.room(host).resumed(view, &vec![7; MAX_LABELS + 1]),
        Err(KaigiMediaError::Membership)
    );
}

#[test]
fn a_restarted_listener_gets_a_key_with_its_first_claim() {
    let a = key(2);
    let (_, state, mut hub, labels) = meeting(&[&a]);
    let (host, view) = (labels[0], state.at(21));
    // The speaker still counts on the link that ended with the listener's old application.
    hub.drop_connection(labels[1]);
    hub.offers();
    let listener = hub.enter(view, &a);
    hub.run(view);
    assert_eq!(hub.offers(), 1);
    assert_eq!(hub.say(view, host, b"heard"), [listener]);
}

#[test]
fn a_listener_that_lost_its_key_asks_for_another() {
    let a = key(2);
    let (_, state, mut hub, labels) = meeting(&[&a]);
    let [host, listener] = labels[..] else {
        panic!("two members")
    };
    let view = state.at(21);
    // As if the hub had lost the key package.
    hub.room(listener).voices.clear();
    assert!(hub.say(view, host, b"unheard").is_empty());
    hub.offers();
    hub.update(view);
    assert_eq!(hub.offers(), 0, "not at once, the key may be on its way");
    *hub.room(listener).deaf.get_mut(&host).unwrap() -= ASK_TIME;
    hub.update(view);
    assert_eq!(hub.offers(), 0, "the pause between two offers holds");
    for peer in hub.room(host).peers.values_mut() {
        peer.retry_at -= RETRY_TIME;
    }
    hub.update(view);
    assert_eq!(hub.offers(), 1);
    assert_eq!(hub.say(view, host, b"heard"), [listener]);
}

#[test]
fn silent_members_get_offers_again_and_stop_nobody() {
    let (host, eager) = (key(1), key(2));
    let mut room = empty_room(&host, KaigiPrivacyMode::Transparent);
    let silent: Vec<_> = (0..=OFFERS_PER_STEP)
        .map(|n| {
            let mut seed = vec![9; 32];
            seed[..8].copy_from_slice(&(n as u64).to_le_bytes());
            KeyPair::try_from_seed(seed, Algorithm::Ed25519).unwrap()
        })
        .collect();
    for member in silent.iter().chain([&eager]) {
        room.join(account(member), Some(member.public_key()));
    }
    let state = room.roster();
    let view = state.at(20);
    let mut speaker = KaigiRoom::new(identity(&host));
    let labels: Vec<_> = (10..).take(silent.len()).collect();
    speaker.joined(view, 1, &labels).unwrap();
    assert!(speaker.next_outgoing().is_none(), "nobody asked");
    speaker.start_speaking(view).unwrap();
    let question = speaker.next_outgoing().unwrap();
    assert!(question.to.is_none() && speaker.next_outgoing().is_none());
    let claims: Vec<_> = labels
        .iter()
        .zip(&silent)
        .map(|(label, member)| {
            let mut listener = KaigiRoom::new(identity(member));
            listener.joined(view, *label, &[1]).unwrap();
            assert!(listener.next_outgoing().is_none(), "a listener waits");
            listener.receive(view, 1, &question.payload).unwrap();
            let claim = listener.next_outgoing().unwrap();
            assert!(claim.to == Some(1) && listener.next_outgoing().is_none());
            (*label, claim.payload)
        })
        .collect();
    let claim = |speaker: &mut KaigiRoom| {
        for (label, hello) in &claims {
            speaker.receive(view, *label, hello).unwrap();
        }
    };
    let offers = |speaker: &mut KaigiRoom| {
        std::iter::from_fn(|| speaker.next_outgoing())
            .filter(|message| matches!(decode(message), Message::Offer(_)))
            .count()
    };
    claim(&mut speaker);
    assert_eq!(offers(&mut speaker), silent.len());
    // Claiming the seat again and again brings no second offer.
    claim(&mut speaker);
    speaker.speak(view, b"nobody answers").unwrap();
    speaker.update(view).unwrap();
    assert_eq!(offers(&mut speaker), 0);

    // Somebody who does answer is served at once.
    let carry = |from: &mut KaigiRoom, label: u32, to: &mut KaigiRoom| {
        std::iter::from_fn(|| from.next_outgoing())
            .filter_map(|message| to.receive(view, label, &message.payload).unwrap())
            .count()
    };
    let mut listener = KaigiRoom::new(identity(&eager));
    listener.joined(view, 2, &[1]).unwrap();
    speaker.peer_joined(view, 2).unwrap();
    for _ in 0..3 {
        carry(&mut speaker, 1, &mut listener);
        carry(&mut listener, 2, &mut speaker);
    }
    speaker.speak(view, b"still here").unwrap();
    assert_eq!(carry(&mut speaker, 1, &mut listener), 1);

    // The others get another chance, a limited number in one step.
    for pending in speaker.speaking.as_mut().unwrap().pending.values_mut() {
        pending.sent -= ANSWER_TIME;
    }
    speaker.update(view).unwrap();
    assert_eq!(offers(&mut speaker), 0, "not before the pause is over");
    for peer in speaker.peers.values_mut() {
        peer.retry_at -= RETRY_TIME;
    }
    speaker.update(view).unwrap();
    assert_eq!(offers(&mut speaker), OFFERS_PER_STEP);
    speaker.update(view).unwrap();
    assert_eq!(offers(&mut speaker), silent.len() - OFFERS_PER_STEP);
    assert_eq!(speaker.listeners(view).unwrap(), [account(&eager)]);
    assert_eq!(speaker.present().count(), silent.len() + 1);
}

#[test]
fn a_spent_key_is_replaced_without_a_handshake_and_links_are_renewed_early() {
    let (_, state, mut hub, labels) = meeting(&[&key(2), &key(3)]);
    let host = labels[0];
    let view = state.at(21);
    hub.offers();
    let speaking = hub.room(host).speaking.as_mut().unwrap();
    speaking.stream.as_mut().unwrap().spend_payload_for_test();
    assert_eq!(hub.say(view, host, b"next key"), labels[1..]);
    assert_eq!(hub.offers(), 0);
    let later = u64::try_from(RENEW_AGE.as_millis()).unwrap() + 21;
    hub.update(state.at(later));
    assert_eq!(hub.offers(), 0, "the last offers were just made");
    for peer in hub.room(host).peers.values_mut() {
        peer.retry_at -= RETRY_TIME;
    }
    hub.update(state.at(later));
    assert_eq!(hub.offers(), 2);
    // The renewed link brought the same key. An old frame stays spent.
    assert_eq!(hub.say(state.at(later), host, b"once"), labels[1..]);
    let frame = hub.carried.last().unwrap().1.clone();
    hub.refused.clear();
    hub.deliver(state.at(later), host, &frame);
    assert_eq!(
        hub.refused,
        [
            (labels[1], host, KaigiMediaError::Replay),
            (labels[2], host, KaigiMediaError::Replay)
        ]
    );
}

#[test]
fn a_room_follows_its_own_seat_and_the_end_of_the_call() {
    let (host, a) = (key(1), key(2));
    let mut room = room(&host, &[]);
    let mut member = KaigiRoom::new(identity(&a));
    let state = room.roster();
    assert_eq!(
        member.joined(state.at(20), 2, &[1]),
        Err(KaigiMediaError::Membership)
    );
    // The join is committed before the media key is.
    room.join(account(&a), None);
    assert_eq!(
        member.update(room.roster().at(21)),
        Err(KaigiMediaError::MediaKey)
    );
    assert!(member.next_outgoing().is_none());
    room.set_key(&account(&a), Some(a.public_key()));
    let state = room.roster();
    member.update(state.at(22)).unwrap();
    assert!(member.next_outgoing().is_none(), "nobody asked");
    member.start_speaking(state.at(22)).unwrap();
    assert!(matches!(
        decode(&member.next_outgoing().unwrap()),
        Message::Hello(hello) if hello.want == Want::Claim
    ));
    // Alone with a stream: there is nobody to speak to, and that is no error.
    room.set_key(&account(&host), None);
    let alone = room.roster();
    member.start_speaking(alone.at(23)).unwrap();
    while member.next_outgoing().is_some() {}
    member.speak(alone.at(23), b"anybody?").unwrap();
    assert!(member.next_outgoing().is_none());
    room.leave(&account(&a));
    room.call.status = KaigiStatus::Ended;
    room.call.ended_at_ms = Some(30);
    let ended = room.roster();
    assert_eq!(member.update(ended.at(30)), Err(KaigiMediaError::Inactive));
    assert_eq!(
        member.speak(ended.at(30), b"late"),
        Err(KaigiMediaError::Inactive)
    );
}
