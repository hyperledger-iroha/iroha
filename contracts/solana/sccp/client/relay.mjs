// Relaying between Taira and a Solana cluster: mints from Taira's proof bundles, witnesses of
// events and validator sets (specs/sccp_solana.md §3 and §5.6).
//
// A relayer pays fees and is trusted with nothing: the program and Taira check every byte.
import { createHash } from 'node:crypto'
import { be, burnBody, burnPayload, decodeBridge, decodeLocator, decodeSet, ERRORS, finalizedBody, readPayload } from './bridge.mjs'
import { hint, signedMessage } from './hint.mjs'

/** Vote accounts in one `AppendSet`. More would not fit in a transaction. */
const VOTES_PER_APPEND = 24
/** Time between two looks at a sent transaction. */
const POLL_MS = 500
/** Time after which a transaction is given up although the RPC still calls its blockhash good. That lasts about a minute. */
const INCLUDE_MS = 5 * 60_000
/** Bytes of a proof that fit next to the other accounts of `Finalize`. */
const INLINE_PROOF_BYTES = 480
const BUFFER_CHUNK = 900
/** Seconds after the cluster's clock in which a transaction sent now can run. */
const ROTATION_SECONDS = 6
/** The part at the end of an epoch in which no good spend of a witness is replaced. */
const NO_SPEND = 1 / 200
const VOTE_PROGRAM = 'Vote111111111111111111111111111111111111111'
/** Slots before a reading of the vote accounts from which its changes are followed, in case the RPC names its slot badly. */
const OVERLAP = 64
/** Slots after a span in which the next block is looked for. */
const NEXT_BLOCK = 128
/** Time for which public RPC nodes count the calls of a method. */
const RATE_WINDOW = 10_000
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

/** Bytes of a known length. Torii's JSON writes them as hexadecimal text. */
const fixed = (value, length, name) => {
  if (typeof value === 'string' && /[^0-9a-f]/i.test(value)) throw RangeError(`${name} is not hexadecimal`)
  const bytes = typeof value === 'string' ? Buffer.from(value, 'hex') : Buffer.from(value)
  if (bytes.length !== length) throw RangeError(`${name} must have ${length} bytes, not ${bytes.length}`)
  return bytes
}

/** The certificate of a proof bundle in the program's encoding, and the keys that signed it. */
export function certificateOf({ qc, aggregate_signature, header, committee }, instance) {
  const parts = {
    qc: fixed(qc, 116, 'qc'), header: fixed(header, 221, 'header'), signature: fixed(aggregate_signature, 96, 'signature'),
  }
  return {
    ...parts, hint: hint(signedMessage(fixed(instance, 32, 'consensus instance'), parts.qc, parts.header)),
    height: parts.header.readBigUInt64BE(48), root: parts.header.subarray(149, 181),
    generation: parts.header.readBigUInt64BE(141), rotates: (parts.header[64] & 2) !== 0,
    keys: Buffer.concat(committee.map(key => fixed(key, 48, 'committee key'))),
  }
}

const path = siblings => Buffer.concat([be(siblings.length, 1), ...siblings.map(s => fixed(s, 32, 'sibling'))])

/** The leaf proof of a message or control bundle. */
export const leafProof = ({ leaf_index, path: siblings, block }) => Buffer.concat([
  be(leaf_index, 4), path(siblings), be(block.height, 8), fixed(block.sccp_root, 32, 'root'), be(block.message_count, 4),
  be(block.history_index, 8), path(block.history_path),
])

/** The value of a durable nonce account's blockhash field, as the runtime derives it. */
export const durableNonce = blockhash => createHash('sha256').update('DURABLE_NONCE').update(blockhash).digest()

const BASE58 = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'

/** The bytes of a base58 text, as the RPC writes the data of instructions. */
export function base58(text) {
  let value = 0n
  for (const letter of text) {
    const digit = BASE58.indexOf(letter)
    if (digit < 0) throw RangeError('not base58')
    value = value * 58n + BigInt(digit)
  }
  const digits = value ? value.toString(16) : '', zeros = text.match(/^1*/)[0].length
  return Buffer.concat([Buffer.alloc(zeros), Buffer.from(digits.padStart(digits.length + digits.length % 2, '0'), 'hex')])
}

/**
 * What an instruction of the vote program changes in the node identity (`node`) or the BLS key (`key`, with its proof
 * of `possession`) of its first account, in hexadecimal, or null. These are all instructions of Agave 4.5 that do so
 * (specs/sccp_solana.md §5.4). `account(i)` returns the bytes of the instruction's account.
 */
