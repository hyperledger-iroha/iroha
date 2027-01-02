// Instruction builders and account decoders for the SCCP Solana destination.
// `bridge(web3, programId, configBytes)` takes @solana/web3.js, so the caller owns the dependency.

const be = (value, bytes) => {
  const out = Buffer.alloc(bytes)
  let v = BigInt(value)
  for (let i = bytes - 1; i >= 0; i--) { out[i] = Number(v & 0xffn); v >>= 8n }
  if (v !== 0n) throw RangeError(`${value} does not fit ${bytes} bytes`)
  return out
}
export { be }

export const PAGE_NONCES = 2048n
export const CONFIG_BYTES = 133
export const ERRORS = {
  400: 'WrongChain', 401: 'MintingIsPaused', 402: 'CommitteeNotAccepted', 403: 'BadCommittee',
  404: 'BadCertificate', 405: 'BadSignature', 406: 'BadHeader', 407: 'BadProof', 408: 'BadPayload',
  410: 'SupplyCapExceeded', 411: 'UnknownCheckpoint', 412: 'BadRecipient', 413: 'BadAmount',
  414: 'DeadlinePassed', 415: 'DeadlineNotReached', 416: 'NotFrozen', 417: 'StaleControl',
  419: 'AlreadyInitialized', 420: 'BadControl', 425: 'BadNonce', 426: 'BadRange', 428: 'NothingToDo',
  429: 'BadConfig', 433: 'Equivocated', 500: 'AlreadyConsumed', 501: 'BadHint', 502: 'BadInstruction',
  503: 'BadAccount', 504: 'ProgramUpgradeable',
  505: 'IncompleteSet',
}

/** The arguments of `Initialize` (133 bytes). */
export function encodeConfig(c) {
  return Buffer.concat([
    Buffer.from(c.tairaNetworkId), Buffer.from(c.consensusInstance), be(c.networkTag, 1), be(c.routeRevision, 4),
    be(c.maxWrappedSupply, 8), be(c.generation, 8), Buffer.from(c.committeeRoot), be(c.startHeight, 8), be(c.untilMs, 8),
  ])
}

/**
 * @param keccak a function from Buffer to a 32-byte Buffer (Keccak-256, not SHA3-256)
 */
