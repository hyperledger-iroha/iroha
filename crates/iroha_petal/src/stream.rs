//! Payload streams: the sender-side [`StreamEncoder`] and the receiver-side
//! [`StreamAssembler`].
//!
//! Each frame carries 19 field atoms. The fifth slot in a rotating sector
//! carries a checked beacon, so the rings can disappear without losing lock.
//! Lane `D` repeats the beacon every fourth frame and carries one atom
//! otherwise. Atom ids are contiguous over these data slots. The turns
//! and katakana bands each carry up to 16 more repair atoms, for at most
//! 52 atoms (832 bytes) per frame. All integers are big-endian.

use std::collections::VecDeque;

use crate::crc::{crc32c, crc32c_parts};
use crate::fountain::{Atom, FountainDecoder, RepairTable, split_payload};
use crate::kana::{KanaLane, encode_kana_lane, kana_first_id};
use crate::lanes::{
    ATOM_LEN, ATOMS_PER_FRAME, D_ATOMS, D_DATA, FIELD_ATOMS, FIELD_DATA, FrameCells,
    LANE_HEADER_LEN, Lane, encode_lane,
};
use crate::layout::{KANA_BANDS, SECTORS};
use crate::turns::{TURN_ATOMS, encode_turn_lane, turn_first_id};

/// Version/profile byte of the beacon: format version 6, layout profile 0.
pub const FORMAT_VERSION: u8 = 0x60;
/// Largest payload a beacon can describe (`u24`).
pub const MAX_PAYLOAD_LEN: usize = (1 << 24) - 1;
/// Default receiver payload limit; override with [`AssemblerLimits`].
pub const DEFAULT_MAX_PAYLOAD_LEN: usize = 65_536;
/// A beacon replaces the lane-`D` atom on frames divisible by this interval.
pub const BEACON_INTERVAL: u16 = 4;

const BEACON_META_LEN: usize = 9;

/// The last slot of this sector carries the field beacon. The slow rotation
/// covers every sector even when the camera always samples the same phase
/// of a four-frame cycle.
#[must_use]
pub const fn field_beacon_sector(frame: u16) -> u8 {
    3 - ((frame ^ (frame >> 2)) & 3) as u8
}

/// Whether `frame` carries the beacon in lane `D`.
#[must_use]
pub const fn is_beacon_frame(frame: u16) -> bool {
    frame.is_multiple_of(BEACON_INTERVAL)
}

/// Field and ring fountain atoms carried by `frame` (excluding turns and kana).
#[must_use]
pub const fn atoms_in_frame(frame: u16) -> usize {
    if is_beacon_frame(frame) {
        ATOMS_PER_FRAME - D_ATOMS
    } else {
        ATOMS_PER_FRAME
    }
}

/// Fountain id of the first atom of `frame`.
///
/// Frame `f` follows `f` earlier frames, `ceil(f / 4)` of which were beacon
/// frames with one atom fewer.
#[must_use]
pub fn first_atom_id(frame: u16) -> u32 {
    let f = u32::from(frame);
    f * ATOMS_PER_FRAME as u32 - f.div_ceil(u32::from(BEACON_INTERVAL))
}

/// Fountain id of the first atom `lane` carries in `frame`: the field lanes come first, in
/// sector order, then lane `D`.
#[must_use]
pub fn lane_first_id(lane: Lane, frame: u16) -> u32 {
    let base = first_atom_id(frame);
    match lane {
        Lane::Field(sector) => {
            base + u32::from(sector) * FIELD_ATOMS as u32
                - u32::from(sector > field_beacon_sector(frame))
        }
        Lane::D => base + (SECTORS * FIELD_ATOMS - 1) as u32,
    }
}

/// Errors raised by the sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    /// The payload is empty.
    EmptyPayload,
    /// The payload exceeds [`MAX_PAYLOAD_LEN`].
    PayloadTooLarge,
}

impl core::fmt::Display for StreamError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EmptyPayload => f.write_str("petal stream payload is empty"),
            Self::PayloadTooLarge => {
                f.write_str("petal stream payload exceeds the 24-bit length field")
            }
        }
    }
}

impl std::error::Error for StreamError {}

/// Identity of a stream, as carried by every beacon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamMeta {
    /// Application payload kind.
    pub kind: u8,
    /// Payload length in bytes.
    pub len: u32,
    /// CRC-32C of the payload.
    pub crc: u32,
}

impl StreamMeta {
    /// The one-byte stream tag repeated in every lane header.
    #[must_use]
    pub fn tag(&self) -> u8 {
        self.crc as u8
    }

    /// Number of fountain source atoms.
    #[must_use]
    pub fn source_atoms(&self) -> usize {
        (self.len as usize).div_ceil(ATOM_LEN)
    }
}

/// The common three-byte header of every lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneHeader {
    /// Stream tag.
    pub tag: u8,
    /// Frame counter (wraps at 65536).
    pub frame: u16,
}

/// A decoded beacon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beacon {
    /// Lane header.
    pub header: LaneHeader,
    /// Stream identity.
    pub meta: StreamMeta,
}

/// Atoms read from one lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomPacket {
    /// Checked beacon sharing this field lane, when present.
    pub beacon: Option<Beacon>,
    /// Lane header.
    pub header: LaneHeader,
    /// Fountain id of the first atom; the rest follow consecutively.
    pub first_id: u32,
    /// The atoms.
    pub atoms: Vec<Atom>,
}

/// What lane `D` carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DLane {
    /// The stream beacon.
    Beacon(Beacon),
    /// A payload atom.
    Atoms(AtomPacket),
}

