// The relayer that runs by itself: it finishes every transfer in both directions, keeps the bridge
// at Taira's newest generation and records Solana's validators in every epoch (specs/sccp_solana.md
// §5.4 and §5.6).
//
// It holds fee money and no power. What it knows about transfers can be read again from the two
// networks, so losing its state costs time and never a transfer. Only the keys that validators had
// when an epoch began cannot be read later.
import { ERRORS } from './bridge.mjs'
import { rotationsFrom } from './relay.mjs'
import { NOTED_KEYS } from './taira.mjs'
import { refusal, Tasks } from './tasks.mjs'

/** Taira's clock may run ahead of Solana's, so a transfer near its deadline is left to expire. */
const DEADLINE_MARGIN = 5 * 60_000
/** Age of a spent witness after which it is spent again: soon if no proof can be built from it. */
const PROOF_PATIENCE = 10 * 60_000, WITNESS_AGE = 60 * 60_000, MAX_PATIENCE = 6 * 60 * 60_000
/** Time that Taira's own nodes get to take over the validators of the next epoch. */
const HANDOVER_PATIENCE = 60 * 60_000
/** Part of an epoch after which a witness that Taira has not used is spent again. */
const RESPEND = 1 / 24
/** Time between two readings of the validators' keys, except around the end of an epoch. */
const KEYS_PAUSE = 2 * 60_000
/** The most slots whose blocks are read for one question about the validators. The public node of testnet allows six blocks in ten seconds, of which half are used, so 1,000 take an hour. */
const MAX_SCAN = 10_000
/** Epochs for which the noted keys are kept. Taira forgets a set after 7 days. */
const KEPT_EPOCHS = 10
/** The key of a vote account that was closed when it was recorded, and that of one without a key. */
const CLOSED = '0'.repeat(64) + 'f'.repeat(96), NONE = '0'.repeat(160)

export class Service extends Tasks {
  /**
   * @param relayer a `Relayer`
   * @param torii the address of a Taira node
   * @param instance Taira's consensus instance, from the bridge's configuration
   * @param route `{ profile, revision }`
   * @param taira `claim(locator, retry)`, `settle(messageId, retry)`, `refund(messageId, locator, retry)`, which return
   *   `confirmed`, `failed` or `waiting`, and `handOver(locator)`
   * @param directory where the state is saved
   * @param limits `jobsPerDay` paid mints for others, as many refunds and as many claims, `reserve` in lamports that only upkeep may spend, `smallestClaim` in units,
   *   and on Taira the XOR that it may cost on one day as `xorPerDay`, and `lowXor`, which stays
   */
  constructor({ relayer, instance, route, ...options }) {
    super(options)
    Object.assign(this, { relayer, instance, route })
    this.rotations = rotationsFrom(this.torii)
    /** The transfers: `open` holds what each unfinished one waits for. */
    this.state = this.load('state.json', { outbound: { from: '0', done: [], open: {} }, inbound: { done: [], open: [] }, paid: { day: 0, outbound: 0, inbound: 0, refunds: 0, xorDay: 0, spent: 0 } })
    /**
     * Solana's validators: the newest reading of their keys, the slots between which each new key was `born`, what is
     * known about the `start` of an epoch, and what became of its record.
     */
    this.sets = this.load('validators.json', { last: null, born: {}, start: null, seen: {}, notes: [], recorded: 0, witnessed: {}, missing: { epoch: 0, since: 0 } })
    // Also after a restart, no node that is behind can bring back an epoch that has ended.
    relayer.seen.epoch = Math.max(relayer.seen.epoch, this.sets.recorded - 1)
  }

  saveSets() { this.save('validators.json', this.sets) }

  async funds() {
    return await this.relayer.connection.getBalance(this.relayer.me, 'confirmed') - this.limits.reserve
  }

  /**
   * Whether the relayer may pay for a claim or a refund, which costs XOR on Taira besides the SOL. A mint costs no XOR, so it goes on without
   * any. So does the handover of validators (§5.4), because without it all returns end. Its XOR counts as spent like everything else.
   */
  async mayClaim(kind, { refusals }) {
    if (this.held[kind] || !await this.mayPay(kind)) return false
    const left = await this.xorLeft()
    if (left <= 0) this.held[kind] = this.state.paid.spent >= this.limits.xorPerDay ? 'the day has cost too much XOR' : 'the XOR on Taira is low'
    return left > 0 && !(refusals && this.halfSpent(kind))
  }

