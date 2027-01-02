//! UDP client of the validators' repair port.
//!
//! Solana's JSON-RPC serves neither shreds nor block ids nor finality certificates. Validators
//! serve the shreds of the blocks they hold to every node that answers a ping, so that others can
//! repair blocks they received in part. A block's footer carries the certificate of an earlier
//! block, so the shreds of a few blocks are all that a proof needs.
//!
//! The client asks several validators at once and spreads the shreds of a block over those that
//! hold it. A validator that lies can only spoil the attempt: the Merkle tree over the shreds
//! must close, and the light client checks its root against the votes of the cluster.

use std::{
    collections::{BTreeMap, VecDeque},
    fmt, io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ed25519_dalek::{Signer as _, SigningKey};
use iroha_sccp::solana_source::{SOLANA_DATA_SHRED_BYTES, SolanaShredBlockV1, SolanaSourceError};
use rand::Rng as _;
use sha2::{Digest as _, Sha256};

use crate::{
    PollBudget,
    ton::adnl::{AdnlError, os_random},
};

/// Validators asked for a block at the same time.
const PROBED_AT_ONCE: usize = 24;
/// Validators asked for one block before the client gives up.
const MAX_PROBED: usize = 120;
/// Holders of a block after which no more answers are awaited.
const ENOUGH_HOLDERS: usize = 6;
/// Time to answer whether a validator holds a block, including the ping before the first answer.
const PROBE_TIME: Duration = Duration::from_millis(1_800);
/// Time after which an unanswered request is sent again.
const RESEND_AFTER: Duration = Duration::from_millis(300);
/// Time to fetch the shreds of one block.
const FETCH_TIME: Duration = Duration::from_secs(20);
/// Open requests to one validator.
const OPEN_PER_PEER: usize = 48;
/// Open requests to all validators.
const OPEN_REQUESTS: usize = 256;
/// Attempts to fetch one shred.
const MAX_ATTEMPTS: u32 = 12;
/// Most shreds of a block (Solana's limit of data shreds in a slot).
const MAX_BLOCK_SHREDS: u32 = 32_768;
/// Validators asked one by one after a block of several did not close.
const SINGLE_HOLDERS: usize = 3;

const TAG_PONG: u32 = 7;
const TAG_SHRED: u32 = 8;
const TAG_HIGHEST_SHRED: u32 = 9;
/// Tag, sender, token and signature.
const PING_BYTES: usize = 4 + 32 + 32 + 64;
/// Tags of a ping before an answer about shreds and before one about block ids.
const PING_TAGS: [u32; 2] = [0, 2];
/// The flags of a block's last shred.
const LAST_SHRED: u8 = 0xc0;

/// A validator that serves repairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepairPeer {
    /// Address of its repair port.
    pub address: SocketAddrV4,
    /// Its node identity.
    pub identity: [u8; 32],
}

/// Why no validator served a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairError {
    /// The local socket failed.
    Socket(String),
    /// No asked validator holds the block.
    NotHeld {
        /// Slot of the block.
        slot: u64,
        /// Number of validators asked.
        asked: usize,
    },
    /// Its holders did not deliver every shred in time.
    Incomplete {
        /// Slot of the block.
        slot: u64,
        /// Number of shreds that are missing.
        missing: usize,
    },
    /// The delivered shreds are not one block.
    Invalid {
        /// Slot of the block.
        slot: u64,
        /// What is wrong with them.
        error: SolanaSourceError,
    },
    /// The time of the poll is used up.
    OutOfTime,
}

impl fmt::Display for RepairError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(detail) => write!(formatter, "UDP socket: {detail}"),
            Self::NotHeld { slot, asked } => write!(
                formatter,
                "none of {asked} Solana validators serves the block of slot {slot}"
            ),
            Self::Incomplete { slot, missing } => write!(
                formatter,
                "{missing} shreds of the Solana block of slot {slot} were not served"
            ),
            Self::Invalid { slot, error } => {
                write!(formatter, "the served Solana block of slot {slot}: {error}")
            }
            Self::OutOfTime => formatter.write_str("the time to read Solana blocks is used up"),
        }
    }
}

impl std::error::Error for RepairError {}

impl From<io::Error> for RepairError {
    fn from(error: io::Error) -> Self {
        Self::Socket(error.to_string())
    }
}