impl LaneHeader {
    pub(crate) fn parse(data: &[u8]) -> Option<Self> {
        let &[tag, high, low, ..] = data else {
            return None;
        };
        Some(Self {
            tag,
            frame: u16::from_be_bytes([high, low]),
        })
    }

    fn bytes(self) -> [u8; LANE_HEADER_LEN] {
        let [high, low] = self.frame.to_be_bytes();
        [self.tag, high, low]
    }

    /// Every check binds the body to the shown frame and the physical lane.
    pub(crate) fn check(self, code: u8, body: &[u8]) -> u32 {
        crc32c_parts(&[&self.bytes(), &[code], body])
    }

    pub(crate) fn checked_data(self, code: u8, atoms: impl Iterator<Item = u8>) -> Vec<u8> {
        let mut data = Vec::with_capacity(atoms.size_hint().0 + 4);
        data.extend(atoms);
        data.extend_from_slice(&self.check(code, &data).to_be_bytes());
        data
    }

    /// Verify a turn or kana payload before copying any atoms into the assembler.
    pub(crate) fn checked_atoms(self, code: u8, count: usize, data: &[u8]) -> Option<&[Atom]> {
        let (body, check) = data.split_at_checked(count * ATOM_LEN)?;
        if check.len() != 4 || check != self.check(code, body).to_be_bytes() {
            return None;
        }
        Some(body.as_chunks::<ATOM_LEN>().0)
    }

    pub(crate) fn packet(self, first_id: u32, atoms: &[Atom]) -> AtomPacket {
        AtomPacket {
            beacon: None,
            header: self,
            first_id,
            atoms: atoms.to_vec(),
        }
    }
}

fn beacon_check(header: LaneHeader, lane: Lane, meta: &[u8]) -> [u8; 4] {
    let code = match lane {
        Lane::Field(sector) => sector,
        Lane::D => SECTORS as u8,
    };
    header.check(code, meta).to_be_bytes()
}

fn beacon_body(header: LaneHeader, lane: Lane, meta: StreamMeta) -> Atom {
    let mut body = [0; ATOM_LEN];
    body[0] = FORMAT_VERSION;
    body[1] = meta.kind;
    body[2..5].copy_from_slice(&meta.len.to_be_bytes()[1..]);
    body[5..9].copy_from_slice(&meta.crc.to_be_bytes());
    let check = beacon_check(header, lane, &body[..BEACON_META_LEN]);
    body[9..13].copy_from_slice(&check);
    body
}

fn parse_beacon(header: LaneHeader, lane: Lane, body: &[u8]) -> Option<Beacon> {
    if body[0] != FORMAT_VERSION
        || body[13..] != [0; 3]
        || body[9..13] != beacon_check(header, lane, &body[..BEACON_META_LEN])
    {
        return None;
    }
    let meta = StreamMeta {
        kind: body[1],
        len: u32::from_be_bytes([0, body[2], body[3], body[4]]),
        crc: u32::from_be_bytes([body[5], body[6], body[7], body[8]]),
    };
    (meta.len != 0 && meta.tag() == header.tag).then_some(Beacon { header, meta })
}

/// Parses a field lane, rejecting a damaged scheduled beacon along with its atoms.
#[must_use]
pub fn parse_atom_lane(lane: Lane, data: &[u8]) -> Option<AtomPacket> {
    let Lane::Field(sector) = lane else {
        return None;
    };
    if usize::from(sector) >= SECTORS || data.len() != FIELD_DATA {
        return None;
    }
    let header = LaneHeader::parse(data)?;
    let (atoms, _) = data[LANE_HEADER_LEN..].as_chunks::<ATOM_LEN>();
    let (atoms, beacon) = if sector == field_beacon_sector(header.frame) {
        let (body, rest) = atoms.split_last()?;
        (rest, Some(parse_beacon(header, lane, body)?))
    } else {
        (atoms, None)
    };
    let mut packet = header.packet(lane_first_id(lane, header.frame), atoms);
    packet.beacon = beacon;
    Some(packet)
}

/// Parses the data bytes of lane `D`.
#[must_use]
pub fn parse_d_lane(data: &[u8]) -> Option<DLane> {
    if data.len() != D_DATA {
        return None;
    }
    let header = LaneHeader::parse(data)?;
    if is_beacon_frame(header.frame) {
        parse_beacon(header, Lane::D, &data[LANE_HEADER_LEN..]).map(DLane::Beacon)
    } else {
        let (atoms, _) = data[LANE_HEADER_LEN..].as_chunks::<ATOM_LEN>();
        Some(DLane::Atoms(
            header.packet(lane_first_id(Lane::D, header.frame), atoms),
        ))
    }
}

/// Automatic playback holds each opening card for at least five 60 Hz refreshes.
pub const OPENING_FPS: u16 = 12;
/// Recovery cards stay visible for at least six refreshes.
pub const RECOVERY_FPS: u16 = 10;
const CYCLE: usize = 16;
const DISPLAY_HZ: u32 = 60;
const OPENING_TICKS: u32 = DISPLAY_HZ / OPENING_FPS as u32;
const RECOVERY_TICKS: u32 = DISPLAY_HZ / RECOVERY_FPS as u32;
const HOLD_INTERVAL: u32 = 4;

/// A sender's timing relative to the beginning of playback. Counter wrap does
/// not restart the opening pass. The atom schedule is independent of timing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playback {
    opening: u32,
    fixed_fps: Option<f64>,
}

impl Playback {
    /// Constant-rate playback, for a transport with an explicit frame rate.
    ///
    /// # Panics
    /// Panics if the rate is non-positive or non-finite.
    #[must_use]
    pub fn fixed(fps: f64) -> Self {
        assert!(fps.is_finite() && fps > 0.0);
        Self {
            opening: 0,
            fixed_fps: Some(fps),
        }
    }

