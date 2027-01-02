//! Certificates that shares gave to final heights, kept on this node.
//!
//! One file holds one 128-byte slot per height, so any old height is found by its offset. A slot
//! that is absent, torn or damaged reads as "no certificate": the node then asks its peers again.
//! Every stored aggregate passed the destination relation against the node's own block (R7), and
//! a reader checks it once more before it serves it.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Seek as _, SeekFrom, Write as _},
    path::Path,
    sync::{Mutex, MutexGuard},
};

use iroha_crypto::Hash;
use iroha_data_model::NetworkId;
use iroha_fs::{PrivateDirectory, read_exact_at, sync_file};

use super::{CheckedAggregateV1, MAX_BATCH, OutboundAggregateV1, OutboundErrorV1, Result};

const FILE: &str = "outbound-aggregates.dat";
const SLOT: usize = 128;
const SLOT_U64: u64 = 128;
const TAG: &[u8; 3] = b"SOA";
const CHECKSUM_TAG: &[u8] = b"iroha:sccp-outbound-aggregate-slot:v1\0";
const BODY: std::ops::Range<usize> = 16..112;
const CHECKSUM: std::ops::Range<usize> = 112..128;

// Heights 0 and 1 have no certificate. Their slots name the network and the resume mark.
const NETWORK_SLOT: u64 = 0;
const MARK_SLOT: u64 = 1;
// Heights between two writes of the mark: the most that a restart reads again.
const MARK_INTERVAL: u64 = 1_024;

const KIND_NETWORK: u8 = 1;
const KIND_MARK: u8 = 2;
const KIND_EXEMPT: u8 = 3;
const KIND_AGGREGATE: u8 = 4;

/// What this node knows for good about one final height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    variant_size_differences,
    reason = "a value lives on the stack or in one batch of heights until it is written"
)]
pub enum SettledV1 {
    /// No certificate comes from shares at this height.
    Exempt(u64),
    /// The checked aggregate of the height.
    Certified(CheckedAggregateV1),
}

impl SettledV1 {
    pub(super) const fn height(&self) -> u64 {
        match self {
            Self::Exempt(height) => *height,
            Self::Certified(aggregate) => aggregate.get().height,
        }
    }

