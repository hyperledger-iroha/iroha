// Read finalized Solana blocks from a validator's repair port.
//
// The RPC interface has no shreds, block ids or finality certificates. The repair protocol
// serves the shreds and roots of a block to anyone who answers a ping, and each block's footer carries the
// finality certificate of an earlier one. Nothing here is trusted: the light client on Taira
// checks every byte (specs/sccp_solana.md §5).
import { createHash, generateKeyPairSync, sign } from 'node:crypto'
import { createSocket } from 'node:dgram'

const u16 = v => { const b = Buffer.alloc(2); b.writeUInt16LE(v); return b }
const u32 = v => { const b = Buffer.alloc(4); b.writeUInt32LE(v); return b }
const u64 = v => { const b = Buffer.alloc(8); b.writeBigUInt64LE(BigInt(v)); return b }
const sha = (...parts) => { const h = createHash('sha256'); parts.forEach(p => h.update(p)); return h.digest() }

export const SHREDS_PER_SET = 32
const SHRED = 1203, BODY = 88

/** A cursor over little-endian fields. */
export class Cursor {
  constructor(bytes) { this.bytes = bytes; this.at = 0 }
  take(n) { if (this.at + n > this.bytes.length) throw RangeError('short'); this.at += n; return this.bytes.subarray(this.at - n, this.at) }
  u8() { return this.take(1)[0] }
  u16() { return this.take(2).readUInt16LE() }
  u32() { return this.take(4).readUInt32LE() }
  u64() { return this.take(8).readBigUInt64LE() }
}

const joinNodes = (a, b) => sha('\x01SOLANA_MERKLE_SHREDS_NODE', a.subarray(0, 20), b.subarray(0, 20))
/** The root over `leaf` at `index`, for 20-byte siblings. */
export function treeRoot(leaf, index, proof) {
  let node = leaf
  for (let at = 0; at < proof.length; at += 20, index >>= 1) {
    const other = proof.subarray(at, at + 20)
    node = index & 1 ? joinNodes(other, node) : joinNodes(node, other)
  }
  if (index !== 0) throw Error('index beyond the tree')
  return node
}

/** The fields and the FEC-set root of a data shred. */
export function parseShred(raw) {
  if (raw.length !== SHRED) throw Error(`data shred of ${raw.length} bytes`)
  const variant = raw[64], resigned = (variant & 0xf0) === 0xb0
  if ((variant & 0xf0) !== 0x90 && !resigned) throw Error(`not a chained data shred: ${variant.toString(16)}`)
  const proofSize = (variant & 15) * 20, end = SHRED - (resigned ? 64 : 0) - proofSize
  const index = raw.readUInt32LE(73), set = raw.readUInt32LE(79), flags = raw[85], size = raw.readUInt16LE(86)
  if (size < BODY || size > end - 32) throw Error('bad data size')
  return {
    slot: raw.readBigUInt64LE(65), index, version: raw.readUInt16LE(77), set, flags, data: raw.subarray(BODY, size),
    root: treeRoot(sha('\x00SOLANA_MERKLE_SHREDS_LEAF', raw.subarray(64, end)), index - set, raw.subarray(end, end + proofSize)),
    signed: raw.subarray(64, end), proof: raw.subarray(end, end + proofSize),
    dataComplete: (flags & 0x40) !== 0, last: (flags & 0xc0) === 0xc0,
  }
}

export class RepairClient {
  /** `peer` is `{ address, port, identity }`, the identity a 32-byte key. */
  constructor(peer) {
    this.peer = peer
    const { publicKey, privateKey } = generateKeyPairSync('ed25519')
    this.key = privateKey
    this.id = publicKey.export({ format: 'der', type: 'spki' }).subarray(-32)
    this.nonce = Math.floor(Math.random() * 2 ** 31)
    this.waiting = new Map()
    this.socket = createSocket('udp4')
    this.socket.on('message', (m, from) => this.receive(m, from))
  }
  close() { this.socket.close() }
  send(bytes) { this.socket.send(bytes, this.peer.port, this.peer.address) }

  receive(message, from) {
    if (from.address !== this.peer.address) return
    // `Ping` of shred requests (tag 0) or of block-id requests (tag 2), without a nonce.
    if (message.length === 132 && [0, 2].includes(message.readUInt32LE(0))) {
      const hash = sha('SOLANA_PING_PONG', message.subarray(36, 68))
      this.send(Buffer.concat([u32(7), this.id, hash, sign(null, hash, this.key)]))
      return
    }
    const waiting = this.waiting.get(message.readUInt32LE(message.length - 4))
    if (waiting) waiting(message.subarray(0, -4))
  }