export function voteChange(data, account) {
  const hex = (at, length) => data.subarray(at, at + length).toString('hex')
  const keyed = at => ({ key: hex(at, 48), possession: hex(at + 48, 96) })
  /** A new voter at `at`: kind 2 brings a key. */
  const voter = at => data.length >= at + 148 && data.readUInt32LE(at) === 2 ? keyed(at + 4) : null
  if (data.length < 4) return null
  switch (data.readUInt32LE(0)) {
    case 0: return { node: hex(4, 32), key: '0'.repeat(96) } // InitializeAccount
    case 1: return voter(36) // Authorize
    case 4: return { node: account(1).toString('hex') } // UpdateValidatorIdentity
    case 7: case 10: case 11: return voter(4) // AuthorizeChecked, AuthorizeWithSeed, AuthorizeCheckedWithSeed
    case 16: return { node: hex(4, 32), ...keyed(68) } // InitializeAccountV2
    default: return null
  }
}

/** `fetch` that gives up after `ms`. A relayer that waits for a lost answer would stand still for good. */
export const timed = ms => (url, init) => fetch(url, { ...init, signal: AbortSignal.timeout(ms) })

/** Reads the certificates that ended Taira's generations from `after` on, from a node's Torii address. */
export const rotationsFrom = torii => async after => {
  const response = await timed(20_000)(`${torii.replace(/\/+$/, '')}/v1/sccp/committees/rotations?after_generation=${after}&limit=16`)
  if (!response.ok) throw Error(`Taira answers ${response.status} for its generations`)
  return response.json()
}

export class Relayer {
  /**
   * @param b the bridge from `bridge(web3, keccak, program, config)`
   * @param signer the keypair that pays and signs
   * @param patience milliseconds for one transaction
   */
  constructor({ web3, keccak, connection, signer, b, log = () => {}, patience = INCLUDE_MS }) {
    Object.assign(this, { web3, keccak, connection, signer, b, log, patience, me: signer.publicKey, sent: 0, seen: { epoch: 0 } })
  }

  /** The same relayer with its own count of `sent` transactions. */
  counting() { return Object.assign(Object.create(this), { sent: 0 }) }

  async send(name, instructions, signers = []) {
    const { ComputeBudgetProgram, TransactionMessage, VersionedTransaction } = this.web3
    const { blockhash, lastValidBlockHeight } = await this.connection.getLatestBlockhash('confirmed')
    const tx = new VersionedTransaction(new TransactionMessage({
      payerKey: this.me, recentBlockhash: blockhash,
      instructions: [ComputeBudgetProgram.setComputeUnitLimit({ units: 1_400_000 }), ...[instructions].flat()],
    }).compileToV0Message())
    tx.sign([this.signer, ...signers])
    const { value } = await this.connection.simulateTransaction(tx, { commitment: 'confirmed' })
    if (value.err) {
      const code = value.err.InstructionError?.[1]?.Custom
      throw Object.assign(Error(`${name}: ${ERRORS[code] ?? JSON.stringify(value.err)}`), { code: ERRORS[code], logs: value.logs })
    }
    const signature = await this.include(name, tx, lastValidBlockHeight)
    this.log(`${name}: ${signature}`)
    return signature
  }

  /**
   * Send a signed transaction until it is confirmed or can no longer be included. This polls,
   * because a confirmation over a lost websocket never arrives.
   */
  async include(name, tx, lastValidBlockHeight) {
    const { connection } = this, bytes = tx.serialize(), end = Date.now() + this.patience
    this.sent++
    for (let last = false; ;) {
      // Not `Expired`: only the accounts tell.
      if (Date.now() > end) throw Error(`${name}: not confirmed, and the RPC's block height stands still. It may still be included, so look before you repeat it`)
      const signature = await connection.sendRawTransaction(bytes, { skipPreflight: true, maxRetries: 0 })
      for (let i = 0; i < 5; i++) {
        const { value: [status] } = await connection.getSignatureStatuses([signature])
        if (status?.err) {
          // The state changed after the simulation, for example because an epoch began.
          const code = ERRORS[status.err.InstructionError?.[1]?.Custom]
          throw Object.assign(Error(`${name}: ${code ?? JSON.stringify(status.err)}`), { code })
        }
        if (['confirmed', 'finalized'].includes(status?.confirmationStatus)) return signature
        await sleep(POLL_MS)
      }
      if (last) throw Object.assign(Error(`${name}: not included before its blockhash expired`), { code: 'Expired' })
      last = await connection.getBlockHeight('confirmed') > lastValidBlockHeight
    }
  }