    /// Number of frames shown before switching to the recovery rate.
    #[must_use]
    pub const fn opening_frames(self) -> u32 {
        self.opening
    }

    /// Time from playback start to the start of a frame, in seconds.
    #[must_use]
    pub fn seconds_at(self, index: u32) -> f64 {
        if let Some(fps) = self.fixed_fps {
            return f64::from(index) / fps;
        }
        // One extra refresh every fourth card shifts the sampling phase
        // even for cameras capturing at a divisor of the display rate.
        let n = index.min(self.opening);
        let ticks = f64::from(OPENING_TICKS) * f64::from(n)
            + f64::from(RECOVERY_TICKS) * f64::from(index - n)
            + f64::from(index / HOLD_INTERVAL);
        ticks / f64::from(DISPLAY_HZ)
    }

    /// Zero-based frame index at the specified elapsed time. Select a card
    /// using `start_frame.wrapping_add(index as u16)`.
    #[must_use]
    pub fn frame_at(self, seconds: f64) -> u32 {
        let index = if let Some(fps) = self.fixed_fps {
            (seconds * fps) as u32
        } else {
            // Undo the change in base duration at the pass boundary.
            // Counting the longer holds at their average cost estimates
            // the index within one card. Check the precise deadlines below.
            let ticks = seconds * f64::from(DISPLAY_HZ);
            let (elapsed, duration) = if seconds < self.seconds_at(self.opening) {
                (ticks, OPENING_TICKS)
            } else {
                (
                    ticks + f64::from(self.opening * (RECOVERY_TICKS - OPENING_TICKS)),
                    RECOVERY_TICKS,
                )
            };
            (elapsed * f64::from(HOLD_INTERVAL) / f64::from(duration * HOLD_INTERVAL + 1)) as u32
        };
        // Use exact deadlines to resolve partial groups and floating-point ties.
        if self.seconds_at(index) > seconds {
            index.saturating_sub(1)
        } else if self.seconds_at(index.saturating_add(1)) <= seconds {
            index.saturating_add(1)
        } else {
            index
        }
    }
}

/// Sender side: turns one payload into an endless sequence of frames.
#[derive(Debug, Clone)]
pub struct StreamEncoder {
    meta: StreamMeta,
    source: Vec<Atom>,
    repairs: RepairTable,
}

impl StreamEncoder {
    /// Prepares `payload` of application kind `kind` for streaming.
    ///
    /// # Errors
    /// Fails for empty or oversized payloads.
    pub fn new(payload: &[u8], kind: u8) -> Result<Self, StreamError> {
        if payload.is_empty() {
            return Err(StreamError::EmptyPayload);
        }
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(StreamError::PayloadTooLarge);
        }
        let source = split_payload(payload);
        Ok(Self {
            meta: StreamMeta {
                kind,
                len: payload.len() as u32,
                crc: crc32c(payload),
            },
            repairs: RepairTable::new(&source),
            source,
        })
    }

    /// Stream identity.
    #[must_use]
    pub fn meta(&self) -> StreamMeta {
        self.meta
    }

    /// Frames needed to send every source atom once (no losses, no repair).
    #[must_use]
    pub fn systematic_frames(&self) -> usize {
        // A prefix of n cards carries floor(79*n/4) source slots because
        // the ring beacon occupies the first slot in each four-card cycle.
        let cycle = usize::from(BEACON_INTERVAL);
        (self.source.len() * cycle).div_ceil(ATOMS_PER_FRAME * cycle - D_ATOMS)
    }

    /// Give cameras at least five 60 Hz refreshes per opening card and
    /// six per recovery card, plus an extra refresh every fourth card.
    #[must_use]
    pub fn playback(&self) -> Playback {
        Playback {
            opening: self.systematic_frames() as u32,
            fixed_fps: None,
        }
    }

    /// Recovery frames for a finite export. For automatic playback add
    /// [`Playback::opening_frames`] to this budget.
    ///
    /// Each sector supplies at least four atoms per frame. Budget 16 extra
    /// equations for fountain overhead and round up to a whole beacon cycle.
    /// A live display should continue advancing its counter instead of looping.
    #[must_use]
    pub fn recommended_loop_frames(&self) -> usize {
        (self.source.len() + 16).div_ceil(CYCLE * (FIELD_ATOMS - 1)) * CYCLE
    }

    fn atoms(&self, first_id: u32, count: usize) -> impl Iterator<Item = u8> {
        (0..count as u32)
            .flat_map(move |i| self.repairs.atom(&self.source, self.meta.crc, first_id + i))
    }

    /// The data bytes of every lane of `frame`, turn lanes included.
    #[must_use]
    pub fn lane_data(&self, frame: u16) -> LaneData {
        let lane_header = LaneHeader {
            tag: self.meta.tag(),
            frame,
        };
        let build = |lane: Lane| {
            let beacon = match lane {
                Lane::D => is_beacon_frame(frame),
                Lane::Field(sector) => sector == field_beacon_sector(frame),
            };
            let mut data = Vec::with_capacity(lane.data_len());
            data.extend_from_slice(&lane_header.bytes());
            let count = lane.atoms() - usize::from(beacon);
            data.extend(self.atoms(lane_first_id(lane, frame), count));
            if beacon {
                data.extend_from_slice(&beacon_body(lane_header, lane, self.meta));
            }
            debug_assert_eq!(data.len(), lane.data_len());
            data
        };
        LaneData {
            fields: Lane::FIELDS.map(build),
            d: build(Lane::D),
            turns: core::array::from_fn(|s| {
                let sector = s as u8;
                let atoms = self.atoms(turn_first_id(frame, sector), TURN_ATOMS);
                lane_header.checked_data(sector, atoms)
            }),
            kana: core::array::from_fn(|b| {
                KanaLane::pair(b as u8).map(|lane| {
                    let atoms = self.atoms(kana_first_id(frame, lane), lane.atoms());
                    lane_header.checked_data(lane.code(), atoms)
                })
            }),
        }
    }

    /// The lane codewords of `frame`. Turn words are the 90-byte cores.
    /// [`FrameCells::set_turns`] adds parity according to each sector's lit cells.
    #[must_use]
    pub fn words(&self, frame: u16) -> LaneData {
        let data = self.lane_data(frame);
        LaneData {
            d: encode_lane(Lane::D, &data.d),
            fields: core::array::from_fn(|s| encode_lane(Lane::FIELDS[s], &data.fields[s])),
            turns: core::array::from_fn(|s| encode_turn_lane(s as u8, &data.turns[s])),
            kana: core::array::from_fn(|b| {
                let lanes = KanaLane::pair(b as u8);
                core::array::from_fn(|i| encode_kana_lane(lanes[i], &data.kana[b][i]))
            }),
        }
    }

    /// Every cell of `frame`, lit, turned and with its katakana tiles, ready to render.
    #[must_use]
    pub fn cells(&self, frame: u16) -> FrameCells {
        let words = self.words(frame);
        let mut cells =
            FrameCells::from_words(&words.d, words.fields.each_ref().map(Vec::as_slice));
        cells.set_turns(words.turns.each_ref().map(Vec::as_slice));
        cells.set_kana(
            words
                .kana
                .each_ref()
                .map(|band| band.each_ref().map(Vec::as_slice)),
        );
        cells
    }
}

