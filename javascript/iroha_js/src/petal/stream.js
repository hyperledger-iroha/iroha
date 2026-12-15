// Payload streams: the sender-side encoder and the receiver-side assembler.
//
// Each frame carries 19 fountain atoms in the four field lanes and a beacon
// in the last slot of a rotating sector. Lane D carries another atom except
// on every fourth frame, when it carries a beacon too. Atom ids run
// contiguously over the atoms actually sent (see `firstAtomId`). The turns
// of each sector's petals add four repair atoms (see `turns.js`). The two
// katakana bands add eight atoms each (see `kana.js`), bringing the total
// to as many as 52 atoms (832 bytes) a frame.
//
// Lane data layouts (all big-endian):
//
// * every lane but the turn and kana lanes starts with `tag:u8, frame:u16`;
//   `tag` is the low byte of the payload CRC-32C.
// * field lanes and D: atom slots (16 bytes each).
// * beacon slot: `version:u8, kind:u8, len:u24, crc:u32, check:u32`, then three
//   zeros. The check covers the header, lane index and first nine slot bytes.
// * turn lanes: `atoms... check:u32`, where the check binds the atoms to the
//   header of the field lane they ride on.
// * kana lanes: `atoms... check:u32`, where the check binds the atoms to the
//   stream tag, the frame and the lane.

import { crc32c } from "./crc.js";
import { PetalFountainDecoder, encodeAtomsInto } from "./fountain.js";
import { KANA_LANES, encodeKanaLane, kanaData, kanaFirstId, kanaLaneSpec } from "./kana.js";
import {
  ATOM_LEN,
  ATOMS_PER_FRAME,
  D_ATOMS,
  D_DATA,
  FIELD_ATOMS,
  FIELD_LANES,
  LANE_HEADER_LEN,
  PetalFrameCells,
  encodeLane,
  laneSpec,
} from "./lanes.js";
import { SECTORS } from "./layout.js";
import { PetalError, requireIndex, toBytes } from "./support.js";
import { TURN_ATOMS, encodeTurnLane, turnData, turnFirstId } from "./turns.js";

/** The only accepted beacon version and profile, format 6, profile 0. */
export const FORMAT_VERSION = 0x60;
/** Largest payload a beacon can describe (`u24`). */
export const MAX_PAYLOAD_LEN = 2 ** 24 - 1;
/** Default receiver payload limit; override with the assembler limits. */
export const DEFAULT_MAX_PAYLOAD_LEN = 65536;
/** A beacon replaces the lane-D atom on frames divisible by this interval. */
export const BEACON_INTERVAL = 4;
/** Default number of atoms buffered while waiting for the first beacon. */
export const DEFAULT_MAX_PENDING_ATOMS = 512;

const BEACON_BODY_LEN = 9;

function frameNumber(frame) {
  if (!Number.isInteger(frame)) {
    throw new TypeError("frame must be an integer");
  }
  return ((frame % 65536) + 65536) % 65536;
}

/** Whether `frame` (a `u16` counter) carries the beacon in lane D. */
export function isBeaconFrame(frame) {
  return frameNumber(frame) % BEACON_INTERVAL === 0;
}

/** Sector carrying this frame's field beacon, including across counter wrap. */
export function fieldBeaconSector(frame) {
  const f = frameNumber(frame);
  return 3 - ((f ^ (f >>> 2)) & 3);
}

/** Fountain atoms carried by the field and lane D together. */
export function atomsInFrame(frame) {
  return isBeaconFrame(frame) ? ATOMS_PER_FRAME - D_ATOMS : ATOMS_PER_FRAME;
}

/**
 * Fountain id of the first atom of `frame`.
 *
 * Frame `f` follows `f` earlier frames, `ceil(f / 4)` of which were beacon
 * frames with one atom fewer.
 */
export function firstAtomId(frame) {
  const f = frameNumber(frame);
  return f * ATOMS_PER_FRAME - Math.ceil(f / BEACON_INTERVAL);
}

/**
 * Fountain id of the first atom `lane` carries in `frame`: the field lanes
 * come first, in sector order, then lane D.
 */