  /**
   * An account that its program has made, or null. Anybody can send money to an address before, so
   * one that only holds money does not count.
   */
  async account(address, commitment = 'confirmed') {
    const info = await this.connection.getAccountInfo(address, commitment)
    return info && !info.owner.equals(this.web3.SystemProgram.programId) ? info : null
  }

  exists = async address => (await this.account(address)) !== null

  /** Whether an event is recorded: `finalized`, only `confirmed`, or null. */
  async recorded(event) {
    const record = this.b.event(event)
    return await this.account(record, 'finalized') ? 'finalized' : await this.account(record) ? 'confirmed' : null
  }

  /**
   * Keep `bytes` in a buffer account while `use` runs. Its address follows from the purpose and the length, so what an
   * interrupted run left there is written over and closed by the next one.
   */
  async staged(name, bytes, use) {
    const id = createHash('sha256').update(`${name} ${bytes.length}`).digest().readUInt32BE(0), { b, me } = this
    for (let at = 0; at < bytes.length; at += BUFFER_CHUNK) {
      await this.send(`${name}, bytes ${at} on`, b.writeBuffer(me, id, bytes.length, at, bytes.subarray(at, at + BUFFER_CHUNK)))
    }
    try { return await use({ buffer: b.buffer(me, id) }) } finally { await this.send(`${name}, close`, b.closeBuffer(me, id)) }
  }

  /** The bridge's state. */
  async state() {
    const account = await this.account(this.b.address)
    if (!account) throw Error('the bridge does not exist')
    return decodeBridge(account.data)
  }

  /**
   * Register the committee that signed a certificate, once per root. The program takes any
   * committee for a deposit, so a lying node must not choose which.
   */
  async register(certificate) {
    const { b, me } = this
    if (await this.exists(b.committee(certificate.root))) return
    const { root, generation } = await this.state()
    if (certificate.root.toString('hex') !== root) {
      throw Object.assign(Error(`the bridge is at generation ${generation}, whose committee did not sign this certificate`), { code: 'CommitteeNotAccepted' })
    }
    const register = keys => this.send('register the committee', b.registerCommittee(me, certificate.root, keys))
    await (certificate.keys.length <= 800 ? register(certificate.keys) : this.staged('committee keys', certificate.keys, register))
  }

  /** Make the checkpoint of a certificate available. */
  async checkpoint(certificate) {
    const { b, me } = this
    if (await this.exists(b.checkpoint(certificate.height))) return
    await this.register(certificate)
    if (certificate.rotates) return this.rotate(certificate)
    await this.send(`checkpoint ${certificate.height}`, b.submitCheckpoint(me, certificate))
  }

  /**
   * Install the next generation. Its event record names the second in which the cluster runs the
   * transaction, and nobody knows that second before. So one transaction goes out for each second
   * that is likely. The program refuses all but the one that fits.
   */
  async rotate(certificate) {
    const { b, me, keccak, connection } = this, { ComputeBudgetProgram, PublicKey, TransactionMessage, VersionedTransaction } = this.web3
    const x = certificate.header, next = certificate.generation + 1n
    const record = now => {
      const until = BigInt(Math.min(Number(x.readBigUInt64BE(56)), now)) + x.readBigUInt64BE(181)
      return b.event(b.eventId(4, Buffer.concat([x.subarray(48, 56), keccak(x), be(next, 8), x.subarray(189), be(certificate.height + 1n, 8), be(until, 8), be(now, 8)])))
    }
    for (let attempt = 0; attempt < 12; attempt++) {
      const { generation } = await this.state()
      if (generation === next) return this.log(`generation ${next} is installed`)
      if (generation !== certificate.generation) throw Error(`the bridge is at generation ${generation}, the certificate is of ${certificate.generation}`)
      const clock = await connection.getAccountInfo(new PublicKey('SysvarC1ock11111111111111111111111111111111'), 'confirmed')
      const now = Number(clock.data.readBigInt64LE(32)) * 1000
      const { blockhash } = await connection.getLatestBlockhash('confirmed')
      const wire = Array.from({ length: ROTATION_SECONDS }, (_, i) => {
        const tx = new VersionedTransaction(new TransactionMessage({
          payerKey: me, recentBlockhash: blockhash,
          instructions: [ComputeBudgetProgram.setComputeUnitLimit({ units: 1_400_000 }), b.submitCheckpoint(me, certificate, record(now + 1000 * i))],
        }).compileToV0Message())
        tx.sign([this.signer])
        return tx
      })
      // A record of another second is the one refusal that another try can cure.
      const { value } = await connection.simulateTransaction(wire[0], { commitment: 'confirmed' })
      const refused = ERRORS[value.err?.InstructionError?.[1]?.Custom]
      if (value.err && refused !== 'BadAccount') throw Object.assign(Error(`generation ${next}: ${refused ?? JSON.stringify(value.err)}`), { code: refused, logs: value.logs })
      this.sent++
      const signatures = await Promise.all(wire.map(tx => connection.sendTransaction(tx, { skipPreflight: true })))
      for (let i = 0; i < 40; i++) {
        await sleep(500)
        const { value: seen } = await connection.getSignatureStatuses(signatures)
        const at = seen.findIndex(s => s && !s.err && s.confirmationStatus !== 'processed')
        if (at >= 0) { this.log(`generation ${next}: ${signatures[at]}`); return }
        if (seen.every(s => s?.err)) break
      }
    }
    throw Error(`generation ${next} was not installed`)
  }