/// The bytes of every lane of one frame: lane data, or transmitted codewords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneData {
    /// Lane `D`.
    pub d: Vec<u8>,
    /// The field lanes, sector 0 first.
    pub fields: [Vec<u8>; SECTORS],
    /// The turn lanes, sector 0 first.
    pub turns: [Vec<u8>; SECTORS],
    /// The kana lanes: `kana[band]` is `[polarity, glyphs]`, band 0 (above the square) first.
    pub kana: [[Vec<u8>; 2]; KANA_BANDS],
}

impl LaneData {
    /// The bytes of `lane`.
    #[must_use]
    pub fn lane(&self, lane: Lane) -> &[u8] {
        match lane {
            Lane::D => &self.d,
            Lane::Field(sector) => &self.fields[usize::from(sector)],
        }
    }
}

/// Receiver limits that bound memory and work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblerLimits {
    /// Largest payload the receiver accepts.
    pub max_payload_len: usize,
    /// Distinct (tag, id, atom) triples buffered while waiting for the first beacon.
    pub max_pending_atoms: usize,
}

impl Default for AssemblerLimits {
    fn default() -> Self {
        Self {
            max_payload_len: DEFAULT_MAX_PAYLOAD_LEN,
            max_pending_atoms: 512,
        }
    }
}

/// A reassembled, CRC-verified payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completed {
    /// Stream identity.
    pub meta: StreamMeta,
    /// The payload bytes.
    pub payload: Vec<u8>,
}

/// Snapshot of receive progress for a UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Stream identity once a beacon was accepted.
    pub meta: Option<StreamMeta>,
    /// Source atoms of the active stream.
    pub source_atoms: usize,
    /// Independent atoms collected so far.
    pub rank: usize,
    /// Atoms offered to the decoder (including duplicates).
    pub atoms_received: u32,
    /// Reassembled payloads that failed the CRC check and were discarded
    /// (cumulative over the assembler's lifetime, not cleared by `reset`).
    pub integrity_failures: u32,
    /// Whether the payload is complete and verified.
    pub complete: bool,
}

struct Active {
    meta: StreamMeta,
    state: Assembly,
    atoms_received: u32,
}

enum Assembly {
    Receiving(FountainDecoder),
    // Verification releases the decoder. Taking the bytes leaves progress complete.
    Verified(Option<Vec<u8>>),
}

/// Receiver side: collects atoms from any lane of any frame.
pub struct StreamAssembler {
    limits: AssemblerLimits,
    active: Option<Active>,
    pending: VecDeque<(u8, u32, Atom)>,
    conflicting: Option<(StreamMeta, u16)>,
    integrity_failures: u32,
}

impl StreamAssembler {
    /// Creates an assembler.
    #[must_use]
    pub fn new(limits: AssemblerLimits) -> Self {
        Self {
            limits,
            active: None,
            pending: VecDeque::new(),
            conflicting: None,
            integrity_failures: 0,
        }
    }

    /// Forgets the active stream and any completed payload.
    pub fn reset(&mut self) {
        self.active = None;
        self.pending.clear();
        self.conflicting = None;
    }

    /// Current progress.
    #[must_use]
    pub fn progress(&self) -> Progress {
        let Some(active) = &self.active else {
            return Progress {
                integrity_failures: self.integrity_failures,
                ..Progress::default()
            };
        };
        let source_atoms = active.meta.source_atoms();
        let (rank, complete) = match &active.state {
            Assembly::Receiving(decoder) => (decoder.rank(), false),
            Assembly::Verified(_) => (source_atoms, true),
        };
        Progress {
            meta: Some(active.meta),
            source_atoms,
            rank,
            atoms_received: active.atoms_received,
            integrity_failures: self.integrity_failures,
            complete,
        }
    }

    /// Takes the completed payload, if any.
    pub fn take_completed(&mut self) -> Option<Completed> {
        let active = self.active.as_mut()?;
        let Assembly::Verified(payload) = &mut active.state else {
            return None;
        };
        Some(Completed {
            meta: active.meta,
            payload: payload.take()?,
        })
    }