export function bridge(web3, keccak, program, config) {
  const { PublicKey, SystemProgram, TransactionInstruction, SYSVAR_RECENT_BLOCKHASHES_PUBKEY, SYSVAR_RENT_PUBKEY } = web3
  const TOKEN = new PublicKey('TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA')
  const ASSOCIATED = new PublicKey('ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL')
  const METADATA = new PublicKey('metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s')
  const LOADER = new PublicKey('BPFLoaderUpgradeab1e11111111111111111111111')
  const system = SystemProgram.programId
  const pda = (seeds, id = program) =>
    PublicKey.findProgramAddressSync(seeds.map(s => (typeof s === 'string' ? Buffer.from(s) : s.toBuffer?.() ?? s)), id)[0]
  const r = pubkey => ({ pubkey, isSigner: false, isWritable: false })
  const w = pubkey => ({ pubkey, isSigner: false, isWritable: true })
  const signs = pubkey => ({ pubkey, isSigner: true, isWritable: true })
  const ix = (kind, keys, ...data) =>
    new TransactionInstruction({ programId: program, keys, data: Buffer.concat([Buffer.from([kind]), ...data]) })

  const configId = keccak(Buffer.concat([Buffer.from('SCCP/SOLANA/CONFIG/V1'), config]))
  const address = pda(['bridge', configId])
  const mint = pda(['mint', address])
  /** The account in which wallets read the token's name and symbol. */
  const metadata = pda(['metadata', METADATA, mint], METADATA)
  const wallet = owner => pda([owner, TOKEN, mint], ASSOCIATED)
  const checkpoint = height => pda(['checkpoint', address, be(height, 8)])
  const page = nonce => pda(['consumed', address, be(BigInt(nonce) / PAGE_NONCES, 8)])
  const committee = root => pda(['committee', root])
  const buffer = (author, id) => pda(['buffer', author, be(id, 4)])
  /** An event's id, over the bridge, the kind and the body. */
  const eventId = (kind, body) =>
    keccak(Buffer.concat([Buffer.from('SCCP/SOLANA/EVENT/V1'), address.toBuffer(), be(kind, 1), body]))
  const event = id => pda(['event', id])
  /** The id of a validator set's event, which belongs to no bridge. */
  const setEventId = body => keccak(Buffer.concat([Buffer.from('SCCP/SOLANA/EVENT/V1'), Buffer.alloc(32), be(6, 1), body]))
  /** An author's account for the validators of even or of odd epochs. */
  const setAccount = (author, epoch) => pda(['set', author, be(Number(BigInt(epoch) % 2n), 1)])
  /** The account that names the set account with the recorded validators of an epoch. */
  const epochAccount = epoch => pda(['epoch', be(epoch, 8)])
  const witness = (id, authority) => pda(['witness', id, authority])
  /** The account that says where a witness was spent. Its address names the proof on Taira. */
  const locator = (id, authority) => pda(['locator', witness(id, authority)])
  // A proof goes inline, or in the buffer at the end of the accounts.
  const source = proof => proof instanceof Uint8Array
    ? [[], Buffer.concat([Buffer.from([0]), proof])] : [[r(proof.buffer)], Buffer.from([1])]

  return {
    program, address, mint, metadata, wallet, checkpoint, page, committee, buffer, event, eventId, setEventId, setAccount, epochAccount, witness, locator, configId,

    initialize: payer => ix(0, [signs(payer), w(address), w(mint), r(program), r(pda([program], LOADER)), r(system), r(TOKEN)], config),

    /** Write the token's name and symbol, once and for good. */
    describe: payer => ix(13, [signs(payer), r(address), r(mint), w(metadata), r(METADATA), r(system)]),

    writeBuffer: (author, id, length, offset, bytes) =>
      ix(1, [signs(author), w(buffer(author, id)), r(system)], be(id, 4), be(length, 2), be(offset, 2), bytes),
    closeBuffer: (author, id) => ix(2, [signs(author), w(buffer(author, id))]),

    registerCommittee(payer, root, keys) {
      const [extra, data] = source(keys)
      return ix(3, [signs(payer), w(committee(root)), r(system), ...extra], data)
    },

    /** `certificate` holds `qc`, `header`, `signature` and the relayer's `hint` as buffers. */
    submitCheckpoint(payer, certificate, now) {
      const x = certificate.header
      const keys = [signs(payer), w(address), r(committee(x.subarray(149, 181))), w(checkpoint(x.readBigUInt64BE(48))), r(system)]
      if (x[64] & 2) {
        if (!now) throw Error('a rotation needs its event record: pass `record`')
        keys.push(w(now))
      }
      return ix(4, keys, certificate.qc, x, certificate.signature, certificate.hint)
    },

    finalize(payer, height, transfer, proof) {
      const [extra, data] = source(proof)
      const owner = new PublicKey(transfer.recipient)
      const id = eventId(5, finalizedBody(transfer))
      return ix(5, [signs(payer), w(address), r(checkpoint(height)), w(page(transfer.nonce)), w(event(id)), w(mint), r(owner),
        w(wallet(owner)), r(TOKEN), r(ASSOCIATED), r(system), ...extra], data)
    },

    applyControl(height, proof) {
      const [extra, data] = source(proof)
      return ix(6, [w(address), r(checkpoint(height)), ...extra], data)
    },

    voidExpired(payer, height, nonce, messageId, proof) {
      const [extra, data] = source(proof)
      const id = eventId(2, Buffer.concat([be(nonce, 8), be(1, 8), messageId]))
      return ix(7, [signs(payer), w(address), r(checkpoint(height)), w(page(nonce)), w(event(id)), r(system), ...extra], be(nonce, 8), data)
    },

    voidFrozen(payer, first, count) {
      const id = eventId(3, Buffer.concat([be(first, 8), be(count, 8), Buffer.alloc(32)]))
      return ix(8, [signs(payer), w(address), w(page(first)), w(event(id)), r(system)], be(first, 8), be(count, 8))
    },

    transferToTaira(payer, owner, nonce, amount, recipient, record) {
      return ix(9, [signs(payer), { ...r(owner), isSigner: true }, w(wallet(owner)), w(mint), w(address), w(record), r(TOKEN), r(system)],
        be(nonce, 8), be(amount, 8), recipient)
    },

    createWitness: (payer, id, authority) => ix(10, [signs(payer), r(event(id)), w(witness(id, authority)), r(authority),
      r(system), r(SYSVAR_RECENT_BLOCKHASHES_PUBKEY), r(SYSVAR_RENT_PUBKEY), w(locator(id, authority))]),
    /** Note a spend of the witness, in the same transaction. After the witness is closed, close the locator. */
    locate: (id, authority) => ix(14, [signs(authority), r(witness(id, authority)), w(locator(id, authority))]),

    /** Read vote accounts, which must be in ascending order over all calls. Those without stake are passed over. */
    appendSet: (author, epoch, votes, restart) =>
      ix(11, [signs(author), w(setAccount(author, epoch)), r(system), ...votes.map(r)], be(restart ? 1 : 0, 1)),
    finishSet: (author, body) => {
      const epoch = body.readBigUInt64BE(0)
      return ix(12, [signs(author), w(setAccount(author, epoch)), w(event(setEventId(body))), r(system), w(epochAccount(epoch))])
    },
  }
}

/** The event body of a mint. `transfer` holds `id`, `nonce` and `amount`. */
export const finalizedBody = ({ id, nonce, amount }) => Buffer.concat([Buffer.from(id), be(nonce, 8), be(amount, 8)])

/** Where a witness was spent: the slots of the last spend and of the block that had set its nonce. */
export function decodeLocator(data) {
  if (data.length !== 96 || data.subarray(0, 8).toString() !== 'SCCPloc1') throw Error('not a locator')
  const slot = at => Number(data.readBigUInt64BE(at))
  return { nonceSlot: slot(72), spentSlot: slot(80), originSlot: slot(88) }
}