  /**
   * Bring the bridge to Taira's newest generation, or to `target`. Taira starts one every day, the
   * bridge takes them only in order, and it freezes for good when the newest one it knows is
   * 14 days old. So run this every day.
   */
  async sync(rotations, instance, target) {
    for (let before = -1n, since; ;) {
      const { generation, untilMs } = await this.state()
      // Another node of the RPC can be a little behind, but not for minutes.
      if (generation !== before) since = Date.now()
      else if (Date.now() - since > this.patience) throw Error(`the bridge stays at generation ${generation}, although Taira serves newer ones`)
      else await sleep(4 * POLL_MS)
      before = generation
      if (target !== undefined && generation >= target) return { generation, untilMs }
      const page = await rotations(generation)
      if (page.length === 0) {
        if (target !== undefined) throw Error(`Taira serves no generation after ${generation}, but the proof needs ${target}`)
        return { generation, untilMs }
      }
      for (const { certificate } of page) {
        const next = certificateOf(certificate, instance)
        if (target !== undefined && next.generation >= target) break
        await this.register(next)
        await this.rotate(next)
      }
    }
  }

  /** Mint a message on Solana from Taira's proof bundle. `rotations` reads Taira's generations, as in `sync`. */
  async mint(bundle, instance, rotations) {
    const { b, me } = this, transfer = this.minted(bundle)
    if (await this.exists(b.event(transfer.event))) return transfer
    await this.prove(`mint ${transfer.nonce}`, bundle, instance, rotations, (height, proof) => b.finalize(me, height, transfer, proof))
    return transfer
  }

  /** The transfer in a proof bundle, and the event of its mint. */
  minted(bundle) {
    const transfer = { ...readPayload(Buffer.from(bundle.payload, 'base64')), id: fixed(bundle.message_id, 32, 'message id') }
    return { ...transfer, event: this.b.eventId(5, finalizedBody(transfer)) }
  }

  /**
   * Make sure that an expired message can never be minted. Returns the event whose witness lets
   * Taira refund the sender.
   */
  async void(bundle, instance, rotations) {
    const { b, me } = this, { nonce, id } = this.minted(bundle)
    const event = b.eventId(2, Buffer.concat([be(nonce, 8), be(1, 8), id]))
    if (!await this.exists(b.event(event))) {
      await this.prove(`void ${nonce}`, bundle, instance, rotations, (height, proof) => b.voidExpired(me, height, nonce, id, proof))
    }
    return event
  }

  /** Send an instruction that takes the proof of a bundle, after everything the proof needs. */
  async prove(name, bundle, instance, rotations, instruction) {
    const payload = Buffer.from(bundle.payload, 'base64'), certificate = certificateOf(bundle.certificate, instance)
    if (rotations) await this.sync(rotations, instance, certificate.generation)
    await this.checkpoint(certificate)
    const proof = Buffer.concat([be(payload.length, 2), payload, leafProof(bundle)])
    const use = source => this.send(name, instruction(certificate.height, source))
    await (proof.length <= INLINE_PROOF_BYTES ? use(proof) : this.staged('proof', proof, use))
  }

