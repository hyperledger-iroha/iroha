// The decisions of the unattended relayer, without a network: stand-ins for both chains and for the
// `iroha` command. `validator.mjs` runs the same code against a real cluster.
//
//   SCCP_NODE_ROOT=<a package.json whose tree has @solana/web3.js> node --test tests/relayer.mjs
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { after, test } from 'node:test'
import { be, bridge, setBody } from '../client/bridge.mjs'
import { base58, Relayer, timed, voteChange } from '../client/relay.mjs'
import { checkClient, checkJournal, limitsOf, patiently, readSettings, run } from '../client/run.mjs'
import { Service } from '../client/service.mjs'
import { NOTED_KEYS, Taira, XOR } from '../client/taira.mjs'

const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
const web3 = require('@solana/web3.js'), { keccak_256 } = require('@noble/hashes/sha3')
const keccak = bytes => Buffer.from(keccak_256(bytes))
const temp = mkdtempSync(join(tmpdir(), 'sccp-relayer-'))
after(() => rmSync(temp, { recursive: true, force: true }))
const folder = () => mkdtempSync(join(temp, 'run-'))
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR, SLOTS = 432_000

/** A relayer between two chains whose state the test sets. */
function world(options = {}) {
  const w = {
    calls: [], time: 1_900_000_000_000, balance: 5e9, xor: 1_000, price: 0, messages: new Map(), burns: [], answers: [], records: {}, sets: {}, known: 101,
    slot: 100 * SLOTS + 5_000, keys: {}, nodes: {}, listed: [], spends: {}, directory: folder(), ...options,
  }
  const call = (name, ...args) => { w.calls.push([name, ...args].join(' ')) }
  /** An event by the start of its name, and that of a validator set by its epoch. */
  const name = id => id.length === 8 ? `set ${id.readBigUInt64BE()}` : id.toString('hex').slice(0, 2)
  /** The next answer of Taira's command. */
  const answer = (...args) => {
    call(...args)
    const next = w.answers.shift() ?? 'waiting'
    if (next instanceof Error) throw next
    w.xor -= w.price // What Taira takes for a transaction, also for one that fails.
    return next
  }
  const relayer = Object.assign(Object.create(Relayer.prototype), {
    seen: { epoch: 0 },
    counting() { return Object.assign(Object.create(this), { sent: 0 }) },
    me: 'me', web3, b: { eventId: (kind, body) => Buffer.from(body.subarray(0, 32)), setEventId: body => body, locator: name },
    connection: {
      getBalance: async () => w.balance,
      getEpochInfo: async () => ({ absoluteSlot: w.slot, slotIndex: w.slot % SLOTS, slotsInEpoch: SLOTS, epoch: Math.floor(w.slot / SLOTS) }),
      getMultipleAccountsInfo: async part => part.map(record => w.burns.find(burn => burn.record === record).account ?? null),
    },
    minted: ({ message_id: id }) => ({ event: `mint-${id}` }),
    recorded: async event => w.records[event] ?? null,
    async mint({ id }) {
      call('mint', id)
      if (w.refuse) throw Object.assign(Error('mint: SupplyCapExceeded'), { code: 'SupplyCapExceeded' }) // Before it sends.
      this.sent++
      if (w.break) throw Error('the RPC does not answer') // After it has sent something.
      w.records[`mint-${id}`] ??= 'confirmed'
    },
    void: async ({ id }) => { call('void', id); return Buffer.from(id.padEnd(64, '0'), 'hex') },
    async witness(id, epoch = null) {
      assert.equal(epoch, id.length === 8 ? Math.floor(w.slot / SLOTS) : null, 'the validators of the next epoch are proven in this one, and a transfer at any time')
      if (w.stuck) throw Error('the witness transaction was not included')
      this.sent++
      call('witness', name(id))
      w.spends[name(id)] = w.slot
      return 'locator'
    },
    spent: async id => w.spends[name(id)] ?? null,
    closeWitness: async id => { call('close', name(id)); delete w.spends[name(id)] },
    burnRecords: async () => w.burns.map(burn => burn.record),
    voteKeys: async (all = false) => { call(all ? 'keys all' : 'keys'); if (w.silent) throw Error('the RPC does not answer'); return { slot: w.behind ?? w.slot, keys: { ...w.keys }, nodes: all ? { ...w.nodes } : {} } },
    keysBefore: async (slot, reading) => { call('replay', reading.slot, slot); if (!w.exact) throw Error(`the RPC does not serve the block of slot ${slot - 1}`); return w.exact },
    proofsIn: async (from, to, wanted, proofs) => {
      call('scan', from, to, ...Object.keys(wanted))
      for (const vote of Object.keys(wanted)) {
        if (from === w.unserved) throw Error(`the RPC does not serve the block of slot ${from}`)
        proofs[vote] = 'cd'.repeat(96)
        if (from === w.broken) throw Error(`the RPC does not serve the block of slot ${from + 1}`)
      }
    },
    listedVotes: async () => w.listed,
    recordedSet: async epoch => w.sets[epoch] ?? null,
    recordSet: async (more, vanished) => {
      const epoch = Math.floor(w.slot / SLOTS) + 1
      call('record', epoch)
      w.more = more
      if (w.incomplete) w.vanished = await vanished(epoch) // Stake is missing although all of `more` was tried.
      w.sets[epoch] ??= { records: w.recording(), body: be(epoch, 8) }
      w.spends[`set ${epoch}`] = w.slot
      return { epoch, id: be(epoch, 8) }
    },
  })
  const taira = {
    claim: async (locator, retry) => answer('claim', locator, retry), settle: async (id, retry) => answer('settle', id, retry),
    refund: async (id, locator, retry) => answer('refund', id, locator, retry),
    /** Taira can check only blocks that validators it knows have signed, so the epoch of the spend decides. */
    async handOver(locator) {
      call('handOver', locator)
      const spent = locator ? w.spends[locator] : w.others
      if (w.outage) throw Error('no certificate verifies')
      if (locator && locator !== `set ${w.known + 1}`) throw Error(`the witness is of ${locator}`)
      if (!spent || Math.floor(spent / SLOTS) > w.known) throw Error(`Taira does not hold the validators of the block of slot ${spent}`)
      w.known++
    },
    async held() { w.readings = (w.readings ?? 0) + 1; if (w.hidden) throw Error('Taira does not tell the XOR'); return w.xor },
  }
  w.open = () => {
    relayer.seen = { epoch: 0 } // A new process knows only what was saved.
    const service = new Service({
      relayer, taira, torii: 'http://127.0.0.1:9', instance: null, route: { profile: 'p', revision: 1 }, directory: w.directory, now: () => w.time,
      limits: { jobsPerDay: 100, reserve: 1e9, smallestClaim: 1_000, xorPerDay: 100, lowXor: 5, ...w.limits }, log: line => { (w.said ??= []).push(line) },
    })
    service.read = async path => {
      if (path.startsWith('light-clients/')) return { light_client: { head: { latest_set_id: w.known } } }
      if (w.pages && path.startsWith('outbound/')) return w.pages(path)
      if (path.startsWith('outbound/')) return { records: [...w.messages.values()], next_outbound_nonce: 1 + w.messages.size, next_from_nonce: null }
      const [, id, rest] = path.split(/[/?]/)
      return rest ? { id } : w.inbound?.[id] ?? { direction: 'unknown', detail: null }
    }
    return service
  }
  /** What was called since the last look. */
  w.did = () => w.calls.splice(0)
  return w
}
const message = (nonce, deadline_ms, state = 'recorded', detail = { deadline_ms, provable: true }) =>
  ({ message_id: be(nonce, 1).toString('hex'), record: { nonce, payload: '' }, state: { state, detail } })
/** A burn of `amount` whose event and message start with `byte`. */
const burn = (byte, amount, nonce = 0) => ({
  record: `burn-${byte}`, account: { data: Buffer.concat([Buffer.alloc(41), Buffer.alloc(32, byte), Buffer.alloc(10), be(nonce, 8), Buffer.alloc(17), be(0, 2), be(amount, 16)]) },
})
const id = byte => Buffer.alloc(32, byte).toString('hex')
const claimed = (status, detail = {}) => ({ direction: 'inbound', detail: { record: { status: { status, detail } } } })

test('a mint is done only once Solana cannot drop it any more', async () => {
  const w = world(), service = w.open()
  w.messages.set(1, message(1, w.time + DAY))
  await service.outbound()
  await service.outbound() // It is confirmed: neither done nor minted again.
  assert.deepEqual([w.did(), service.state.outbound.from, service.waiting], [['mint 01'], '1', 1])
  w.records['mint-01'] = null // A fork dropped it.
  await service.outbound()
  w.records['mint-01'] = 'finalized'
  await service.outbound()
  assert.deepEqual([w.did(), service.state.outbound], [['mint 01'], { from: '2', done: [], open: {} }])
})

test('without money above the reserve, or beyond the limit of the day, it pays for nobody', async () => {
  for (const [change, held] of [[{ balance: 1e9 }, /money is low/], [{ limits: { jobsPerDay: 0 } }, /limit of the day/]]) {
    const w = world({ ...change, burns: [burn(7, 5_000), burn(8, 5_000)] }), service = w.open()
    w.messages = new Map([[1, message(1, w.time + DAY)], [2, message(2, w.time - DAY)], [3, message(3, 0, 'voided', {})]])
    w.inbound = { [id(8)]: claimed('released') }
    await service.outbound()
    await service.inbound()
    assert.deepEqual(w.did(), ['close 08'], 'only deposits come back')
    assert.match(service.held.outbound, held)
    assert.match(service.held.inbound, held)
  }
})

test('the limit counts every step that costs money, and starts again the next day', async () => {
  const w = world({ limits: { jobsPerDay: 3 } }), service = w.open()
  w.messages = new Map([1, 2, 3, 4, 5].map(nonce => [nonce, message(nonce, w.time + 9 * DAY)]))
  await service.outbound()
  assert.deepEqual(w.did(), ['mint 01', 'mint 02', 'mint 03'])
  w.time += DAY
  await w.open().outbound() // Also after a restart.
  assert.deepEqual(w.did(), ['mint 04', 'mint 05'])
})

test('neither direction can use up the limit of the other, and what sends nothing costs nothing', async () => {
  const w = world({ limits: { jobsPerDay: 2 }, burns: [burn(7, 5_000), burn(8, 5_000), burn(9, 5_000)] }), service = w.open()
  w.messages = new Map([1, 2, 3].map(nonce => [nonce, message(nonce, w.time + 9 * DAY)]))
  w.refuse = true
  await service.outbound()
  assert.deepEqual([w.did(), service.state.paid.outbound], [['mint 01', 'mint 02', 'mint 03'], 0])
  Object.assign(w, { refuse: false, break: true })
  w.time += HOUR
  w.messages = new Map([[1, message(1, w.time + 9 * DAY)]])
  await service.outbound()
  assert.deepEqual([w.did(), service.state.paid.outbound], [['mint 01'], 1], 'what was sent before a failure counts')
  service.state.paid.outbound = 0
  w.messages = new Map([1, 2, 3].map(nonce => [nonce, message(nonce, w.time + 9 * DAY)]))
  w.break = false
  w.time += HOUR
  await service.outbound()
  await service.inbound()
  assert.deepEqual(w.did(), ['mint 01', 'mint 02', 'witness 07', 'claim locator false', 'witness 08', 'claim locator false'])
  assert.deepEqual(service.held, { outbound: 'the limit of the day is reached', refunds: null, inbound: 'the limit of the day is reached' })
})

const status = w => JSON.parse(readFileSync(join(w.directory, 'status.json'), 'utf8'))

test('claims and refunds stop at the XOR of the day and when little is left, and go on the next day, but mints never stop', async () => {
  for (const [change, done, why] of [[{ limits: { xorPerDay: 2 } }, 2, 'the day has cost too much XOR'], [{ xor: 8 }, 3, 'the XOR on Taira is low'], [{ xor: 5 }, 0, 'the XOR on Taira is low']]) {
    const w = world({ price: 1, burns: [7, 8, 9, 10].map(n => burn(n, 5_000, n)), ...change, time: 1_900_000_000_000 - 1_900_000_000_000 % DAY }), service = w.open()
    await service.inbound()
    assert.deepEqual(w.did().filter(call => call.startsWith('witness')), ['witness 07', 'witness 08', 'witness 09'].slice(0, done), 'the oldest ones, and nobody pays on Solana for a claim that Taira does not get')
    assert.equal(service.held.inbound, why)
    assert.equal(w.readings, done + 1, 'a limit ends the round, and not every burn asks again')
    await service.describe()
    assert.deepEqual(status(w).claims, { today: done, spent: done, xor: w.xor, low: 5, limit: w.limits?.xorPerDay ?? 100, held: why })
    // What costs no XOR goes on: a mint, and a deposit that comes back. A refund costs some.
    w.messages = new Map([[1, message(1, w.time + 9 * DAY)], [2, message(2, w.time - HOUR)], [3, message(3, 0, 'voided', {})]])
    w.inbound = { [id(9)]: claimed('released') }
    w.time += HOUR
    await service.outbound()
    await service.inbound()
    assert.deepEqual(w.did().filter(call => !call.startsWith('claim')), ['mint 01', 'close 09'])
    assert.deepEqual(service.held, { outbound: null, refunds: why, inbound: why })
    // The next days the rest gets its turn, also after a restart and once somebody has filled the account up.
    w.xor += 50
    w.time += DAY
    await w.open().outbound()
    assert.deepEqual(w.did().filter(call => call.startsWith('refund')), ['refund 02 locator false', 'refund 03  false'])
    w.time += DAY
    await w.open().inbound()
    assert.match(w.did().join(), /claim locator false/)
  }
})

test('the handover of validators waits for no limit, because without it all returns end', async () => {
  const w = world({ known: 100, recording: () => [], xor: 0, hidden: true, limits: { jobsPerDay: 0, xorPerDay: 0 } }), service = w.open()
  await service.validators()
  await service.handover()
  w.time += HOUR
  await service.handover()
  assert.deepEqual([w.did().at(-1), w.known], ['handOver set 101', 101])
})

test('what the account lost counts once, also if two tasks look at the same time, and a new day starts from nothing', async () => {
  const w = world({ time: 1_900_000_000_000 - 1_900_000_000_000 % DAY }), service = w.open()
  assert.equal(await service.xorLeft(), 100)
  // The first answer is older than the second one and comes later.
  const answers = [[1_000, 30], [990, 1], [990, 1]]
  service.taira.held = () => { const [xor, ms] = answers.shift(); return new Promise(done => setTimeout(done, ms, xor)) }
  assert.deepEqual(await Promise.all([service.xorLeft(), service.xorLeft(), service.xorLeft()]), [100, 90, 90])
  assert.equal(service.state.paid.spent, 10)
  service.taira.held = async () => { throw Error('Taira does not answer') }
  await assert.rejects(service.xorLeft(), /does not answer/)
  service.taira.held = async () => 1_500 // Somebody has filled it up. That is no payment, and a failure holds up no later look.
  assert.deepEqual([await service.xorLeft(), service.state.paid.spent], [90, 10])
  w.time += DAY
  assert.deepEqual([await service.xorLeft(), service.state.paid.spent], [100, 0])
})