export function laneFirstId(lane, frame) {
  const spec = laneSpec(lane);
  const base = firstAtomId(frame);
  const sector = spec.sector ?? SECTORS;
  return base + sector * FIELD_ATOMS - Number(sector > fieldBeaconSector(frame));
}

/**
 * Identity of a stream, as carried by every beacon.
 *
 * @returns {{kind: number, len: number, crc: number, tag: number, sourceAtoms: number}}
 */
function streamMeta(kind, len, crc) {
  return Object.freeze({ kind, len, crc, tag: crc & 0xff, sourceAtoms: Math.ceil(len / ATOM_LEN) });
}

function sameMeta(a, b) {
  return a.kind === b.kind && a.len === b.len && a.crc === b.crc;
}

function parseHeader(data) {
  return Object.freeze({ tag: data[0], frame: (data[1] << 8) | data[2] });
}

// Beacon checks bind each copy to its frame and lane, including lane D (index 4).
function beaconCheck(data, sector, body) {
  const bytes = new Uint8Array(LANE_HEADER_LEN + 1 + BEACON_BODY_LEN);
  bytes.set(data.subarray(0, LANE_HEADER_LEN));
  bytes[LANE_HEADER_LEN] = sector;
  bytes.set(body.subarray(0, BEACON_BODY_LEN), LANE_HEADER_LEN + 1);
  return crc32c(bytes);
}

/** Write the last slot of a fresh, zero-filled lane. */
function writeBeacon(data, sector, { kind, len, crc }) {
  const body = data.subarray(-ATOM_LEN);
  const view = new DataView(body.buffer, body.byteOffset, ATOM_LEN);
  body[0] = FORMAT_VERSION;
  body[1] = kind;
  body[2] = len >>> 16;
  view.setUint16(3, len);
  view.setUint32(5, crc);
  view.setUint32(BEACON_BODY_LEN, beaconCheck(data, sector, body));
}

function parseBeacon(data, sector, header) {
  const body = data.subarray(-ATOM_LEN);
  const view = new DataView(body.buffer, body.byteOffset, ATOM_LEN);
  const len = (body[2] << 16) | view.getUint16(3);
  const crc = view.getUint32(5);
  if (
    body[0] !== FORMAT_VERSION || len === 0 || header.tag !== (crc & 0xff) ||
    body.subarray(BEACON_BODY_LEN + 4).some((byte) => byte !== 0) ||
    view.getUint32(BEACON_BODY_LEN) !== beaconCheck(data, sector, body)
  ) {
    return null;
  }
  return Object.freeze({ header, meta: streamMeta(body[1], len, crc) });
}

function parseAtoms(lane, data, header, count, beacon = null) {
  const atoms = [];
  for (let index = 0; index < count; index += 1) {
    const start = LANE_HEADER_LEN + index * ATOM_LEN;
    atoms.push(data.slice(start, start + ATOM_LEN));
  }
  return Object.freeze({ header, firstId: laneFirstId(lane, header.frame), atoms: Object.freeze(atoms), beacon });
}

/**
 * Parses the data bytes of a field lane (`"F0"` ... `"F3"`); `null` for lane D
 * or a wrong length. A malformed rotating beacon rejects its entire field lane.
 */
export function parseAtomLane(lane, data) {
  const spec = laneSpec(lane);
  if (lane === "D") {
    return null;
  }
  const bytes = toBytes(data, "lane data");
  if (bytes.length !== spec.dataLen) {
    return null;
  }
  const header = parseHeader(bytes);
  if (spec.sector !== fieldBeaconSector(header.frame)) {
    return parseAtoms(lane, bytes, header, FIELD_ATOMS);
  }
  const beacon = parseBeacon(bytes, spec.sector, header);
  return beacon === null ? null : parseAtoms(lane, bytes, header, FIELD_ATOMS - 1, beacon);
}

/**
 * Parses the data bytes of lane D: a beacon on beacon frames, otherwise one
 * atom. Returns `null` for malformed data.
 */