  /**
   * Burn the signer's own tokens for a Taira account, given as canonical bytes, and make the burn
   * provable. `network` is the profile of the cluster, `config` the bridge's `Initialize` argument.
   */
  async burn(network, config, amount, recipient) {
    const { b, me, keccak, web3 } = this, nonce = BigInt(Date.now())
    const payload = burnPayload(network, config.readUInt32BE(65), nonce, amount, me.toBuffer(), recipient)
    const event = b.eventId(1, burnBody(keccak, network, new web3.PublicKey(network.genesis).toBuffer(), config.subarray(0, 32), payload))
    await this.send(`burn ${amount}`, b.transferToTaira(me, me, nonce, amount, recipient, b.event(event)))
    // If this step fails, `witness` with the event repeats it. The burn stands.
    this.log(`event ${event.toString('hex')}`)
    return { event, locator: await this.witness(event) }
  }

  /**
   * The epoch now. An answer from an epoch that has ended comes from a node that is behind, and nothing may be recorded or
   * spent on its word (`witness`).
   */
  async epochInfo() {
    for (let i = 1; ; i++) {
      const info = await this.connection.getEpochInfo('confirmed')
      if (info.epoch >= this.seen.epoch) {
        this.seen.epoch = info.epoch
        return info
      }
      if (i === 5) throw Error(`the RPC is behind: it answers from epoch ${info.epoch}, but epoch ${this.seen.epoch} has begun`)
      await sleep(POLL_MS)
    }
  }

  /**
   * Make an event provable on Taira: create its witness account and spend the nonce there, which
   * only a block after the event can do. Returns the address of the locator, which names the proof.
   *
   * The validators of the next epoch are proven only by a spend during `epoch`. A later one would take the place of the good
   * one, so a spend that is there stays when the epoch ends, and a little before.
   */
  async witness(id, epoch = null) {
    const { b, me, connection, web3 } = this, account = b.witness(id, me), locator = b.locator(id, me)
    if (!await this.nonce(account)) await this.send('create the witness', b.createWitness(me, id, me))
    for (let attempt = 0; attempt < 12; attempt++) {
      const held = await this.nonce(account), note = await this.account(locator)
      if (!held || !note) { await sleep(POLL_MS); continue } // Another node of the RPC is a little behind.
      const { nonce } = held, { nonceSlot, spentSlot } = decodeLocator(note.data)
      if (epoch !== null) {
        const now = await this.epochInfo(), over = now.epoch !== epoch
        if (spentSlot && (over || now.slotsInEpoch - now.slotIndex <= now.slotsInEpoch * NO_SPEND)) return locator
        if (over) throw Error(`epoch ${epoch} has ended, so no spend proves the validators of epoch ${epoch + 1} any more`)
      }
      const tx = new web3.VersionedTransaction(new web3.TransactionMessage({
        payerKey: me, recentBlockhash: nonce,
        instructions: [web3.SystemProgram.nonceAdvance({ noncePubkey: account, authorizedPubkey: me }), b.locate(id, me)],
      }).compileToLegacyMessage())
      tx.sign([this.signer])
      this.sent++
      const signature = await connection.sendTransaction(tx, { skipPreflight: true, maxRetries: 0 })
      // A nonce cannot advance under the blockhash that it derives from, so the first try can be early.
      for (let i = 0; i < 15; i++) {
        await sleep(400)
        const { value: [status] } = await connection.getSignatureStatuses([signature])
        if (status?.err) break
        if (!['confirmed', 'finalized'].includes(status?.confirmationStatus)) continue
        // A prover needs the block that set the spent nonce. The locator names another one if somebody
        // spent the nonce without a note before, and no node keeps old blocks. Spending again cures both.
        if (!await this.setNonce(nonceSlot, nonce)) break
        this.log(`spend the witness of ${id.toString('hex')}: ${signature}`)
        return locator
      }
    }
    throw Error('the witness transaction was not included')
  }

  /** The slot of the newest spend of this relayer's witness of an event, or null if there is none. */
  async spent(id) {
    const note = await this.account(this.b.locator(id, this.me))
    return note && decodeLocator(note.data).spentSlot || null
  }

  /** The nonce and the deposit of a witness of this relayer, or null if there is no such account. */
  async nonce(account) {
    const { NONCE_ACCOUNT_LENGTH, PublicKey, SystemProgram } = this.web3
    const info = await this.connection.getAccountInfo(account, 'confirmed')
    // Money alone makes an account of the same owner, but without data.
    if (!info?.owner.equals(SystemProgram.programId) || info.data.length !== NONCE_ACCOUNT_LENGTH) return null
    const initialized = info.data.readUInt32LE(4) === 1 && this.me.equals(new PublicKey(info.data.subarray(8, 40)))
    return initialized ? { nonce: new PublicKey(info.data.subarray(40, 72)).toBase58(), lamports: info.lamports } : null
  }