/**
 * The 120-byte record of a staked vote account: address, node, BLS key and stake. The node and the
 * key are zeros for an account without a key. `data` is the content of an account in the current
 * format, or nothing if it was closed. Taira counts a closed one but no signature of it.
 */
export function voteRecord(address, data, stake) {
  if (data && (data.length < 193 || data.readUInt32LE(0) > 3)) throw RangeError('an unknown format of vote accounts')
  const keyed = data?.readUInt32LE(0) === 3 && data[144] === 1
  const identity = keyed ? Buffer.concat([data.subarray(4, 36), data.subarray(145, 193)]) : Buffer.alloc(80)
  if (!data) identity.fill(0xff, 32)
  return Buffer.concat([address, identity, be(stake, 8)])
}

/** The event body of a validator set. `roster` holds the vote records in ascending order. */
export function setBody(keccak, epoch, roster) {
  let hash = keccak(Buffer.concat([Buffer.from('SCCP/SOLANA/SET/V1'), be(epoch, 8)])), total = 0n
  for (const record of roster) {
    hash = keccak(Buffer.concat([hash, record]))
    total += record.readBigUInt64BE(112)
  }
  return Buffer.concat([be(epoch, 8), be(roster.length, 4), be(total, 8), hash])
}

const SET_HEAD = 125, RECORD_BYTES = 120

/** The validators in a set account: their epoch, vote records and event body. */
export function decodeSet(data) {
  if (data.subarray(0, 8).toString() !== 'SCCPset1') throw Error('not a set account')
  const count = data.readUInt32BE(80), end = SET_HEAD + RECORD_BYTES * count
  if (data.length < end) throw RangeError('a truncated set account')
  return {
    epoch: Number(data.readBigUInt64BE(40)),
    records: Array.from({ length: count }, (_, i) => data.subarray(SET_HEAD + RECORD_BYTES * i, SET_HEAD + RECORD_BYTES * (i + 1))),
    body: Buffer.concat([data.subarray(40, 48), data.subarray(80, 124)]),
    recorded: data[124] === 1,
  }
}

/** The payload of a burn (specs/sccp.md §3.2). */
export function burnPayload({ domain, codec, routeId }, revision, nonce, amount, sender, recipient) {
  const field = (kind, bytes) => Buffer.concat([be(kind, 1), be(bytes.length, 2), bytes])
  return Buffer.concat([
    Buffer.from([2, 1]), be(domain, 4), be(0, 4), be(nonce, 8), be(revision, 4), be(0, 8), be(0, 4),
    field(1, Buffer.from('xor')), be(amount, 16), field(codec, sender), field(3, recipient), field(1, Buffer.from(routeId)),
  ])
}

/** The fields of a payload to Solana that `Finalize` needs (specs/sccp.md §3.2). */
export function readPayload(payload) {
  let at = 2
  const take = n => { const part = payload.subarray(at, at += n); if (part.length !== n) throw RangeError('a truncated payload'); return part }
  const number = n => BigInt('0x' + take(n).toString('hex'))
  const field = () => { take(1); return take(Number(number(2))) }
  const source = Number(number(4)), target = Number(number(4)), nonce = number(8), revision = Number(number(4)), deadlineMs = number(8)
  take(4); field() // reserved, asset
  const amount = number(16)
  const sender = field()
  const recipient = field()
  field() // route
  if (at !== payload.length || recipient.length !== 32) throw RangeError('not a payload to Solana')
  return { source, target, nonce, revision, deadlineMs, amount, sender, recipient }
}

export const SOLANA_TESTNET = {
  tag: 0x47, domain: 8, codec: 8, routeId: 'taira_solana_testnet_xor', genesis: '4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY',
}
const TAG_TAIRA = 0x40

/** The event body of a burn: its message id (specs/sccp.md §3.3) and its payload. `genesis` is 32 bytes. */
export function burnBody(keccak, { tag }, genesis, tairaNetworkId, payload) {
  const lane = Buffer.concat([be(tag, 1), genesis, be(TAG_TAIRA, 1), tairaNetworkId])
  const id = keccak(Buffer.concat([Buffer.from('SCCP/MESSAGE/V1'), lane, keccak(Buffer.concat([Buffer.from('SCCP/PAYLOAD/V1'), payload]))]))
  return Buffer.concat([id, payload])
}

/** Decode the bridge account. */
export function decodeBridge(data) {
  const u64 = at => data.readBigUInt64BE(at)
  const s = data.length - 90
  if (data.length !== 265 || data.subarray(0, 8).toString() !== 'SCCPbrg1') throw Error('not a bridge account')
  return {
    root: data.subarray(s, s + 32).toString('hex'), generation: u64(s + 32), start: u64(s + 40), high: u64(s + 48),
    untilMs: u64(s + 56), equivocated: data[s + 64] === 1, parliamentPaused: data[s + 65] === 1,
    fastPauseUntilMs: u64(s + 66), controlNonce: u64(s + 74), opCount: u64(s + 82),
  }
}