  /** Read what the account on Taira holds, also while there is nothing to claim. */
  async purse() { await this.xorLeft() }

  // --- Upkeep -------------------------------------------------------------------------------------

  /** Record the validators of the next epoch as soon as an epoch has begun, and note who changed a key. */
  async validators() {
    const { relayer, sets } = this, info = await relayer.epochInfo(), next = info.epoch + 1
    // Recording must not wait for a reading that fails.
    const failure = await this.readKeys(info).then(() => null, error => error)
    if (sets.recorded !== next) {
      const { epoch, id } = await relayer.recordSet(Object.keys(sets.seen), epoch => this.vanished(epoch))
      sets.recorded = epoch
      sets.witnessed[epoch] = id.toString('hex')
      this.saveSets()
    }
    // What the two readings tell is there at once. `boundary` finds out the rest.
    if (sets.start && !sets.start.noted) await this.note(sets.start)
    if (failure) throw failure
  }

  /**
   * Read the keys of all vote accounts, at once when an epoch has begun and often before it does.
   * Solana fixes the signers of an epoch at the start of the epoch before, and the record is made a
   * little later. What is read on both sides of that start tells who changed a key in between.
   */
  async readKeys({ absoluteSlot, slotIndex, slotsInEpoch, epoch }) {
    const { relayer, sets } = this, { last } = sets, first = absoluteSlot - slotIndex, left = slotsInEpoch - slotIndex
    if (last && last.slot >= first && left >= slotsInEpoch / 60 && this.since(last.time) < KEYS_PAUSE) return
    // The last reading of an epoch is the one from which `boundary` goes on, so it has every account.
    const { slot, keys, nodes } = await relayer.voteKeys(left < slotsInEpoch / 300), late = slot >= first + slotsInEpoch
    if (last && slot < last.slot && last.slot - slot < MAX_SCAN) return // Another node of the RPC is a little behind.
    const [begun, start] = late ? [epoch + 1, first + slotsInEpoch] : [epoch, first]
    if (!last || last.slot < start) {
      sets.start = { epoch: begun + 1, slot: start, before: last, after: keys, born: { ...sets.born }, exact: null, proofs: {}, noted: false, done: false }
    }
    // Its proof of possession is in a transaction between the two readings.
    if (last) for (const [vote, key] of Object.entries(keys)) if (last.keys[vote]?.slice(64) !== key.slice(64)) sets.born[vote] = { key: key.slice(64), from: last.slot, to: slot }
    for (const vote of Object.keys(sets.born)) if (!keys[vote]) delete sets.born[vote]
    sets.last = { slot, time: this.now(), keys, nodes }
    // An account that closed since the epoch began still counts, but no list has it any more.
    for (const address of [...Object.keys(keys), ...await relayer.listedVotes()]) sets.seen[address] = begun
    for (const [address, seen] of Object.entries(sets.seen)) if (seen < begun - 1) delete sets.seen[address]
    this.saveSets()
  }

  /** Read the blocks between the last reading before the start of an epoch and that start, once. */
  async replay(start) {
    const slots = start.before && start.slot - start.before.slot
    if (start.exact || !start.before) return
    if (slots > MAX_SCAN) return this.tell(start, `no keys were read in the ${slots} slots before the start of epoch ${start.epoch - 1}`)
    const { keys, proofs, touched } = await this.relayer.keysBefore(start.slot, start.before)
    Object.assign(start, { exact: keys, touched })
    for (const [vote, proof] of Object.entries(proofs)) start.proofs[`${vote} ${keys[vote].slice(64)}`] = proof
    this.saveSets()
  }

  /**
   * Accounts that may hold stake in `epoch` although no list names them. Stake counts from the start of the epoch before if
   * it was there a moment earlier. So somebody can open an account after the last reading and close it right after the
   * start. The blocks between show its address. An account that was read then without a key and without stake is another
   * one that nobody noted.
   */
  async vanished(epoch) {
    const { start } = this.sets
    if (start?.epoch !== epoch || !start.before) throw Error(`no keys were read before the start of epoch ${epoch - 1}, so nobody knows which accounts closed after it. Name them to relay.mjs record-set`)
    await this.replay(start)
    const { keys, nodes } = await this.relayer.voteKeys(true)
    return [...start.touched ?? [], ...Object.keys(start.before.nodes ?? {}).filter(vote => !keys[vote] && !nodes[vote])]
  }