    fn slot(&self) -> Slot {
        match self {
            Self::Exempt(height) => Slot {
                kind: KIND_EXEMPT,
                signers: 0,
                height: *height,
                body: [0; 96],
            },
            Self::Certified(aggregate) => {
                let aggregate = aggregate.get();
                Slot {
                    kind: KIND_AGGREGATE,
                    signers: aggregate.signers,
                    height: aggregate.height,
                    body: aggregate.signature,
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    kind: u8,
    signers: u32,
    height: u64,
    body: [u8; 96],
}

impl Slot {
    fn encode(&self) -> [u8; SLOT] {
        let mut out = [0; SLOT];
        out[..3].copy_from_slice(TAG);
        out[3] = self.kind;
        out[4..8].copy_from_slice(&self.signers.to_be_bytes());
        out[8..16].copy_from_slice(&self.height.to_be_bytes());
        out[BODY].copy_from_slice(&self.body);
        let checksum = checksum(&out);
        out[CHECKSUM].copy_from_slice(&checksum);
        out
    }

    fn decode(bytes: &[u8; SLOT], height: u64) -> Option<Self> {
        let slot = Self {
            kind: bytes[3],
            signers: u32::from_be_bytes(bytes[4..8].try_into().ok()?),
            height: u64::from_be_bytes(bytes[8..16].try_into().ok()?),
            body: bytes[BODY].try_into().ok()?,
        };
        (bytes[..3] == *TAG && slot.height == height && bytes[CHECKSUM] == checksum(bytes))
            .then_some(slot)
    }
}

fn checksum(bytes: &[u8; SLOT]) -> [u8; 16] {
    let hash = Hash::new_from_chunks(&[CHECKSUM_TAG, &bytes[..CHECKSUM.start]]);
    let mut out = [0; 16];
    out.copy_from_slice(&hash.as_ref()[..16]);
    out
}

#[derive(Debug)]
struct Inner {
    file: File,
    /// Every height up to this one is settled.
    complete: u64,
    /// Highest height with an aggregate; zero before the first one.
    latest: u64,
    /// `complete` of the written mark.
    marked: u64,
    /// Whether slots were written that no sync has confirmed.
    unsynced: bool,
    /// Heights up to `complete` whose slot a reader found damaged.
    damaged: BTreeSet<u64>,
}

impl Inner {
    fn read(&self, height: u64) -> Result<Option<Slot>> {
        let Some(offset) = height.checked_mul(SLOT_U64) else {
            return Ok(None);
        };
        let mut bytes = [0; SLOT];
        match read_exact_at(&self.file, &mut bytes, offset) {
            Ok(()) => Ok(Slot::decode(&bytes, height)),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&mut self, slot: &Slot) -> Result<()> {
        let offset = slot
            .height
            .checked_mul(SLOT_U64)
            .ok_or(OutboundErrorV1::Source("height out of range"))?;
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(&slot.encode())?;
        Ok(())
    }

    fn settled(&self, height: u64) -> Result<Option<Slot>> {
        Ok(self
            .read(height)?
            .filter(|slot| matches!(slot.kind, KIND_EXEMPT | KIND_AGGREGATE)))
    }

    // Move `complete` over every settled height that follows it.
    fn advance(&mut self) -> Result<()> {
        while let Some(next) = self.complete.checked_add(1) {
            if self.settled(next)?.is_none() {
                break;
            }
            self.complete = next;
        }
        Ok(())
    }

    fn mark(&mut self) -> Result<()> {
        let mut body = [0; 96];
        body[..8].copy_from_slice(&self.complete.to_be_bytes());
        body[8..16].copy_from_slice(&self.latest.to_be_bytes());
        self.write(&Slot {
            kind: KIND_MARK,
            signers: 0,
            height: MARK_SLOT,
            body,
        })?;
        sync_file(&self.file)?;
        self.marked = self.complete;
        Ok(())
    }
}

/// The certificates of this node for one network. The open file is the writer's lock.
#[derive(Debug)]
pub struct OutboundStoreV1 {
    inner: Mutex<Inner>,
}

impl OutboundStoreV1 {
    /// Open the file in `path`, or make both.
    ///
    /// # Errors
    /// Refuses a second writer, the file of another network, a nonempty file without its
    /// identity and storage failures.
    pub fn open(path: &Path, network: NetworkId) -> Result<Self> {
        let directory = PrivateDirectory::open_or_create(path)?;
        let file = directory.open_lock(FILE)?;
        file.try_lock().map_err(io::Error::from)?;
        let length = file.metadata()?.len();
        let mut inner = Inner {
            file,
            complete: 1,
            latest: 0,
            marked: 1,
            unsynced: false,
            damaged: BTreeSet::new(),
        };
        let mut body = [0; 96];
        body[..32].copy_from_slice(network.as_bytes());
        match inner.read(NETWORK_SLOT)? {
            Some(slot) if slot.kind == KIND_NETWORK => {
                if slot.body != body {
                    return Err(OutboundErrorV1::Network);
                }
            }
            // A crash may have cut the very first write short.
            _ if length <= SLOT_U64 => {
                inner.write(&Slot {
                    kind: KIND_NETWORK,
                    signers: 0,
                    height: NETWORK_SLOT,
                    body,
                })?;
                sync_file(&inner.file)?;
                directory.sync()?;
            }
            _ => return Err(OutboundErrorV1::Record),
        }
        if let Some(mark) = inner.read(MARK_SLOT)?.filter(|slot| slot.kind == KIND_MARK) {
            let word = |at: usize| {
                let mut bytes = [0; 8];
                bytes.copy_from_slice(&mark.body[at..at + 8]);
                u64::from_be_bytes(bytes)
            };
            inner.complete = word(0).max(1);
            inner.latest = word(8);
            inner.marked = inner.complete;
        }
        inner.advance()?;
        let end = length / SLOT_U64;
        for height in (inner.marked.max(inner.latest) + 1..end).rev() {
            if inner
                .settled(height)?
                .is_some_and(|slot| slot.kind == KIND_AGGREGATE)
            {
                inner.latest = height;
                break;
            }
        }
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    /// Keep what is known about some heights and sync it. A settled height keeps its first
    /// record.
    ///
    /// # Errors
    /// Refuses genesis and storage failures. After a failure the heights may or may not be
    /// kept; the same call is safe again.
    pub fn settle(&self, heights: &[SettledV1]) -> Result<()> {
        let mut inner = self.lock()?;
        let mut latest = inner.latest;
        for settled in heights {
            let height = settled.height();
            if height < 2 {
                return Err(OutboundErrorV1::Source("genesis has no certificate"));
            }
            let kept = match inner.settled(height)? {
                Some(slot) => slot,
                None => {
                    let slot = settled.slot();
                    inner.unsynced = true;
                    inner.write(&slot)?;
                    slot
                }
            };
            if kept.kind == KIND_AGGREGATE {
                latest = latest.max(height);
            }
            inner.damaged.remove(&height);
        }
        if !inner.unsynced {
            return Ok(());
        }
        sync_file(&inner.file)?;
        inner.unsynced = false;
        inner.latest = latest;
        inner.advance()?;
        if inner.complete - inner.marked >= MARK_INTERVAL {
            inner.mark()?;
        }
        Ok(())
    }

    /// The stored aggregate of `height`.
    ///
    /// # Errors
    /// Storage failures. A damaged slot is an absent one, and the worker gets it again.
    pub fn aggregate(&self, height: u64) -> Result<Option<OutboundAggregateV1>> {
        let mut inner = self.lock()?;
        let slot = inner.settled(height)?;
        if slot.is_none() && (2..=inner.complete).contains(&height) && inner.damaged.len() < 64 {
            inner.damaged.insert(height);
        }
        Ok(slot
            .filter(|slot| slot.kind == KIND_AGGREGATE)
            .map(|slot| OutboundAggregateV1 {
                height,
                signers: slot.signers,
                signature: slot.body,
            }))
    }

    /// Whether `height` needs nothing more: it has its aggregate or needs none.
    ///
    /// # Errors
    /// Storage failures.
    pub fn is_settled(&self, height: u64) -> Result<bool> {
        Ok(self.lock()?.settled(height)?.is_some())
    }

    /// Every height up to this one is settled.
    ///
    /// # Errors
    /// An earlier writer panicked.
    pub fn complete(&self) -> Result<u64> {
        Ok(self.lock()?.complete)
    }

    /// The lowest height that [`Self::aggregate`] found damaged and nobody has settled again.
    ///
    /// # Errors
    /// An earlier writer panicked.
    pub fn damaged(&self) -> Result<Option<u64>> {
        Ok(self.lock()?.damaged.first().copied())
    }

    /// The certificate height that a view of `tip` blocks calls its latest: `tip` when it needs
    /// no aggregate, else the highest height up to it with one. An older view asks for a few
    /// heights at most.
    ///
    /// # Errors
    /// Storage failures.
    pub fn latest(&self, tip: u64) -> Result<Option<u64>> {
        let inner = self.lock()?;
        if inner
            .settled(tip)?
            .is_some_and(|slot| slot.kind == KIND_EXEMPT)
        {
            return Ok(Some(tip));
        }
        for height in (2..=inner.latest.min(tip)).rev().take(MAX_BATCH) {
            if inner
                .settled(height)?
                .is_some_and(|slot| slot.kind == KIND_AGGREGATE)
            {
                return Ok(Some(height));
            }
        }
        Ok(None)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| OutboundErrorV1::Record)
    }
}

#[cfg(test)]
mod tests;