export function parseDLane(data) {
  const bytes = toBytes(data, "lane D data");
  if (bytes.length !== D_DATA) {
    return null;
  }
  const header = parseHeader(bytes);
  if (header.frame % BEACON_INTERVAL !== 0) {
    return Object.freeze({ type: "atoms", packet: parseAtoms("D", bytes, header, D_ATOMS) });
  }
  const beacon = parseBeacon(bytes, SECTORS, header);
  return beacon === null ? null : Object.freeze({ type: "beacon", beacon });
}

/** Sender side: turns one payload into an endless sequence of frames. */
export class PetalStreamEncoder {
  /**
   * Prepares `payload` of application kind `kind` (`0..=255`) for streaming.
   *
   * @throws {PetalError} `empty_payload` or `payload_too_large`
   */
  constructor(payload, kind) {
    const bytes = toBytes(payload, "payload");
    if (!Number.isInteger(kind) || kind < 0 || kind > 255) {
      throw new TypeError("payload kind must be an integer in 0..=255");
    }
    if (bytes.length === 0) {
      throw new PetalError("empty_payload");
    }
    if (bytes.length > MAX_PAYLOAD_LEN) {
      throw new PetalError("payload_too_large");
    }
    this._meta = streamMeta(kind, bytes.length, crc32c(bytes));
    this._source = new Uint32Array((this._meta.sourceAtoms * ATOM_LEN) / Uint32Array.BYTES_PER_ELEMENT);
    new Uint8Array(this._source.buffer).set(bytes);
  }

  /** Stream identity: `{kind, len, crc, tag, sourceAtoms}`. */
  get meta() {
    return this._meta;
  }

  /** Frames needed to send every source atom once (no losses, no repair). */
  systematicFrames() {
    let frames = 0;
    let atoms = 0;
    while (atoms < this._meta.sourceAtoms) {
      atoms += atomsInFrame(frames % 65536);
      frames += 1;
    }
    return frames;
  }

  /** A finite loop leaves 16 spare equations even with one sector, rounded up to a full beacon cycle. */
  recommendedLoopFrames() {
    const cycle = 16;
    return Math.ceil((this._meta.sourceAtoms + 16) / (cycle * (FIELD_ATOMS - 1))) * cycle;
  }

  _atoms(firstId, count, out, offset) {
    encodeAtomsInto(this._source, this._meta.crc, firstId, count, out, offset);
  }

  /**
   * The data bytes of every lane of `frame` (a counter reduced modulo 65536):
   * lane D, the four field lanes and the four turn lanes, sector 0 first, and
   * the four kana lanes (`P0`, `K0`, `P1`, `K1`).
   *
   * @returns {{d: Uint8Array, fields: Uint8Array[], turns: Uint8Array[], kana: Uint8Array[]}}
   */
  laneData(frame) {
    const f = frameNumber(frame);
    const header = [this._meta.tag, f >> 8, f & 0xff];
    const build = (lane) => {
      const data = new Uint8Array(laneSpec(lane).dataLen);
      data.set(header);
      return data;
    };
    const beaconSector = fieldBeaconSector(f);
    const fields = FIELD_LANES.map((lane, sector) => {
      const data = build(lane);
      const count = sector === beaconSector ? FIELD_ATOMS - 1 : FIELD_ATOMS;
      this._atoms(laneFirstId(lane, f), count, data, LANE_HEADER_LEN);
      if (sector === beaconSector) writeBeacon(data, sector, this._meta);
      return data;
    });
    const d = build("D");
    if (f % BEACON_INTERVAL === 0) {
      writeBeacon(d, SECTORS, this._meta);
    } else {
      this._atoms(laneFirstId("D", f), D_ATOMS, d, LANE_HEADER_LEN);
    }
    const laneHeader = { tag: this._meta.tag, frame: f };
    const turns = [];
    for (let sector = 0; sector < SECTORS; sector += 1) {
      const atoms = new Uint8Array(TURN_ATOMS * ATOM_LEN);
      this._atoms(turnFirstId(f, sector), TURN_ATOMS, atoms, 0);
      turns.push(turnData(laneHeader, sector, atoms));
    }
    const kana = KANA_LANES.map((lane) => {
      const count = kanaLaneSpec(lane).atoms;
      const atoms = new Uint8Array(count * ATOM_LEN);
      this._atoms(kanaFirstId(f, lane), count, atoms, 0);
      return kanaData(laneHeader, lane, atoms);
    });
    return { d, fields, turns, kana };
  }