test('without an answer about the XOR nothing is claimed, mints go on, and the status says it', async () => {
  const w = world({ hidden: true, burns: [burn(7, 5_000)] }), service = w.open()
  w.messages.set(1, message(1, w.time + DAY))
  await service.outbound()
  await service.inbound()
  assert.deepEqual(w.did(), ['mint 01'])
  assert.match(service.state.inbound.open[0].error, /does not tell the XOR/)
  await assert.rejects(service.purse(), /does not tell the XOR/)
  await service.describe()
  assert.equal(status(w).claims.xor, null)
  w.hidden = false
  await service.purse()
  await service.describe()
  assert.deepEqual(status(w).claims, { today: 0, spent: 0, xor: 1_000, low: 5, limit: 100, held: null })
})

test('burns that Taira never takes leave half of every day to new ones, and get their turn on the next day', async () => {
  for (const limits of [{ jobsPerDay: 16 }, { xorPerDay: 8 }]) { // A claim costs 1 XOR, and two steps with its witness.
    const w = world({ price: 1, limits, time: 1_900_000_000_000 - 1_900_000_000_000 % DAY, burns: [1, 2, 3, 4, 5, 6].map(n => burn(n, 5_000, n)) }), service = w.open()
    service.taira.claim = async () => { w.calls.push('claim'); w.xor -= w.price; return 'failed' }
    const claims = async rounds => {
      for (let i = 0; i < rounds; i++) { await service.inbound(); w.time += 15 * MINUTE }
      return w.did().filter(call => call === 'claim').length
    }
    assert.equal(await claims(48), 6, 'each one once')
    w.burns.push(burn(9, 5_000, 9))
    assert.equal(await claims(40), 1, 'the new one')
    assert.equal(service.state.inbound.open.find(({ id }) => id.startsWith('09')).refusals, 1)
    w.time += 2 * HOUR
    assert.equal(await claims(8), 4, 'the oldest ones again, until half of the next day is used')
  }
})

test('a message that Solana refuses is tried less and less, and holds up no other', async () => {
  const w = world({ refuse: true }), service = w.open(), pauses = []
  w.messages.set(1, message(1, w.time + 400 * DAY))
  for (let i = 0; i < 16; i++) {
    await service.outbound()
    const { until, refusals, error } = service.state.outbound.open[1]
    assert.deepEqual([refusals, error], [i + 1, 'mint: SupplyCapExceeded'])
    pauses.push(until - w.time)
    w.time = until - 1
    await service.outbound()
    w.time++
  }
  assert.equal(w.did().length, 16, 'nothing happens during a pause')
  assert.deepEqual([pauses[0], pauses[1], pauses.at(-1)], [30_000, MINUTE, DAY])
  w.refuse = false
  await service.outbound()
  assert.deepEqual(w.did(), ['mint 01'])
})

test('an expired message is voided on Solana and refunded on Taira', async () => {
  const w = world({ answers: ['waiting', 'confirmed'] }), service = w.open()
  w.messages.set(1, message(1, w.time - 2 * MINUTE))
  await service.outbound()
  assert.deepEqual(w.did(), [], 'the clocks may differ a little')
  w.time += HOUR
  await service.outbound()
  assert.deepEqual(w.did(), ['void 01', 'witness 01', 'refund 01 locator false'])
  await service.outbound()
  assert.deepEqual(w.did(), ['void 01', 'refund 01 locator false'], 'the same witness and the same transaction')
  w.messages.set(1, message(1, 0, 'refunded', {}))
  await service.outbound()
  assert.deepEqual([w.did(), service.state.outbound.from], [['close 01'], '2'])
})

test('burns are claimed step by step, and one that waits holds up no other', async () => {
  const w = world({ burns: [burn(7, 5_000), burn(8, 999), burn(9, 6_000)] }), service = w.open()
  // One node of the RPC lists a burn that the next one does not have yet.
  const { account } = w.burns[2]
  w.burns[2].account = null
  await service.inbound()
  assert.deepEqual(w.did(), ['witness 07', 'claim locator false'], 'a tiny burn is left to its owner')
  assert.deepEqual(w.said, ['burn record burn-8 of 999 units is below the smallest claim and is left to its owner'])
  w.burns[2].account = account
  w.inbound = { [id(7)]: { direction: 'unknown', detail: null } }
  await service.inbound()
  assert.deepEqual(w.did(), ['claim locator false', 'witness 09', 'claim locator false'])
  w.inbound = { [id(9)]: claimed('released') } // By this relayer or by anybody else.
  await service.inbound()
  assert.deepEqual(w.did(), ['claim locator false', 'close 09'])
  assert.deepEqual([service.state.inbound.done, service.state.inbound.open.map(o => o.record)], [['burn-8', 'burn-9'], ['burn-7']])
})

const PASSED = `the endpoint's answer differs from the selected cut; if the bridge has moved on since, export a newer cut and run the same command again`

const passed = () => Object.assign(Error(PASSED), { code: 'Passed' })
/** Let every command of Taira end with `end`, and note for whom it ran. Each witness gets a name of its own. */
const commands = (service, end) => {
  const ran = [], { witness } = service.relayer, one = async name => { ran.push(name); return end() }
  service.relayer.witness = async function (id) { await witness.call(this, id); return id.toString('hex').slice(0, 2) }
  Object.assign(service.taira, { claim: one, refund: async id => one(id.slice(0, 2)), settle: async id => one(id.slice(0, 2)) })
  return ran
}

test('while the bridge is too fast the oldest burn goes first, soon again and at no cost', async () => {
  const w = world({ burns: [burn(7, 5_000, 3), burn(9, 6_000, 1), burn(8, 7_000, 2)] })
  let service = w.open(), end = () => { throw passed() }
  const ran = commands(service, () => end()), started = w.time, pauses = [], claims = () => ran.splice(0)
  const round = async () => { await service.inbound(); return service.state.inbound.open }
  while (w.time < started + 29 * MINUTE) {
    const [first] = await round()
    pauses.push(first.until - w.time)
    assert.deepEqual([first.id.slice(0, 2), first.tries, first.refusals, first.passed, first.unproven], ['09', undefined, undefined, started, undefined])
    w.time += 1_000
    await round()
    assert.deepEqual(claims(), ['09'], 'nobody else goes ahead during the pause')
    w.time = first.until
  }
  assert(pauses.length > 170 && pauses.every(pause => pause >= 5_000 && pause <= 10_000), 'the pause does not grow')
  assert.deepEqual(w.did(), ['witness 09'], 'no witness is spent again, because nothing is wrong with the proof')
  // If that lasts, it is no longer sure that the others would fail too. Each one gets its turn, also after a restart.
  service = w.open()
  w.time = started + 31 * MINUTE
  for (const expected of ['09', '08', '07', undefined]) {
    const open = await round()
    assert.deepEqual(claims(), expected ? [expected] : [], 'one in each round')
    if (expected) assert.equal(open.find(o => o.id.startsWith(expected)).until - w.time, 10 * MINUTE)
    w.time += 20_000
  }
  w.time += 10 * MINUTE
  end = () => 'waiting'
  let open = await round()
  assert.deepEqual([claims(), open.map(o => o.passed)], [['09', '08', '07'], [undefined, undefined, undefined]], 'a run that ends well forgets everything')
  // Another failure is an ordinary one again.
  end = () => { throw passed() }
  assert.equal((await round())[0].passed, w.time)
  w.time = service.state.inbound.open[0].until
  end = () => { throw Error('Taira answers 503') }
  const [first] = await round()
  assert.deepEqual([first.tries, first.passed, first.until - w.time], [1, undefined, 30_000])
  // A time that lies in the future comes from a clock that was wrong.
  w.time = first.until
  first.passed = w.time + DAY
  end = () => { throw passed() }
  await round()
  assert.equal(first.passed, w.time)
})

test('while the bridge is too fast for the refunds, new messages are still minted', async () => {
  const w = world(), service = w.open(), ran = commands(service, () => { throw passed() })
  w.messages = new Map([[1, message(1, 0, 'voided', {})], ...[2, 3].map(nonce => [nonce, message(nonce, w.time - DAY)]), [4, message(4, 0, 'voided', {})], [5, message(5, w.time + DAY)]])
  await service.outbound()
  assert.deepEqual([ran, w.did()], [['01'], ['mint 05']], 'one refund for all')
  const [job] = Object.values(service.state.outbound.open)
  assert.deepEqual([job.passed, job.tries, w.open().state.outbound.open[1].passed], [w.time, undefined, w.time], 'it is no failure, and a restart knows it')
  w.time += HOUR
  for (let round = 0; round < 3; round++, w.time += 15_000) await service.outbound()
  assert.deepEqual(ran, ['01', '01', '02', '03'])
})

test('mints come before the refunds of a round, on every page, and a page that fails stops neither', async () => {
  const w = world(), past = w.time - 3_600_000, later = w.time + 3_600_000
  const pages = { 0: [message(0, past, 'voided', 'supply_cap'), message(1, later)], 2: [message(2, past, 'voided', 'supply_cap'), message(3, later)] }
  w.pages = path => {
    const from = Number(/from_nonce=(\d+)/.exec(path)[1])
    if (w.lost === from) throw Error('Taira does not answer')
    return { records: pages[from], next_outbound_nonce: 4, next_from_nonce: from ? null : 2 }
  }
  const service = w.open(), order = () => w.did().filter(call => /^(mint|refund) /.test(call)).map(call => call.split(' ').slice(0, 2).join(' '))
  w.lost = 2
  await assert.rejects(service.outbound(), /Taira does not answer/)
  assert.deepEqual(order(), ['mint 01', 'refund 00'], 'what the first page holds is done')
  assert.equal(service.state.outbound.from, '0')
  w.lost = null
  await service.outbound()
  const next = order()
  assert(next.indexOf('mint 03') >= 0 && next.indexOf('mint 03') < next.indexOf('refund 02'), next.join(', '))
  assert.equal(service.state.outbound.from, '0', 'the oldest unfinished one, although it came last')
})

test('neither new messages nor refunds can use up the limit of the other, day after day', async () => {
  for (const [many, one] of [['mint', 'refund'], ['refund', 'mint']]) {
    const w = world({ limits: { jobsPerDay: 4 } }), service = w.open(), id = nonce => be(nonce, 2).toString('hex')
    const add = (nonce, kind) => w.messages.set(nonce, { ...message(1, w.time + 7 * DAY, ...kind === 'refund' ? ['voided', 'supply_cap'] : []), message_id: id(nonce), record: { nonce, payload: '' } })
    Object.assign(service.taira, { refund: async id => { w.calls.push(`refund ${id}`); return 'confirmed' } })
    let nonce = 0
    for (let i = 0; i < 8; i++) add(nonce++, many)
    const rare = nonce
    add(nonce++, one)
    for (let day = 0; day < 3; day++, w.time += DAY) {
      for (let round = 0; round < 3; round++) { add(nonce++, many); await service.outbound() }
      const did = w.did()
      assert.equal(did.filter(call => call.startsWith(many)).length, 4, `day ${day}: the ${many}s end at their limit`)
      if (day === 0) assert(did.includes(`${one} ${id(rare)}`), `the ${one} gets its turn on the first day`)
      assert.equal(service.held[{ mint: 'outbound', refund: 'refunds' }[many]], 'the limit of the day is reached')
      assert.equal(service.held[{ mint: 'outbound', refund: 'refunds' }[one]], null)
    }
  }
})

test('every step of an expired message counts as a refund and none as a mint', async () => {
  const w = world({ limits: { jobsPerDay: 2 }, answers: ['failed'] }), service = w.open(), { void: end } = service.relayer
  service.relayer.void = async function (bundle) { this.sent++; return end(bundle) }
  for (const nonce of [1, 2, 3]) w.messages.set(nonce, message(nonce, w.time + DAY))
  w.messages.set(4, message(4, w.time - HOUR))
  await service.outbound()
  assert.deepEqual(w.did().map(call => call.split(' ').slice(0, 2).join(' ')), ['mint 01', 'mint 02', 'void 04', 'witness 04', 'refund 04'])
  const { outbound, refunds } = service.state.paid
  assert.deepEqual([outbound, refunds], [2, 3], 'the end on Solana, its witness and what Taira refused')
  assert.deepEqual([service.held.outbound, service.held.refunds], ['the limit of the day is reached', null])
  await service.outbound()
  assert.equal(service.held.refunds, null, 'a transfer in its pause asks for nothing')
  w.messages.set(5, message(5, w.time - HOUR))
  await service.outbound()
  assert.deepEqual([w.did(), service.held.refunds], [[], 'the limit of the day is reached'])
})

test('a state from before the limits of refunds and of XOR is still read, and counts from none', async () => {
  const w = world(), old = { outbound: { from: '0', done: [], open: {} }, inbound: { done: [], open: [] }, paid: { day: Math.floor(w.time / DAY), outbound: 7, inbound: 1 } }
  writeFileSync(join(w.directory, 'state.json'), JSON.stringify(old))
  w.messages.set(1, message(1, w.time - HOUR))
  const service = w.open()
  await service.outbound()
  assert.deepEqual(JSON.parse(readFileSync(join(w.directory, 'state.json'), 'utf8')).paid, { ...old.paid, refunds: 1, xorDay: old.paid.day, spent: 0, held: 1_000 })
})

test('burns that are known are claimed although the search for new ones fails', async () => {
  const w = world({ burns: [burn(7, 5_000)] }), service = w.open(), { burnRecords } = service.relayer
  w.stuck = true
  await service.inbound()
  assert.equal(service.state.inbound.open.length, 1)
  w.did()
  w.stuck = false
  w.time = service.state.inbound.open[0].until
  service.relayer.burnRecords = async () => { throw Error('the RPC does not list accounts') }
  await assert.rejects(service.inbound(), /does not list accounts/, 'and the operator hears of it')
  assert.deepEqual(w.did(), ['witness 07', 'claim locator false'])
  service.relayer.burnRecords = burnRecords
})