  /** Whether the block of `slot` set this durable nonce and the RPC still serves it. */
  async setNonce(slot, nonce) {
    const { PublicKey } = this.web3
    // A node can answer for a transaction a moment before it serves the block.
    const block = await this.block(slot, 'none', 4).catch(() => null)
    return block !== null && durableNonce(new PublicKey(block.previousBlockhash).toBuffer()).equals(new PublicKey(nonce).toBuffer())
  }

  /** Take back the deposits of a witness that Taira no longer needs. */
  async closeWitness(id) {
    const { b, me, web3 } = this, account = b.witness(id, me), held = await this.nonce(account)
    if (!held && !await this.exists(b.locator(id, me))) return
    const withdraw = held && web3.SystemProgram.nonceWithdraw({ noncePubkey: account, authorizedPubkey: me, toPubkey: me, lamports: held.lamports })
    await this.send('close the witness', [withdraw, b.locate(id, me)].filter(Boolean))
  }

  /** The addresses of the records of all burns, which nobody can hide behind other transactions. */
  async burnRecords() {
    const { b, connection } = this
    const bytes = Buffer.concat([Buffer.from('SCCPevt1'), b.address.toBuffer(), be(1, 1)]).toString('base64')
    const records = await connection.getProgramAccounts(b.program, {
      commitment: 'finalized', dataSlice: { offset: 0, length: 0 }, filters: [{ memcmp: { offset: 0, bytes, encoding: 'base64' } }],
    })
    return records.map(record => record.pubkey)
  }

  /** The recorded validators of an epoch, or null. */
  async recordedSet(epoch) {
    const named = await this.account(this.b.epochAccount(epoch))
    const holder = named && await this.account(new this.web3.PublicKey(named.data.subarray(8, 40)))
    const set = holder && decodeSet(holder.data)
    return set?.epoch === epoch ? set : null
  }

  /** A method of the RPC that web3.js does not have in this form. */
  async call(method, params) { return (await this.request(method, params)).result }

  /** The answer to a method, and the `pause` after which it can be called again without using more than half of what the RPC allows. */
  async request(method, params) {
    const response = await timed(60_000)(this.connection.rpcEndpoint, {
      method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    })
    if (!response.ok) {
      const wait = 1000 * Number(response.headers.get('retry-after'))
      throw Object.assign(Error(`${method}: the RPC answers ${response.status}`), { wait: response.status === 429 && wait > 0 ? wait : null })
    }
    const { result, error } = await response.json(), limit = Number(response.headers.get('x-ratelimit-method-limit'))
    if (error) throw Error(`${method}: ${error.message}`)
    return { result, pause: limit > 0 ? 2 * RATE_WINDOW / limit : 0 }
  }

  /** The addresses of the vote accounts with stake in this epoch, or of `all` vote accounts. */
  async listedVotes(all = false) {
    const { current, delinquent } = await this.call('getVoteAccounts', [{ commitment: 'confirmed', keepUnstakedDelinquents: all }])
    return [...current, ...delinquent].filter(vote => all || vote.activatedStake > 0).map(vote => vote.votePubkey)
  }

  /**
   * The node and the BLS key (80 bytes in hexadecimal) of every vote account that has a key, by its
   * address, and the slot in which they were read. `all` adds the `nodes` of the accounts without a
   * key, which are far more.
   */
  async voteKeys(all = false) {
    const at = (offset, bytes) => ({ memcmp: { offset, bytes: Buffer.from(bytes).toString('base64'), encoding: 'base64' } })
    const { context, value } = await this.call('getProgramAccounts', [VOTE_PROGRAM, {
      commitment: 'confirmed', encoding: 'base64', withContext: true, dataSlice: { offset: 0, length: 193 }, filters: all ? [] : [at(0, [3, 0, 0, 0]), at(144, [1])],
    }])
    const keys = {}, nodes = {}
    for (const { pubkey, account } of value) {
      const data = Buffer.from(account.data[0], 'base64')
      if (data.length < 193) continue
      const node = data.subarray(4, 36).toString('hex')
      if (data.readUInt32LE(0) === 3 && data[144] === 1) keys[pubkey] = node + data.subarray(145).toString('hex')
      else nodes[pubkey] = node
    }
    return { slot: context.slot, keys, nodes }
  }