  /**
   * Find out which keys the accounts had at the very start of an epoch, and the proofs of possession
   * of those that they have changed since. The two readings alone can both be wrong: an account can
   * change its key twice in between, or stop sharing its node with another one, which moves the
   * number of every signer behind them. And it can hide the transaction with the proof behind others.
   * The blocks hide nothing.
   */
  async boundary() {
    const { relayer, sets: { start } } = this
    if (!start || start.done) return
    const recorded = await relayer.recordedSet(start.epoch)
    if (!recorded) return
    // Blocks that nobody serves must not hold up what the others show.
    const failures = [], or = work => work.catch(error => { failures.push(error) })
    await or(this.replay(start))
    if (start.exact) await this.note(start)
    const keys = start.exact ?? start.before?.keys ?? {}, windows = new Map()
    // Taira needs no proof for the keys of its set before. If it does not hold that set, a proof still helps, so each one that can be found is.
    const known = rankedKeys((await relayer.recordedSet(start.epoch - 1))?.records ?? [])
    for (const record of recorded.records) {
      const vote = this.address(record.subarray(0, 32)), key = keys[vote]?.slice(64), born = start.born[vote]
      if (!key || key === record.subarray(64, 112).toString('hex') || start.proofs[`${vote} ${key}`]) continue
      if (born?.key !== key || born.to - born.from > MAX_SCAN) {
        if (!known.has(key)) this.tell(start, `nobody saw when ${vote} got its key`)
        continue
      }
      const window = `${born.from} ${born.to}`
      windows.set(window, { ...windows.get(window), [vote]: key })
    }
    for (const [window, wanted] of windows) {
      const [from, to] = window.split(' ').map(Number), proofs = {}
      await or(relayer.proofsIn(from, to, wanted, proofs))
      for (const [vote, proof] of Object.entries(proofs)) start.proofs[`${vote} ${wanted[vote]}`] = proof
      if (Object.keys(proofs).length) await this.note(start)
    }
    if (failures.length) throw failures[0]
    start.done = true
    this.saveSets()
  }

  /** Log a line once for each start of an epoch. */
  tell(start, line) {
    if ((start.told ??= []).includes(line)) return
    start.told.push(line)
    this.log(line)
  }

  address(bytes) { return new this.relayer.web3.PublicKey(bytes).toBase58() }

  /**
   * Write the keys that differ from the recorded ones to the file that the command of Taira takes. The
   * best note comes first: the exact keys, if they are known, and then the readings on both sides.
   */
  async note(start) {
    const { relayer, sets } = this, recorded = await relayer.recordedSet(start.epoch)
    if (!recorded) return
    const changes = (keys, closed) => recorded.records.flatMap(record => {
      const vote = this.address(record.subarray(0, 32)), then = keys[vote] ?? NONE, now = record.subarray(32, 112).toString('hex')
      // An account that is missing after the start had closed by then, which says nothing about the start.
      if (then === now || (closed && then === NONE && now === CLOSED)) return []
      const key = then.slice(64), possession = start.proofs[`${vote} ${key}`]
      return [{ vote, node: this.address(Buffer.from(then.slice(0, 64), 'hex')), bls_key: key, ...(possession && { possession }) }]
    })
    const notes = [start.exact && changes(start.exact, false), start.before && changes(start.before.keys, false), changes(start.after, true)].filter(note => note?.length)
    const texts = notes.map(note => JSON.stringify(note)), different = notes.filter((_, i) => texts.indexOf(texts[i]) === i)
    const before = JSON.stringify(sets.notes.find(({ epoch }) => epoch === start.epoch)?.notes ?? [])
    sets.notes = sets.notes.filter(({ epoch }) => epoch !== start.epoch && epoch > start.epoch - KEPT_EPOCHS)
    if (different.length) sets.notes.push({ epoch: start.epoch, notes: different })
    this.save(NOTED_KEYS, sets.notes)
    start.noted = true
    this.saveSets()
    if (different.length && JSON.stringify(different) !== before) this.log(`${different.map(note => note.length).join(' or ')} validators of epoch ${start.epoch} changed their keys before they were recorded`)
  }

  /**
   * Pass the recorded validators to Taira if its own nodes do not. They look only for the witness
   * of whoever recorded the set, who may not have spent one.
   *
   * The validators of an epoch vouch for those of the next one. So the witness has to be spent while the newest
   * validators that Taira knows still sign. A later spend proves nothing to Taira, and it takes the place of the good one.
   */
  async handover() {
    const info = await this.relayer.epochInfo()
    // A witness that cannot be spent must not keep Taira from those of others.
    const failure = await this.refresh(info).then(() => null, error => error)
    await this.offer(info)
    if (failure) throw failure
  }

