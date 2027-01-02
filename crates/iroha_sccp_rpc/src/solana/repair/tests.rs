//! The repair client against validators on loopback sockets.

use std::{
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::{self, JoinHandle},
};

use ed25519_dalek::{Signature, VerifyingKey};
use iroha_sccp::test_support::solana::{batch, footer, parent_marker, shreds};

use super::*;

const SLOT: u64 = 482_636_300;
const REQUEST_BYTES: usize = 160;

fn synthetic(slot: u64, transactions: usize) -> Vec<Vec<u8>> {
    let transaction =
        iroha_sccp::test_support::solana::nonce_transaction(false, &[7; 32], &[8; 32]);
    let entries = vec![vec![transaction; transactions]];
    shreds(
        slot,
        slot - 1,
        9_065,
        &[
            parent_marker(1, (slot - 1, [9; 32])),
            batch(&entries),
            footer(1_798_700_000_000, None),
            batch(&[vec![]]),
        ],
    )
}

/// How a validator treats a block.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Manner {
    Honest,
    /// It drops every third request.
    Lossy,
    /// It serves shreds with changed data.
    Lying,
    /// It knows the last shred only.
    Partial,
}

struct Validator {
    peer: RepairPeer,
    served: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Validator {
    /// A validator that holds `block`.
    fn start(block: Vec<Vec<u8>>, manner: Manner) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("socket");
        socket
            .set_read_timeout(Some(Duration::from_millis(20)))
            .expect("timeout");
        let SocketAddr::V4(address) = socket.local_addr().expect("address") else {
            panic!("an IPv4 socket");
        };
        let key =
            SigningKey::from_bytes(&address.port().to_le_bytes().repeat(16).try_into().unwrap());
        let peer = RepairPeer {
            address,
            identity: key.verifying_key().to_bytes(),
        };
        let served = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let served = Arc::clone(&served);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let mut known = None;
                let mut requests = 0_u32;
                let mut buffer = [0_u8; 2_048];
                while !stop.load(Ordering::SeqCst) {
                    let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                        continue;
                    };
                    let message = &buffer[..length];
                    let token = [0x70; 32];
                    if message[..4] == TAG_PONG.to_le_bytes() {
                        assert_pong(message, &token);
                        known = Some(from);
                        continue;
                    }
                    let (tag, nonce, slot, index) = read_request(message, &peer.identity);
                    if known != Some(from) {
                        let mut ping = 0_u32.to_le_bytes().to_vec();
                        ping.extend_from_slice(&peer.identity);
                        ping.extend_from_slice(&token);
                        ping.extend_from_slice(&key.sign(&token).to_bytes());
                        socket.send_to(&ping, from).expect("ping");
                        continue;
                    }
                    requests += 1;
                    let found = match tag {
                        TAG_HIGHEST_SHRED => block.last(),
                        TAG_SHRED if manner == Manner::Partial => None,
                        TAG_SHRED => block.get(index),
                        other => panic!("request {other}"),
                    };
                    let Some(raw) = found.filter(|raw| {
                        shred_position(raw).is_some_and(|(at, _, _)| at == slot)
                            && !(manner == Manner::Lossy && requests % 3 == 0)
                    }) else {
                        continue;
                    };
                    let mut answer = raw.clone();
                    if manner == Manner::Lying && tag == TAG_SHRED {
                        answer[90] ^= 1;
                    }
                    answer.extend_from_slice(&nonce.to_le_bytes());
                    served.fetch_add(1, Ordering::SeqCst);
                    socket.send_to(&answer, from).expect("answer");
                }
            })
        };
        Self {
            peer,
            served,
            stop,
            thread: Some(thread),
        }
    }

    fn served(&self) -> u32 {
        self.served.load(Ordering::SeqCst)
    }
}

impl Drop for Validator {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let result = self.thread.take().map(JoinHandle::join);
        assert!(
            thread::panicking() || matches!(result, Some(Ok(()))),
            "the validator refused a message"
        );
    }
}

/// Tag, nonce, slot and index of a request, after the checks that validators make.
fn read_request(message: &[u8], identity: &[u8; 32]) -> (u32, u32, u64, usize) {
    assert_eq!(message.len(), REQUEST_BYTES);
    let signature = Signature::from_bytes(message[4..68].try_into().unwrap());
    let sender = VerifyingKey::from_bytes(message[68..100].try_into().unwrap()).unwrap();
    let signed = [&message[..4], &message[68..]].concat();
    sender
        .verify_strict(&signed, &signature)
        .expect("signature");
    assert_eq!(&message[100..132], identity, "recipient");
    let sent = u64::from_le_bytes(message[132..140].try_into().unwrap());
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    assert!(now.as_millis().abs_diff(u128::from(sent)) < 600_000, "time");
    (
        u32::from_le_bytes(message[..4].try_into().unwrap()),
        u32::from_le_bytes(message[140..144].try_into().unwrap()),
        u64::from_le_bytes(message[144..152].try_into().unwrap()),
        usize::try_from(u64::from_le_bytes(message[152..160].try_into().unwrap())).unwrap(),
    )
}