    fn start(&mut self, meta: StreamMeta) {
        self.active = Some(Active {
            meta,
            state: Assembly::Receiving(FountainDecoder::new(meta.source_atoms())),
            atoms_received: 0,
        });
        self.conflicting = None;
        let tag = meta.tag();
        let pending = std::mem::take(&mut self.pending);
        for (pending_tag, id, atom) in pending {
            if pending_tag == tag {
                self.add_atom(id, atom);
            }
        }
    }

    /// Offers a checked ring or field beacon.
    pub fn push_beacon(&mut self, beacon: &Beacon) {
        let meta = beacon.meta;
        if meta.len == 0 || meta.len as usize > self.limits.max_payload_len {
            return;
        }
        match &self.active {
            None => self.start(meta),
            Some(active) if active.meta == meta => self.conflicting = None,
            Some(_) => {
                // A field and the rings on one card give only one sighting.
                let frame = beacon.header.frame;
                if matches!(self.conflicting, Some((candidate, previous)) if candidate == meta && previous != frame)
                {
                    self.start(meta);
                } else {
                    self.conflicting = Some((meta, frame));
                }
            }
        }
    }

    /// Offers atoms read from a lane, including its field beacon if present.
    pub fn push_atoms(&mut self, packet: &AtomPacket) {
        self.push_packets(None, std::slice::from_ref(packet));
    }

    /// Process one capture's identity before its atoms even with a zero pending limit.
    /// A torn capture may contain several counters. Give the rings precedence
    /// and never mix a conflicting checked identity into the current stream.
    pub(crate) fn push_packets(&mut self, ring: Option<Beacon>, packets: &[AtomPacket]) -> bool {
        let identity = ring.or_else(|| packets.iter().find_map(|p| p.beacon));
        if let Some(beacon) = identity {
            self.push_beacon(&beacon);
        }
        let meta = self.active.as_ref().map(|active| active.meta);
        if identity.is_some_and(|b| Some(b.meta) != meta) {
            return false;
        }
        for packet in packets {
            let tag = packet.header.tag;
            if packet.beacon.is_some_and(|b| Some(b.meta) != meta)
                || meta.is_some_and(|m| m.tag() != tag)
            {
                continue;
            }
            for (index, &atom) in packet.atoms.iter().enumerate() {
                let id = packet.first_id + index as u32;
                if meta.is_some() {
                    self.add_atom(id, atom);
                } else {
                    self.buffer_atom(tag, id, atom);
                }
            }
        }
        true
    }

    fn buffer_atom(&mut self, tag: u8, id: u32, atom: Atom) {
        // A repeat must not evict an independent atom or refresh its age.
        let entry = (tag, id, atom);
        if self.limits.max_pending_atoms == 0 || self.pending.contains(&entry) {
            return;
        }
        if self.pending.len() >= self.limits.max_pending_atoms {
            self.pending.pop_front();
        }
        self.pending.push_back(entry);
    }

    /// Offers whatever lane `D` carried.
    pub fn push_d_lane(&mut self, lane: &DLane) {
        match lane {
            DLane::Beacon(beacon) => self.push_beacon(beacon),
            DLane::Atoms(packet) => self.push_atoms(packet),
        }
    }