  /**
   * The transmitted codewords of `frame`.
   *
   * @returns {{d: Uint8Array, fields: Uint8Array[], turns: Uint8Array[], kana: Uint8Array[]}}
   */
  words(frame) {
    const { d, fields, turns, kana } = this.laneData(frame);
    return {
      d: encodeLane("D", d),
      fields: fields.map((data, sector) => encodeLane(FIELD_LANES[sector], data)),
      turns: turns.map((data, sector) => encodeTurnLane(sector, data)),
      kana: kana.map((data, index) => encodeKanaLane(KANA_LANES[index], data)),
    };
  }

  /** Every cell of `frame`, lit, turned and with its katakana tiles, ready to render. */
  cells(frame) {
    const { d, fields, turns, kana } = this.words(frame);
    const cells = PetalFrameCells.fromWords(d, fields);
    cells.setTurns(turns);
    cells.setKana(kana);
    return cells;
  }
}

function resolveLimits(limits) {
  if (limits === undefined || limits === null) {
    return { maxPayloadLen: DEFAULT_MAX_PAYLOAD_LEN, maxPendingAtoms: DEFAULT_MAX_PENDING_ATOMS };
  }
  if (typeof limits !== "object") {
    throw new TypeError("assembler limits must be an object");
  }
  const maxPayloadLen = limits.maxPayloadLen ?? DEFAULT_MAX_PAYLOAD_LEN;
  const maxPendingAtoms = limits.maxPendingAtoms ?? DEFAULT_MAX_PENDING_ATOMS;
  requireIndex(maxPayloadLen, "maxPayloadLen");
  requireIndex(maxPendingAtoms, "maxPendingAtoms");
  return { maxPayloadLen, maxPendingAtoms };
}

/** Receiver side: collects atoms from any lane of any frame. */
export class PetalStreamAssembler {
  /**
   * @param {{maxPayloadLen?: number, maxPendingAtoms?: number}} [limits]
   *   largest accepted payload (default 65536) and distinct atoms buffered
   *   while waiting for the first beacon (default 512, zero buffers nothing)
   */
  constructor(limits) {
    this._limits = Object.freeze(resolveLimits(limits));
    this._active = null;
    this._pending = [];
    this._conflicting = null;
    this._completed = null;
    this._atomsReceived = 0;
    this._integrityFailures = 0;
  }

  /** The limits in force. */
  get limits() {
    return this._limits;
  }

  /**
   * Forgets the active stream, buffered atoms and any completed payload. The
   * integrity-failure count is cumulative over the assembler's lifetime and
   * is not cleared.
   */
  reset() {
    this._active = null;
    this._pending = [];
    this._conflicting = null;
    this._completed = null;
    this._atomsReceived = 0;
  }

  /**
   * Snapshot of receive progress for a UI. `integrityFailures` counts
   * reassembled payloads that failed the CRC check and were discarded
   * (cumulative, not cleared by `reset`).
   *
   * @returns {{meta: object | null, sourceAtoms: number, rank: number,
   *   atomsReceived: number, integrityFailures: number, complete: boolean}}
   */
  progress() {
    const active = this._active;
    return Object.freeze({
      meta: active === null ? null : active.meta,
      sourceAtoms: active === null ? 0 : active.decoder.sourceAtoms,
      rank: active === null ? 0 : active.decoder.rank,
      atomsReceived: this._atomsReceived,
      integrityFailures: this._integrityFailures,
      complete: active === null ? false : active.done,
    });
  }

  /** Takes the completed, CRC-verified payload (`{meta, payload}`), if any. */
  takeCompleted() {
    const completed = this._completed;
    this._completed = null;
    return completed;
  }

  _start(meta) {
    this._active = { meta, decoder: new PetalFountainDecoder(meta.sourceAtoms), done: false };
    this._conflicting = null;
    this._completed = null;
    this._atomsReceived = 0;
    const pending = this._pending;
    this._pending = [];
    for (const entry of pending) {
      if (entry.tag === meta.tag) {
        this._addAtom(entry.id, entry.atom);
      }
    }
  }