fn assert_pong(message: &[u8], token: &[u8; 32]) {
    assert_eq!(message.len(), PING_BYTES);
    let sender = VerifyingKey::from_bytes(message[4..36].try_into().unwrap()).unwrap();
    let expected: [u8; 32] = Sha256::digest([&b"SOLANA_PING_PONG"[..], token].concat()).into();
    assert_eq!(message[36..68], expected);
    let signature = Signature::from_bytes(message[68..].try_into().unwrap());
    sender
        .verify_strict(&expected, &signature)
        .expect("pong signature");
}

fn client() -> RepairClient {
    RepairClient::new(PollBudget::new()).expect("client")
}

fn peers(validators: &[Validator]) -> Vec<RepairPeer> {
    validators.iter().map(|validator| validator.peer).collect()
}

#[test]
fn a_block_is_read_from_several_validators_at_once() {
    let raw = synthetic(SLOT, 300);
    let expected = SolanaShredBlockV1::new(raw.clone())
        .expect("block")
        .block_id();
    let validators: Vec<_> = (0..3)
        .map(|_| Validator::start(raw.clone(), Manner::Honest))
        .collect();
    let client = client();
    for _ in 0..2 {
        let block = client.block(SLOT, &peers(&validators)).expect("block");
        assert_eq!((block.slot(), block.block_id()), (SLOT, expected));
    }
    let served = validators.iter().filter(|peer| peer.served() > 20).count();
    assert!(served >= 2, "the shreds came from {served} validators");
}

#[test]
fn lost_packets_are_asked_for_again() {
    let validator = Validator::start(synthetic(SLOT, 20), Manner::Lossy);
    client().block(SLOT, &[validator.peer]).expect("block");
}

#[test]
fn a_block_that_only_a_liar_serves_is_invalid() {
    let raw = synthetic(SLOT, 5);
    let liar = Validator::start(raw.clone(), Manner::Lying);
    assert!(matches!(
        client().block(SLOT, &[liar.peer]),
        Err(RepairError::Invalid { slot: SLOT, .. })
    ));
    let honest = Validator::start(raw, Manner::Honest);
    client()
        .block(SLOT, &[liar.peer, honest.peer])
        .expect("the honest validator alone serves the block");
}

#[test]
fn a_block_that_no_validator_holds_is_reported() {
    let other = Validator::start(synthetic(SLOT + 1, 1), Manner::Honest);
    let failure = client().block(SLOT, &[other.peer]).expect_err("no block");
    assert_eq!(
        failure,
        RepairError::NotHeld {
            slot: SLOT,
            asked: 1
        }
    );
    assert_eq!(
        failure.to_string(),
        format!("none of 1 Solana validators serves the block of slot {SLOT}")
    );
}

#[test]
fn a_used_up_poll_reads_nothing() {
    let budget = PollBudget::new();
    let _guard = budget.start(Duration::ZERO);
    let client = RepairClient::new(budget.clone()).expect("client");
    let validator = Validator::start(synthetic(SLOT, 1), Manner::Partial);
    assert_eq!(
        client.block(SLOT, &[validator.peer]).expect_err("no time"),
        RepairError::OutOfTime
    );
}

#[test]
fn only_pings_are_answered_with_a_pong() {
    let client = client();
    let mut ping = 2_u32.to_le_bytes().to_vec();
    ping.extend_from_slice(&[3; 32]);
    ping.extend_from_slice(&[4; 32]);
    ping.extend_from_slice(&[5; 64]);
    assert_pong(&client.pong(&ping).expect("pong"), &[4; 32]);
    assert_eq!(client.pong(&ping[1..]), None);
    ping[0] = 7;
    assert_eq!(client.pong(&ping), None);
    assert_eq!(client.pong(&[]), None);
}

#[test]
fn a_shred_names_its_slot_index_and_flags() {
    let raw = synthetic(SLOT, 1);
    let last = raw.last().expect("shreds");
    let index = u32::try_from(raw.len() - 1).expect("index");
    assert_eq!(shred_position(last), Some((SLOT, index, LAST_SHRED)));
    assert_eq!(shred_position(&last[1..]), None);
}