  /** A block, with its transactions if they are wanted, and the `pause` until the next one. The RPC can refuse one for a moment. */
  async block(slot, transactionDetails, tries) {
    for (let i = 1; ; i++) {
      try {
        const { result, pause } = await this.request('getBlock', [slot, {
          commitment: 'confirmed', encoding: 'json', transactionDetails, rewards: false, maxSupportedTransactionVersion: 255,
        }])
        if (result) return { ...result, pause }
        throw Error(`the RPC does not serve the block of slot ${slot}`)
      } catch (error) {
        if (i === tries) throw error
        await sleep(error.wait ?? POLL_MS * 2 ** i)
      }
    }
  }

  /**
   * Every change of a node identity or a BLS key of a vote account in the blocks from slot `from` to
   * before slot `to`, in order. No transaction can hide here behind others, as it can in the history
   * of an account. It throws if the RPC leaves out a block.
   */
  async *voteChanges(from, to) {
    const { PublicKey } = this.web3
    const slots = await this.call('getBlocks', [from, to + NEXT_BLOCK, { commitment: 'confirmed' }])
    for (let i = 0, parent = null; i < slots.length; parent = slots[i++]) {
      const block = await this.block(slots[i], 'full', 7)
      if (parent === null ? block.parentSlot >= from : block.parentSlot !== parent) throw Error(`the RPC does not list the block of slot ${block.parentSlot}`)
      if (slots[i] >= to) return
      await sleep(block.pause) // The witnesses of transfers need blocks too.
      for (const { transaction, meta } of block.transactions) {
        if (meta.err) continue
        const { message } = transaction, { writable = [], readonly = [] } = meta.loadedAddresses ?? {}
        const keys = [...message.accountKeys, ...writable, ...readonly]
        if (!keys.includes(VOTE_PROGRAM)) continue
        if (!meta.innerInstructions) throw Error(`the RPC does not show the inner instructions of slot ${slots[i]}`)
        const run = message.instructions.flatMap((instruction, at) => [instruction, ...meta.innerInstructions.filter(({ index }) => index === at).flatMap(inner => inner.instructions)])
        for (const { programIdIndex, accounts, data } of run) {
          if (keys[programIdIndex] !== VOTE_PROGRAM) continue
          const change = voteChange(base58(data), i => new PublicKey(keys[accounts[i]]).toBuffer())
          if (change) yield { vote: keys[accounts[0]], ...change }
        }
      }
    }
    throw Error(`the RPC has no block after slot ${to} yet`)
  }

  /**
   * The keys of all vote accounts right before slot `slot`: a `reading` of `voteKeys` from a little
   * earlier, and every change since then. `proofs` holds the proofs of possession of the changed ones, and `touched`
   * the addresses of all that were opened or changed, also of those that are closed by now.
   */
  async keysBefore(slot, reading) {
    const changed = {}, keys = { ...reading.keys }, proofs = {}
    for await (const { vote, ...change } of this.voteChanges(Math.max(1, reading.slot - OVERLAP), slot)) changed[vote] = { ...changed[vote], ...change }
    for (const [vote, change] of Object.entries(changed)) {
      const key = change.key ?? keys[vote]?.slice(64) ?? ''
      if (!/[1-9a-f]/.test(key)) { delete keys[vote]; continue }
      // Only an account that was not read has no node here.
      keys[vote] = (change.node ?? keys[vote]?.slice(0, 64) ?? reading.nodes?.[vote] ?? await this.node(vote)) + key
      if (change.possession) proofs[vote] = change.possession
    }
    return { keys, proofs, touched: Object.keys(changed) }
  }

  /** The node identity of a vote account now, or zeros if it is closed. */
  async node(vote) {
    const account = await this.account(new this.web3.PublicKey(vote))
    return account ? account.data.subarray(4, 36).toString('hex') : '0'.repeat(64)
  }

  /**
   * The proofs of possession with which the accounts in `wanted` (address to key) got their keys between two slots. They are
   * in `proofs` as soon as they are found, also if a later block cannot be read.
   */
  async proofsIn(from, to, wanted, proofs = {}) {
    for await (const { vote, key, possession } of this.voteChanges(Math.max(1, from - OVERLAP), to + OVERLAP)) {
      if (possession && wanted[vote] === key) proofs[vote] = possession
      if (Object.keys(wanted).every(vote => proofs[vote])) break
    }
    return proofs
  }