test('the wait for a bridge that is too fast costs no witness and is not forgotten at the limit of the day', async () => {
  const w = world({ burns: [burn(7, 5_000)], limits: { jobsPerDay: 3 } }), service = w.open(), started = w.time
  commands(service, () => { throw passed() })
  for (; w.time < started + 6 * HOUR; w.time += 5 * MINUTE) await service.inbound()
  assert.deepEqual([w.did(), service.state.paid.inbound], [['witness 07'], 1])
  service.state.paid.inbound = 3
  await service.inbound()
  assert.deepEqual([service.state.inbound.open[0].passed, service.held.inbound], [started, 'the limit of the day is reached'])
  // What Taira would hold back is asked for no more often.
  w.inbound = { [id(7)]: claimed('released') }
  await service.inbound()
  assert.deepEqual([service.state.inbound.open, service.held.inbound], [[], null], 'without a transfer nothing is held')
})

test('while the bridge is too fast only one of the returns that Taira holds back is settled', async () => {
  const w = world({ burns: [burn(7, 5_000, 1), burn(8, 5_000, 2)], inbound: { [id(7)]: claimed('pending'), [id(8)]: claimed('pending') } }), service = w.open()
  let end = () => { throw passed() }
  const ran = commands(service, () => end()), open = () => service.state.inbound.open
  await service.inbound()
  assert.deepEqual([ran.splice(0), open().map(o => o.passed)], [['07'], [w.time, undefined]])
  w.time = open()[0].until
  end = () => 'waiting'
  await service.inbound()
  assert.deepEqual([ran, open().map(o => o.passed)], [['07', '08'], [undefined, undefined]])
})

test('burns are kept page by page, the oldest of them first', async () => {
  const w = world({ burns: Array.from({ length: 150 }, (_, i) => burn(1 + i, 5_000, 1_000 - i)) }), service = w.open(), { connection } = service.relayer, { getMultipleAccountsInfo: read } = connection
  let pages = 0
  connection.getMultipleAccountsInfo = async part => { if (++pages === 2) throw Error('the RPC does not answer'); return read(part) }
  await assert.rejects(service.inbound(), /does not answer/)
  assert.equal(w.open().state.inbound.open.length, 100)
  service.claim = async () => false
  await service.inbound()
  const records = service.state.inbound.open.map(({ record }) => Number(record.slice(5)))
  assert.deepEqual(records, [...Array.from({ length: 100 }, (_, i) => 100 - i), ...Array.from({ length: 50 }, (_, i) => 150 - i)])
})

test('claims get through although others move the bridge during the first eight runs', async () => {
  const w = world({ burns: [burn(7, 5_000, 2), burn(9, 6_000, 1)] }), service = w.open(), directory = folder(), iroha = join(directory, 'iroha')
  const node = createServer((_, response) => response.end('{"blocks":5}'))
  await new Promise(done => node.listen(0, '127.0.0.1', done))
  after(() => node.close())
  // A cut holds the row of the route as it is. During the first eight runs somebody else's transfer changes the row right after it.
  writeFileSync(join(directory, 'row'), '0')
  writeFileSync(iroha, `#!/bin/sh
case "$*" in
*export-cut*) all="$*"; out=\${all#*--output }; cat row > "\${out%% *}"; echo '{"at_height":5}'; echo cut >> runs; n=$(grep -c cut runs); [ $n -gt 8 ] || printf $n > row;;
*" ledger asset list "*) echo '{"items": [{"asset": "${XOR}", "quantity": "100"}]}';;
*) if [ "$(cat cut-*)" = "$(cat row)" ]; then echo '{"state": "awaiting_reconciliation"}'; echo "claimed $(cat row)" >> runs; else echo "${PASSED}" >&2; exit 1; fi;;
esac\n`)
  chmodSync(iroha, 0o755)
  service.taira = new Taira({ iroha, config: 'payer', torii: `http://127.0.0.1:${node.address().port}`, directory, network: 'solana-testnet' })
  const runs = () => readFileSync(join(directory, 'runs'), 'utf8').trim().split('\n')
  await service.inbound()
  assert.equal(runs().length, 6, 'six runs at once')
  const [oldest, newer] = service.state.inbound.open
  assert.deepEqual([oldest.id.slice(0, 2), oldest.passed, newer.locator], ['09', w.time, undefined], 'the newer burn waits')
  w.time = oldest.until
  await service.inbound()
  assert.deepEqual(runs().slice(6), ['cut', 'cut', 'cut', 'claimed 8', 'cut', 'claimed 8'], 'then both get through, the oldest first')
  assert.deepEqual([oldest.passed, oldest.tries, newer.passed, newer.tries], [undefined, undefined, undefined, undefined])
  assert.deepEqual(w.did(), ['witness 09', 'witness 07'])
})

test('a claim that Taira refused is signed again, after a pause that grows', async () => {
  const w = world({ burns: [burn(7, 5_000)], answers: ['waiting', 'failed', 'waiting', 'failed', 'confirmed'] }), service = w.open()
  await service.inbound()
  await service.inbound()
  const [open] = service.state.inbound.open
  assert.deepEqual([open.refusals, open.retry, open.until - w.time, open.error], [1, true, 30_000, 'Taira refused the transaction'])
  await service.inbound()
  assert.deepEqual(w.did(), ['witness 07', 'claim locator false', 'claim locator false'])
  w.time += 30_000
  const next = w.open() // Another process knows it too.
  await next.inbound()
  await next.inbound()
  assert.deepEqual(w.did(), ['claim locator true', 'claim locator false'], 'only one new transaction for each refusal')
  assert.equal(next.state.inbound.open[0].until - w.time, MINUTE)
})

test('a proof that cannot be built gets new witnesses, less and less often', async () => {
  const failure = () => Error('no certificate verifies')
  const w = world({ burns: [burn(7, 5_000)] }), service = w.open(), spends = [], started = w.time
  const day = async () => {
    for (const end = w.time + DAY; w.time < end; w.time += MINUTE) {
      w.answers = [failure()]
      await service.inbound()
      for (const call of w.did()) if (call.startsWith('witness')) spends.push((w.time - started) / MINUTE)
    }
  }
  await day()
  // After ten minutes at the next try, which itself pauses for up to ten.
  assert.deepEqual(spends.map((at, i) => at - (spends[i - 1] ?? 0)), [0, 16, 20, 40, 80, 160, 320, 360, 360])
  assert(service.state.inbound.open[0].until - w.time <= 10 * MINUTE, 'it goes on trying with the last one')
  // With a proof it only waits, and a later witness is a first one again.
  w.answers = ['waiting', failure(), failure()]
  w.time += 10 * MINUTE
  await service.inbound()
  assert.deepEqual([service.state.inbound.open[0].unproven, w.did()], [false, ['claim locator false']])
  w.time += HOUR
  await service.inbound()
  assert.deepEqual([service.state.inbound.open[0].spends, w.did()], [1, ['witness 07', 'claim locator false']])
  w.time += 10 * MINUTE
  await service.inbound()
  assert.deepEqual(w.did(), ['witness 07', 'claim locator false'])
})

test('what Taira holds back is settled again, less and less often', async () => {
  const w = world({ burns: [burn(7, 5_000)], answers: ['waiting', 'confirmed'] }), service = w.open()
  w.inbound = { [id(7)]: claimed('pending', { reason: 'held' }) }
  await service.inbound()
  await service.inbound()
  assert.deepEqual(w.did(), ['close 07', `settle ${id(7)} false`, 'close 07', `settle ${id(7)} false`])
  await service.inbound() // Taira ran it, and still holds the burn.
  assert.match(service.state.inbound.open[0].error, /holds it back.*held/)
  w.did()
  w.time += 30_000
  w.answers = ['confirmed']
  await service.inbound()
  assert.deepEqual(w.did(), ['close 07', `settle ${id(7)} true`])
  await service.inbound()
  assert.equal(service.state.inbound.open[0].until - w.time, MINUTE)
  w.time += MINUTE
  w.inbound[id(7)] = claimed('released')
  await service.inbound()
  assert.deepEqual(service.state.inbound.open, [])
  // The same for a refund whose proof Taira has.
  w.did()
  w.messages.set(1, message(1, 0, 'voided', { reason: 'refund_deferred' }))
  await service.outbound()
  assert.deepEqual(w.did(), ['refund 01  false'])
})

test('a damaged state is set aside and read again', async () => {
  const w = world()
  for (const text of ['{"outbound":', '{"outbound":{}}', 'null']) {
    writeFileSync(join(w.directory, 'state.json'), text)
    w.time++
    assert.equal(w.open().state.outbound.from, '0')
  }
  assert.equal(readdirSync(w.directory).filter(name => name.startsWith('state.json.damaged-')).length, 3)
  assert.equal(w.said.length, 3)
})

// --- Validators ------------------------------------------------------------------------------------

const vote = n => new web3.PublicKey(Buffer.alloc(32, n)), keysOf = (node, key) => Buffer.concat([Buffer.alloc(32, node), Buffer.alloc(48, key)])
const record = (n, node, key) => Buffer.concat([vote(n).toBuffer(), keysOf(node, key), be(5, 8)])
const noted = (n, node, key) => ({ vote: String(vote(n)), node: String(vote(node)), bls_key: Buffer.alloc(48, key).toString('hex') })
const reading = accounts => Object.fromEntries(accounts.map(([n, node, key]) => [String(vote(n)), keysOf(node, key).toString('hex')]))

test('keys that changed around the start of an epoch are noted', async () => {
  const w = world({ listed: [String(vote(50))] }), service = w.open(), first = 101 * SLOTS
  // The last reading before the start, the first one after it, and the record a little later.
  w.keys = reading([[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4]])
  w.recording = () => Object.entries(w.keys).map(([address, keys]) => Buffer.concat([new web3.PublicKey(address).toBuffer(), Buffer.from(keys, 'hex'), be(5, 8)]))
  w.slot = first - 100
  await service.validators()
  assert.deepEqual([w.did(), service.sets.recorded], [['keys all', 'record 101'], 101])
  w.slot = first + 10
  w.keys = reading([[1, 1, 1], [2, 2, 22], [3, 3, 3], [5, 5, 5]])
  // Validator 1 changes its key after the first reading, 3 closes, 4 closed before, and 5 is new.
  w.recording = () => [record(1, 1, 11), record(2, 2, 22), record(3, 0, 0xff), record(4, 0, 0xff), record(5, 5, 5), record(6, 0, 0)]
  await service.validators()
  assert.deepEqual(JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))), [{
    epoch: 102,
    notes: [
      [noted(1, 1, 1), noted(2, 2, 2), noted(3, 3, 3), noted(4, 4, 4), noted(5, 0, 0)],
      [noted(1, 1, 1), noted(3, 3, 3)],
    ],
  }])
  // The program gets the accounts that no list has any more.
  assert.deepEqual(w.more.toSorted(), [1, 2, 3, 4, 5, 50].map(n => String(vote(n))).toSorted())
  assert.match(w.said.at(-1), /5 or 2 validators of epoch 102/)
  // The next epoch changes nothing, and the note stays for older burns.
  w.did()
  w.slot = 102 * SLOTS + 10
  w.keys = service.sets.last.keys
  w.recording = () => Object.entries(w.keys).map(([address, keys]) => Buffer.concat([new web3.PublicKey(address).toBuffer(), Buffer.from(keys, 'hex'), be(5, 8)]))
  await w.open().validators()
  assert.deepEqual([w.did(), JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).map(note => note.epoch)], [['keys', 'record 103'], [102]])
})

test('the exact keys at the start of an epoch come first, with proofs that no history has to show', async () => {
  const w = world(), service = w.open(), first = 101 * SLOTS, notes = () => JSON.parse(readFileSync(join(w.directory, NOTED_KEYS)))
  w.sets[101] = { records: [record(1, 1, 1), record(5, 5, 5)] }
  w.keys = reading([[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4], [5, 5, 5]])
  w.recording = () => [record(1, 1, 11), record(2, 2, 22), record(3, 3, 3), record(4, 9, 4), record(5, 5, 55)]
  w.slot = first - 9_000
  await service.validators()
  w.time += 2 * MINUTE
  w.slot += 600
  w.keys = reading([[1, 1, 1], [2, 2, 20], [3, 3, 3], [4, 4, 4], [5, 5, 5]]) // Validator 2 has a new key.
  await service.validators()
  w.slot = first - 200
  await service.validators()
  await service.boundary()
  w.did()
  // 1 and 5 change after the start, 4 moves to another node and 3 changes twice around it.
  w.slot = first + 10
  w.keys = reading([[1, 1, 11], [2, 2, 22], [3, 3, 3], [4, 9, 4], [5, 5, 55]])
  w.exact = { keys: reading([[1, 1, 1], [2, 2, 20], [3, 3, 33], [4, 9, 4], [5, 5, 5]]), proofs: { [vote(3)]: 'ab'.repeat(96) } }
  await service.validators()
  assert.deepEqual(notes()[0].notes, [[noted(1, 1, 1), noted(2, 2, 20), noted(4, 4, 4), noted(5, 5, 5)]], 'at once, what the readings tell')
  w.did()
  const next = w.open() // The blocks are still there after a restart.
  await next.boundary()
  assert.deepEqual(w.did(), [`replay ${first - 200} ${first}`, `scan ${first - 9_000} ${first - 8_400} ${vote(2)}`])
  assert.deepEqual(notes(), [{
    epoch: 102,
    notes: [
      [noted(1, 1, 1), { ...noted(2, 2, 20), possession: 'cd'.repeat(96) }, { ...noted(3, 3, 33), possession: 'ab'.repeat(96) }, noted(5, 5, 5)],
      [noted(1, 1, 1), { ...noted(2, 2, 20), possession: 'cd'.repeat(96) }, noted(4, 4, 4), noted(5, 5, 5)],
    ],
  }], 'the set before vouches for the keys of 1 and 5')
  await next.boundary()
  assert.deepEqual(w.did(), [], 'once is enough')
})

test('without a reading soon before the start of an epoch it says so and keeps what it knows', async () => {
  const w = world({ keys: reading([[1, 1, 1]]), recording: () => [record(1, 1, 11)] }), service = w.open()
  await service.validators()
  await service.boundary()
  assert.deepEqual([w.did(), service.sets.start.done], [['keys', 'record 101'], true])
  w.slot = 101 * SLOTS + 10
  await service.validators()
  await service.boundary()
  assert.deepEqual(w.did(), ['keys', 'record 102'])
  assert.match(w.said.join(), /no keys were read in the 427000 slots before the start of epoch 101.*nobody saw when/)
  assert.equal(JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).length, 2)
})

test('keys are read often only around the end of an epoch', async () => {
  const w = world({ recording: () => [] }), service = w.open(), readings = async () => { await service.validators(); return w.did().filter(call => call === 'keys').length }
  assert.equal(await readings(), 1)
  w.time += MINUTE
  assert.equal(await readings(), 0)
  w.time += MINUTE
  assert.equal(await readings(), 1)
  w.time += 1
  w.slot = 101 * SLOTS - 7_000
  assert.equal(await readings(), 1)
  assert.equal(await readings(), 1)
  w.slot = 101 * SLOTS
  assert.equal(await readings(), 1)
  assert.equal(await readings(), 0)
})