  /** Nodes serve a block for some hours only. If Taira is silent until the epoch has ended, there has to be a late spend. */
  async refresh({ absoluteSlot, slotsInEpoch, epoch }) {
    const { relayer, sets } = this, pending = sets.witnessed[epoch + 1] && Buffer.from(sets.witnessed[epoch + 1], 'hex')
    if (pending && absoluteSlot - (await relayer.spent(pending) ?? 0) > slotsInEpoch * RESPEND) await relayer.witness(pending, epoch)
  }

  async offer({ absoluteSlot, slotIndex, slotsInEpoch, epoch }) {
    const { relayer, sets } = this, first = absoluteSlot - slotIndex
    const client = await this.read(`light-clients/${this.route.profile}`), known = Number(client.light_client.head.latest_set_id)
    for (const [recorded, id] of Object.entries(sets.witnessed)) {
      if (Number(recorded) > known) continue
      await relayer.closeWitness(Buffer.from(id, 'hex'))
      delete sets.witnessed[recorded]
    }
    const wanted = known + 1, late = wanted <= epoch + 1
    if (!late) sets.missing = { epoch: 0, since: 0 }
    else if (sets.missing.epoch !== wanted || sets.missing.since > this.now()) sets.missing = { epoch: wanted, since: this.now() }
    this.saveSets()
    if (!late || this.since(sets.missing.since) < HANDOVER_PATIENCE) return
    const recorded = await relayer.recordedSet(wanted)
    if (!recorded) throw Error(`Taira does not have the validators of epoch ${wanted}, and no record of them exists`)
    const id = relayer.b.setEventId(recorded.body)
    sets.witnessed[wanted] = id.toString('hex')
    this.saveSets()
    const failure = known === epoch ? await relayer.witness(id, epoch).then(() => null, error => error) : null
    const spent = await relayer.spent(id) ?? 0, serves = spent >= first - (epoch - known) * slotsInEpoch && spent < first - (epoch - known - 1) * slotsInEpoch
    if (!serves) this.log(`no witness of this relayer proves the validators of epoch ${wanted}, so it offers those of others`)
    await this.taira.handOver(serves ? String(relayer.b.locator(id, relayer.me)) : null)
    this.log(`offered the validators of epoch ${wanted} to Taira`)
    if (failure) throw failure
  }

  /** Bring the bridge to Taira's newest generation. */
  async generations() {
    const { generation, untilMs } = await this.relayer.sync(this.rotations, this.instance)
    this.generation = { generation: String(generation), until: new Date(Number(untilMs)).toISOString() }
  }

  // --- Steps of transfers -------------------------------------------------------------------------

  /** Let `work` use a relayer, and count it as paid only if that has sent something. */
  async paying(kind, work) {
    const relayer = this.relayer.counting()
    try { return await work(relayer) } finally { if (relayer.sent) this.pay(kind) }
  }

  /**
   * Spend the witness of an event, unless its last spend still serves. If no proof can be built from
   * it, a new one may help, but less and less likely. While the bridge is too fast, nobody looks at the witness.
   */
  async prepare(kind, job, id) {
    const patience = job.unproven ? Math.min(PROOF_PATIENCE * 2 ** (job.spends - 1), MAX_PATIENCE) : WITNESS_AGE
    if (job.locator && (job.passed || this.since(job.spent) < patience)) return
    job.locator = String(await this.paying(kind, relayer => relayer.witness(id)))
    Object.assign(job, { spent: this.now(), spends: job.unproven ? job.spends + 1 : 1 })
    this.save()
  }

  // --- Taira to Solana ----------------------------------------------------------------------------