  /**
   * Addresses that may hold stake in the next epoch, in ascending order. The program passes over
   * those that do not, but each costs a part of a transaction, and anybody can open accounts without
   * stake. So the first list (`width` 0) has only the accounts with stake and those of the record
   * before. An account that closed since the epoch began is on no list any more: the second one adds
   * those of `more` that are gone, and the wider ones everything.
   */
  async voteAccounts(epoch, more, width) {
    const { PublicKey } = this.web3, before = (await this.recordedSet(epoch - 1))?.records ?? []
    const addresses = new Set([...await this.listedVotes(width >= 2), ...before.map(record => String(new PublicKey(record.subarray(0, 32))))])
    if (width === 1) {
      for (let at = 0; at < more.length; at += 100) {
        const part = more.slice(at, at + 100)
        const accounts = await this.connection.getMultipleAccountsInfo(part.map(address => new PublicKey(address)), { commitment: 'confirmed', dataSlice: { offset: 0, length: 0 } })
        for (const [i, account] of accounts.entries()) if (String(account?.owner) !== VOTE_PROGRAM) addresses.add(part[i])
      }
    } else if (width >= 2) {
      const { keys } = await this.voteKeys().catch(error => { this.log(error.message); return { keys: {} } })
      for (const address of [...Object.keys(keys), ...more]) addresses.add(address)
    }
    return [...addresses].map(address => new PublicKey(address)).sort((a, b) => Buffer.compare(a.toBuffer(), b.toBuffer()))
  }

  /** The last account in this relayer's unfinished record of an epoch, or null if there is none. */
  async lastRecorded(epoch) {
    const data = (await this.account(this.b.setAccount(this.me, epoch)))?.data
    return data && Number(data.readBigUInt64BE(40)) === epoch && data.readUInt32BE(80) > 0 ? data.subarray(48, 80) : null
  }

  /**
   * Record the validators of the next epoch, unless someone has, and make the record provable. Run
   * it right after an epoch began: a validator that changes its key later could then not be counted
   * (§5.4). `more` holds addresses of vote accounts that the RPC may no longer list. If stake is still missing then,
   * `vanished(epoch)` looks for more of them, which takes minutes. It goes on with a record that a lost transaction interrupted.
   */
  async recordSet(more = [], vanished = null) {
    const { b, me } = this, widest = vanished ? 3 : 2
    for (let failures = 0, width = 0, list = null, anew = false, read = ''; ;) {
      let progress = false
      try {
        const epoch = (await this.epochInfo()).epoch + 1
        const recorded = await this.recordedSet(epoch)
        if (recorded) {
          const id = b.setEventId(recorded.body)
          return { epoch, validators: recorded.records.length, id, locator: await this.witness(id, epoch - 1) }
        }
        if (list?.epoch !== epoch || list.width !== width) list = { epoch, width, votes: await this.voteAccounts(epoch, width === 3 ? [...more, ...await vanished(epoch).catch(error => { throw Error(`${read}. ${error.message}`) })] : more, width) }
        const last = anew ? null : await this.lastRecorded(epoch), { votes } = list
        const from = last ? votes.filter(vote => Buffer.compare(vote.toBuffer(), last) <= 0).length : 0
        for (let at = from; at < votes.length; at += VOTES_PER_APPEND) {
          const part = votes.slice(at, at + VOTES_PER_APPEND)
          await this.send(`validators ${at + 1} to ${at + part.length} of ${votes.length}`, b.appendSet(me, epoch, part, at === 0))
          anew = false
          progress = true
        }
        const { body, records } = decodeSet((await this.account(b.setAccount(me, epoch))).data)
        read = `${records.length} of ${votes.length} accounts hold stake, ${body.readBigUInt64BE(12) / 1_000_000_000n} SOL in all, but the epoch has more. Name the missing vote accounts`
        await this.send(`record the validators of epoch ${epoch}`, b.finishSet(me, body))
      } catch (error) {
        // An epoch began, another relayer was faster, the lists left out a validator, or the cluster
        // dropped a transaction.
        const incomplete = error.code === 'IncompleteSet'
        if (!incomplete && !(error.code === 'Expired' && progress)) failures++
        if (incomplete ? width === widest : failures > 3 || !['BadAccount', 'NothingToDo', 'Expired'].includes(error.code)) {
          if (incomplete) error.message += `: ${read}`
          throw error
        }
        if (incomplete) { width++; anew = true }
        this.log(`${error.message}; it goes on`)
      }
    }
  }
}