  /** Offers a beacon from lane D or the rotating field sector. */
  pushBeacon(beacon) {
    const meta = beacon.meta;
    if (meta.len === 0 || meta.len > this._limits.maxPayloadLen) {
      return;
    }
    const normalized = streamMeta(meta.kind, meta.len, meta.crc);
    const active = this._active;
    if (active === null) {
      this._start(normalized);
    } else if (sameMeta(active.meta, normalized)) {
      this._conflicting = null;
    } else {
      // Two copies from one frame or repeated camera captures count as one sighting.
      const conflicting = this._conflicting;
      const frame = beacon.header.frame;
      if (conflicting !== null && sameMeta(conflicting.meta, normalized) && conflicting.frame !== frame) {
        this._start(normalized);
      } else {
        this._conflicting = { meta: normalized, frame };
      }
    }
  }

  /** Offers a lane's beacon, if present, before its atoms. */
  pushAtoms(packet) {
    this._pushPackets(null, [packet]);
  }

  // Lock before processing the capture's atoms, even with a zero pending limit.
  // A torn capture can include multiple counters. Prefer the ring beacon and
  // count only one checked identity per capture.
  _pushPackets(ring, packets) {
    const beacon = ring ?? packets.find((packet) => packet.beacon)?.beacon;
    if (beacon) {
      this.pushBeacon(beacon);
      if (this._active === null || !sameMeta(this._active.meta, beacon.meta)) return false;
    }
    for (const packet of packets) {
      if (packet.beacon && !sameMeta(packet.beacon.meta, this._active.meta)) continue;
      this._pushPacketAtoms(packet);
    }
    return true;
  }

  _pushPacketAtoms(packet) {
    const tag = packet.header.tag;
    for (let index = 0; index < packet.atoms.length; index += 1) {
      const id = (packet.firstId + index) >>> 0;
      const atom = packet.atoms[index];
      const active = this._active;
      if (active !== null) {
        if (active.meta.tag === tag) {
          this._addAtom(id, atom);
        }
      } else {
        // Repeated camera captures must not evict distinct atoms while waiting for the beacon.
        if (this._limits.maxPendingAtoms === 0) {
          continue;
        }
        const duplicate = this._pending.some(
          (entry) =>
            entry.tag === tag &&
            entry.id === id &&
            entry.atom.length === atom.length &&
            entry.atom.every((byte, i) => byte === atom[i]),
        );
        if (duplicate) {
          continue;
        }
        if (this._pending.length >= this._limits.maxPendingAtoms) {
          this._pending.shift();
        }
        this._pending.push({ tag, id, atom: Uint8Array.from(atom) });
      }
    }
  }

  /** Offers whatever lane D carried (the result of `parseDLane`). */
  pushDLane(lane) {
    if (lane.type === "beacon") {
      this.pushBeacon(lane.beacon);
    } else {
      this.pushAtoms(lane.packet);
    }
  }

  _addAtom(id, atom) {
    const active = this._active;
    if (active === null || active.done) {
      return;
    }
    this._atomsReceived = Math.min(this._atomsReceived + 1, 0xffffffff);
    active.decoder.addEncoded(active.meta.crc, id, atom);
    if (!active.decoder.isComplete()) {
      return;
    }
    const source = active.decoder.solve();
    if (source === null) {
      return;
    }
    const payload = new Uint8Array(active.meta.len);
    for (let index = 0; index < source.length; index += 1) {
      const start = index * ATOM_LEN;
      if (start >= payload.length) break;
      payload.set(source[index].subarray(0, Math.min(ATOM_LEN, payload.length - start)), start);
    }
    if (crc32c(payload) === active.meta.crc) {
      active.done = true;
      this._completed = Object.freeze({ meta: active.meta, payload });
    } else {
      // Corrupt atoms slipped through: start the elimination over.
      this._integrityFailures = Math.min(this._integrityFailures + 1, 0xffffffff);
      active.decoder = new PetalFountainDecoder(active.meta.sourceAtoms);
    }
  }
}