  /**
   * Mint every provable message, and void those whose deadline has passed. The mints come first, because one refund can keep
   * the command of Taira busy for a long time, and Solana needs none for a mint. So refunds have their own limit of the day.
   */
  async outbound() {
    const { outbound } = this.state, { profile, revision } = this.route, waiting = []
    const before = JSON.stringify(outbound)
    this.begin('outbound', 'refunds')
    let from = outbound.from, next = from, failure = null
    const refunds = [], isRefund = ({ state, detail }) => state === 'voided' || (state === 'recorded' && Number(detail.deadline_ms) <= this.now())
    const move = async view => {
      const nonce = String(view.record.nonce), job = outbound.open[nonce] ??= {}
      if (await this.step('outbound', `message ${nonce}`, job, () => this.finish(view, job))) outbound.done.push(nonce)
      else waiting.push(nonce)
      if (outbound.done.includes(nonce) || !Object.keys(job).length) delete outbound.open[nonce]
    }
    try {
      while (from !== null) {
        const page = await this.read(`outbound/${profile}/${revision}?from_nonce=${from}&limit=64`)
        for (const view of page.records) {
          if (outbound.done.includes(String(view.record.nonce))) continue
          if (isRefund(view.state)) refunds.push(view)
          else await move(view)
        }
        next = String(page.next_outbound_nonce)
        const after = page.next_from_nonce === null ? null : String(page.next_from_nonce)
        if (after !== null && BigInt(after) <= BigInt(from)) throw Error(`Taira names nonce ${after} as the next page after ${from}`)
        from = after
      }
    } catch (error) { failure = error } // A page that nobody serves keeps no refund from before it waiting.
    for (const view of refunds) await move(view)
    if (failure) throw failure
    // Everything below the first unfinished nonce need not be read again.
    outbound.from = waiting.sort((a, b) => (BigInt(a) < BigInt(b) ? -1 : 1))[0] ?? next
    outbound.done = outbound.done.filter(nonce => BigInt(nonce) >= BigInt(outbound.from))
    this.waiting = waiting.length
    if (JSON.stringify(outbound) !== before) this.save()
  }

  /** Move one message on. Returns whether nothing is left to do for it. */
  async finish({ message_id: id, record, state: { state, detail } }, job) {
    const { relayer, instance, rotations, taira } = this
    if (state === 'refunded' || state === 'stranded') {
      if (job.event) await relayer.closeWitness(Buffer.from(job.event, 'hex'))
      if (job.event) this.log(`refunded message ${record.nonce}`)
      return true
    }
    if (state === 'voided') return !this.tooFast.outbound && await this.mayClaim('refunds', job) && this.settle('refunds', job, detail, retry => taira.refund(id, null, retry))
    if (state !== 'recorded') return false
    const minted = await relayer.recorded(relayer.minted({ message_id: id, payload: record.payload }).event)
    if (minted) return minted === 'finalized' // Until then Solana could still drop it.
    const left = Number(detail.deadline_ms) - this.now()
    if (!detail.provable || Math.abs(left) < DEADLINE_MARGIN || (left < 0 && this.tooFast.outbound) || !await (left < 0 ? this.mayClaim('refunds', job) : this.mayPay('outbound'))) return false
    const bundle = await this.read(`messages/${id}/proof?at=latest`)
    if (left > 0) {
      await this.paying('outbound', relayer => relayer.mint(bundle, instance, rotations))
      this.log(`minted message ${record.nonce}`)
      return false
    }
    const event = await this.paying('refunds', relayer => relayer.void(bundle, instance, rotations))
    job.event = event.toString('hex')
    await this.prepare('refunds', job, event)
    await this.ask('refunds', job, retry => taira.refund(id, job.locator, retry))
    return false // Taira says itself when the refund is done.
  }

  // --- Solana to Taira ----------------------------------------------------------------------------

  /** Find new burns and claim every open one, also if nobody serves the new ones. */
  async inbound() {
    const { inbound } = this.state
    this.begin('inbound')
    const failure = await this.findBurns().then(() => null, error => error)
    for (const burn of [...inbound.open]) {
      const before = JSON.stringify(burn)
      if (await this.step('inbound', `burn ${burn.id}`, burn, () => this.claim(burn))) {
        inbound.open.splice(inbound.open.indexOf(burn), 1)
        inbound.done.push(burn.record)
        this.save()
      } else if (JSON.stringify(burn) !== before) this.save()
    }
    if (failure) throw failure
  }