    fn add_atom(&mut self, id: u32, atom: Atom) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Assembly::Receiving(decoder) = &mut active.state else {
            return;
        };
        active.atoms_received = active.atoms_received.saturating_add(1);
        decoder.add_encoded(active.meta.crc, id, atom);
        let Some(source) = decoder.solve() else {
            return;
        };
        let mut payload = source.into_flattened();
        payload.truncate(active.meta.len as usize);
        if crc32c(&payload) == active.meta.crc {
            active.state = Assembly::Verified(Some(payload));
        } else {
            // Corrupt atoms slipped through: start the elimination over.
            self.integrity_failures = self.integrity_failures.saturating_add(1);
            *decoder = FountainDecoder::new(active.meta.source_atoms());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes::decode_lane;
    use crate::prng::Xorshift32;

    fn payload(len: usize, seed: u32) -> Vec<u8> {
        let mut rng = Xorshift32::new(seed);
        (0..len).map(|_| rng.next_byte()).collect()
    }

    fn feed_frame(
        assembler: &mut StreamAssembler,
        encoder: &StreamEncoder,
        frame: u16,
        lanes: &[Lane],
    ) {
        let words = encoder.words(frame);
        for lane in lanes {
            let data = decode_lane(*lane, words.lane(*lane), &[]).expect("clean lane");
            match lane {
                Lane::D => assembler.push_d_lane(&parse_d_lane(&data).expect("d lane")),
                _ => assembler.push_atoms(&parse_atom_lane(*lane, &data).expect("atoms")),
            }
        }
    }

    #[test]
    fn taking_a_partial_last_atom_payload_preserves_verified_progress() {
        let bytes = payload(35, 123);
        let encoder = StreamEncoder::new(&bytes, 2).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        feed_frame(&mut assembler, &encoder, 0, &Lane::ALL);
        let complete = assembler.progress();
        assert!(complete.complete);
        assert_eq!(complete.rank, encoder.meta().source_atoms());
        assert_eq!(complete.atoms_received as usize, complete.rank);
        assert_eq!(assembler.take_completed().unwrap().payload, bytes);

        feed_frame(&mut assembler, &encoder, 1, &Lane::ALL);
        assert_eq!(assembler.progress(), complete);
        assert!(assembler.take_completed().is_none());
        assembler.reset();
        assert_eq!(assembler.progress(), Progress::default());
    }

    #[test]
    fn checked_lane_binds_header_code_and_exact_body_length() {
        let header = LaneHeader {
            tag: 7,
            frame: 0x1234,
        };
        let atoms = [42; ATOM_LEN];
        let data = header.checked_data(3, atoms.into_iter());
        assert_eq!(LaneHeader::parse(&[7, 0x12]), None);
        assert_eq!(LaneHeader::parse(&[7, 0x12, 0x34, 0]), Some(header));
        assert_eq!(header.bytes(), [7, 0x12, 0x34]);
        assert_eq!(
            header.check(3, &atoms),
            crc32c(&[&[7, 0x12, 0x34, 3][..], &atoms].concat())
        );
        assert_eq!(header.checked_atoms(3, 1, &data), Some(&[atoms][..]));
        for end in 0..data.len() {
            assert!(header.checked_atoms(3, 1, &data[..end]).is_none());
        }
        let mut extra = data.clone();
        extra.push(0);
        assert!(header.checked_atoms(3, 1, &extra).is_none());
        assert!(header.checked_atoms(2, 1, &data).is_none());
        assert!(header.checked_atoms(3, 2, &data).is_none());
    }

    #[test]
    fn atom_ids_are_contiguous_across_frames() {
        let mut expected = 0u32;
        for frame in 0..=70u16 {
            assert_eq!(first_atom_id(frame), expected, "frame {frame}");
            for sector in 0..4 {
                assert_eq!(lane_first_id(Lane::Field(sector), frame), expected);
                expected += 5 - u32::from(field_beacon_sector(frame) == sector);
            }
            assert_eq!(lane_first_id(Lane::D, frame), expected);
            expected += u32::from(!is_beacon_frame(frame));
        }
        assert_eq!(atoms_in_frame(0), 19);
        assert_eq!(atoms_in_frame(1), 20);
        assert_eq!(lane_first_id(Lane::Field(0), 4), first_atom_id(4));
        assert_eq!(lane_first_id(Lane::Field(3), 5), first_atom_id(5) + 15);
        assert_eq!(lane_first_id(Lane::D, 5), first_atom_id(5) + 19);
        // the frame counter wraps on a beacon frame, so ids repeat cleanly
        assert!(is_beacon_frame(0) && 65_536u32.is_multiple_of(u32::from(BEACON_INTERVAL)));
    }

    #[test]
    fn beacon_reaches_every_sector_even_when_sampling_every_fourth_frame() {
        for phase in 0..4 {
            let mut sectors = [false; SECTORS];
            for frame in (phase..16).step_by(4) {
                sectors[usize::from(field_beacon_sector(frame))] = true;
            }
            assert_eq!(sectors, [true; SECTORS]);
        }
        let encoder = StreamEncoder::new(&payload(500, 3), 4).unwrap();
        for frame in (0..16).chain([u16::MAX]) {
            let card = encoder.lane_data(frame);
            let sector = field_beacon_sector(frame);
            let lane = Lane::Field(sector);
            let field = card.lane(lane);
            let packet = parse_atom_lane(lane, field).unwrap();
            assert_eq!(packet.beacon.unwrap().meta, encoder.meta());
            assert_eq!(packet.atoms.len(), 4);
            for index in FIELD_DATA - ATOM_LEN..FIELD_DATA {
                let mut damaged = field.to_vec();
                damaged[index] ^= 1;
                assert!(parse_atom_lane(lane, &damaged).is_none());
            }
            let mut wrong = field.to_vec();
            wrong[1] ^= 1; // same sector, different high counter byte
            assert!(parse_atom_lane(lane, &wrong).is_none());
            if is_beacon_frame(frame) {
                wrong.copy_from_slice(field);
                wrong[FIELD_DATA - ATOM_LEN..].copy_from_slice(&card.d[LANE_HEADER_LEN..]);
                assert!(parse_atom_lane(lane, &wrong).is_none());
            }
        }
    }

    #[test]
    fn systematic_pass_ends_on_the_first_card_with_enough_source_slots() {
        for atoms in [1, 19, 20, 39, 40, 59, 60, 79, 80, 762, 4096] {
            let encoder = StreamEncoder::new(&vec![0; atoms * ATOM_LEN - 1], 0).unwrap();
            let frames = encoder.systematic_frames() as u16;
            assert!((first_atom_id(frames - 1) as usize) < atoms);
            assert!(first_atom_id(frames) as usize >= atoms);
        }
    }

    #[test]
    fn playback_preserves_every_deadline_through_transition_and_wrap() {
        let encoder = StreamEncoder::new(&payload(12_182, 3), 2).unwrap();
        let auto = encoder.playback();
        assert_eq!(auto.opening_frames(), 39);
        for (i, ticks) in [
            (0, 0),
            (3, 15),
            (4, 21),
            (16, 84),
            (38, 199),
            (39, 204),
            (40, 211),
            (43, 229),
            (247, 1504),
        ] {
            assert!((auto.seconds_at(i) - f64::from(ticks) / 60.0).abs() < 1e-12);
        }
        assert_eq!(auto.frame_at(0.349), 3);
        assert_eq!(auto.frame_at(0.35), 4);
        assert_eq!(auto.frame_at(3.399), 38);
        assert_eq!(auto.frame_at(3.4), 39);
        assert_eq!(auto.frame_at(3.516), 39);
        assert_eq!(auto.frame_at(3.517), 40);
        assert_eq!(Playback::fixed(30.0).frame_at(1.0), 30);
        assert_eq!(Playback::fixed(12.0).frame_at(1.0), 12);
        for plan in [
            auto,
            Playback::fixed(15.0),
            Playback::fixed(30.0),
            StreamEncoder::new(&[7; 65_536], 0).unwrap().playback(),
            StreamEncoder::new(&[8], 0).unwrap().playback(),
        ] {
            for index in 1..=65_550 {
                let boundary = plan.seconds_at(index);
                assert_eq!(plan.frame_at(boundary), index);
                assert_eq!(plan.frame_at(boundary - 0.000_001), index - 1);
            }
        }
    }

    #[test]
    fn slow_cameras_get_clean_exposures_during_both_passes() {
        let playback = StreamEncoder::new(&payload(12_182, 3), 2)
            .unwrap()
            .playback();
        // A full 33 ms exposure plus 20 ms of rolling readout must fit
        // inside a single card. Sweep one camera period in 100 steps.
        for fps in [6, 8, 10, 12, 15, 20, 24, 30] {
            for pass in [0, playback.opening_frames()] {
                for phase in 0..100 {
                    let clean = (0..2 * fps)
                        .filter(|&i| {
                            let start = playback.seconds_at(pass)
                                + (f64::from(i) + f64::from(phase) / 100.0) / f64::from(fps);
                            playback.frame_at(start) == playback.frame_at(start + 0.053)
                        })
                        .count();
                    assert!(clean >= 2, "{fps} fps, pass {pass}, phase {phase}: {clean}");
                }
            }
        }
    }

    #[test]
    fn clean_stream_completes_after_one_systematic_pass() {
        let data = payload(1_000, 21);
        let encoder = StreamEncoder::new(&data, 2).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        for frame in 0..encoder.systematic_frames() as u16 {
            feed_frame(&mut assembler, &encoder, frame, &Lane::ALL);
        }
        let done = assembler.take_completed().expect("complete");
        assert_eq!(done.payload, data);
        assert_eq!(done.meta.kind, 2);
        assert!(assembler.progress().complete);
    }

    #[test]
    fn any_single_base_lane_can_acquire_and_finish() {
        let data = payload(400, 22);
        let encoder = StreamEncoder::new(&data, 1).unwrap();
        for lane in Lane::ALL {
            let mut assembler = StreamAssembler::new(AssemblerLimits::default());
            for frame in 0..400u16 {
                feed_frame(&mut assembler, &encoder, frame, &[lane]);
                if assembler.progress().complete {
                    break;
                }
            }
            assert_eq!(
                assembler
                    .take_completed()
                    .unwrap_or_else(|| panic!("{lane:?} alone"))
                    .payload,
                data
            );
        }
    }

    #[test]
    fn atoms_seen_before_the_first_beacon_are_not_lost() {
        let data = payload(300, 23);
        let encoder = StreamEncoder::new(&data, 1).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        // frames 1..: no beacon among them until frame 4
        for frame in 1..4u16 {
            let lanes: Vec<_> = Lane::ALL
                .into_iter()
                .filter(|&l| l != Lane::Field(field_beacon_sector(frame)))
                .collect();
            feed_frame(&mut assembler, &encoder, frame, &lanes);
        }
        assert!(assembler.progress().meta.is_none());
        for frame in 4..encoder.systematic_frames() as u16 + 8 {
            feed_frame(&mut assembler, &encoder, frame, &Lane::ALL);
        }
        assert_eq!(assembler.take_completed().expect("complete").payload, data);
    }

    #[test]
    fn repeated_reads_before_the_beacon_preserve_distinct_atoms() {
        let data = payload(10 * ATOM_LEN, 23);
        let encoder = StreamEncoder::new(&data, 3).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits {
            max_pending_atoms: 10,
            ..AssemblerLimits::default()
        });
        // The camera sees the second sector twice while the rings are obscured.
        feed_frame(
            &mut assembler,
            &encoder,
            0,
            &[Lane::Field(0), Lane::Field(1), Lane::Field(1)],
        );
        assert_eq!(assembler.progress().atoms_received, 0);
        feed_frame(&mut assembler, &encoder, 0, &[Lane::D]);
        assert_eq!(assembler.progress().rank, 10);
        assert_eq!(assembler.progress().atoms_received, 10);
        assert_eq!(assembler.take_completed().unwrap().payload, data);
    }