test('validators are recorded even if their keys cannot be read', async () => {
  const w = world({ silent: true, recording: () => [] }), service = w.open()
  await assert.rejects(service.validators(), /does not answer/)
  assert.deepEqual(w.did(), ['keys', 'record 101'])
  w.silent = false
  await service.validators()
  assert.deepEqual(w.did(), ['keys'])
})

test('an account that no reading saw is found in the blocks before the start of the epoch', async () => {
  const w = world({ keys: reading([[1, 1, 1]]), nodes: { [vote(6)]: '06'.repeat(32), [vote(7)]: '07'.repeat(32) }, recording: () => [record(1, 1, 1), record(2, 0, 0xff)] })
  const service = w.open(), first = 101 * SLOTS
  w.incomplete = true
  await assert.rejects(service.validators(), /no keys were read before the start of epoch 100, so nobody knows which accounts closed after it/)
  w.incomplete = false
  await service.validators()
  w.slot = first - 100
  await service.validators()
  // Validator 2 comes after that reading. It is gone at once, and so is 6, which had no key.
  w.slot = first + 10
  w.nodes = { [vote(7)]: '07'.repeat(32) }
  w.exact = { keys: reading([[1, 1, 1], [2, 0, 2]]), proofs: { [vote(2)]: 'ab'.repeat(96) }, touched: [String(vote(2))] }
  w.incomplete = true
  w.did()
  await service.validators()
  assert.deepEqual([w.did(), w.vanished], [['keys', 'record 102', `replay ${first - 100} ${first}`, 'keys all'], [2, 6].map(n => String(vote(n)))])
  assert.equal(JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).at(-1).notes[0][0].possession, 'ab'.repeat(96))
  await w.open().boundary()
  assert.deepEqual(w.did(), [], 'the blocks are read once')
  await assert.rejects(service.vanished(103), /no keys were read before the start of epoch 102/, 'the accounts of one epoch say nothing about another')
})

test('a proof that nobody serves holds up no other', async () => {
  const w = world({ recording: () => [record(1, 1, 11), record(2, 2, 22)] }), service = w.open(), first = 101 * SLOTS
  const at = async (slot, ...accounts) => { w.slot = slot; w.time += 2 * MINUTE; w.keys = reading(accounts); await service.validators() }
  await at(first - 9_000, [1, 1, 1], [2, 2, 2])
  await at(first - 8_000, [1, 1, 10], [2, 2, 2])
  await at(first - 7_000, [1, 1, 10], [2, 2, 20])
  await at(first - 100, [1, 1, 10], [2, 2, 20])
  w.exact = { keys: w.keys, proofs: {}, touched: [] }
  await at(first + 10, [1, 1, 11], [2, 2, 22])
  w.did()
  w.unserved = first - 9_000
  await assert.rejects(service.boundary(), /does not serve/)
  const { notes: [exact] } = JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).at(-1)
  assert.deepEqual(exact.map(note => note.possession?.length), [undefined, 192])
  assert.deepEqual(w.did(), [`replay ${first - 100} ${first}`, `scan ${first - 9_000} ${first - 8_000} ${vote(1)}`, `scan ${first - 8_000} ${first - 7_000} ${vote(2)}`])
  w.unserved = null
  await service.boundary()
  assert.deepEqual([w.did(), service.sets.start.done], [[`scan ${first - 9_000} ${first - 8_000} ${vote(1)}`], true])
})

test('blocks that nobody serves hide only what is in them', async () => {
  const w = world({ recording: () => [record(1, 1, 11), record(2, 2, 22)] }), service = w.open(), first = 101 * SLOTS
  const at = async (slot, ...accounts) => { w.slot = slot; w.time += 2 * MINUTE; w.keys = reading(accounts); await service.validators() }
  await at(first - 9_000, [1, 1, 1], [2, 2, 2])
  await at(first - 100, [1, 1, 10], [2, 2, 20])
  await at(first + 10, [1, 1, 11], [2, 2, 22])
  // Neither the blocks right before the start nor the end of the window of the proofs are there.
  w.broken = first - 9_000
  w.did()
  w.said = []
  await assert.rejects(service.boundary(), RegExp(`block of slot ${first - 1}`))
  assert.deepEqual(w.did(), [`replay ${first - 100} ${first}`, `scan ${first - 9_000} ${first - 100} ${vote(1)} ${vote(2)}`])
  const before = () => JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).at(-1).notes[0].map(note => note.possession?.length)
  assert.deepEqual([before(), service.sets.start.done], [[192, undefined], false])
  // The same note is not logged again.
  assert.equal(w.said.filter(line => /changed their keys/.test(line)).length, 1)
  const again = w.said.length
  await service.note(service.sets.start)
  assert.equal(w.said.length, again)
  w.broken = null
  w.exact = { keys: { ...w.sets && service.sets.start.before.keys }, proofs: {}, touched: [] }
  await service.boundary()
  assert.deepEqual([before(), service.sets.start.done], [[192, 192], true])
})

test('a key that Taira does not hold needs its proof, also if the record before names it', async () => {
  const w = world(), service = w.open(), first = 101 * SLOTS
  // 1 and 2 share a node, 5 and 6 a key, so Taira left them out.
  w.sets[101] = { records: [record(1, 7, 1), record(2, 7, 2), record(3, 3, 3), record(4, 4, 4), record(5, 5, 5), record(6, 6, 5)] }
  w.recording = () => [record(1, 7, 11), record(2, 8, 22), record(3, 3, 33), record(5, 5, 55)]
  for (const n of [1, 3]) service.sets.born[vote(n)] = { key: `0${n}`.repeat(48), from: first - 9_000, to: first - 8_400 }
  w.keys = reading([[1, 7, 1], [2, 8, 2], [3, 3, 3], [5, 5, 5]])
  w.slot = first - 200
  await service.validators()
  w.exact = { keys: { ...w.keys }, proofs: {}, touched: [] }
  w.slot = first + 10
  w.keys = reading([[1, 7, 11], [2, 8, 22], [3, 3, 33], [5, 5, 55]])
  await service.validators()
  w.did()
  await service.boundary()
  assert.deepEqual(w.did(), [`replay ${first - 200} ${first}`, `scan ${first - 9_000} ${first - 8_400} ${vote(1)} ${vote(3)}`])
  // That of 3 may help if Taira does not hold the set before.
  assert.deepEqual(JSON.parse(readFileSync(join(w.directory, NOTED_KEYS))).at(-1).notes[0], [{ ...noted(1, 7, 1), possession: 'cd'.repeat(96) }, noted(2, 8, 2), { ...noted(3, 3, 3), possession: 'cd'.repeat(96) }, noted(5, 5, 5)])
  assert.deepEqual(w.said.filter(line => /nobody saw/.test(line)), [2, 5].map(n => `nobody saw when ${vote(n)} got its key`))
})

test('blocks are read for a proof only if somebody can say in which it is', async () => {
  const w = world({ recording: () => [record(1, 1, 11), record(2, 2, 22)] }), service = w.open(), first = 101 * SLOTS
  w.keys = reading([[1, 1, 1], [2, 2, 2]])
  service.sets.born = { [vote(1)]: { key: '01'.repeat(48), from: first - 20_300, to: first - 10_299 }, [vote(2)]: { key: '02'.repeat(48), from: first - 20_300, to: first - 10_300 } }
  w.slot = first - 200
  await service.validators()
  w.exact = { keys: { ...w.keys }, proofs: {}, touched: [] }
  w.slot = first + 10
  w.keys = reading([[1, 1, 11], [2, 2, 22]])
  await service.validators()
  w.did()
  await service.boundary()
  assert.deepEqual(w.did(), [`replay ${first - 200} ${first}`, `scan ${first - 20_300} ${first - 10_300} ${vote(2)}`])
})

test('a reading from a node that is behind replaces no newer one, and the last one has every account', async () => {
  const w = world({ keys: reading([[1, 1, 1]]), recording: () => [] }), service = w.open()
  await service.validators()
  assert.deepEqual(w.did(), ['keys', 'record 101'])
  w.time += 2 * MINUTE
  w.behind = w.slot - 50
  w.keys = {}
  await service.validators()
  assert.deepEqual([w.did(), Object.keys(service.sets.last.keys).length, service.sets.last.slot], [['keys'], 1, w.slot])
  w.behind = undefined
  w.slot = 101 * SLOTS - 1_000
  await service.validators()
  assert.deepEqual(w.did(), ['keys all'])
})

test('sets that Taira misses are offered in order after an hour, also after a restart', async () => {
  const w = world({ known: 100, recording: () => [] }), service = w.open()
  await service.validators()
  await service.handover()
  w.did()
  w.time += 59 * MINUTE
  await w.open().handover()
  assert.deepEqual(w.did(), [])
  w.time += MINUTE
  const spent = w.spends['set 101']
  w.slot += SLOTS // The next epoch has begun meanwhile.
  const next = w.open()
  await next.validators()
  w.did()
  await next.handover()
  assert.deepEqual(w.did(), ['handOver set 101'], 'the older set first, with the spend that the validators of epoch 100 signed')
  assert.deepEqual([w.known, next.sets.missing.epoch, Object.keys(next.sets.witnessed)], [101, 101, ['101', '102']])
  assert.equal(w.spends['set 101'], spent)
  await next.handover()
  assert.deepEqual([w.did(), next.sets.missing.epoch], [['close set 101'], 102])
  w.known = 102
  await next.handover()
  assert.deepEqual([w.did(), next.sets.missing.epoch, next.sets.witnessed], [['close set 102'], 0, {}])
  w.known = 50
  await next.handover()
  w.time += HOUR
  await assert.rejects(next.handover(), /does not have the validators of epoch 51/)
})

test('a handover that stays open over the end of an epoch keeps a witness that Taira can check', async () => {
  const w = world({ known: 100, recording: () => [], outage: true, slot: 100 * SLOTS + 10 }), service = w.open(), spends = []
  await service.validators()
  for (; w.slot < 101 * SLOTS; w.slot += 6_000, w.time += 20 * MINUTE) {
    await service.handover().catch(() => {})
    if (w.did().some(call => call === 'witness set 101')) spends.push(w.slot)
  }
  // As long as Taira asks for it, the witness is as new as the proof can be. In the last minutes of the epoch it stays as it is.
  assert.deepEqual([spends.length > 60, spends.at(-1)], [true, 101 * SLOTS - 5_990])
  for (let i = 0; i < 10; i++, w.slot += 6_000, w.time += 20 * MINUTE) {
    await service.validators()
    await service.handover().catch(() => {})
  }
  assert.equal(w.spends['set 101'], spends.at(-1), 'a spend in the next epoch would prove nothing')
  w.outage = false
  w.did()
  await service.handover()
  assert.deepEqual([w.did().at(-1), w.known], ['handOver set 101', 101])
  w.time += HOUR
  await service.handover()
  w.time += HOUR
  await service.handover()
  assert.equal(w.known, 102)
})

test('the witness of the next validators is spent again as long as Taira is silent', async () => {
  const w = world({ recording: () => [], slot: 100 * SLOTS + 10 }), service = w.open(), spends = []
  await service.validators()
  w.did()
  service.read = async () => { throw Error('Taira does not answer') }
  for (; w.slot < 101 * SLOTS; w.slot += 1_500) {
    await assert.rejects(service.handover(), /Taira does not answer/)
    if (w.did().length) spends.push(w.slot)
  }
  assert.deepEqual([spends.length, spends[1] - spends[0]], [22, 19_500])
  assert(spends.at(-1) > 101 * SLOTS - SLOTS / 12 && spends.at(-1) < 101 * SLOTS - SLOTS / 200)
})

test('a good spend stays when its epoch ends, and nothing is spent for an epoch that is over', async () => {
  const me = web3.Keypair.generate(), b = bridge(web3, keccak, vote(3), Buffer.alloc(133)), id = Buffer.alloc(32, 7), w = { slot: 0, note: { nonce: 5, spent: 0 }, sent: 0 }
  const relayer = Object.assign(new Relayer({ web3, keccak, signer: me, b, connection: {
    getEpochInfo: async () => ({ absoluteSlot: w.slot, slotIndex: w.slot % SLOTS, slotsInEpoch: SLOTS, epoch: Math.floor(w.slot / SLOTS) }),
    sendTransaction: async () => { w.sent++; w.note.spent = w.slot; return 'signature' }, getSignatureStatuses: async () => ({ value: [{ confirmationStatus: 'confirmed' }] }),
  } }), {
    nonce: async () => ({ nonce: String(vote(9)) }), setNonce: async () => true,
    account: async () => ({ data: Buffer.concat([Buffer.from('SCCPloc1'), Buffer.alloc(64), be(w.note.nonce, 8), be(w.note.spent, 8), be(0, 8)]) }),
  })
  const end = 101 * SLOTS, good = end - 20_000, at = async (slot, spent, epoch) => { Object.assign(w, { slot, sent: 0, note: { nonce: 5, spent } }); const locator = await relayer.witness(id, epoch); return [String(locator) === String(b.locator(id, me.publicKey)), w.sent] }
  assert.deepEqual(await at(end - SLOTS / 200 - 1, good, 100), [true, 1])
  assert.deepEqual(await at(end - SLOTS / 200, good, 100), [true, 0])
  assert.deepEqual(await at(end - 1, 0, 100), [true, 1], 'without a good one there is nothing to lose')
  assert.equal(await relayer.spent(id), end - 1)
  assert.deepEqual(await at(end - 1, good, undefined), [true, 1], 'the proof of a burn is as good in the next epoch')
  assert.deepEqual(await at(end, good, 100), [true, 0])
  await assert.rejects(at(end, 0, 100), /epoch 100 has ended, so no spend proves the validators of epoch 101/)
  assert.equal(w.sent, 0)
})

test('a node that is behind makes the relayer record and spend nothing for an epoch that is over', async () => {
  // It has seen that epoch 9 began, and the next answers are of epoch 8.
  const w = recorder({ stakes: { 1: 1 }, listed: [1] })
  await w.relayer.epochInfo()
  w.sets[9] = { recorded: true, records: [record(1, 1, 1)] }
  w.behind = 3
  assert.equal((await w.relayer.recordSet()).epoch, 10)
  assert.deepEqual([w.spent, w.sent], [[9], [[1]]])
  w.behind = 5
  await assert.rejects(w.relayer.recordSet(), /the RPC is behind: it answers from epoch 8, but epoch 9 has begun/)
  assert.deepEqual(w.spent, [9])
  // Also after a restart, and if the answer is minutes old.
  const late = world({ recording: () => [], slot: 101 * SLOTS + 10 })
  await late.open().validators()
  late.did()
  late.slot = 101 * SLOTS - 10
  const next = late.open()
  await assert.rejects(next.validators(), /the RPC is behind/)
  await assert.rejects(next.handover(), /the RPC is behind/)
  assert.deepEqual([late.did(), next.sets.recorded], [[], 102])
})