impl From<AdnlError> for RepairError {
    fn from(error: AdnlError) -> Self {
        Self::Socket(error.to_string())
    }
}

#[derive(Debug, Clone, Copy)]
enum Ask {
    /// The shred of this index.
    Shred(u32),
    /// The last shred.
    Highest,
}

/// The client. Validators remember its key and address after a ping, so it keeps both.
#[derive(Debug)]
pub struct RepairClient {
    key: SigningKey,
    exchange: Mutex<Exchange>,
    budget: PollBudget,
}

#[derive(Debug)]
struct Exchange {
    socket: UdpSocket,
    nonce: u32,
    /// Validators that served the last block.
    holders: Vec<RepairPeer>,
}

/// An answer to one request.
struct Answer {
    nonce: u32,
    from: Ipv4Addr,
    body: Vec<u8>,
}

/// Slot, index and flags of a data shred.
fn shred_position(raw: &[u8]) -> Option<(u64, u32, u8)> {
    (raw.len() == SOLANA_DATA_SHRED_BYTES).then_some(())?;
    Some((
        u64::from_le_bytes(raw[65..73].try_into().ok()?),
        u32::from_le_bytes(raw[73..77].try_into().ok()?),
        raw[85],
    ))
}

impl RepairClient {
    /// A client with a fresh key on a free local port. `budget` bounds the time of a poll.
    ///
    /// # Errors
    /// [`RepairError::Socket`] without a socket or randomness.
    pub fn new(budget: PollBudget) -> Result<Self, RepairError> {
        let mut secret = [0_u8; 32];
        os_random(&mut secret)?;
        Ok(Self {
            key: SigningKey::from_bytes(&secret),
            exchange: Mutex::new(Exchange {
                socket: UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?,
                nonce: rand::rng().next_u32(),
                holders: Vec::new(),
            }),
            budget,
        })
    }

    /// The time budget that bounds every read.
    #[must_use]
    pub const fn budget(&self) -> &PollBudget {
        &self.budget
    }

    /// Read the block of `slot` from any of `peers`.
    ///
    /// # Errors
    /// [`RepairError`] if none serves the whole block in time.
    pub fn block(
        &self,
        slot: u64,
        peers: &[RepairPeer],
    ) -> Result<SolanaShredBlockV1, RepairError> {
        let mut exchange = self.exchange.lock().unwrap_or_else(PoisonError::into_inner);
        let mut order = exchange.holders.clone();
        order.retain(|holder| peers.contains(holder));
        for peer in peers {
            if !order.contains(peer) {
                order.push(*peer);
            }
        }
        order.truncate(MAX_PROBED);
        let mut failure = RepairError::NotHeld {
            slot,
            asked: order.len(),
        };
        for peers in order.chunks(PROBED_AT_ONCE) {
            let mut lengths: BTreeMap<u32, Vec<RepairPeer>> = BTreeMap::new();
            for (peer, last) in self.probe(&mut exchange, slot, peers)? {
                lengths.entry(last).or_default().push(peer);
            }
            // The holders of a finalized block agree about its length, unless some lie.
            let mut lengths: Vec<_> = lengths.into_iter().collect();
            lengths.sort_by_key(|(_, holders)| std::cmp::Reverse(holders.len()));
            for (last, holders) in &lengths {
                let singles = holders.iter().map(std::slice::from_ref);
                let together = (holders.len() > 1).then_some(holders.as_slice());
                for group in together.into_iter().chain(singles.take(SINGLE_HOLDERS)) {
                    match self.fetch(&mut exchange, slot, *last, group) {
                        Ok(block) => {
                            exchange.holders.clone_from(holders);
                            return Ok(block);
                        }
                        Err(error @ (RepairError::Socket(_) | RepairError::OutOfTime)) => {
                            return Err(error);
                        }
                        Err(error) => failure = error,
                    }
                }
            }
        }
        Err(failure)
    }

