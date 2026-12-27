# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Payload streams: the sender-side :class:`StreamEncoder` and the
receiver-side :class:`StreamAssembler`.

Every frame carries 19 field atoms and a rotating field beacon. The ring
adds one atom except every fourth frame when it carries a second beacon.
The turns and katakana bands each add up to 16 repair atoms. A full frame
therefore carries up to 52 atoms (832 bytes). Field and ring atom ids are
contiguous over the atoms actually sent (see :func:`first_atom_id`).

Lane data layouts (all big-endian):

* every lane but the turn and kana lanes starts with ``tag:u8, frame:u16``;
  ``tag`` is the low byte of the payload CRC-32C.
* field lanes and non-beacon ``D``: ``atoms...`` (16 bytes each).
* The rotating field's fifth slot and every fourth ring slot contain a beacon
  ``version:u8, kind:u8, len:u24, crc:u32, check:u32, zero:u24``. The check
  covers the header, lane number and first nine beacon bytes.
* turn lanes: ``atoms... check:u32``, where the check binds the atoms to the
  header of the field lane they ride on.
* kana lanes: ``atoms... check:u32``, where the check binds the atoms to the
  stream tag, the frame and the lane.
"""

from __future__ import annotations

import collections
import enum
from dataclasses import dataclass
from typing import Deque, Optional, Sequence, Tuple, Union

from .crc import crc32c
from .fountain import FountainDecoder, _PackedSource
from .lanes import (
    ATOM_LEN,
    ATOMS_PER_FRAME,
    D_ATOMS,
    D_DATA,
    FIELD_ATOMS,
    FIELD_LANES,
    LANE_HEADER_LEN,
    FrameCells,
    Lane,
    encode_lane,
)
from .layout import SECTORS

__all__ = [
    "FORMAT_VERSION",
    "MAX_PAYLOAD_LEN",
    "DEFAULT_MAX_PAYLOAD_LEN",
    "BEACON_INTERVAL",
    "is_beacon_frame",
    "field_beacon_sector",
    "atoms_in_frame",
    "first_atom_id",
    "lane_first_id",
    "StreamErrorKind",
    "StreamError",
    "StreamMeta",
    "LaneHeader",
    "Beacon",
    "AtomPacket",
    "DLane",
    "LaneData",
    "parse_atom_lane",
    "parse_d_lane",
    "StreamEncoder",
    "AssemblerLimits",
    "Completed",
    "Progress",
    "StreamAssembler",
]

#: Format 6, layout profile 0. Other beacon versions are rejected.
FORMAT_VERSION = 0x60
#: Largest payload a beacon can describe (``u24``).
MAX_PAYLOAD_LEN = (1 << 24) - 1
#: Default receiver payload limit; override with :class:`AssemblerLimits`.
DEFAULT_MAX_PAYLOAD_LEN = 65_536
#: A beacon replaces the lane-``D`` atom on frames divisible by this interval.
BEACON_INTERVAL = 4

_BEACON_BODY_LEN = 9
_U32 = 0xFFFFFFFF


def _check_frame(frame: int) -> int:
    if not 0 <= frame <= 0xFFFF:
        raise ValueError("frame counters are 16-bit unsigned integers")
    return frame


def is_beacon_frame(frame: int) -> bool:
    """Whether ``frame`` carries the beacon in lane ``D``."""
    return frame % BEACON_INTERVAL == 0


def field_beacon_sector(frame: int) -> int:
    """Sector carrying the field beacon, cycling even at four-frame strides."""
    f = _check_frame(frame)
    return 3 - ((f ^ (f >> 2)) & 3)


def atoms_in_frame(frame: int) -> int:
    """Fountain atoms carried by ``frame``."""
    if is_beacon_frame(frame):
        return ATOMS_PER_FRAME - D_ATOMS
    return ATOMS_PER_FRAME


def first_atom_id(frame: int) -> int:
    """Fountain id of the first atom of ``frame``.

    Frame ``f`` follows ``f`` earlier frames, ``ceil(f / 4)`` of which were
    beacon frames with one atom fewer.
    """
    f = _check_frame(frame)
    return f * ATOMS_PER_FRAME - (f + BEACON_INTERVAL - 1) // BEACON_INTERVAL


def lane_first_id(lane: Lane, frame: int) -> int:
    """Fountain id of the first atom ``lane`` carries in ``frame``: the field lanes come
    first, in sector order, then lane ``D``."""
    base = first_atom_id(frame)
    if lane is Lane.D:
        return base + SECTORS * FIELD_ATOMS - 1
    sector = FIELD_LANES.index(lane)
    return base + sector * FIELD_ATOMS - int(sector > field_beacon_sector(frame))


class StreamErrorKind(enum.Enum):
    """Reasons the sender rejects a payload."""

    #: The payload is empty.
    EMPTY_PAYLOAD = "petal stream payload is empty"
    #: The payload exceeds :data:`MAX_PAYLOAD_LEN`.
    PAYLOAD_TOO_LARGE = "petal stream payload exceeds the 24-bit length field"


class StreamError(ValueError):
    """The sender rejected a payload; :attr:`kind` says why."""

    def __init__(self, kind: StreamErrorKind) -> None:
        super().__init__(kind.value)
        self.kind = kind


@dataclass(frozen=True)
class StreamMeta:
    """Identity of a stream, as carried by every beacon."""

    #: Application payload kind.
    kind: int
    #: Payload length in bytes.
    length: int
    #: CRC-32C of the payload.
    crc: int

    @property
    def tag(self) -> int:
        """The one-byte stream tag repeated in every lane header."""
        return self.crc & 0xFF

    @property
    def source_atoms(self) -> int:
        """Number of fountain source atoms."""
        return (self.length + ATOM_LEN - 1) // ATOM_LEN


@dataclass(frozen=True)
class LaneHeader:
    """The common three-byte header of every lane."""

    #: Stream tag.
    tag: int
    #: Frame counter (wraps at 65536).
    frame: int


@dataclass(frozen=True)
class Beacon:
    """A decoded beacon."""

    #: Lane header.
    header: LaneHeader
    #: Stream identity.
    meta: StreamMeta


@dataclass(frozen=True)
class AtomPacket:
    """Atoms read from one lane."""

    #: Lane header.
    header: LaneHeader
    #: Fountain id of the first atom; the rest follow consecutively.
    first_id: int
    #: The 16-byte atoms.
    atoms: Tuple[bytes, ...]
    #: Checked beacon in the last slot of the rotating field, when present.
    beacon: Optional[Beacon] = None


#: What lane ``D`` carried: the stream beacon or a payload atom.
DLane = Union[Beacon, AtomPacket]


@dataclass(frozen=True)
class LaneData:
    """The bytes of every lane of one frame: lane data, or transmitted codewords."""

    #: Lane ``D``.
    d: bytes
    #: The field lanes, sector 0 first.
    fields: Tuple[bytes, ...]
    #: The turn lanes, sector 0 first.
    turns: Tuple[bytes, ...]
    #: The kana lanes in the order ``P0``, ``K0``, ``P1``, ``K1``: band 0 (above the square)
    #: first, each band's polarity lane before its glyph lane.
    kana: Tuple[bytes, ...]

    def lane(self, lane: Lane) -> bytes:
        """The bytes of ``lane``."""
        if lane is Lane.D:
            return self.d
        return self.fields[FIELD_LANES.index(lane)]


def _parse_header(data: bytes) -> LaneHeader:
    return LaneHeader(tag=data[0], frame=(data[1] << 8) | data[2])


def _beacon_check(header: bytes, lane_id: int, body: bytes) -> bytes:
    return crc32c(header + bytes((lane_id,)) + body[:_BEACON_BODY_LEN]).to_bytes(4, "big")


def _parse_beacon(data: bytes, header: LaneHeader, lane_id: int) -> Optional[Beacon]:
    body = data[-ATOM_LEN:]
    if body[0] != FORMAT_VERSION or header.tag != body[8] or any(body[13:]):
        return None
    if body[9:13] != _beacon_check(data[:LANE_HEADER_LEN], lane_id, body):
        return None
    length = int.from_bytes(body[2:5], "big")
    if length == 0:
        return None
    crc = int.from_bytes(body[5:9], "big")
    return Beacon(header=header, meta=StreamMeta(kind=body[1], length=length, crc=crc))


def _parse_atoms(
    lane: Lane, data: bytes, header: LaneHeader, count: int, beacon: Optional[Beacon] = None
) -> AtomPacket:
    atoms = tuple(
        bytes(data[LANE_HEADER_LEN + i * ATOM_LEN : LANE_HEADER_LEN + (i + 1) * ATOM_LEN])
        for i in range(count)
    )
    return AtomPacket(
        header=header, first_id=lane_first_id(lane, header.frame), atoms=atoms, beacon=beacon
    )


def parse_atom_lane(lane: Lane, data: bytes) -> Optional[AtomPacket]:
    """Parse the data bytes of a field lane."""
    if lane is Lane.D or len(data) != lane.data_len:
        return None
    header = _parse_header(data)
    sector = FIELD_LANES.index(lane)
    if sector != field_beacon_sector(header.frame):
        return _parse_atoms(lane, data, header, FIELD_ATOMS)
    beacon = _parse_beacon(data, header, sector)
    if beacon is None:
        return None
    return _parse_atoms(lane, data, header, FIELD_ATOMS - 1, beacon)


def parse_d_lane(data: bytes) -> Optional[DLane]:
    """Parse the data bytes of lane ``D``: a :class:`Beacon` or an :class:`AtomPacket`."""
    if len(data) != D_DATA:
        return None
    header = _parse_header(data)
    if not is_beacon_frame(header.frame):
        return _parse_atoms(Lane.D, data, header, D_ATOMS)
    return _parse_beacon(data, header, SECTORS)


class StreamEncoder:
    """Sender side: turns one payload into an endless sequence of frames."""

    __slots__ = ("_meta", "_source")

    def __init__(self, payload: bytes, kind: int) -> None:
        """Prepare ``payload`` of application kind ``kind`` (``0..=255``) for streaming.

        Raises :class:`StreamError` for empty or oversized payloads.
        """
        payload = bytes(payload)
        if not 0 <= kind <= 0xFF:
            raise ValueError("payload kind is an 8-bit unsigned integer")
        if not payload:
            raise StreamError(StreamErrorKind.EMPTY_PAYLOAD)
        if len(payload) > MAX_PAYLOAD_LEN:
            raise StreamError(StreamErrorKind.PAYLOAD_TOO_LARGE)
        self._meta = StreamMeta(kind=kind, length=len(payload), crc=crc32c(payload))
        self._source = _PackedSource(payload)

    @property
    def meta(self) -> StreamMeta:
        """Stream identity."""
        return self._meta

    def systematic_frames(self) -> int:
        """Frames needed to send every source atom once (no losses, no repair)."""
        cycle = BEACON_INTERVAL
        capacity = cycle * ATOMS_PER_FRAME - D_ATOMS
        return (len(self._source) * cycle + capacity - 1) // capacity

    def playback_ticks(self, index: int) -> int:
        """Start time of card *index* in 1/60-second ticks from playback start.

        Opening cards last five ticks and recovery cards last six ticks.
        Hold every fourth card an extra tick across both passes so slow
        cameras can avoid sampling the same transition each time.
        Pass the elapsed index before wrapping the transmitted counter.
        """
        if index < 0:
            raise ValueError("playback index must be non-negative")
        opening = min(index, self.systematic_frames())
        return 5 * opening + 6 * (index - opening) + index // 4

    def recommended_loop_frames(self) -> int:
        """Recovery frames after the opening pass, rounded up to a whole beacon cycle.

        Allow four atoms per frame from one sector plus 16 repair equations.
        For a finite export, add :meth:`systematic_frames` to this count.
        A live display should continue advancing its counter.
        """
        return ((len(self._source) + 16 + 63) // 64) * 16

    def _atoms(self, first_id: int, count: int) -> bytes:
        crc = self._meta.crc
        return b"".join(self._source.encode_atom(crc, (first_id + i) & _U32) for i in range(count))

    def lane_data(self, frame: int) -> LaneData:
        """The data bytes of every lane of ``frame``, turn and kana lanes included."""
        # imported here: the turns and kana modules build on this one
        from .kana import KANA_LANES, kana_data, kana_first_id
        from .turns import TURN_ATOMS, turn_data, turn_first_id

        _check_frame(frame)
        header = bytes((self._meta.tag, frame >> 8, frame & 0xFF))
        meta = self._meta
        body = (
            bytes((FORMAT_VERSION, meta.kind))
            + meta.length.to_bytes(3, "big")
            + meta.crc.to_bytes(4, "big")
        )

        def beacon(lane_id: int) -> bytes:
            return body + _beacon_check(header, lane_id, body) + bytes(3)

        carrying = field_beacon_sector(frame)
        fields = tuple(
            header
            + self._atoms(lane_first_id(lane, frame), FIELD_ATOMS - int(sector == carrying))
            + (beacon(sector) if sector == carrying else b"")
            for sector, lane in enumerate(FIELD_LANES)
        )
        if is_beacon_frame(frame):
            d = header + beacon(SECTORS)
        else:
            d = header + self._atoms(lane_first_id(Lane.D, frame), D_ATOMS)
        lane_header = LaneHeader(self._meta.tag, frame)
        turns = tuple(
            turn_data(lane_header, sector, self._atoms(turn_first_id(frame, sector), TURN_ATOMS))
            for sector in range(SECTORS)
        )
        kana = tuple(
            kana_data(lane_header, lane, self._atoms(kana_first_id(frame, lane), lane.atoms))
            for lane in KANA_LANES
        )
        return LaneData(d=d, fields=fields, turns=turns, kana=kana)

    def words(self, frame: int) -> LaneData:
        """The lane codewords of ``frame``. Turn words are 90-byte cores.
        Placement by ``FrameCells.with_turns`` adds the available extra parity."""
        from .kana import KANA_LANES, encode_kana_lane
        from .turns import encode_turn_lane

        data = self.lane_data(frame)
        return LaneData(
            d=encode_lane(Lane.D, data.d),
            fields=tuple(encode_lane(lane, data.lane(lane)) for lane in FIELD_LANES),
            turns=tuple(encode_turn_lane(sector, data.turns[sector]) for sector in range(SECTORS)),
            kana=tuple(encode_kana_lane(lane, kana) for lane, kana in zip(KANA_LANES, data.kana)),
        )

    def cells(self, frame: int) -> FrameCells:
        """Every cell of ``frame``, lit, turned and with its katakana tiles, ready to
        render."""
        words = self.words(frame)
        return (
            FrameCells.from_words(words.d, words.fields)
            .with_turns(words.turns)
            .with_kana(words.kana)
        )


@dataclass(frozen=True)
class AssemblerLimits:
    """Receiver limits that bound memory and work."""

    #: Largest payload the receiver accepts.
    max_payload_len: int = DEFAULT_MAX_PAYLOAD_LEN
    #: Distinct atoms buffered while waiting for the first beacon (0 drops them).
    max_pending_atoms: int = 512


@dataclass(frozen=True)
class Completed:
    """A reassembled, CRC-verified payload."""

    #: Stream identity.
    meta: StreamMeta
    #: The payload bytes.
    payload: bytes


@dataclass(frozen=True)
class Progress:
    """Snapshot of receive progress for a UI."""

    #: Stream identity once a beacon was accepted.
    meta: Optional[StreamMeta] = None
    #: Source atoms of the active stream.
    source_atoms: int = 0
    #: Independent atoms collected so far.
    rank: int = 0
    #: Atoms offered to the decoder (including duplicates).
    atoms_received: int = 0
    #: Reassembled payloads that failed the CRC check and were discarded
    #: (cumulative over the assembler's lifetime, not cleared by ``reset``).
    integrity_failures: int = 0
    #: Whether the payload is complete and verified.
    complete: bool = False


class _Active:
    __slots__ = ("meta", "decoder", "done")

    def __init__(self, meta: StreamMeta) -> None:
        self.meta = meta
        self.decoder = FountainDecoder(meta.source_atoms)
        self.done = False


class StreamAssembler:
    """Receiver side: collects atoms from any lane of any frame."""

    def __init__(self, limits: Optional[AssemblerLimits] = None) -> None:
        self._limits = limits if limits is not None else AssemblerLimits()
        self._active: Optional[_Active] = None
        self._pending: Deque[Tuple[int, int, bytes]] = collections.deque()
        self._conflicting: Optional[Tuple[StreamMeta, int]] = None
        self._completed: Optional[Completed] = None
        self._atoms_received = 0
        self._integrity_failures = 0

    @property
    def limits(self) -> AssemblerLimits:
        """The limits this assembler enforces."""
        return self._limits

    def reset(self) -> None:
        """Forget the active stream and any completed payload.

        The integrity-failure counter is cumulative and survives a reset.
        """
        self._active = None
        self._pending.clear()
        self._conflicting = None
        self._completed = None
        self._atoms_received = 0

    def progress(self) -> Progress:
        """Current progress."""
        active = self._active
        if active is None:
            return Progress(
                atoms_received=self._atoms_received,
                integrity_failures=self._integrity_failures,
            )
        return Progress(
            meta=active.meta,
            source_atoms=active.decoder.source_atoms,
            rank=active.decoder.rank,
            atoms_received=self._atoms_received,
            integrity_failures=self._integrity_failures,
            complete=active.done,
        )

    def take_completed(self) -> Optional[Completed]:
        """Take the completed payload, if any."""
        completed = self._completed
        self._completed = None
        return completed

    def _start(self, meta: StreamMeta) -> None:
        self._active = _Active(meta)
        self._conflicting = None
        self._completed = None
        self._atoms_received = 0
        tag = meta.tag
        pending = self._pending
        self._pending = collections.deque()
        for pending_tag, atom_id, atom in pending:
            if pending_tag == tag:
                self._add_atom(atom_id, atom)

    def push_beacon(self, beacon: Beacon) -> None:
        """Offer a beacon read from the ring or a field."""
        meta = beacon.meta
        if (
            not 0 < meta.length <= min(MAX_PAYLOAD_LEN, self._limits.max_payload_len)
            or beacon.header.tag != meta.tag
        ):
            return
        active = self._active
        if active is None:
            self._start(meta)
        elif active.meta == meta:
            self._conflicting = None
        else:
            # The ring, field and repeat captures of one frame count only once.
            candidate = self._conflicting
            if candidate is not None and candidate[0] == meta and candidate[1] != beacon.header.frame:
                self._start(meta)
            else:
                self._conflicting = (meta, beacon.header.frame)

    def push_atoms(self, packet: AtomPacket) -> None:
        """Offer atoms read from a lane."""
        self._push_packets(None, (packet,))

    def _push_packets(self, ring: Optional[Beacon], packets: Sequence[AtomPacket]) -> bool:
        """Lock before any atoms, even with no pending queue. A torn capture
        counts as one sighting, with the ring taking precedence. A rejected
        identity also rules out using this capture for further repairs.
        """
        beacon = ring or next((p.beacon for p in packets if p.beacon is not None), None)
        if beacon is not None:
            self.push_beacon(beacon)
            if self._active is None or self._active.meta != beacon.meta:
                return False
        for packet in packets:
            if packet.beacon is None or (
                self._active is not None and packet.beacon.meta == self._active.meta
            ):
                self._push_packet_atoms(packet)
        return True

    def _push_packet_atoms(self, packet: AtomPacket) -> None:
        for index, atom in enumerate(packet.atoms):
            atom_id = (packet.first_id + index) & _U32
            active = self._active
            if active is not None:
                if active.meta.tag == packet.header.tag:
                    self._add_atom(atom_id, atom)
            else:
                limit = self._limits.max_pending_atoms
                if limit == 0:
                    continue
                # A repeat capture must not evict a different atom or refresh its own age.
                entry = (packet.header.tag, atom_id, atom)
                if entry in self._pending:
                    continue
                if len(self._pending) >= limit:
                    self._pending.popleft()
                self._pending.append(entry)

    def push_d_lane(self, lane: DLane) -> None:
        """Offer whatever lane ``D`` carried."""
        if isinstance(lane, Beacon):
            self.push_beacon(lane)
        else:
            self.push_atoms(lane)

    def _add_atom(self, atom_id: int, atom: bytes) -> None:
        active = self._active
        if active is None or active.done:
            return
        self._atoms_received = min(self._atoms_received + 1, _U32)
        decoder = active.decoder
        decoder.add_encoded(active.meta.crc, atom_id, atom)
        if not decoder.is_complete:
            return
        source = decoder.solve()
        if source is None:
            return
        payload = b"".join(source)[: active.meta.length]
        if crc32c(payload) == active.meta.crc:
            active.done = True
            self._completed = Completed(meta=active.meta, payload=payload)
        else:
            # Corrupt atoms slipped through: start the elimination over.
            self._integrity_failures = min(self._integrity_failures + 1, _U32)
            active.decoder = FountainDecoder(active.meta.source_atoms)