test('a witness that cannot be spent does not keep Taira from those of others', async () => {
  // Both halves of the handover spend it, and each says that it failed.
  for (const hand of [service => service.handover(), async service => service.offer(await service.relayer.epochInfo())]) {
    const w = world({ known: 100, recording: () => [], slot: 100 * SLOTS + 10 }), service = w.open()
    await service.validators()
    await service.handover()
    w.time += HOUR
    Object.assign(w, { stuck: true, others: 100 * SLOTS + 700, slot: 100 * SLOTS + 40_000 })
    delete w.spends['set 101']
    w.did()
    await assert.rejects(hand(service), /was not included/)
    assert.deepEqual([w.did(), w.known], [['handOver '], 101])
  }
})

test('without a witness of its own from the right epoch it offers those of others', async () => {
  // There is none, or it was spent when the validators that Taira knows had stopped signing.
  for (const spent of [undefined, 101 * SLOTS + 5]) {
    const w = world({ known: 100, recording: () => [], slot: 101 * SLOTS + 10 }), service = w.open()
    w.sets[101] = { records: [], body: be(101, 8) }
    await service.validators()
    await service.handover()
    w.time += HOUR
    if (spent) w.spends['set 101'] = spent
    w.did()
    await assert.rejects(service.handover(), /does not hold the validators/)
    assert.deepEqual(w.did(), ['handOver '])
    assert.match(w.said.join(), /no witness of this relayer proves the validators of epoch 101/)
    w.others = 100 * SLOTS + 700
    await service.handover()
    assert.equal(w.known, 101)
  }
})

test('a clock that jumped and was set right stops nothing for longer than it has to', async () => {
  const w = world({ known: 100, recording: () => [], burns: [burn(7, 5_000)], refuse: true }), service = w.open(), right = w.time
  w.messages.set(1, message(1, w.time + 900 * DAY))
  w.time += 400 * DAY
  await service.validators()
  await service.handover()
  await service.inbound()
  await service.outbound()
  w.time = right
  w.refuse = false
  w.did()
  const next = w.open()
  await next.validators()
  await next.inbound()
  await next.outbound()
  assert.deepEqual(w.did(), ['keys', 'witness 07', 'claim locator false', 'mint 01'])
  await next.handover()
  w.time += HOUR
  await next.handover()
  assert.equal(w.did().at(-1), 'handOver set 101')
})

test('pages of Taira that lead nowhere end', async () => {
  const w = world(), service = w.open()
  w.pages = path => ({ records: [], next_outbound_nonce: 9, next_from_nonce: Number(/from_nonce=(\d+)/.exec(path)[1]) })
  await assert.rejects(service.outbound(), /names nonce 0 as the next page after 0/)
  w.pages = path => ({ records: [], next_outbound_nonce: 9, next_from_nonce: /from_nonce=0/.test(path) ? 5 : null })
  await service.outbound()
  assert.equal(service.state.outbound.from, '9')
})

test('every task goes on at its own pace, and one that fails more slowly', async () => {
  const w = world({ silent: true, recording: () => [] }), service = w.open(), pauses = {}
  let rounds = 0
  service.inbound = async () => {}
  service.validators = async () => { throw Error('fetch failed') }
  service.pause = async ms => { (pauses[ms] ??= 0); pauses[ms]++; if (++rounds === 24) service.stop() }
  await service.run({ validators: 60, inbound: 20 })
  assert.deepEqual(Object.entries(pauses).map(([ms, count]) => [Number(ms), count]), [[20_000, 12], [120_000, 1], [240_000, 1], [480_000, 1], [600_000, 9]])
  const status = JSON.parse(readFileSync(join(w.directory, 'status.json')))
  assert.deepEqual([status.tasks.validators.error, status.tasks.inbound.error], ['fetch failed', null])
  for (const name of readdirSync(w.directory)) assert.equal(statSync(join(w.directory, name)).mode & 0o077, 0, `${name} is for the relayer only`)
})

// --- The command of Taira --------------------------------------------------------------------------

test('the last state in the output of the command counts', async () => {
  const directory = folder(), iroha = join(directory, 'iroha'), node = createServer((_, response) => response.end('{"blocks":5}'))
  await new Promise(done => node.listen(0, '127.0.0.1', done))
  writeFileSync(iroha, '#!/bin/sh\necho "$*" >> runs\ncase "$*" in *export-cut*) all="$*"; out=${all#*--output }; echo cut > "${out%% *}"; echo \'{"at_height":5}\';; *) cat cut-* >> used; cat output;; esac\n')
  chmodSync(iroha, 0o755)
  const taira = new Taira({ iroha, config: 'payer', exporter: 'reader', genesis: { genesis_hash: 'ab' }, torii: `http://127.0.0.1:${node.address().port}`, directory, network: 'solana-testnet' })
  after(() => node.close())
  const states = (...names) => names.map(state => `SCCP flow 1\n{\n  "transaction": "00",\n  "state": "${state}"\n}\n`).join('')
  const runs = () => { const text = readFileSync(join(directory, 'runs'), 'utf8'); rmSync(join(directory, 'runs')); return text.trim().split('\n') }
  for (const [output, expected] of [
    [states('confirmed'), 'confirmed'], [states('superseded'), 'confirmed'], [states('failed'), 'failed'], [states('awaiting_reconciliation'), 'waiting'],
    [states('confirmed', 'awaiting_reconciliation'), 'waiting'], [states('confirmed', 'failed'), 'failed'], ['', 'waiting'],
    [states('failed') + '{"direction": "outbound", "detail": {"state": {"state": "recorded"}}}', 'failed'],
  ]) {
    writeFileSync(join(directory, 'output'), output)
    assert.equal(await taira.claim('L', false), expected, output)
  }
  assert.match(runs().at(-1), /^--config payer --fee-payer authority sccp claim --genesis-hash ab --at-height 5 --world-snapshot \S+ --network solana-testnet --tx-hash L$/)
  taira.tlsRoot = '/node.der'
  writeFileSync(join(directory, 'output'), states('confirmed'))
  await taira.settle('M', false)
  assert.match(runs()[0], /^--config reader .* export-cut .* --observed-height 5 --output \S+ --tls-root \/node.der$/)
  // Noted keys are named only when there are some, and only where a proof is built.
  writeFileSync(join(directory, NOTED_KEYS), '[]')
  await taira.claim('L', true)
  assert.match(runs().at(-1), /--tx-hash L --retry$/)
  writeFileSync(join(directory, NOTED_KEYS), '[{"epoch":1,"notes":[]}]')
  await taira.claim('L', false)
  await taira.refund('M', 'L', true)
  await taira.refund('M', null, true)
  await taira.settle('M', false)
  await taira.handOver('L')
  const file = join(directory, NOTED_KEYS), commands = runs().filter(line => !line.includes('export-cut'))
  assert.deepEqual(commands.map(line => line.includes(`--solana-noted-keys ${file}`)), [true, true, false, false, true])
  assert.deepEqual(commands.map(line => line.endsWith('--retry')), [false, true, true, false, false])
  assert.match(readFileSync(join(directory, 'used'), 'utf8'), /^(cut\n){12,}$/, 'each command had its cut')
  assert(!readdirSync(directory).some(name => name.startsWith('cut-')))
  writeFileSync(join(directory, 'output'), JSON.stringify({ items: [{ asset: 'other', quantity: '7' }, { asset: XOR, quantity: '1.5' }, { asset: XOR, quantity: '2' }] }))
  assert.equal(await taira.held(), 3.5)
  assert.match(runs().at(-1), /^--config payer --fee-payer authority ledger asset list --all$/)
  await taira.handOver(null)
  assert.match(runs().at(-1), /light-client advance --network solana-testnet --solana-noted-keys/)
  // What a killed process left goes away at the next start, and nothing else does.
  for (const name of ['cut-77-1.nrt', 'cut-77-2.nrt.partial', 'cut-notes.txt']) writeFileSync(join(directory, name), '')
  taira.tidy()
  assert.deepEqual(readdirSync(directory).filter(name => name.startsWith('cut-')), ['cut-notes.txt'])
})

test('a cut that the bridge has passed is replaced at once, but not for ever', async () => {
  const directory = folder(), iroha = join(directory, 'iroha'), node = createServer((_, response) => response.end('{"blocks":5}'))
  await new Promise(done => node.listen(0, '127.0.0.1', done))
  after(() => node.close())
  // Every run takes one line of `answers`. A line that does not start with { is an error.
  writeFileSync(iroha, `#!/bin/sh\ncase "$*" in *export-cut*) echo cut >> runs; all="$*"; out=\${all#*--output }; echo cut > "\${out%% *}"; echo '{"at_height":5}'; exit;; esac
echo "$*" >> runs; line=$(head -1 answers); sed 1d answers > rest; mv rest answers; case "$line" in {*) echo "$line";; *) echo "$line" >&2; exit 1;; esac\n`)
  chmodSync(iroha, 0o755)
  const taira = new Taira({ iroha, config: 'payer', torii: `http://127.0.0.1:${node.address().port}`, directory, network: 'solana-testnet' })
  const claim = async (retry, ...answers) => {
    writeFileSync(join(directory, 'answers'), answers.join('\n') + '\n')
    const outcome = await taira.claim('L', retry).catch(error => error.message), runs = readFileSync(join(directory, 'runs'), 'utf8').trim().split('\n')
    rmSync(join(directory, 'runs'))
    return [outcome, runs.filter(line => line === 'cut').length, runs.filter(line => line !== 'cut')]
  }
  const [outcome, cuts, commands] = await claim(true, PASSED, PASSED, '{"state": "confirmed"}')
  assert.deepEqual([outcome, cuts, commands.length], ['confirmed', 3, 3], 'every run has a newer cut')
  assert(commands.every(line => line.endsWith('--retry')))
  const [error, all] = await claim(false, ...Array(9).fill(PASSED))
  assert.match(error, /export a newer cut/)
  assert.equal(all, 6, 'then the pause of the job follows')
  assert.deepEqual((await claim(false, 'no proof of the burn yet', PASSED)).slice(0, 2), ['iroha sccp claim: no proof of the burn yet', 1], 'another error is no reason to hurry')
  assert.equal((await claim(false, `the transaction was sent, but its outcome could not be read: ${PASSED}`, PASSED))[1], 1, 'nor is one after a transaction')
  const long = `the transaction was sent, but its outcome could not be read: ${'x'.repeat(700)} ${PASSED}`
  const [cut, once] = await claim(false, long, PASSED)
  assert(!cut.includes('was sent') && once === 1, 'also if the log no longer shows it')
  taira.stopped = true
  assert.equal((await claim(false, PASSED, PASSED))[1], 1, 'a relayer that has to stop starts no other run')
  // The command really says so.
  const source = readFileSync(new URL('../../../../crates/iroha_cli/src/sccp/origin.rs', import.meta.url), 'utf8').replace(/\\\n\s*/g, '')
  assert(source.includes(`"${PASSED}"`), 'the text of CutPassed')
  assert(!readdirSync(directory).some(name => name.startsWith('cut-')))
})

test('a proof that Taira cannot read for a moment is asked for again, but never after a transaction', async () => {
  const directory = folder(), iroha = join(directory, 'iroha'), runs = join(directory, 'runs')
  // Every run takes one line of `answers`. A line that does not start with { is an error.
  writeFileSync(iroha, `#!/bin/sh\necho "$*" >> runs; line=$(head -1 answers); sed 1d answers > rest; mv rest answers; case "$line" in {*) echo "$line";; *) echo "$line" >&2; exit 1;; esac\n`)
  chmodSync(iroha, 0o755)
  const taira = new Taira({ iroha, config: 'payer', directory, network: 'solana-testnet', pauses: [1, 1, 1] })
  const claim = async (...answers) => {
    writeFileSync(join(directory, 'answers'), answers.join('\n') + '\n')
    const outcome = await taira.output('payer', 'claim', '--tx-hash', 'L').then(({ stdout }) => stdout.trim(), error => error.message), ran = readFileSync(runs, 'utf8').trim().split('\n')
    rmSync(runs)
    assert.equal(new Set(ran).size, 1, 'the same command each time')
    return [outcome, ran.length]
  }
  const unread = 'sumeragi.finality_proof.read response decoding failed: sumeragi.finality_proof.read; status: 500 Internal Server Error; response body: internal_server_error: Torii could not complete the request.'
  const fine = '{"state": "confirmed"}'
  assert.deepEqual(await claim(unread, unread, fine), [fine, 3])
  const [error, all] = await claim(...Array(9).fill(unread))
  assert.match(error, /status: 500/)
  assert.equal(all, 4, 'then the pause of the job follows')
  for (const other of [
    `the transaction was sent, but its outcome could not be read: ${unread}`, `the transaction was sent, but its outcome could not be read: ${'x'.repeat(700)} ${unread}`,
    unread.replace('500 Internal Server Error', '503 Service Unavailable'), unread.replaceAll('sumeragi.finality_proof.read', 'transaction.submit'), 'no proof of the burn yet',
  ]) assert.equal((await claim(other, fine))[1], 1, other)
  taira.stopped = true
  assert.equal((await claim(unread, fine))[1], 1, 'a relayer that has to stop starts no other run')
  // The command really says so.
  const client = path => readFileSync(new URL(`../../../../crates/iroha/src/${path}`, import.meta.url), 'utf8')
  assert.ok(client('client/sumeragi_finality.rs').includes('"sumeragi.finality_proof.read"'))
  assert.ok(client('client.rs').includes('"{msg}; status: {status}{reject_suffix}{route_suffix}; response body: {body}"'))
  const sent = readFileSync(new URL('../../../../crates/iroha_cli/src/sccp/flows.rs', import.meta.url), 'utf8')
  assert.ok(sent.includes('"the transaction was sent, but its outcome could not be read;'))
})

test('a command that takes too long is ended, and the log says so', async () => {
  const directory = folder(), iroha = join(directory, 'iroha')
  writeFileSync(iroha, '#!/bin/sh\necho reading the blocks >&2\nexec sleep 60\n')
  chmodSync(iroha, 0o755)
  const taira = new Taira({ iroha, config: 'payer', torii: 'http://127.0.0.1:9', directory, network: 'solana-testnet', patience: 3_000 }), began = Date.now()
  await assert.rejects(taira.handOver('L'), /light-client: ended after 0.05 minutes without a result. reading the blocks/)
  assert(Date.now() - began < 40_000)
})