    /// The validators of `peers` that hold the whole block of `slot`, with the index of its last
    /// shred.
    fn probe(
        &self,
        exchange: &mut Exchange,
        slot: u64,
        peers: &[RepairPeer],
    ) -> Result<Vec<(RepairPeer, u32)>, RepairError> {
        let end = self.deadline(PROBE_TIME)?;
        let mut open: BTreeMap<u32, usize> = BTreeMap::new();
        let mut silent = vec![true; peers.len()];
        let mut found = Vec::new();
        let mut resend = Instant::now();
        while found.len() < ENOUGH_HOLDERS && silent.contains(&true) && Instant::now() < end {
            if Instant::now() >= resend {
                for (at, peer) in peers.iter().enumerate() {
                    if !silent[at] {
                        continue;
                    }
                    if let Some(nonce) = self.send(exchange, peer, slot, Ask::Highest)? {
                        open.insert(nonce, at);
                    } else {
                        silent[at] = false;
                    }
                }
                resend = Instant::now() + RESEND_AFTER;
            }
            let Some(answer) = self.receive(exchange, peers, resend.min(end))? else {
                continue;
            };
            let Some(at) = open
                .get(&answer.nonce)
                .copied()
                .filter(|at| silent[*at] && *peers[*at].address.ip() == answer.from)
            else {
                continue;
            };
            silent[at] = false;
            if let Some((found_slot, last, LAST_SHRED..)) = shred_position(&answer.body)
                && found_slot == slot
                && last < MAX_BLOCK_SHREDS
            {
                found.push((peers[at], last));
            }
        }
        Ok(found)
    }

    /// Read the shreds up to index `last` from `holders`.
    fn fetch(
        &self,
        exchange: &mut Exchange,
        slot: u64,
        last: u32,
        holders: &[RepairPeer],
    ) -> Result<SolanaShredBlockV1, RepairError> {
        struct Open {
            index: u32,
            attempt: u32,
            holder: usize,
            until: Instant,
        }
        let end = self.deadline(FETCH_TIME)?;
        let mut shreds: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        let count = usize::try_from(last)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        let mut waiting: VecDeque<(u32, u32)> = (0..=last).map(|index| (index, 0)).collect();
        let mut open: BTreeMap<u32, Open> = BTreeMap::new();
        // Open requests and unanswered ones of each holder.
        let mut load = vec![(0_usize, 0_usize); holders.len()];
        let missing = |shreds: &BTreeMap<u32, Vec<u8>>| RepairError::Incomplete {
            slot,
            missing: count - shreds.len(),
        };
        while shreds.len() < count {
            let now = Instant::now();
            if now >= end {
                return Err(missing(&shreds));
            }
            let expired: Vec<u32> = open
                .iter()
                .filter(|(_, request)| request.until <= now)
                .map(|(nonce, _)| *nonce)
                .collect();
            for nonce in expired {
                let Some(request) = open.remove(&nonce) else {
                    continue;
                };
                load[request.holder].0 -= 1;
                load[request.holder].1 += 1;
                if shreds.contains_key(&request.index) {
                    continue;
                }
                if request.attempt + 1 == MAX_ATTEMPTS {
                    return Err(missing(&shreds));
                }
                waiting.push_front((request.index, request.attempt + 1));
            }
            while open.len() < OPEN_REQUESTS
                && let Some((holder, _)) = load
                    .iter()
                    .enumerate()
                    .filter(|(_, (open, _))| *open < OPEN_PER_PEER)
                    .min_by_key(|(_, (open, unanswered))| open + 8 * unanswered)
                && let Some((index, attempt)) = waiting.pop_front()
            {
                load[holder].0 += 1;
                if let Some(nonce) =
                    self.send(exchange, &holders[holder], slot, Ask::Shred(index))?
                {
                    let until = now + RESEND_AFTER + RESEND_AFTER * attempt / 2;
                    open.insert(
                        nonce,
                        Open {
                            index,
                            attempt,
                            holder,
                            until,
                        },
                    );
                } else {
                    load[holder].0 -= 1;
                    load[holder].1 += 1;
                    waiting.push_back((index, attempt));
                    break;
                }
            }
            let next = open.values().map(|request| request.until).min();
            let until = next.unwrap_or(now + RESEND_AFTER).min(end);
            let Some(answer) = self.receive(exchange, holders, until)? else {
                continue;
            };
            let expected = open.get(&answer.nonce).filter(|request| {
                *holders[request.holder].address.ip() == answer.from
                    && shred_position(&answer.body)
                        .is_some_and(|(at, index, _)| at == slot && index == request.index)
            });
            if let Some(index) = expected.map(|request| request.index)
                && let Some(request) = open.remove(&answer.nonce)
            {
                load[request.holder].0 -= 1;
                load[request.holder].1 = load[request.holder].1.saturating_sub(1);
                shreds.insert(index, answer.body);
            }
        }
        SolanaShredBlockV1::new(shreds.into_values().collect())
            .map_err(|error| RepairError::Invalid { slot, error })
    }