    #[test]
    fn pending_atoms_match_on_tag_id_and_content_without_refreshing_fifo_order() {
        let mut assembler = StreamAssembler::new(AssemblerLimits {
            max_pending_atoms: 3,
            ..AssemblerLimits::default()
        });
        let mut packet = AtomPacket {
            beacon: None,
            header: LaneHeader { tag: 1, frame: 0 },
            first_id: 0,
            atoms: vec![[1; ATOM_LEN]],
        };
        assembler.push_atoms(&packet);
        packet.first_id = 1;
        assembler.push_atoms(&packet);
        packet.first_id = 0;
        assembler.push_atoms(&packet);
        packet.header.tag = 2;
        assembler.push_atoms(&packet);
        packet.atoms[0][0] = 3;
        assembler.push_atoms(&packet);
        assert_eq!(
            assembler.pending,
            [
                (1, 1, [1; ATOM_LEN]),
                (2, 0, [1; ATOM_LEN]),
                (2, 0, packet.atoms[0]),
            ]
        );
    }

    #[test]
    fn joining_mid_stream_and_losing_frames_still_completes() {
        let data = payload(2_500, 24);
        let encoder = StreamEncoder::new(&data, 3).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        let mut rng = Xorshift32::new(77);
        let mut frame = 15u16; // join late
        let mut shown = 0;
        while !assembler.progress().complete {
            if rng.next_u32() % 10 < 6 {
                // 60 % of the frames are readable
                feed_frame(&mut assembler, &encoder, frame, &Lane::ALL);
            }
            frame = frame.wrapping_add(1);
            shown += 1;
            assert!(shown < 600, "stream failed to complete");
        }
        assert_eq!(assembler.take_completed().expect("complete").payload, data);
    }