test('no key gets from a client file into a log', async () => {
  const directory = folder(), iroha = join(directory, 'iroha')
  writeFileSync(iroha, `#!/bin/sh\nprintf 'bad file\\n  |\\n4 | private_key = "8026%0700d"\\n  | ^^^ too long\\n' 5 >&2\nexit 1\n`)
  chmodSync(iroha, 0o755)
  const taira = new Taira({ iroha, config: 'payer', torii: 'http://127.0.0.1:9', directory, network: 'solana-testnet' })
  await assert.rejects(taira.handOver('L'), error => /a line with a key/.test(error.message) && /too long/.test(error.message) && !/8026|000005/.test(error.message))
})

// --- The library -----------------------------------------------------------------------------------

/** An RPC that answers `answers[method](...params)`. */
async function node(answers) {
  const server = createServer(async (request, response) => {
    let text = ''
    for await (const part of request) text += part
    const { id, method, params } = JSON.parse(text)
    try { response.end(JSON.stringify({ jsonrpc: '2.0', id, result: answers[method](...params) })) } catch (error) {
      if (error.status) response.writeHead(error.status, error.headers).end()
      else response.end(JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32000, message: error.message } }))
    }
  })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  after(() => { server.closeAllConnections(); server.close() })
  return `http://127.0.0.1:${server.address().port}`
}
const VOTE = 'Vote111111111111111111111111111111111111111', OTHER = String(vote(200)), LOOKED_UP = String(vote(201))
const le = value => { const bytes = Buffer.alloc(4); bytes.writeUInt32LE(value); return bytes }
const fill = (length, byte) => Buffer.alloc(length, byte), base58Of = bytes => {
  let value = BigInt('0x0' + bytes.toString('hex')), text = ''
  for (; value; value /= 58n) text = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'[value % 58n] + text
  return '1'.repeat(bytes.findIndex(byte => byte) < 0 ? bytes.length : bytes.findIndex(byte => byte)) + text
}
/** Every instruction that gives an account a node or a key, as the vote program reads it. */
const orders = {
  initialize: node => Buffer.concat([le(0), fill(32, node), fill(64, 9), fill(1, 0)]),
  authorize: key => Buffer.concat([le(1), fill(32, 9), le(2), fill(48, key), fill(96, key + 1)]),
  identity: () => le(4),
  checked: key => Buffer.concat([le(7), le(2), fill(48, key), fill(96, key + 1)]),
  withSeed: key => Buffer.concat([le(10), le(2), fill(48, key), fill(96, key + 1), fill(32, 8), le(1), fill(4, 0), fill(1, 65), fill(32, 9)]),
  checkedWithSeed: key => Buffer.concat([le(11), le(2), fill(48, key), fill(96, key + 1), fill(32, 8), le(0), fill(4, 0)]),
  initializeV2: (node, key) => Buffer.concat([le(16), fill(32, node), fill(32, 9), fill(48, key), fill(96, key + 1), fill(32, 9), fill(2, 0)]),
}

test('the vote program changes a node or a key with these instructions only', () => {
  const key = byte => ({ key: fill(48, byte).toString('hex'), possession: fill(96, byte + 1).toString('hex') }), node = byte => ({ node: fill(32, byte).toString('hex') })
  const change = data => { assert.deepEqual(base58(base58Of(data)), data); return voteChange(data, i => fill(32, 40 + i)) }
  assert.deepEqual(change(orders.initialize(3)), { ...node(3), key: '0'.repeat(96) })
  for (const name of ['authorize', 'checked', 'withSeed', 'checkedWithSeed']) assert.deepEqual(change(orders[name](5)), key(5), name)
  assert.deepEqual(change(orders.identity()), node(41))
  assert.deepEqual(change(orders.initializeV2(3, 5)), { ...node(3), ...key(5) })
  // A new voter or withdrawer without a key, a vote, a withdrawal and nothing at all.
  for (const data of [Buffer.concat([le(1), fill(32, 9), le(0)]), Buffer.concat([le(1), fill(32, 9), le(1)]), Buffer.concat([le(7), le(0)]), le(14), Buffer.concat([le(3), fill(8, 1)]), Buffer.alloc(0)]) {
    assert.equal(change(data), null)
  }
  assert.throws(() => base58('0OIl'), /base58/)
})

/** Blocks of a cluster. A transaction is `[account, data, options]`. */
const blocksOf = blocks => {
  const slots = Object.keys(blocks).map(Number)
  return {
    getBlocks: (from, to) => slots.filter(slot => slot >= from && slot <= to),
    getBlock: slot => ({
      parentSlot: slots[slots.indexOf(slot) - 1] ?? 900,
      transactions: blocks[slot].map(([account, data, { failed, inner, other } = {}]) => {
        const instruction = { programIdIndex: 1, accounts: [0, 3], data: base58Of(data) }
        return {
          meta: { err: failed ? {} : null, loadedAddresses: { writable: [LOOKED_UP], readonly: [] }, innerInstructions: inner ? [{ index: 0, instructions: [instruction] }] : [] },
          transaction: { message: { accountKeys: [String(vote(account)), VOTE, OTHER], instructions: [other || inner ? { ...instruction, programIdIndex: 2, data: '1' } : instruction] } },
        }
      }),
    }),
  }
}
const client = async answers => new Relayer({ web3, signer: { publicKey: 'me' }, connection: { rpcEndpoint: await node(answers), getAccountInfo: async () => ({ owner: vote(1), data: Buffer.concat([le(2), fill(189, 77)]) }) } })

test('the keys at the start of an epoch are a reading and every change since then', async () => {
  const w = {
    990: [[1, orders.authorize(10)]], // The reading has it already.
    1000: [[2, orders.authorize(20)], [3, orders.authorize(30), { failed: true }], [4, orders.identity()]],
    1003: [[2, orders.checked(21), { inner: true }], [5, orders.withSeed(50)], [6, orders.withSeed(60)], [7, orders.initializeV2(7, 70)], [8, orders.initialize(8)]],
    1004: [[9, orders.authorize(90), { other: true }]],
    1010: [[1, orders.authorize(11)], [2, orders.authorize(22)]], // The first block of the epoch.
    1070: [],
  }
  const relayer = await client(blocksOf(w)), before = { slot: 1000, keys: reading([[1, 1, 10], [2, 2, 2], [3, 3, 3], [4, 4, 4], [8, 8, 8], [9, 9, 9]]), nodes: { [vote(5)]: fill(32, 5).toString('hex') } }
  const { keys, proofs } = await relayer.keysBefore(1005, before)
  // Account 8 was closed and opened again without a key. Nobody read the node of 6 before.
  assert.deepEqual(keys, reading([[1, 1, 10], [2, 2, 21], [3, 3, 3], [4, 201, 4], [5, 5, 50], [6, 77, 60], [7, 7, 70], [9, 9, 9]]))
  assert.deepEqual(Object.keys(proofs).toSorted(), [1, 2, 5, 6, 7].map(n => String(vote(n))).toSorted())
  assert.equal(proofs[vote(2)], fill(96, 22).toString('hex'))
  assert.equal(before.keys[vote(2)], reading([[2, 2, 2]])[vote(2)], 'the reading stays as it was')
  // A proof is found in the blocks, however many transactions came later.
  assert.deepEqual(await relayer.proofsIn(1000, 1003, { [vote(2)]: fill(48, 20).toString('hex') }), { [vote(2)]: fill(96, 21).toString('hex') })
  assert.deepEqual(await relayer.proofsIn(1000, 1003, { [vote(2)]: fill(48, 99).toString('hex') }), {})
  assert((await relayer.keysBefore(1005, before)).touched.includes(String(vote(8))), 'also one that has no key any more')
  // What is found stays, also if the RPC does not serve a later block.
  const served = blocksOf(w), found = {}, broken = await client({ ...served, getBlocks: (from, to) => served.getBlocks(from, to).filter(slot => slot !== 1004) })
  await assert.rejects(broken.proofsIn(1000, 1003, { [vote(2)]: fill(48, 20).toString('hex'), [vote(3)]: 'no' }, found), /does not list the block of slot 1004/)
  assert.deepEqual(Object.keys(found), [String(vote(2))])
})

test('a block that the RPC leaves out is noticed', async () => {
  const all = blocksOf({ 1000: [], 1001: [], 1002: [], 1010: [] }), before = { slot: 1000, keys: {}, nodes: {} }
  assert.deepEqual((await (await client(all)).keysBefore(1005, before)).keys, {})
  const without = slot => ({ ...all, getBlocks: (from, to) => all.getBlocks(from, to).filter(other => other !== slot) })
  for (const slot of [1000, 1001, 1002]) {
    await assert.rejects((await client(without(slot))).keysBefore(1005, before), RegExp(`does not list the block of slot ${slot}`))
  }
  await assert.rejects((await client(without(1010))).keysBefore(1005, before), /no block after slot 1005/)
  // One that is refused for a while is read again.
  let refusals = 9
  const busy = await client({ ...all, getBlock: slot => { if (slot === 1001 && refusals-- > 7) throw Object.assign(Error(), { status: 429, headers: { 'retry-after': '1' } }); return all.getBlock(slot) } }), began = Date.now()
  assert.deepEqual((await busy.keysBefore(1005, before)).keys, {})
  assert(Date.now() - began >= 2_000, 'it waits as long as the RPC says')
})

/** The recording half of the program, with the stake of each account, and an RPC that lists some of them. */
function recorder({ stakes, listed, gone = [], known = [] }) {
  const w = { sent: [], spent: [], epoch: 9, lose: () => false }, sets = {}, sorted = Object.keys(stakes).map(Number)
  const order = votes => votes.map(address => address.toBuffer()[0])
  const relayer = Object.assign(Object.create(Relayer.prototype), {
    web3, me: 'me', log: () => {}, seen: { epoch: 0 }, witness: async (id, epoch) => { w.spent.push(epoch); return 'locator' },
    connection: {
      getEpochInfo: async () => ({ epoch: w.behind-- > 0 ? w.epoch - 1 : w.epoch }),
      getMultipleAccountsInfo: async part => part.map(address => gone.includes(order([address])[0]) ? null : { owner: VOTE }),
    },
    b: { appendSet: (me, epoch, votes, restart) => ({ epoch, votes: order(votes), restart }), finishSet: () => ({}), setAccount: (me, epoch) => epoch, setEventId: body => body },
    listedVotes: async all => (all ? [...listed, ...known] : listed).map(n => String(vote(n))),
    voteKeys: async () => ({ keys: {} }),
    recordedSet: async epoch => sets[epoch]?.recorded ? { records: sets[epoch].records, body: 'body' } : null,
    account: async epoch => {
      if (!sets[epoch]) return null
      const { records } = sets[epoch], roster = Buffer.concat([be(epoch, 8), records.at(-1)?.subarray(0, 32) ?? Buffer.alloc(32), setBody(keccak, epoch, records).subarray(8)])
      return { data: Buffer.concat([Buffer.from('SCCPset1'), Buffer.alloc(32), roster, Buffer.alloc(1), ...records]) }
    },
    send: async (name, { epoch, votes, restart }) => {
      if (w.lose(votes)) throw Object.assign(Error('lost'), { code: 'Expired' })
      if (!votes) {
        if (sets[10].records.length !== sorted.length) throw Object.assign(Error('incomplete'), { code: 'IncompleteSet' })
        sets[10].recorded = true
        return
      }
      if (restart) sets[epoch] = { records: [] }
      w.sent.push(votes)
      for (const n of votes) if (stakes[n]) {
        assert(!sets[epoch].records.length || sets[epoch].records.at(-1)[0] < n, 'ascending')
        sets[epoch].records.push(record(n, n, n))
      }
    },
  })
  return Object.assign(w, { relayer, sets })
}
const upTo = n => Array.from({ length: n }, (_, i) => i + 1)

test('a lost transaction does not start a record again', async () => {
  const w = recorder({ stakes: Object.fromEntries(upTo(100).map(n => [n, 1])), listed: upTo(100) }), lost = []
  w.lose = votes => { const again = votes && votes[0] % 2 && !lost.includes(votes[0]); if (again) lost.push(votes[0]); return again }
  assert.deepEqual((await w.relayer.recordSet()).validators, 100)
  assert.deepEqual([lost, w.sent.flat()], [[1, 25, 49, 73, 97], upTo(100)], 'every account once')
  // Another process goes on as well.
  const other = recorder({ stakes: Object.fromEntries(upTo(60).map(n => [n, 1])), listed: upTo(60) })
  other.lose = votes => votes?.[0] === 49
  await assert.rejects(other.relayer.recordSet(), { code: 'Expired' })
  other.lose = () => false
  await other.relayer.recordSet()
  assert.deepEqual(other.sent.flat(), upTo(60))
})

test('accounts without stake do not make a record longer, and closed ones are found', async () => {
  const known = upTo(200).filter(n => n > 9), stakes = { 1: 1, 2: 1, 3: 1 }
  const plain = recorder({ stakes, listed: [1, 2, 3], known })
  await plain.relayer.recordSet(known.map(n => String(vote(n))))
  assert.deepEqual(plain.sent, [[1, 2, 3]])
  const closed = recorder({ stakes, listed: [1, 3], known, gone: [2, 5] })
  await closed.relayer.recordSet([2, 5, ...known].map(n => String(vote(n))))
  assert.deepEqual(closed.sent, [[1, 3], [1, 2, 3, 5]])
  const hidden = recorder({ stakes, listed: [1, 3], known })
  await hidden.relayer.recordSet([String(vote(2))])
  assert.deepEqual(hidden.sent.flat().length, 2 + 2 + 3 + known.length)
  // One that nobody noted is looked for last, once, and only if stake is still missing.
  const asked = [], search = found => async epoch => { asked.push(epoch); return found.map(n => String(vote(n))) }
  const vanished = recorder({ stakes, listed: [1, 3], known, gone: [2] })
  await vanished.relayer.recordSet([], search([2]))
  assert.deepEqual([asked.splice(0), vanished.sent.flat().includes(2)], [[10], true])
  // That last list has everything that the ones before it had.
  await recorder({ stakes, listed: [1], known: [3], gone: [2] }).relayer.recordSet([], search([2]))
  asked.splice(0)
  await recorder({ stakes, listed: [1, 2, 3] }).relayer.recordSet([], search([]))
  assert.deepEqual(asked, [])
  await assert.rejects(recorder({ stakes, listed: [1, 3] }).relayer.recordSet([], search([5])), { code: 'IncompleteSet' })
  const blind = async () => { throw Error('no keys were read') }
  await assert.rejects(recorder({ stakes, listed: [1, 3] }).relayer.recordSet([], blind), /2 of 2 accounts hold stake.*Name the missing vote accounts\. no keys were read/)
  const missing = recorder({ stakes, listed: [1, 3] })
  await assert.rejects(missing.relayer.recordSet(), error => error.code === 'IncompleteSet' && /2 of 2 accounts hold stake/.test(error.message))
})