    fn deadline(&self, time: Duration) -> Result<Instant, RepairError> {
        let now = Instant::now();
        let end = crate::endpoints::attempt_deadline(now, time, self.budget.deadline());
        if end <= now {
            return Err(RepairError::OutOfTime);
        }
        Ok(end)
    }

    /// Send one signed request and return its nonce. `None` if the peer cannot be reached.
    fn send(
        &self,
        exchange: &mut Exchange,
        peer: &RepairPeer,
        slot: u64,
        ask: Ask,
    ) -> Result<Option<u32>, RepairError> {
        exchange.nonce = exchange.nonce.wrapping_add(1);
        let nonce = exchange.nonce;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| RepairError::Socket(error.to_string()))?;
        let (tag, index) = match ask {
            Ask::Shred(index) => (TAG_SHRED, index),
            Ask::Highest => (TAG_HIGHEST_SHRED, 0),
        };
        let mut packet = tag.to_le_bytes().to_vec();
        packet.extend_from_slice(&self.key.verifying_key().to_bytes());
        packet.extend_from_slice(&peer.identity);
        packet.extend_from_slice(
            &u64::try_from(now.as_millis())
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        packet.extend_from_slice(&nonce.to_le_bytes());
        packet.extend_from_slice(&slot.to_le_bytes());
        packet.extend_from_slice(&u64::from(index).to_le_bytes());
        // The signature stands behind the tag but covers only the bytes around it.
        let signature = self.key.sign(&packet).to_bytes();
        packet.splice(4..4, signature);
        match exchange.socket.send_to(&packet, peer.address) {
            Ok(_) => Ok(Some(nonce)),
            Err(error) if is_unreachable(&error) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The next answer of one of `peers` before `until`. Pings are answered on the way.
    fn receive(
        &self,
        exchange: &Exchange,
        peers: &[RepairPeer],
        until: Instant,
    ) -> Result<Option<Answer>, RepairError> {
        let mut buffer = [0_u8; SOLANA_DATA_SHRED_BYTES + 64];
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            exchange.socket.set_read_timeout(Some(left))?;
            let (length, SocketAddr::V4(from)) = (match exchange.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                // A closed port of some peer.
                Err(error) if is_unreachable(&error) => continue,
                Err(error) => return Err(error.into()),
            }) else {
                continue;
            };
            if !peers.iter().any(|peer| peer.address.ip() == from.ip()) {
                continue;
            }
            let message = &buffer[..length];
            if let Some(pong) = self.pong(message) {
                match exchange.socket.send_to(&pong, from) {
                    Err(error) if !is_unreachable(&error) => return Err(error.into()),
                    _ => continue,
                }
            }
            if let Some((body, nonce)) = message.split_last_chunk::<4>() {
                return Ok(Some(Answer {
                    nonce: u32::from_le_bytes(*nonce),
                    from: *from.ip(),
                    body: body.to_vec(),
                }));
            }
        }
    }

    /// The answer to a ping, which proves that this client receives at its address.
    fn pong(&self, message: &[u8]) -> Option<Vec<u8>> {
        let tag = u32::from_le_bytes(*message.first_chunk()?);
        if message.len() != PING_BYTES || !PING_TAGS.contains(&tag) {
            return None;
        }
        let hash: [u8; 32] = Sha256::new()
            .chain_update(b"SOLANA_PING_PONG")
            .chain_update(&message[36..68])
            .finalize()
            .into();
        let mut out = TAG_PONG.to_le_bytes().to_vec();
        out.extend_from_slice(&self.key.verifying_key().to_bytes());
        out.extend_from_slice(&hash);
        out.extend_from_slice(&self.key.sign(&hash).to_bytes());
        Some(out)
    }
}

/// Whether the network refused one packet. Other peers may still answer.
fn is_unreachable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::AddrNotAvailable
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests;