    #[test]
    fn a_different_stream_replaces_the_active_one_after_two_beacons() {
        let first = StreamEncoder::new(&payload(100, 1), 1).unwrap();
        let second = StreamEncoder::new(&payload(100, 2), 1).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        feed_frame(&mut assembler, &first, 0, &[Lane::D]);
        assert_eq!(assembler.progress().meta, Some(first.meta()));
        feed_frame(&mut assembler, &second, 0, &[Lane::D]);
        assert_eq!(assembler.progress().meta, Some(first.meta()));
        // Both copies and another identical capture still count as one sighting.
        feed_frame(&mut assembler, &second, 0, &[Lane::Field(3), Lane::D]);
        assert_eq!(assembler.progress().meta, Some(first.meta()));
        feed_frame(&mut assembler, &second, 1, &[Lane::Field(2)]);
        assert_eq!(assembler.progress().meta, Some(second.meta()));
    }

    #[test]
    fn a_zero_pending_limit_buffers_nothing() {
        let data = payload(300, 41);
        let encoder = StreamEncoder::new(&data, 1).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits {
            max_pending_atoms: 0,
            ..AssemblerLimits::default()
        });
        // atoms before any beacon are dropped, not buffered
        for frame in 1..4u16 {
            let lanes: Vec<_> = Lane::ALL
                .into_iter()
                .filter(|&l| l != Lane::Field(field_beacon_sector(frame)))
                .collect();
            feed_frame(&mut assembler, &encoder, frame, &lanes);
        }
        feed_frame(&mut assembler, &encoder, 4, &[Lane::D]);
        assert_eq!(assembler.progress().rank, 0);
        assert_eq!(assembler.progress().atoms_received, 0);
    }

    #[test]
    fn oversized_beacons_are_ignored() {
        let encoder = StreamEncoder::new(&payload(4_000, 5), 1).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits {
            max_payload_len: 1_000,
            ..AssemblerLimits::default()
        });
        feed_frame(&mut assembler, &encoder, 0, &[Lane::D]);
        assert!(assembler.progress().meta.is_none());
    }

    #[test]
    fn corrupt_atoms_are_caught_by_the_payload_crc() {
        let data = payload(2_000, 25);
        let encoder = StreamEncoder::new(&data, 1).unwrap();
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        feed_frame(&mut assembler, &encoder, 0, &[Lane::D, Lane::Field(1)]);
        // atom 0 arrives with a valid header but a wrong body
        assembler.push_atoms(&AtomPacket {
            beacon: None,
            header: LaneHeader {
                tag: encoder.meta().tag(),
                frame: 0,
            },
            first_id: 0,
            atoms: vec![[0xEE; ATOM_LEN]],
        });
        let mut frame = 1u16;
        while assembler.progress().integrity_failures == 0 {
            feed_frame(&mut assembler, &encoder, frame, &Lane::ALL);
            frame += 1;
            assert!(frame < 100, "the corrupt atom was never caught");
        }
        assert!(assembler.take_completed().is_none());
        assert_eq!(assembler.progress().integrity_failures, 1);
        // clean repair frames after the reset recover the payload
        for frame in 100..600u16 {
            feed_frame(&mut assembler, &encoder, frame, &Lane::ALL);
            if assembler.progress().complete {
                break;
            }
        }
        assert_eq!(assembler.take_completed().expect("recovered").payload, data);
    }

    #[test]
    fn encoder_rejects_empty_and_oversized_payloads() {
        assert_eq!(
            StreamEncoder::new(&[], 0).unwrap_err(),
            StreamError::EmptyPayload
        );
        assert_eq!(
            StreamEncoder::new(&vec![0u8; MAX_PAYLOAD_LEN + 1], 0).unwrap_err(),
            StreamError::PayloadTooLarge
        );
    }

    #[test]
    fn beacon_rejects_inconsistent_tags_and_nonzero_padding() {
        let encoder = StreamEncoder::new(&payload(77, 9), 3).unwrap();
        let d = encoder.lane_data(0).d;
        for index in [0, 11].into_iter().chain(12..D_DATA) {
            let mut bad = d.clone();
            bad[index] ^= 1;
            assert!(parse_d_lane(&bad).is_none(), "beacon byte {index}");
        }
        // On other frames all 16 bytes after the header belong to the atom.
        let mut d = encoder.lane_data(1).d;
        d[11..].fill(0xFF);
        assert!(matches!(parse_d_lane(&d), Some(DLane::Atoms(_))));
    }

    #[test]
    fn beacon_roundtrip_through_lane_d() {
        let encoder = StreamEncoder::new(&payload(77, 9), 3).unwrap();
        let d = encoder.lane_data(512).d;
        let DLane::Beacon(beacon) = parse_d_lane(&d).unwrap() else {
            panic!("beacon expected")
        };
        assert_eq!(beacon.meta, encoder.meta());
        assert_eq!(beacon.header.frame, 512);
        assert!(parse_d_lane(&d[..11]).is_none());
        // A retired format is refused even with a valid check over its version byte.
        for retired in [0x10, 0x20, 0x30, 0x40, 0x50] {
            let mut bad = d.clone();
            bad[3] = retired;
            let check = beacon_check(beacon.header, Lane::D, &bad[3..12]);
            bad[12..16].copy_from_slice(&check);
            assert!(parse_d_lane(&bad).is_none());
        }
        // non-beacon frames carry an atom instead
        let d = encoder.lane_data(513).d;
        assert!(matches!(parse_d_lane(&d), Some(DLane::Atoms(_))));
    }
}