test('what an interrupted run left in a buffer is written over and closed by the next one', async () => {
  const me = web3.Keypair.generate(), b = bridge(web3, keccak, vote(3), Buffer.alloc(133)), sent = []
  const relayer = Object.assign(new Relayer({ web3, keccak, connection: null, signer: me, b }), { send: async (name, { keys }) => { sent.push([name, String(keys[1].pubkey)]) } })
  const bytes = fill => Buffer.alloc(1_000, fill), killed = new Relayer({ web3, keccak, connection: null, signer: me, b })
  killed.send = async (name, { keys }) => { sent.push([name, String(keys[1].pubkey)]); if (/bytes 900/.test(name)) return new Promise(() => {}) }
  killed.staged('proof', bytes(1), async () => {})
  await new Promise(done => setTimeout(done, 20))
  await relayer.staged('proof', bytes(2), async ({ buffer }) => { sent.push(['use', String(buffer)]) })
  assert.deepEqual(sent.map(([name]) => name), ['proof, bytes 0 on', 'proof, bytes 900 on', 'proof, bytes 0 on', 'proof, bytes 900 on', 'use', 'proof, close'])
  assert.equal(new Set(sent.map(([, address]) => address)).size, 1)
})

test('it pays for no committee but that of the bridge', async () => {
  const sent = [], relayer = Object.assign(Object.create(Relayer.prototype), {
    me: 'me', b: { committee: root => root.toString('hex'), registerCommittee: (me, root) => root }, exists: async () => false,
    state: async () => ({ root: '11'.repeat(32), generation: 4n }), send: async (name, root) => { sent.push(root.toString('hex')) },
  })
  await assert.rejects(relayer.register({ root: Buffer.alloc(32, 0x22), keys: Buffer.alloc(192) }), { code: 'CommitteeNotAccepted' })
  await relayer.register({ root: Buffer.alloc(32, 0x11), keys: Buffer.alloc(192) })
  assert.deepEqual(sent, ['11'.repeat(32)])
})

test('money on an address makes no account', async () => {
  const { Keypair, PublicKey, SystemProgram } = web3, me = Keypair.generate(), program = Keypair.generate().publicKey, accounts = {}
  const relayer = new Relayer({ web3, signer: me, b: { event: event => event }, connection: { getAccountInfo: async (address, commitment) => accounts[`${address} ${commitment}`] ?? null } })
  const at = (owner, data = Buffer.alloc(0)) => ({ owner, data, lamports: 7 })
  accounts['a confirmed'] = at(SystemProgram.programId)
  assert.deepEqual([await relayer.exists('a'), await relayer.recorded('a'), await relayer.nonce('a')], [false, null, null])
  accounts['a confirmed'] = at(program)
  assert.deepEqual([await relayer.exists('a'), await relayer.recorded('a'), await relayer.nonce('a')], [true, 'confirmed', null])
  accounts['a finalized'] = at(program)
  assert.equal(await relayer.recorded('a'), 'finalized')
  const nonce = authority => { const data = Buffer.alloc(80); data.writeUInt32LE(1, 0); data.writeUInt32LE(1, 4); authority.toBuffer().copy(data, 8); data.fill(9, 40, 72); return data }
  accounts['w confirmed'] = at(SystemProgram.programId, nonce(me.publicKey))
  assert.deepEqual(await relayer.nonce('w'), { nonce: String(new PublicKey(Buffer.alloc(32, 9))), lamports: 7 })
  accounts['w confirmed'] = at(SystemProgram.programId, nonce(program))
  assert.equal(await relayer.nonce('w'), null)
})

test('a change of Solana that nobody has looked at is noticed', async () => {
  const feature = (n, active) => ({ pubkey: String(vote(n)), account: { data: [Buffer.from([active ? 1 : 0, 0, 0, 0, 0, 0, 0, 0, 0]).toString('base64'), 'base64'] } })
  const list = { genesis: 'G', looked_at: '2026-12-31', versions_read: ['4.5.2'], unread_limit: 0.4, pending: { [vote(2)]: 'in no release' }, gates: [1, 2].map(n => String(vote(n))) }
  const good = { genesis: 'G', features: [feature(1, true), feature(2, false)], age: 5, versions: ['4.5.2', '6.0.0'], stakes: [6, 3], busy: 0 }, state = {}, directory = folder(), file = join(directory, 'known.json'), looked = join(directory, 'looked')
  const rpc = await node({
    getGenesisHash: () => { if (state.busy-- > 0) throw Object.assign(Error('busy'), { status: 429 }); return state.genesis }, getSlot: () => 7, getBlockTime: slot => slot === 7 ? Date.now() / 1000 - state.age : null, getProgramAccounts: () => state.features,
    getClusterNodes: () => state.versions.map((version, i) => ({ pubkey: 'ab'[i], version })),
    getVoteAccounts: () => ({ current: state.stakes.slice(0, 1).map(activatedStake => ({ nodePubkey: 'a', activatedStake })), delinquent: state.stakes.slice(1).map(activatedStake => ({ nodePubkey: 'b', activatedStake })) }),
  })
  const watch = (change = {}, known = {}, url = rpc) => {
    Object.assign(state, good, change)
    writeFileSync(file, JSON.stringify({ ...list, ...known }))
    return new Promise(done => execFile(process.execPath, [new URL('../scripts/watch-gates.mjs', import.meta.url).pathname, file, url], { env: { ...process.env, WATCH_PAUSE_MS: '1', STATE_DIRECTORY: directory } }, (error, out, err) => done(`${error?.code ?? 0} ${out}${err}`)))
  }
  assert.match(await watch(), /^0 .*2 features, 33.3 % of the stake on unread versions \(6.0.0 33.3 %\)/)
  for (const [change, known, expected] of [
    [{ features: [...good.features, feature(3, false)] }, {}, `21 .*new feature ${vote(3)}, active from the next epoch.*pause the route and freeze the light client at once`],
    [{ features: [...good.features, feature(3, true)] }, {}, `21 .*new feature ${vote(3)}, ACTIVE ALREADY`],
    [{ features: [feature(1, true), feature(2, true)] }, {}, '21 .*is active now.*in no release'],
    [{}, { pending: {} }, `21 .*feature ${vote(2)} is not active, and the list does not say`],
    [{ stakes: [6, 5] }, {}, '22 .*45.5 % of the stake runs versions whose vote program nobody has read: 6.0.0'],
    [{ versions: ['4.5.20', '4.5.2'] }, {}, '22 .*66.7 % .*nobody has read: 4.5.20'],
    [{ versions: ['4.5.20', '4.5.2'], features: [...good.features, feature(3, false)] }, {}, '21 .*new feature .*66.7 % '],
    [{ versions: [null, '4.5.2'] }, {}, '22 .*66.7 % .*nobody has read: unknown'],
    [{ versions: [] }, {}, '22 .*100.0 % .*nobody has read: unknown'],
    // A public RPC refuses a call now and then.
    [{ busy: 3 }, {}, '0 '],
    // Not to know is no good news.
    [{ busy: 4 }, {}, '23 .*nobody knows'],
    [{ features: [feature(1, true)] }, {}, `23 .*does not show 1 of the 2 known features, for example ${vote(2)}`],
    [{ features: [feature(1, true), feature(1, true)] }, {}, '23 .*does not show 1 of the 2'],
    [{ genesis: 'H' }, {}, '23 .*the cluster is H'],
    [{ age: 3_600 }, {}, '23 .*newest block of the RPC is 60 minutes old'],
    [{ age: NaN }, {}, '23 .*newest block'],
    [{ stakes: [] }, {}, '23 .*shows no stake'],
    [{ stakes: [undefined, 3] }, {}, '23 .*shows no stake'],
    [{}, { unread_limit: undefined }, '23 .*is incomplete'],
    [{}, { versions_read: '4.5.2' }, '23 .*is incomplete'],
    [{}, { gates: [] }, '23 .*is incomplete'],
  ]) {
    writeFileSync(looked, '0')
    assert.match(await watch(change, known), RegExp(`^${expected}`, 's'))
    // Only a look that found out counts as one for the daily sign of life.
    assert.equal(Number(readFileSync(looked, 'utf8')) > 0, !expected.startsWith('23'))
  }
  assert.match(await watch({}, {}, 'http://127.0.0.1:9'), /^23 .*nobody knows/)
  // A full disk does not hide what the look has found.
  rmSync(looked)
  mkdirSync(looked)
  assert.match(await watch({ features: [...good.features, feature(3, false)] }), /^21 .*new feature.*EISDIR/s)
  assert.match(await watch({ stakes: [6, 5] }), /^22 /)
  assert.match(await watch(), /^23 .*EISDIR/s)
  rmSync(looked, { recursive: true })
  // The list of the package is one that the script takes, and it says of each waiting feature why it waits.
  const packed = JSON.parse(readFileSync(new URL('../service/known-gates.json', import.meta.url), 'utf8'))
  assert.equal(new Set(packed.gates).size, packed.gates.length)
  for (const gate of Object.keys(packed.pending)) assert(packed.gates.includes(gate))
})