  /** Add the burns that are not known yet, page by page. */
  async findBurns() {
    const { inbound } = this.state, known = new Set([...inbound.done, ...inbound.open.map(burn => burn.record)]), nonces = new Map()
    const found = (await this.relayer.burnRecords()).filter(record => !known.has(String(record))), old = inbound.open.length
    for (let at = 0; at < found.length; at += 100) {
      const part = found.slice(at, at + 100), accounts = await this.relayer.connection.getMultipleAccountsInfo(part, 'finalized')
      for (const [i, account] of accounts.entries()) {
        if (!account) continue // Another node of the RPC is a little behind.
        const record = String(part[i]), body = account.data.subarray(41), amount = readAmount(body.subarray(32))
        // Tiny burns stay provable by their owners. They must not drain the relayer.
        if (amount < BigInt(this.limits.smallestClaim)) {
          inbound.done.push(record)
          this.log(`burn record ${record} of ${amount} units is below the smallest claim and is left to its owner`)
        } else {
          inbound.open.push({ record, id: this.relayer.b.eventId(1, body).toString('hex'), message: body.subarray(0, 32).toString('hex'), amount: String(amount) })
          nonces.set(record, body.readBigUInt64BE(42))
        }
      }
      // The RPC lists new burns in no order. The nonce of an honest one is its time. Whoever chooses a smaller one only gets ahead of these.
      const order = ({ record: a }, { record: b }) => (nonces.get(a) < nonces.get(b) ? -1 : nonces.get(a) > nonces.get(b) ? 1 : 0)
      inbound.open.push(...inbound.open.splice(old).sort(order))
      this.save()
    }
  }

  /** Move one burn on. Returns whether nothing is left to do for it. */
  async claim(burn) {
    const id = Buffer.from(burn.id, 'hex'), { relayer, taira } = this
    const { direction, detail } = await this.read(`messages/${burn.message}`)
    if (direction === 'inbound') {
      const { status } = detail.record
      // Taira has the proof, so the deposits of the witness come back.
      await relayer.closeWitness(id)
      if (status.status !== 'pending') { this.log(`Taira has ${status.status} burn ${burn.id}`); return true }
      return !this.tooFast.inbound && await this.mayClaim('inbound', burn) && this.settle('inbound', burn, status.detail, retry => taira.settle(burn.message, retry))
    }
    if (this.tooFast.inbound || !await this.mayClaim('inbound', burn)) return false
    await this.prepare('inbound', burn, id)
    await this.ask('inbound', burn, retry => taira.claim(burn.locator, retry))
    return false // Taira says itself when the burn is claimed, also if somebody else was faster.
  }

  // --- The loop -----------------------------------------------------------------------------------

  /** Whether Taira or the bridge program refused a step. */
  refused(error) { return super.refused(error) || Object.values(ERRORS).includes(error.code) }

  run(paces = { validators: 60, boundary: 60, handover: 600, generations: 900, outbound: 15, inbound: 20, purse: 600 }) { return super.run(paces) }

  /** The address that names this relayer's proof of the validators of `epoch`, or null if it has none. */
  locatorOf(epoch) {
    const id = this.sets.witnessed[epoch]
    return id ? String(this.relayer.b.locator(Buffer.from(id, 'hex'), this.relayer.me)) : null
  }

  /** Write what an operator needs to see. */
  async describe() {
    const { state, sets, tasks, generation, waiting, held } = this
    const spendable = await this.funds().catch(() => null), { inbound: today, held: xor = null, spent = 0 } = state.paid
    this.save('status.json', {
      time: new Date(this.now()).toISOString(), tasks, bridge: generation, recordedEpoch: sets.recorded,
      missingOnTaira: sets.missing.epoch ? { ...sets.missing, since: new Date(sets.missing.since).toISOString(), locator: this.locatorOf(sets.missing.epoch) } : null,
      claims: { today, spent, xor, low: this.limits.lowXor, limit: this.limits.xorPerDay, held: held.inbound ?? null }, held, spendable, waiting, messages: state.outbound.open, burns: state.inbound.open,
    })
  }
}

/** The keys that Taira stores for these records: it leaves out accounts that share a node or a key, as Solana does (§5.4). */
function rankedKeys(records) {
  const keyed = records.map(record => ({ node: record.subarray(32, 64).toString('hex'), key: record.subarray(64, 112).toString('hex') })).filter(({ key }) => /[^0]/.test(key) && /[^f]/.test(key))
  const alone = field => { const seen = {}; for (const one of keyed) seen[one[field]] = (seen[one[field]] ?? 0) + 1; return one => seen[one[field]] === 1 }
  return new Set(keyed.filter(alone('node')).filter(alone('key')).map(({ key }) => key))
}

/** The amount in a payload (specs/sccp.md §3.2). */
export function readAmount(payload) {
  const asset = payload.readUInt16BE(35)
  return BigInt('0x' + payload.subarray(37 + asset, 53 + asset).toString('hex'))
}