  /** One request, repeated because the first is answered with a ping and UDP may lose any. */
  async ask(tag, ...fields) {
    for (let attempt = 0; attempt < 12; attempt++) {
      const nonce = this.nonce = (this.nonce + 1) % 2 ** 31
      const rest = Buffer.concat([this.id, this.peer.identity, u64(Date.now()), u32(nonce), ...fields])
      const signature = sign(null, Buffer.concat([u32(tag), rest]), this.key)
      const answer = await new Promise(resolve => {
        const timer = setTimeout(() => resolve(null), 150 + 100 * attempt)
        this.waiting.set(nonce, m => { clearTimeout(timer); resolve(m) })
        this.send(Buffer.concat([u32(tag), signature, rest]))
      })
      this.waiting.delete(nonce)
      if (answer) return Buffer.from(answer)
    }
    return null
  }

  shred(slot, index) { return this.ask(8, u64(slot), u64(index)) }
  highest(slot) { return this.ask(9, u64(slot), u64(0)) }
  /** `{ count, parentSlot, parentId, proof }` of a block. */
  async parent(slot, blockId) {
    const a = await this.ask(12, u64(slot), blockId)
    if (!a) return null
    const c = new Cursor(a)
    if (c.u32() !== 0) throw Error('unexpected answer')
    const r = { count: c.u32(), parentSlot: c.u64(), parentId: Buffer.from(c.take(32)) }
    r.proof = Buffer.from(c.take(Number(c.u64())))
    if (!treeRoot(sha(u64(r.parentSlot), r.parentId, u32(r.count)), r.count, r.proof).equals(blockId)) throw Error('parent proof')
    return r
  }
  /** Every data shred of a block, in order. */
  async block(slot) {
    const top = await this.highest(slot)
    if (!top) return null
    const last = parseShred(top)
    if (!last.last) return null
    const raw = []
    for (let from = 0; from <= last.index; from += 64) {
      const indices = Array.from({ length: Math.min(64, last.index + 1 - from) }, (_, i) => from + i)
      raw.push(...await Promise.all(indices.map(i => this.shred(slot, i))))
    }
    return raw.some(r => !r) ? null : raw
  }
}

/** The FEC-set roots of a complete block. */
export const setRoots = shreds => shreds.filter(s => s.index % SHREDS_PER_SET === 0).map(s => s.root)

/** The block id: the root over the FEC-set roots and the parent leaf. */
export function blockTree(roots, parentSlot, parentId) {
  const leaves = [...roots, sha(u64(parentSlot), parentId, u32(roots.length))]
  const levels = [leaves]
  while (levels.at(-1).length > 1) {
    const level = levels.at(-1)
    levels.push(level.filter((_, i) => i % 2 === 0).map((node, i) => joinNodes(node, level[2 * i + 1] ?? node)))
  }
  const proof = index => Buffer.concat(levels.slice(0, -1).map((level, d) => {
    const i = index >> d
    return (level[i ^ 1] ?? level[i]).subarray(0, 20)
  }))
  return { id: levels.at(-1)[0], proof }
}

/** Split the shreds of a block into its components: runs that end with `DATA_COMPLETE`. */
export function components(shreds) {
  const out = []
  let from = 0
  shreds.forEach((s, i) => {
    if (s.dataComplete) { out.push({ from, to: i, bytes: Buffer.concat(shreds.slice(from, i + 1).map(x => x.data)) }); from = i + 1 }
  })
  return out
}

const aggregate = c => ({ signature: Buffer.from(c.take(96)), bitmap: Buffer.from(c.take(c.u16())) })

/** Decode a marker component, or return null for an entry batch. */
export function marker(bytes) {
  const c = new Cursor(bytes)
  if (c.u64() !== 0n) return null
  if (c.u16() !== 1) throw Error('marker version')
  const kind = c.u8(), length = c.u16(), end = c.at + length
  if (kind === 3) return { kind: 'genesis' }
  if (c.u8() !== 1) throw Error('marker body version')
  if (kind === 1 || kind === 2) return { kind: kind === 1 ? 'header' : 'update_parent', parentSlot: c.u64(), parentId: Buffer.from(c.take(32)) }
  if (kind !== 0) throw Error(`marker ${kind}`)
  const footer = { kind: 'footer', bankHash: Buffer.from(c.take(32)), timeNanos: c.u64(), agent: c.take(c.u8()).toString() }
  if (c.u8()) {
    footer.final = { slot: c.u64(), blockId: Buffer.from(c.take(32)), final: aggregate(c) }
    footer.final.notar = c.u8() ? aggregate(c) : null
  }
  if (c.at > end) throw Error('footer length')
  return footer
}

/** The message that validators sign for a certificate. */
export const voteMessage = (kind, slot, version, blockId) =>
  Buffer.concat([Buffer.from([kind === 'notar' ? 1 : 2]), u64(slot), ...(kind === 'notar' ? [blockId] : []), u16(version)])