test('a relayer that stands still, or a part of it that fails, is noticed', async () => {
  const directory = folder(), file = join(directory, 'status.json'), ago = minutes => new Date(Date.now() - minutes * MINUTE).toISOString()
  const watch = (env = { STATE_DIRECTORY: directory }) => new Promise(done => execFile(process.execPath, [new URL('../scripts/watch-relayer.mjs', import.meta.url).pathname, file], { env: { ...process.env, ...env } }, (error, out, err) => done(`${error?.code ?? 0} ${out}${err}`)))
  const names = ['validators', 'boundary', 'handover', 'generations', 'outbound', 'inbound', 'purse'], working = Object.fromEntries(names.map(name => [name, { ok: ago(1), error: null }]))
  const fine = { time: ago(1), tasks: working, missingOnTaira: { epoch: 7, since: ago(100) }, spendable: 5, claims: { today: 3, spent: 1, xor: 50, low: 5, limit: 5, held: null } }, worked = join(directory, 'worked.json')
  assert.match(await watch(), /^1 .*ENOENT/s)
  // Made anew for each look, and never within minutes of a limit, because a busy computer can take that long to start one.
  const looks = () => [
    [{}, /^0 .*the relayer works/], [{ missingOnTaira: null, spendable: null }, /^0 /], [{ time: ago(31) }, /^21 .*written nothing for 3\d minutes\s*$/s], [{ time: undefined }, /^21 .*written nothing/s],
    [{ missingOnTaira: { epoch: 7, since: ago(121) } }, /^21 .*lacks the validators of Solana's epoch 7 for 12\d minutes/s], [{ spendable: 0 }, /^22 .*fee money of the relayer is low/s],
    // A part that fails says nothing about what it could not find out.
    ...['validators', 'handover', 'outbound', 'inbound', 'purse'].flatMap(name => [
      [{ tasks: { ...working, [name]: { ok: ago(110), error: 'busy' } } }, /^0 /], [{ missingOnTaira: null, tasks: { ...working, [name]: { ok: ago(121), error: 'Taira answers 503' } } }, RegExp(`^${/bound|purse/.test(name) ? 22 : 21} WARNING: "${name}" has not worked for 12\\d minutes: Taira answers 503\\s*$`)],
    ]),
    [{ tasks: { ...working, generations: { ok: ago(23 * 60), error: 'busy' } } }, /^0 /], [{ tasks: { ...working, generations: { ok: ago(24 * 60), error: 'busy' } } }, /^22 WARNING: "generations" has/],
    [{ tasks: { ...working, boundary: { error: 'no such block' } } }, /^0 /],
    // A transfer that fails does not make its task fail.
    [{ burns: [{ id: 'aa', tries: 11 }], messages: { 5: { tries: 11, refusals: 40 } } }, /^0 /], [{ burns: [{ id: 'aa', tries: 12, error: 'frozen' }], messages: {} }, /^22 WARNING: 1 transfers fail again and again, for example burn aa: frozen/],
    [{ messages: { 5: { tries: 12, error: 'busy' } } }, /^22 .*for example message 5: busy/],
    // A bridge that is too fast for the proofs is ordinary for a while.
    [{ burns: [{ id: 'aa', passed: Date.now() - 25 * MINUTE }] }, /^0 /], [{ burns: [{ id: 'aa', passed: Date.now() - 31 * MINUTE, error: 'too old' }], messages: { 5: { passed: Date.now() } } }, /^22 WARNING: 1 transfers wait because the bridge changes faster .*for example burn aa for 3\d minutes: too old\s*$/],
    [{ held: { outbound: null, inbound: null } }, /^0 /], [{ held: { outbound: null, inbound: 'the limit of the day is reached' } }, /^22 WARNING: inbound transfers wait: the limit of the day is reached\s*$/],
    [{ claims: { ...fine.claims, xor: 4 } }, /^22 WARNING: the relayer holds only 4 XOR on Taira\s*$/], [{ claims: { ...fine.claims, spent: 3.74 } }, /^0 /],
    [{ claims: { ...fine.claims, spent: 3.75 } }, /^22 WARNING: the relayer has paid 3\.75 of the 5 XOR that it may pay on Taira today\s*$/],
    [{ claims: { ...fine.claims, xor: null }, tasks: { ...working, purse: { ok: ago(5), error: 'no account' } } }, /^22 WARNING: nobody knows the XOR of the relayer on Taira: no account\s*$/],
    // What ends returns comes before what makes somebody wait.
    [{ spendable: 0, missingOnTaira: { epoch: 7, since: ago(3_000) } }, /^21 .*lacks the validators.*fee money/s],
  ]
  for (const at of looks().keys()) {
    const [change, expected] = looks()[at]
    rmSync(worked, { force: true })
    writeFileSync(file, JSON.stringify({ ...fine, ...change }))
    assert.match(await watch(), expected)
  }
  // After a restart the status has no time of the last success. The two hours still count from that one, or from the first look.
  const failing = { ...fine, tasks: { ...working, handover: { error: 'Taira answers 503' } } }
  writeFileSync(file, JSON.stringify(failing))
  writeFileSync(worked, JSON.stringify({ handover: Date.now() - 110 * MINUTE }))
  assert.match(await watch(), /^0 /)
  writeFileSync(worked, JSON.stringify({ handover: Date.now() - 121 * MINUTE }))
  assert.match(await watch(), /^21 WARNING: "handover" has not worked for 12\d minutes: Taira answers 503/)
  for (const nothing of ['', JSON.stringify({ handover: Date.now() + DAY })]) {
    writeFileSync(worked, nothing)
    assert.match(await watch(), /^0 /)
    assert(Math.abs(JSON.parse(readFileSync(worked, 'utf8')).handover - Date.now()) < MINUTE)
  }
  // A full disk does not hide what the look has found.
  rmSync(worked)
  mkdirSync(worked)
  writeFileSync(file, JSON.stringify({ ...fine, spendable: 0 }))
  assert.match(await watch(), /^22 .*fee money.*cannot be noted/s)
  writeFileSync(file, JSON.stringify(fine))
  assert.match(await watch(), /^23 .*cannot be noted/s)
  writeFileSync(file, JSON.stringify(failing))
  assert(Math.abs(Number(readFileSync(join(directory, 'looked'), 'utf8')) - Date.now()) < MINUTE)
  assert.match(await watch({ STATE_DIRECTORY: '' }), /^21 WARNING: "handover" has not worked for as long as the relayer runs/)
})

test('an alarm says the same to everybody, tells no secret and does not repeat itself every ten minutes', async () => {
  const got = [], directory = folder(), file = join(directory, 'address'), hook = createServer(async (request, response) => {
    let body = ''
    for await (const part of request) body += part
    got.push([request.method, request.url, body])
    response.writeHead(got.length === 1 ? 503 : 200).end()
  })
  await new Promise(done => hook.listen(0, '127.0.0.1', done))
  after(() => hook.close())
  const looks = ['gates', 'relayer'].map(name => join(directory, name)), look = (...times) => looks.forEach((path, i) => writeFileSync(path, String(times[i])))
  const alarm = (unit, address = `http://127.0.0.1:${hook.address().port}/topic?key=hidden\n`, status) => {
    writeFileSync(file, address)
    return new Promise(done => execFile(process.execPath, [new URL('../scripts/alarm.mjs', import.meta.url).pathname, unit, file, ...unit === 'daily' ? looks : []], { env: { ...process.env, STATE_DIRECTORY: directory, ...status && { MONITOR_EXIT_STATUS: status } } }, (error, out, err) => done(`${error?.code ?? 0} ${out}${err}`)))
  }
  assert.match(await alarm('sccp-solana-gates'), /^0 sccp-solana-gates was reported/)
  assert.deepEqual([got.length, ...got[1].slice(0, 2)], [2, 'POST', '/topic?key=hidden'], 'it tries again')
  assert.match(got[1][2], /look for changes of Solana reports a problem.*pause the route and freeze the light client first.*journalctl -u sccp-solana-gates/)
  assert.match(await alarm('sccp-solana-gates'), /^0 .*was reported \d+ minutes ago/)
  assert.equal(got.length, 2)
  look(Date.now(), Date.now() - 50 * MINUTE)
  assert.match(await alarm('daily'), /^0 daily was reported/)
  await alarm('daily')
  assert.deepEqual([got.length, /the watch is running/.test(got[3][2])], [4, true])
  writeFileSync(join(directory, 'sccp-solana-gates.last'), String(Date.now() - HOUR - 1))
  assert.match(await alarm('sccp-solana-gates'), /^0 .*was reported/)
  assert.equal(got.length, 5)
  // One kind of problem does not hide another.
  got.splice(0, got.length, [])
  for (const [unit, status, expected] of [
    ['sccp-solana-gates', '23', /changes of Solana does not work/], ['sccp-solana-gates', '22', /much of the stake.*pause the route and freeze the light client first/], ['sccp-solana-gates', '21', /A FEATURE OF SOLANA.*pause the route and freeze the light client first/],
    // Node ends with 1 if the script is broken. Nobody may freeze anything for that.
    ['sccp-solana-gates', '1', /changes of Solana does not work, so nobody knows whether something changes\. Read/], ['sccp-solana-gates', 'TERM', /changes of Solana does not work/],
    ['sccp-solana-relayer-watch', '22', /transfers wait/], ['sccp-solana-relayer-watch', '21', /STANDS STILL.*after 72 hours returns stop/], ['sccp-solana-relayer-watch', '1', /look at the relayer reports a problem or does not work/],
    ['sccp-solana-daily', '1', /a unit reports a problem/], ['test', undefined, /this is a test/],
  ]) {
    assert.match(await alarm(unit, undefined, status), /^0 .* was reported\s*$/)
    assert.match(got.at(-1)[2], expected)
    assert.match(await alarm(unit, undefined, status), /was reported \d+ minutes ago/)
  }
  assert.equal(got.length, 11)
  // A transfer can be stuck for long, and that is said once a day.
  const later = async hours => {
    for (const kind of ['21', '22']) writeFileSync(join(directory, `sccp-solana-relayer-watch-${kind}.last`), String(Date.now() - hours * HOUR - 1))
    const before = got.length
    for (const kind of ['21', '22']) await alarm('sccp-solana-relayer-watch', undefined, kind)
    return got.length - before
  }
  assert.deepEqual([await later(1), await later(23), await later(24)], [1, 1, 2])
  got.splice(11)
  // The daily message says so if nobody watches.
  for (const times of [[Date.now(), Date.now() - 61 * MINUTE], [Date.now() - 61 * MINUTE, Date.now()], [Date.now() + 61 * MINUTE, Date.now()], ['', Date.now()]]) {
    look(...times)
    assert.match(await alarm('daily'), /^0 /)
    assert.match(got.at(-1)[2], /THE WATCH DOES NOT RUN/)
  }
  rmSync(looks[0])
  assert.match(await alarm('daily'), /^1 .*ENOENT/s)
  assert.equal(got.length, 15)
  for (const [address, expected] of [['http://example.com/hidden', /^1 .*begin with https/s], ['hidden', /^1 .*holds no address/s], ['http://127.0.0.1:9/hidden', /^1 .*was not sent: the address answers nothing/s]]) {
    const said = await alarm('other', address)
    assert.match(said, expected)
    assert.doesNotMatch(said, /hidden/)
  }
  assert.match(await alarm('$(x)'), /^1 .*name the unit/s)
})

test('no wait lasts for ever', async () => {
  const me = web3.Keypair.generate(), b = bridge(web3, keccak, vote(3), Buffer.alloc(133)), looks = []
  // A cluster that stands still.
  const still = { sendRawTransaction: async () => 'signature', getSignatureStatuses: async () => ({ value: [null] }), getBlockHeight: async () => 5 }
  const relayer = new Relayer({ web3, keccak, connection: still, signer: me, b, patience: 1 })
  await assert.rejects(relayer.include('mint 1', { serialize: () => Buffer.alloc(1) }, 9), error => /mint 1: not confirmed.*may still be included/.test(error.message) && error.code === undefined)
  // The bridge gets a generation, and the next node of the RPC does not have it yet, or never gets it.
  const zeros = length => '00'.repeat(length), page = [{ certificate: { qc: zeros(116), aggregate_signature: zeros(96), header: zeros(221), committee: [] } }], states = [4n, 4n, 5n]
  const bridged = Object.assign(Object.create(relayer), { state: async () => ({ generation: states.length > 1 ? states.shift() : states[0], untilMs: 7n }), register: async () => {}, rotate: async () => looks.push('rotate') })
  const served = async after => after === 4n ? page : []
  bridged.patience = MINUTE
  const began = Date.now()
  assert.equal((await bridged.sync(served, Buffer.alloc(32))).generation, 5n)
  assert(Date.now() - began >= 1_900, 'it leaves the RPC some time')
  Object.assign(bridged, { patience: 1 })
  states.splice(0, 1, 4n)
  await assert.rejects(bridged.sync(served, Buffer.alloc(32)), /the bridge stays at generation 4, although Taira serves newer ones/)
})

test('an answer that never comes ends the wait', async () => {
  const node = createServer(() => {})
  await new Promise(done => node.listen(0, '127.0.0.1', done))
  await assert.rejects(timed(50)(`http://127.0.0.1:${node.address().port}`), { name: 'TimeoutError' })
  node.closeAllConnections()
  node.close()
  // Taira is never asked without such a limit.
  const { fetch } = globalThis, limits = [], service = new Service({ relayer: { seen: { epoch: 0 } }, torii: 'http://127.0.0.1:9', instance: null, route: {}, taira: {}, directory: folder(), limits: {} })
  globalThis.fetch = async (_, { signal }) => { limits.push(signal instanceof AbortSignal); return Response.json([]) }
  try { await service.read('x'); await service.rotations(1n) } finally { globalThis.fetch = fetch }
  assert.deepEqual(limits, [true, true])
})

test('the start outlasts an outage and ends only at a wrong setting', async () => {
  let failures = 3
  const said = []
  assert.equal(await patiently(async () => { if (failures-- > 0) throw Error('fetch failed'); return 7 }, line => said.push(line), 1), 7)
  assert.deepEqual(said, Array(3).fill('the start waits: fetch failed'))
  // The whole program, with an RPC that is away at first and turns out to be of another cluster.
  let calls = 0
  const rpc = await node({ getGenesisHash: () => { if (++calls < 3) throw Object.assign(Error(), { status: 503 }); return String(vote(9)) } }), directory = folder(), keypair = join(directory, 'keypair.json')
  writeFileSync(keypair, JSON.stringify([...web3.Keypair.generate().secretKey]))
  const settings = { rpc, keypair, program: String(vote(3)), config: Buffer.alloc(133), taira: 'http://127.0.0.1:9', directory, iroha: { path: 'iroha', config: join(directory, 'client.toml'), exporter: join(directory, 'client.toml') } }
  writeFileSync(settings.iroha.config, 'chain = "x"')
  await assert.rejects(run(settings, { web3, keccak_256 }, 1), error => error.code === 'WrongSettings' && /not Solana testnet/.test(error.message))
  assert.equal(calls, 3)
})

test('a client file whose directory nobody can write has to name a journal', async () => {
  const keys = folder(), state = folder(), client = join(keys, 'relayer.toml'), text = `private_key = "secret"\n[sccp]\n`, journal = join(state, 'journal')
  const says = setting => { writeFileSync(client, text + setting); return () => checkJournal(client) }
  const refused = why => error => error.code === 'WrongSettings' && why.test(error.message) && /under \[sccp\]/.test(error.message) && !/secret/.test(error.message)
  for (const setting of ['', 'journal_dir = ""']) assert.equal(says(setting)(), join(keys, 'sccp-journal'))
  assert.equal(says('journal_dir = "deeper"')(), join(keys, 'deeper'))
  const named = `journal_dir = '${journal}' # absolute`
  assert.equal(says(named)(), journal)
  // The command makes only the last directory, and it takes no journal that others may open.
  assert.throws(says(`journal_dir = "${state}/missing/journal"`), refused(/nobody can write/))
  assert.throws(says(`journal_dir = "../${basename(state)}/journal"`), refused(/a path with \.\./))
  writeFileSync(journal, '')
  assert.throws(says(named), refused(/a directory of this user/))
  rmSync(journal)
  mkdirSync(journal)
  chmodSync(journal, 0o755) // mkdir alone follows the umask of whoever runs the tests.
  assert.throws(says(named), refused(/mode 0700/))
  chmodSync(journal, 0o700)
  assert.equal(says(named)(), journal)
  symlinkSync(journal, join(state, 'link'))
  assert.throws(says(`journal_dir = "${state}/link"`), refused(/a directory of this user/))
  for (const setting of [`[a]\nsccp.journal_dir = "${journal}"`, `[a]\nsccp = { journal_dir = "${journal}" }`, `"journal_dir" = "${journal}"`]) assert.throws(says(setting), refused(/line of its own/))
  chmodSync(keys, 0o500) // As systemd hands over credentials.
  after(() => chmodSync(keys, 0o700))
  assert.equal(says(named)(), journal)
  assert.throws(says(`# ${named}`), refused(/nobody can write/))
  // The relayer looks before it does anything else.
  await assert.rejects(run({ directory: state, iroha: { config: client, exporter: client } }, {}, 1), refused(/nobody can write/))
})

test('a client file with a login for a web server ends the relayer before it does anything', async () => {
  const directory = folder(), client = join(directory, 'relayer.toml'), journal = join(directory, 'journal')
  const write = start => writeFileSync(client, `${start}\nchain = "x"\n[account]\nprivate_key_file = "/none"\n[sccp]\njournal_dir = "${journal}"\n`)
  const refused = error => error.code === 'WrongSettings' && error.message.startsWith(`${client} has a section [basic_auth]`) && /web_login and password/.test(error.message) && !/hatter|ilovetea/.test(error.message)
  const login = 'web_login = "mad_hatter"\npassword = "ilovetea"'
  for (const start of [`[basic_auth]\n${login}`, `  [ "basic_auth" ] # of the template\r\n${login}`, 'basic_auth = { web_login = "mad_hatter", password = "ilovetea" }', "'basic_auth'.web_login = \"mad_hatter\""]) {
    write(start)
    assert.throws(() => checkClient(client), refused, start)
    await assert.rejects(run({ directory, iroha: { config: client, exporter: client } }, {}, 1), refused, start)
  }
  // The second file counts as well, and a word of the same name is no section.
  const exporter = join(directory, 'exporter.toml')
  writeFileSync(exporter, `[sccp]\njournal_dir = "${journal}"\n[basic_auth]\n${login}\n`)
  write('# [basic_auth]\nnot_basic_auth = "basic_auth = 1"')
  assert.equal(checkClient(client), journal)
  await assert.rejects(run({ directory, iroha: { config: client, exporter } }, {}, 1), error => error.code === 'WrongSettings' && error.message.startsWith(`${exporter} has a section [basic_auth]`))
})

test('the settings take their paths from systemd and refuse what is missing', () => {
  const example = JSON.parse(readFileSync(new URL('../service/settings.example.json', import.meta.url), 'utf8'))
  const env = { CREDENTIALS_DIRECTORY: '/run/keys', STATE_DIRECTORY: '/var/lib/relayer' }
  const read = change => readSettings(JSON.stringify({ ...example, config: '00'.repeat(133), ...change }), env)
  const { keypair, directory, iroha, config } = read()
  assert.deepEqual([keypair, directory, iroha.config, iroha.exporter, config.length],
    ['/run/keys/solana.json', '/var/lib/relayer', '/run/keys/relayer.toml', '/run/keys/relayer.toml', 133])
  assert.equal(read({ directory: '/srv/$STATE_DIRECTORY' }).directory, '/srv/$STATE_DIRECTORY')
  assert.throws(() => readSettings(JSON.stringify({ ...example, config: '00'.repeat(133) }), {}), /not set/)
  assert.deepEqual(limitsOf(read().limits), { jobsPerDay: 200, reserve: 650_000_000, xorPerDay: 5, lowXor: 5, smallestClaim: 100_000_000 })
  assert.deepEqual(limitsOf(undefined), limitsOf(example.limits), 'the example names the defaults')
  for (const limits of [{ xor_per_day: '400' }, { low_xor: -1 }, { smallest_claim_xor: null }, { jobs_per_day: 'many' }, { reserve_sol: [] }]) assert.throws(() => read({ limits }), RegExp(`limits.${Object.keys(limits)[0]} is a number`))
  for (const name of ['rpc', 'keypair', 'program', 'taira', 'directory', 'iroha']) assert.throws(() => read({ [name]: undefined }), RegExp(`need ${name}`))
  assert.throws(() => read({ config: '00' }), /133 bytes/)
})
