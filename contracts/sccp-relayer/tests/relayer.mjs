// The decisions of the relayer of the bridges to TON and Ethereum Sepolia, without a network: a stand-in for the `iroha` command, or
// for the program behind it.
//
//   node --test tests/relayer.mjs
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'
import { BURNED, etherBurns, readEvent, tonBurns } from '../client/burns.mjs'
import { XOR } from '../../solana/sccp/client/taira.mjs'
import { Command, CURRENT } from '../client/command.mjs'
import { Routes } from '../client/routes.mjs'
import { checkKey, readSettings, run } from '../client/run.mjs'

const temp = mkdtempSync(join(tmpdir(), 'sccp-routes-'))
after(() => rmSync(temp, { recursive: true, force: true }))
const folder = () => mkdtempSync(join(temp, 'run-'))
const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR
const source = path => readFileSync(new URL(`../../../crates/iroha_cli/src/sccp/${path}`, import.meta.url), 'utf8')

const TON = `0:${'ab'.repeat(32)}`, ETHER = `0x${'cd'.repeat(20)}`
const sepolia = { network: 'ethereum-sepolia', revision: 1, servers: ['https://one.example/key-1', 'https://two.example/key-2'], key: '/sepolia.key', wallet: ETHER, low: 0.01, from: 1_000 }
const ton = { network: 'ton-testnet', revision: 1, servers: ['1.2.3.4:5:one', '1.2.3.4:5:two'], key: '/ton.key', wallet: TON, low: 1 }
const kusd = { ...ton, network: 'ton-testnet-kusd', revision: 3 }

const current = { state: undefined, current: true }, waiting = { state: 'waiting', current: false }, confirmed = { state: 'confirmed', current: false }, failed = { state: 'failed', current: false }

/** A relayer whose command gives the answers that the test sets: a list for each network, or a function of the number of the server. */
function world(options = {}) {
  const w = { time: 1_900_000_000_000, calls: [], said: [], answers: {}, routes: [sepolia], directory: folder(), reports: {}, xor: 50, claims: [], ...options }
  const taira = {
    async renew(route, server, { retry, again }) {
      const number = route.servers.indexOf(server) + 1, { [route.network]: answers } = w.answers
      w.calls.push([`renew ${route.network} ${number}`, retry && 'retry', again && 'again'].filter(Boolean).join(' '))
      const answer = typeof answers === 'function' ? await answers(number) : answers?.shift() ?? current
      if (answer instanceof Error) throw answer
      return answer
    },
    async advance(network) { w.calls.push(`advance ${network}`); if (w.stale) throw Error('no newer block is final') },
    async look({ network }) { const report = w.reports[network]; if (!report) throw Error('no server answers'); return report },
    async held() { w.balances = (w.balances ?? 0) + 1; return w.xor },
    /** A claim costs 0.25 XOR if Taira took a transaction. */
    async claim({ network, transaction }, retry) {
      w.calls.push(`claim ${network} ${transaction}${retry ? ' retry' : ''}`)
      const answer = w.refuses?.(transaction) ? 'failed' : w.claims.shift() ?? 'waiting'
      if (answer instanceof Error) throw answer
      w.xor -= 0.25
      return answer
    },
    async settle(id, retry) { w.calls.push(`settle ${id}${retry ? ' retry' : ''}`); w.xor -= 0.25; return 'confirmed' },
  }
  const limits = { jobsPerDay: 100, xorPerDay: 5, lowXor: 5, smallestClaim: 1e8, ...w.limits }
  w.open = () => new Routes({ routes: w.routes, limits, taira, torii: w.at ?? 'http://127.0.0.1:9/', tonApi: w.at ?? 'http://127.0.0.1:9', directory: w.directory, log: line => w.said.push(line), now: () => w.time })
  w.did = () => w.calls.splice(0)
  /** Let the relayer ask once a minute for so many minutes. */
  w.pass = async (relayer, minutes) => { for (let i = 0; i < minutes; i++) { await relayer.upkeep(); w.time += MINUTE } }
  return w
}
const report = (time, days, more = {}) => ({ observation: { generation: 5, until_ms: time + days * DAY, default_send_until_ms: time + (days - 7) * DAY, equivocated: false, effective_pause: false, ...more }, candidates: [], warnings: [] })
const passed = () => Object.assign(Error('export a newer cut'), { code: 'Passed' })

test('a bridge that is current costs one question to each of two servers a day, and nothing else', async () => {
  const w = world(), relayer = w.open()
  await w.pass(relayer, 3 * 24 * 60)
  assert.deepEqual(w.did(), Array(3).fill(['renew ethereum-sepolia 1', 'renew ethereum-sepolia 2']).flat())
})

test('a bridge that is behind is brought to the newest generation, however far it is behind', async () => {
  const w = world(), relayer = w.open()
  w.answers['ethereum-sepolia'] = [confirmed, confirmed, { state: 'confirmed', current: true }, current]
  await w.pass(relayer, 60)
  assert.deepEqual(w.did().length, 4)
  assert.ok(relayer.state.upkeep.open['ethereum-sepolia'].ok)
  // The relayer was off for nine days. It starts at once, and not a day later.
  w.time += 9 * DAY
  w.answers['ethereum-sepolia'] = [confirmed]
  await w.open().upkeep()
  assert.deepEqual(w.did(), ['renew ethereum-sepolia 1'])
})

test('a restart goes on where the last run ended, also with a transaction that failed or is on its way', async () => {
  const w = world()
  w.answers['ethereum-sepolia'] = [waiting]
  await w.open().upkeep()
  w.time += 16 * MINUTE
  await w.open().upkeep()
  assert.deepEqual(w.did(), ['renew ethereum-sepolia 1', 'advance ethereum-sepolia', 'renew ethereum-sepolia 1'], 'the time since it was sent is not forgotten')
  const x = world()
  x.answers['ethereum-sepolia'] = [failed, confirmed, current, current]
  await x.open().upkeep()
  x.time += MINUTE
  await x.pass(x.open(), 5)
  assert.deepEqual(x.did(), ['renew ethereum-sepolia 1', 'renew ethereum-sepolia 1 retry', 'renew ethereum-sepolia 2', 'renew ethereum-sepolia 1'], 'a new attempt is allowed once')
  const y = world()
  await y.pass(y.open(), 2)
  y.did()
  await y.pass(y.open(), 60)
  assert.deepEqual(y.did(), [], 'what was done today is not done again')
})

test('while Ethereum makes a transaction final, the relayer moves the light client of Taira and later sends the same bytes again', async () => {
  const w = world({ routes: [sepolia, ton] }), relayer = w.open()
  Object.assign(w.answers, { 'ethereum-sepolia': () => waiting, 'ton-testnet': () => waiting })
  await w.pass(relayer, 46)
  const calls = w.did(), at = name => calls.filter(call => call.includes('sepolia')).flatMap((call, i) => call.includes(name) ? [i] : [])
  assert.deepEqual([at('advance').length, at('again').length, calls.filter(call => /ton-testnet.*again/.test(call)).length, calls.includes('advance ton-testnet')], [3, 1, 1, false])
  assert.equal(relayer.state.upkeep.open['ethereum-sepolia'].runs, 1, 'it is one transaction all the time')
  w.stale = true // A light client that cannot move holds up nothing.
  Object.assign(w.answers, { 'ethereum-sepolia': [confirmed, current, current] })
  await w.pass(relayer, 20)
  assert.ok(relayer.state.upkeep.open['ethereum-sepolia'].ok)
  assert.equal(relayer.state.upkeep.open['ethereum-sepolia'].sent, undefined)
})

test('one server that hides the need for a renewal cannot stop it', async () => {
  const w = world(), relayer = w.open()
  let due = 2
  w.answers['ethereum-sepolia'] = number => number === 1 || !due ? current : (due--, confirmed) // The first one always says that all is well.
  await w.pass(relayer, 30)
  assert.equal(due, 0)
  assert.ok(relayer.state.upkeep.open['ethereum-sepolia'].ok)
  // If no other server answers, nobody believes it. The other one is asked again and again.
  const x = world(), alone = x.open()
  x.answers['ethereum-sepolia'] = number => number === 1 ? current : Error('no answer')
  await x.pass(alone, 24 * 60)
  assert.equal(alone.state.upkeep.open['ethereum-sepolia'].ok, undefined)
  assert.ok(x.did().filter(call => call.endsWith('2')).length > 24)
  // With a third server two honest ones are enough.
  const y = world({ routes: [{ ...sepolia, servers: [...sepolia.servers, 'https://three.example'] }] }), three = y.open()
  y.answers['ethereum-sepolia'] = number => number === 2 ? Error('no answer') : current
  await y.pass(three, 5)
  assert.ok(three.state.upkeep.open['ethereum-sepolia'].ok)
  // What a server said before the last renewal counts no more.
  const z = world(), later = z.open()
  z.answers['ethereum-sepolia'] = [current, confirmed, confirmed, current, current]
  await z.pass(later, 30)
  assert.equal(z.did().length, 5)
})

test('a server that always wants another renewal cannot empty the wallet', async () => {
  for (const answer of [confirmed, failed]) {
    const w = world(), relayer = w.open()
    let sent = 0
    w.answers['ethereum-sepolia'] = () => { sent++; return answer }
    await w.pass(relayer, 24 * 60)
    assert.ok(sent > 5 && sent <= 24, `${sent} transactions in a day`)
    assert.match(relayer.state.upkeep.open['ethereum-sepolia'].error, answer === confirmed ? /may lie/ : /refused/)
  }
})

test('a cut that the bridge has passed is no failure: the pause is short and does not grow', async () => {
  const w = world(), relayer = w.open(), job = () => relayer.state.upkeep.open['ethereum-sepolia']
  w.answers['ethereum-sepolia'] = () => passed()
  for (let i = 0; i < 10; i++) {
    await relayer.upkeep()
    const pause = job().until - w.time
    assert.ok(pause >= 5_000 && pause <= 10_000, `${pause}`)
    w.time = job().until
  }
  assert.deepEqual([w.did().length, job().refusals, job().tries], [10, undefined, undefined])
  assert.ok(job().passed < w.time, 'the watch learns since when')
  w.answers['ethereum-sepolia'] = [current, current]
  await w.pass(relayer, 3)
  assert.deepEqual([job().passed, job().error, Boolean(job().ok)], [undefined, undefined, true])
})

test('two bridges of one wallet take turns, and another chain waits for neither', async () => {
  const w = world({ routes: [ton, kusd, sepolia] }), relayer = w.open(), running = []
  let release
  const held = new Promise(resolve => { release = resolve })
  for (const { network } of w.routes) w.answers[network] = async () => { running.push(network); await held; return current }
  const round = relayer.upkeep()
  await new Promise(setImmediate)
  assert.deepEqual(running, ['ton-testnet', 'ethereum-sepolia'])
  release()
  await round
  assert.deepEqual(running, ['ton-testnet', 'ethereum-sepolia', 'ton-testnet-kusd'])
})

test('one bridge that fails holds up no other', async () => {
  const w = world({ routes: [ton, kusd] }), relayer = w.open()
  w.answers['ton-testnet'] = () => Error('the route has no such revision')
  await w.pass(relayer, 30)
  assert.deepEqual(Object.entries(relayer.state.upkeep.open).map(([network, { ok }]) => [network, Boolean(ok)]), [['ton-testnet', false], ['ton-testnet-kusd', true]])
})

test('a clock that jumped and was set right does not stop the upkeep', async () => {
  const w = world(), relayer = w.open()
  w.time += 400 * DAY
  await w.pass(relayer, 2)
  w.did()
  w.time -= 400 * DAY
  await w.pass(relayer, 2)
  assert.equal(w.did().length, 2)
})

test('the address of a server gets neither into the log nor into a file', async () => {
  const w = world({ routes: [sepolia, ton] }), relayer = w.open()
  w.answers['ethereum-sepolia'] = number => Error(`eth_call: ${sepolia.servers[number - 1]} answers 500`)
  w.answers['ton-testnet'] = number => Error(`runSmcMethod: ${ton.servers[number - 1]} closed`)
  await w.pass(relayer, 5)
  await relayer.look().catch(() => {})
  await relayer.purse().catch(() => {})
  await relayer.describe()
  const all = [...w.said, ...readdirSync(w.directory).map(name => readFileSync(join(w.directory, name), 'utf8'))].join('\n')
  assert.match(all, /server 2: eth_call: … answers 500/)
  assert.doesNotMatch(all, /example|key-1|1\.2\.3\.4/)
})

test('the look keeps the last known end of a bridge while no server answers', async () => {
  const w = world({ routes: [sepolia, ton] }), relayer = w.open()
  w.reports = { 'ethereum-sepolia': report(w.time, 13), 'ton-testnet': report(w.time, 12) }
  await relayer.look()
  const { until } = relayer.state.looks['ethereum-sepolia']
  assert.equal(until, w.time + 13 * DAY)
  delete w.reports['ethereum-sepolia']
  w.time += DAY
  w.reports['ton-testnet'] = report(w.time, 13)
  await assert.rejects(relayer.look(), /ethereum-sepolia: no server answers/)
  const { looks } = w.open().state
  assert.deepEqual([looks['ethereum-sepolia'].until, looks['ton-testnet'].until, looks['ethereum-sepolia'].error], [until, w.time + 13 * DAY, 'no server answers'])
})

// --- Returns --------------------------------------------------------------------------------------

const events = JSON.parse(readFileSync(new URL('../../../fixtures/sccp/native_transfer_event_v1.json', import.meta.url), 'utf8')).transfers
const [tonEvent, kusdEvent, etherEvent] = ['ton-testnet', 'ton-testnet-kusd', 'ethereum-sepolia'].map(network => events.find(event => event.source_profile === network))
const id = event => event.message_id.slice(2), MINTER = '44'.repeat(32), CONTRACT = etherEvent.log.address
const base64 = hex => Buffer.from(hex.slice(2), 'hex').toString('base64')
/** Transaction number `n` of the minter, as the API of TON writes it, with an event or without one. */
const transaction = (n, event) => ({ transaction_id: { lt: String(n), hash: Buffer.alloc(32, n).toString('base64') }, out_msgs: event ? [{ destination: '', msg_data: { body: base64(event.ext_out_body) } }] : [{ destination: 'EQ', msg_data: { body: base64(tonEvent.ext_out_body) } }] })
const log = (block, index, event = etherEvent, more = {}) => ({ ...event.log, blockNumber: `0x${block.toString(16)}`, logIndex: `0x${index.toString(16)}`, transactionHash: `0x${block.toString(16).padStart(64, '0')}`, ...more })

/** Both chains and the part of Taira that the relayer reads. `w.logs[n]` is what server n of Ethereum has. */
async function chains(w) {
  Object.assign(w, { messages: {}, minter: [], logs: [[], []], final: 20_000, moved: 0, asked: [], receipts: {} })
  const revision = (deployment, activation = 'bidirectional') => ({ deployment, activation: { activation, detail: null } })
  w.registry = [
    { network: { network: 'ton_testnet', profile: null }, revisions: { 1: revision({ family: 'ton', deployment: { master_account: MINTER.toUpperCase() } }), 2: revision({ family: 'ton', deployment: { master_account: '55'.repeat(32) } }, 'staged') } },
    { network: { network: 'ethereum_sepolia', profile: null }, revisions: { 1: revision({ family: 'evm', deployment: { address: CONTRACT.slice(2).toUpperCase() } }, 'inbound_only') } },
  ]
  const answer = (url, body) => {
    const [, name] = /^\/v1\/sccp\/(?:messages\/)?(.*)/.exec(url.pathname) ?? []
    if (name === 'registry') return w.registry
    if (name?.startsWith('light-clients')) return { light_client: { head: { last_progress_taira_ms: w.moved }, frozen: null } }
    if (name) return w.messages[name] ? { direction: 'inbound', detail: { record: { status: w.messages[name] } } } : { direction: 'unknown', detail: null }
    if (url.pathname === '/getTransactions') {
      const from = Number(url.searchParams.get('lt') ?? Infinity), address = url.searchParams.get('address')
      assert.equal(address, `0:${MINTER}`, 'a revision that is only staged has no burns')
      return { ok: true, result: w.minter.filter(one => Number(one.transaction_id.lt) <= from).slice(0, 50) }
    }
    const { method, params: [first] } = JSON.parse(body), logs = w.logs[Number(url.pathname.slice(1)) - 1]
    if (!logs) return { error: { message: 'server is down' } }
    if (method === 'eth_getBlockByNumber') return { result: { number: `0x${w.final.toString(16)}` } }
    if (method === 'eth_getTransactionReceipt') return { result: { logs: [{ logIndex: w.receipts[first] ?? '0x0' }] } }
    if (Number(first.toBlock) - Number(first.fromBlock) >= w.range) return { error: { message: `at most ${w.range} blocks` } }
    w.asked.push([url.pathname, Number(first.fromBlock), Number(first.toBlock)])
    assert.deepEqual([first.address, first.topics], [[CONTRACT], [BURNED]])
    return { result: logs.filter(({ blockNumber: n }) => Number(n) >= Number(first.fromBlock) && Number(n) <= Number(first.toBlock)) }
  }
  const server = createServer((request, response) => { let body = ''; request.on('data', part => { body += part }).on('end', () => response.end(JSON.stringify(answer(new URL(request.url, 'http://x'), body)))) })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  after(() => { server.close(); server.closeAllConnections() })
  w.at = `http://127.0.0.1:${server.address().port}`
  w.routes = w.routes.map(route => route.network === 'ethereum-sepolia' ? { ...route, servers: [`${w.at}/1`, `${w.at}/2`] } : route)
  /** Let the relayer look so many times, once a minute if nothing else is said. */
  w.wait = async (relayer, times, pause = MINUTE) => { for (let i = 0; i < times; i++) { await relayer.returns().catch(error => w.said.push(error.message)); w.time += pause } }
  return w
}

test('a burn that its owner leaves is claimed once, the oldest first, until Taira has paid it', async () => {
  const w = await chains(world({ routes: [ton, sepolia] })), relayer = w.open()
  w.minter = [transaction(9, tonEvent), transaction(8)]
  await w.wait(relayer, 1)
  w.final = 20_500
  w.logs = [[log(20_400, 7)], []]
  w.receipts[log(20_400, 7).transactionHash] = '0x5'
  await w.wait(relayer, 19)
  assert.deepEqual(w.did(), [], 'the first minutes belong to the owner')
  await w.wait(relayer, 3)
  assert.deepEqual(w.did().filter((call, i, all) => all.indexOf(call) === i), ['advance ton-testnet', `claim ton-testnet 9:${'09'.repeat(32)}`, 'advance ethereum-sepolia', `claim ethereum-sepolia ${log(20_400, 7).transactionHash}`])
  assert.deepEqual([relayer.state.inbound.open[id(etherEvent)].log, relayer.state.paid.inbound], [2, 2], 'the command counts the logs of the transaction, and each claim counts once')
  Object.assign(w.messages, { [id(tonEvent)]: { status: 'released', detail: {} }, [id(etherEvent)]: { status: 'released', detail: {} } })
  const next = w.open() // Also after a restart.
  await w.wait(next, 5)
  assert.deepEqual([w.did(), next.state.inbound.open], [[], {}])
  await next.describe()
  assert.deepEqual(JSON.parse(readFileSync(join(w.directory, 'status.json'), 'utf8')).routes['ton-testnet'].returns, { open: 0, since: null, passed: null, error: null })
})

test('the relayer pays nothing for a burn that its owner has claimed, or that is tiny', async () => {
  const w = await chains(world({ routes: [ton], limits: { smallestClaim: 1e8 } })), relayer = w.open()
  w.minter = [transaction(9, tonEvent)]
  await w.wait(relayer, 10)
  w.messages[id(tonEvent)] = { status: 'released', detail: {} }
  await w.wait(relayer, 30)
  assert.deepEqual([w.did(), relayer.state.inbound.open], [[], {}])
  const x = await chains(world({ routes: [ton], limits: { smallestClaim: 2e9 } })), other = x.open()
  x.minter = [transaction(9, tonEvent)]
  await x.wait(other, 40)
  assert.deepEqual([x.did(), other.state.inbound.open, x.said.length], [[], {}, 1])
})

test('claims stop at the limits of the day and when little XOR is left, and go on the next day', async () => {
  const burns = [1, 2, 3, 4].map(n => ({ ...tonEvent, ext_out_body: tonEvent.ext_out_body.replace(id(tonEvent), String(n).repeat(64)) }))
  for (const [change, done, why] of [[{ limits: { jobsPerDay: 2 } }, 2, /limit of the day/], [{ limits: { xorPerDay: 0.5 } }, 2, /cost too much/], [{ xor: 5.6 }, 3, /money is low/]]) {
    const w = await chains(world({ routes: [ton], time: 1_900_000_000_000 - 1_900_000_000_000 % DAY, ...change })), relayer = w.open()
    w.minter = burns.map((event, i) => transaction(9 - i, event))
    const claimed = () => [...new Set(w.did().filter(call => call.startsWith('claim')))].map(call => Number(call.match(/ (\d+):/)[1]))
    await w.wait(relayer, 21)
    assert.deepEqual(claimed(), [6, 7, 8].slice(0, done), 'the oldest ones')
    assert.match(relayer.held.inbound, why)
    await relayer.describe()
    assert.match(JSON.parse(readFileSync(join(w.directory, 'status.json'), 'utf8')).claims.held, why)
    await w.wait(relayer, 6, 10 * MINUTE)
    assert.deepEqual(claimed(), [])
    w.balances = 0
    await w.wait(relayer, 1)
    assert.equal(w.balances, 1, 'a limit ends the round, and not every burn asks again')
    w.xor = 50
    w.time += DAY
    await w.wait(w.open(), 1)
    assert.ok(claimed().length >= 1)
  }
})

test('burns that Taira never takes leave half of every day to new ones, and get their turn on the next day', async () => {
  const burn = n => transaction(n, { ...tonEvent, ext_out_body: tonEvent.ext_out_body.replace(id(tonEvent), String(n).padStart(2, '0').repeat(32)) })
  for (const limits of [{ jobsPerDay: 8, xorPerDay: 100 }, { jobsPerDay: 100, xorPerDay: 2 }]) { // Each claim costs 0.25 XOR.
    const w = await chains(world({ routes: [ton], time: 1_900_000_000_000 - 1_900_000_000_000 % DAY, xor: 1_000, limits })), relayer = w.open()
    const never = [6, 5, 4, 3, 2, 1], number = call => Number(call.match(/ (\d+):/)[1])
    w.minter = never.map(burn)
    w.refuses = transaction => never.includes(Number(transaction.split(':')[0]))
    for (const [fresh, old] of [[10, 6], [11, 4], [12, 4]]) {
      await w.wait(relayer, 48, 15 * MINUTE)
      assert.equal(w.did().filter(call => call.startsWith('claim')).length, old, 'claims that Taira refuses, on the day of ' + fresh)
      w.minter.unshift(burn(fresh))
      await w.wait(relayer, 48, 15 * MINUTE)
      assert.deepEqual([...new Set(w.did().filter(call => call.startsWith('claim')).map(number))], [fresh])
      w.messages[String(fresh).repeat(32)] = { status: 'released', detail: {} }
    }
  }
})

test('a claim that Taira refuses is tried again with growing pauses, and what Taira holds back is settled', async () => {
  const w = await chains(world({ routes: [ton] })), relayer = w.open()
  w.minter = [transaction(9, tonEvent)]
  w.moved = w.time + DAY // The light client is past the burn, so nobody moves it.
  w.claims = ['failed', Error('no proof of the burn yet'), 'failed', passed()]
  await w.wait(relayer, 25)
  const claim = `claim ton-testnet 9:${'09'.repeat(32)}`
  assert.deepEqual(w.did().slice(0, 5), [claim, `${claim} retry`, 'advance ton-testnet', `${claim} retry`, `${claim} retry`], 'after a failure the light client may be the reason')
  w.messages[id(tonEvent)] = { status: 'pending', detail: { reason: { reason: 'held', detail: null } } }
  await w.wait(relayer, 24 * 4, 15 * MINUTE)
  const settled = w.did().filter(call => call.startsWith('settle'))
  assert.ok(settled.length > 1 && settled.length < 15, `${settled.length} tries in a day`)
  assert.match(relayer.state.inbound.open[id(tonEvent)].error, /holds it back.*held/)
  w.messages[id(tonEvent)] = { status: 'bounced', detail: {} }
  w.time += DAY
  await w.wait(relayer, 1)
  assert.deepEqual(relayer.state.inbound.open, {})
})

test('each server of Ethereum is read to its own end, so one that hides a burn or is down hides nothing', async () => {
  const w = await chains(world()), relayer = w.open(), { transactionHash: hash } = log(12_000, 0)
  w.logs = [[], [log(12_000, 0), log(12_001, 0, { log: { ...etherEvent.log, address: `0x${'33'.repeat(20)}`, topics: [BURNED, `0x${'77'.repeat(32)}`] } })]] // The other contract is no bridge.
  await w.wait(relayer, 3)
  assert.deepEqual(w.asked, [['/1', 1_000, 10_999], ['/2', 1_000, 10_999], ['/1', 11_000, 20_000], ['/2', 11_000, 20_000]], 'and no block is asked for twice')
  assert.deepEqual(Object.values(relayer.state.inbound.open).map(({ transaction }) => transaction), [hash])
  w.logs[1] = null
  w.final = 30_000
  await w.wait(relayer, 1)
  assert.deepEqual(relayer.state.inbound.read['ethereum-sepolia'], { 0: 30_001, 1: 20_001 })
  assert.match(w.said.at(-1), /burns on ethereum-sepolia, server 2: .*server is down/)
  const [server] = w.routes[0].servers, next = async from => (await etherBurns(server, [CONTRACT], from)).next
  assert.equal(await next(40_000), 40_000, 'nothing new is final')
  for (const [range, went] of [[1_400, 1_000], [100, 100], [50, 50]]) { // This is what public servers allow.
    w.range = range
    assert.equal(await next(12_000), 12_000 + went)
    assert.equal(await next(29_990), 30_001)
  }
  w.range = 49
  await assert.rejects(next(12_000), /at most 49 blocks/)
})

test('the transactions of a minter are read page by page back to the last one that is known', async () => {
  const w = await chains(world())
  w.minter = Array.from({ length: 120 }, (_, i) => transaction(200 - i, [200, 151, 81].includes(200 - i) ? tonEvent : null))
  const read = seen => tonBurns(w.at, `0:${MINTER}`, seen, 0)
  const all = await read('0')
  assert.deepEqual([all.next, all.burns.map(({ order }) => order)], ['200', [200, 151, 81]])
  assert.deepEqual((await read('150')).burns.map(({ order }) => order), [200, 151])
  assert.deepEqual(await read('200'), { burns: [], next: '200' })
})

test('an event of TON is read as the contract writes it, and nothing else is taken for one', () => {
  for (const event of [tonEvent, kusdEvent]) assert.deepEqual(readEvent(base64(event.ext_out_body)), { id: id(event), amount: event.amount })
  const bytes = Buffer.from(tonEvent.ext_out_body.slice(2), 'hex') // Its first cell, which holds all that is read, ends after 96 bytes.
  for (let length = 0; length < 96; length++) assert.equal(readEvent(bytes.subarray(0, length).toString('base64')), null, `${length} bytes`)
  for (const body of [undefined, '', 'te6cckEBAQEAAgAAAEysuc0=', base64(tonEvent.ext_out_body.replace('53435454', '5343464e'))]) assert.equal(readEvent(body), null)
})

// --- The command ----------------------------------------------------------------------------------

/** A program in the place of `iroha` that notes how it was called. `body` gets the arguments after `sccp`. */
function program(directory, body) {
  const path = join(directory, 'iroha')
  writeFileSync(path, `#!${process.execPath}
const fs = require('node:fs'), args = process.argv.slice(process.argv.indexOf('authority') + 1).filter(word => word !== 'sccp')
fs.appendFileSync(${JSON.stringify(join(directory, 'calls'))}, JSON.stringify(process.argv.slice(2)) + '\\n')
if (args[0] === 'export-cut') { fs.writeFileSync(args[args.indexOf('--output') + 1], 'cut'); console.log('{"at_height": 7}'); process.exit(0) }
;(${body})(args)
`, { mode: 0o755 })
  return path
}
async function node() {
  const server = createServer((_, response) => response.end('{"blocks": 9}'))
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  after(() => server.close())
  return `http://127.0.0.1:${server.address().port}`
}

test('the command gets what it needs, and its answer is read as it is written', async () => {
  const directory = folder(), torii = await node()
  const iroha = program(directory, `args => {
    if (args[0] === 'committee-sync' && args.includes('--rebroadcast')) console.log(JSON.stringify({ state: 'awaiting_reconciliation' }, null, 2))
    else if (args[0] === 'committee-sync') { console.log('{"transaction": "ab", "state": "confirmed"}'); console.error(${JSON.stringify(CURRENT)}) }
    else if (args[0] === 'monitor') console.log(JSON.stringify([args.includes('ton-testnet') ? { observation: null, warnings: ['Observation unavailable: closed'] } : { observation: { until_ms: 5 }, candidates: [], warnings: [] }]))
    else if (args[0] === 'ledger') console.log(JSON.stringify({ items: [{ asset: 'other', asset_alias: null, quantity: '7' }, { asset: '${XOR}', asset_alias: null, quantity: '1.5' }], next_cursor: null }))
    else if (args[0] === 'claim') console.log('{"state": "failed"}')
  }`)
  const command = new Command({ iroha, config: 'payer.toml', torii, directory, genesis: { genesis_hash: 'ab' } })
  assert.deepEqual(await command.renew(sepolia, 'https://one.example', {}), { state: 'confirmed', current: true })
  assert.deepEqual(await command.renew(kusd, '1.2.3.4:5:key', { retry: true, again: true }), { state: 'waiting', current: false })
  assert.equal((await command.look(sepolia)).observation.until_ms, 5)
  await assert.rejects(command.look(ton), /saw nothing: Observation unavailable: closed/)
  await command.advance('ethereum-sepolia')
  assert.equal(await command.claim({ network: 'ton-testnet', transaction: '9:ab' }, false), 'failed')
  assert.equal(await command.claim({ network: 'ethereum-sepolia', transaction: '0xab', log: 2 }, true), 'failed')
  assert.equal(await command.settle('cd', false), 'waiting')
  assert.equal(await command.held(), 1.5)
  const calls = readFileSync(join(directory, 'calls'), 'utf8').trim().split('\n').map(line => JSON.parse(line).join(' ')).filter(call => !call.includes('export-cut'))
  const start = '--config payer.toml --fee-payer authority sccp', origin = String.raw`--genesis-hash ab --at-height 7 --world-snapshot \S+\.nrt`
  for (const [i, wanted] of [
    `${start} committee-sync ${origin} --network ethereum-sepolia --revision 1 --rpc-url https://one.example --key-file /sepolia.key`,
    `${start} committee-sync ${origin} --network ton-testnet-kusd --revision 3 --rpc-url 1.2.3.4:5:key --key-file /ton.key --ton-wallet ${TON} --retry --rebroadcast`,
    `${start} monitor ${origin} --network ethereum-sepolia --revision 1`, `${start} monitor ${origin} --network ton-testnet --revision 1`,
    `${start} light-client advance --network ethereum-sepolia`,
    `${start} claim ${origin} --network ton-testnet --tx-hash 9:ab`, `${start} claim ${origin} --network ethereum-sepolia --tx-hash 0xab --log-index 2 --retry`,
    `${start} settle ${origin} --message-id cd`, '--config payer.toml --fee-payer authority ledger asset list --all',
  ].entries()) assert.match(calls[i], RegExp(`^${wanted}$`))
  assert.deepEqual(readdirSync(directory).filter(name => name.endsWith('.nrt')), [], 'no cut stays')
})

test('the released command says and takes what this relayer expects', () => {
  assert.ok(source('finalization.rs').includes(`context.println("${CURRENT}")`))
  const escrow = readFileSync(new URL('../../../crates/iroha_data_model/src/sccp/escrow.rs', import.meta.url), 'utf8')
  assert.ok(escrow.includes(`pub const SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1: &str = "${XOR}"`))
  assert.match(source('../print_json_context.rs'), /fn println[^}]*Json \{\s*writeln!\(&mut self\.err_write/, 'a remark goes to stderr')
  const report = /struct Observed \{([^}]*)\}/.exec(source('monitor.rs'))[1], commands = source('mod.rs'), flow = source('flows.rs')
  for (const field of ['generation: u64', 'until_ms: u64', 'default_send_until_ms: Option<u64>', 'equivocated: bool', 'effective_pause: bool']) assert.ok(report.includes(field), field)
  for (const field of ['observation: Option<Observed>', 'candidates: Vec<', 'warnings: Vec<String>']) assert.ok(source('monitor.rs').includes(field), field)
  const sync = /pub struct CommitteeSyncArgs \{([\s\S]*?)\n\}/.exec(commands)[1]
  for (const field of ['network: String', 'revision: Option<u32>', 'rpc_url: String', 'key_file: ', 'ton_wallet: Option<String>']) assert.ok(sync.includes(`pub ${field}`), field)
  for (const field of ['rebroadcast: bool', 'retry: bool']) assert.ok(flow.includes(`pub ${field}`), field)
  // A cut more than four blocks old is refused in other words than one that the bridge has passed, and only by commands that no relayer runs:
  // sending, burning, and the unsigned instructions of a reconciliation.
  const asks = readdirSync(new URL('../../../crates/iroha_cli/src/sccp', import.meta.url), { recursive: true })
    .filter(path => path.endsWith('.rs') && path !== 'origin.rs' && source(path).includes('.require_current_cut(')).sort()
  assert.deepEqual(asks, ['reconcile/prepare.rs', 'record.rs', 'transfers/burn_guard.rs'])
})

const settings = (more = {}) => JSON.stringify({ taira: 'https://t', directory: '/d', iroha: { path: '/i', config: '/c', genesis: {} }, ton_api: 'https://a/v2/', routes: [ton, kusd, sepolia], ...more })

test('the settings are read, and what is wrong in them is said without a word of them', () => {
  const read = readSettings(settings())
  assert.deepEqual([read.tonApi, read.iroha.exporter, read.routes.length, read.limits], ['https://a/v2', '/c', 3, { jobsPerDay: 100, xorPerDay: 5, lowXor: 5, smallestClaim: 1e8 }])
  const secret = 'https://one.example/key-1'
  for (const [change, message] of [
    [{ taira: undefined }, /need taira/], [{ routes: [] }, /at least one route/], [{ iroha: { path: '/i' } }, /iroha.config/], [{ ton_api: undefined }, /ton_api/],
    [{ routes: [{ ...ton, network: 'ton-mainnet' }] }, /needs a network/], [{ routes: [ton, ton] }, /the same network/],
    [{ routes: [{ ...sepolia, servers: [secret] }] }, /2 different servers/], [{ routes: [{ ...sepolia, servers: [secret, secret] }] }, /2 different servers/],
    [{ routes: [{ ...sepolia, servers: [secret, 'http://plain'] }] }, /begins with https/], [{ routes: [{ ...sepolia, servers: [secret, `${secret},https://b`] }] }, /begins with https/],
    [{ routes: [{ ...sepolia, wallet: TON }] }, /0x<40/], [{ routes: [{ ...ton, wallet: ETHER }] }, /0:<64/], [{ routes: [{ ...ton, low: undefined }] }, /is low/], [{ routes: [{ ...sepolia, from: undefined }] }, /contract was made/], [{ limits: { xor_per_day: '5' } }, /limits.xor_per_day/],
    [{ routes: [{ ...ton, key: 'ton.key' }] }, /absolute path/], [{ routes: [{ ...ton, revision: 0 }] }, /revision/],
  ]) assert.throws(() => readSettings(settings(change)), error => error.code === 'WrongSettings' && message.test(error.message) && !error.message.includes('one.example'), String(message))
  readSettings(readFileSync(new URL('../service/settings.example.json', import.meta.url), 'utf8').replaceAll('<64 hexadecimal digits>', 'ab'.repeat(32)).replaceAll('<40 hexadecimal digits>', 'cd'.repeat(20))
    .replaceAll('<address:port:key of a liteserver>', '1.2.3.4:5:a').replaceAll('<another one>', '1.2.3.4:6:b')
    .replace('"<number of the block in which its contract was made>"', '12450000'))
})

test('it starts only with a journal and keys that the command accepts', async () => {
  const directory = folder(), key = join(directory, 'ton.key'), client = join(directory, 'relayer.toml')
  writeFileSync(key, 'ab', { mode: 0o400 })
  writeFileSync(client, `[sccp]\njournal_dir = "${directory}/journal"\n`, { mode: 0o400 })
  checkKey(key)
  chmodSync(key, 0o440) // This is how systemd hands a credential over.
  assert.throws(() => checkKey(key), /mode 0400/)
  symlinkSync(client, join(directory, 'link'))
  for (const path of [join(directory, 'link'), directory, join(directory, 'none')]) assert.throws(() => checkKey(path), { code: 'WrongSettings' })
  const start = more => run(readSettings(settings({ directory, iroha: { path: '/none', config: client, genesis: {} }, routes: [{ ...ton, key }], ...more })), {})
  await assert.rejects(start(), /mode 0400/)
  chmodSync(key, 0o400)
  await start() // Without a task it ends at once.
  mkdirSync(join(directory, 'open'))
  chmodSync(join(directory, 'open'), 0o755) // mkdir alone follows the umask of whoever runs the tests.
  const other = join(directory, 'other.toml')
  writeFileSync(other, `[sccp]\njournal_dir = "${directory}/open"\n`)
  await assert.rejects(start({ iroha: { path: '/none', config: client, exporter: other, genesis: {} } }), /journal_dir/)
  // The command refuses a web login at every step, so it must not look like a relayer that waits.
  writeFileSync(other, `[basic_auth]\nweb_login = "mad_hatter"\npassword = "ilovetea"\n[sccp]\njournal_dir = "${directory}/journal"\n`)
  for (const iroha of [{ config: other }, { config: client, exporter: other }]) {
    await assert.rejects(start({ iroha: { path: '/none', genesis: {}, ...iroha } }), error => error.code === 'WrongSettings' && /other\.toml has a section \[basic_auth\]/.test(error.message) && !/hatter|ilovetea/.test(error.message))
  }
})

test('the balances come from the worst server, and the light client of both tokens on TON is the same', async () => {
  const asked = []
  const answers = createServer((request, response) => {
    asked.push(request.url)
    let body = ''
    request.on('data', part => { body += part }).on('end', () => response.end(JSON.stringify(
      request.url.includes('light-clients') ? { light_client: { head: { last_progress_taira_ms: 5 }, frozen: null } }
        : request.url.includes('getAddressBalance') ? { ok: true, result: '2500000000' } : request.url === '/a' ? { result: '0x2386f26fc10000' } : { result: request.url === '/b' ? '0x0' : null })))
  })
  after(() => { answers.close(); answers.closeAllConnections() }) // Otherwise a failure here would keep the run open.
  await new Promise(done => answers.listen(0, '127.0.0.1', done))
  const at = `http://127.0.0.1:${answers.address().port}`, w = world({ routes: [kusd, { ...sepolia, servers: [`${at}/a`, `${at}/b`, `${at}/c`] }] }), relayer = w.open()
  Object.assign(relayer, { torii: at, tonApi: at })
  await relayer.purse()
  assert.deepEqual(relayer.balances, { 'ton-testnet-kusd': { moved: 5, frozen: false, balance: 2.5 }, 'ethereum-sepolia': { moved: 5, frozen: false, balance: 0 } })
  assert.deepEqual(asked.filter(url => url.includes('light-clients')), ['/v1/sccp/light-clients/ton-testnet', '/v1/sccp/light-clients/ethereum-sepolia'])
  answers.close()
  answers.closeAllConnections()
  await assert.rejects(relayer.purse())
  assert.equal(relayer.balances['ton-testnet-kusd'].balance, 2.5)
})

const start = (script, args, env) => new Promise(done => execFile(process.execPath, [new URL(script, import.meta.url).pathname, ...args], { env: { PATH: process.env.PATH, ...env } }, (error, stdout, stderr) => done({ code: error?.code ?? 0, text: stdout + stderr })))

test('the watch tells how long each bridge lives, louder with every step towards its end', async () => {
  const directory = folder(), file = join(directory, 'status.json'), now = Date.now()
  const route = (days, more = {}) => ({ revision: 1, low: 1, balance: 5, moved: now - HOUR, frozen: false, upkeep: { ok: now - HOUR, error: null }, look: { ok: now - HOUR, until: now + days * DAY, ended: false, forged: false }, returns: { open: 0, since: null }, ...more })
  const claims = { today: 3, spent: 0.75, xor: 50, low: 5, limit: 5, held: null }
  const watch = async (routes, more = {}) => {
    writeFileSync(file, JSON.stringify({ time: new Date(now).toISOString(), tasks: {}, claims, routes, ...more }))
    return start('../scripts/watch.mjs', [file], { STATE_DIRECTORY: directory })
  }
  const good = { 'ton-testnet': route(13.5), 'ethereum-sepolia': route(12) }
  const well = await watch(good)
  assert.equal(well.code, 0, well.text)
  assert.match(well.text, /ethereum-sepolia: 1[12](\.9)? days left/)
  assert.doesNotMatch(well.text, /WARNING/)
  for (const [bad, code, text] of [
    [route(6.9), 21, /nobody can send any more/], [route(2.9), 24, /ENDS FOR GOOD: 2\.[89] days left/], [route(-1), 24, /HAS ENDED/],
    [route(10, { look: { ok: now, until: 0, ended: true } }), 24, /HAS ENDED/], [route(10, { look: { ok: now, until: now + 10 * DAY, forged: true } }), 24, /FORGED/],
    [route(10, { upkeep: { ok: now - 2 * DAY, error: 'no money' } }), 22, /renewed 2 days ago: no money/], [route(10, { upkeep: {} }), 22, /renewed never/],
    [route(10, { upkeep: { ok: now, passed: now - HOUR } }), 22, /changes faster/], [route(10, { look: { ok: now - DAY, until: now + 10 * DAY, error: 'closed' } }), 22, /looked at 24 hours ago: closed/],
    [route(10, { balance: 0.5 }), 22, /holds only 0\.5/], [route(10, { balance: undefined }), 22, /nobody knows the balance/], [route(10, { frozen: true }), 22, /frozen/],
    [route(10, { moved: now - 5 * DAY }), 22, /moved 5 days ago/],
  ]) {
    const seen = await watch({ ...good, 'ton-testnet': bad })
    assert.equal(seen.code, code, seen.text)
    assert.match(seen.text, text)
  }
  for (const [returns, code] of [[{ open: 2, since: now - HOUR }, 0], [{ open: 2, since: now - 3 * HOUR, error: 'no proof' }, 22], [{ open: 1, since: now - HOUR, passed: now - HOUR }, 22]]) {
    const seen = await watch({ ...good, 'ton-testnet': route(13, { returns }) })
    assert.equal(seen.code, code, seen.text)
    assert.match(seen.text, /ton-testnet: .*[12] burns wait, the oldest since 20/)
  }
  for (const [change, text] of [[{ xor: 4 }, /only 4 XOR/], [{ xor: null }, /nobody knows the XOR/], [{ held: 'the limit of the day is reached' }, /no more claims: the limit/], [{ spent: 3.75 }, /cost 3\.75 of the 5 XOR/]]) {
    const seen = await watch(good, { claims: { ...claims, ...change } })
    assert.deepEqual([seen.code, text.test(seen.text)], [22, true], seen.text)
  }
  // A relayer that stands still for days: its last words are enough to count down.
  const dead = await watch({ 'ton-testnet': route(2) }, { time: new Date(now - 11 * DAY).toISOString() })
  assert.equal(dead.code, 24, dead.text)
  assert.match(dead.text, /written nothing since/)
  // An end that nobody knows is urgent after a day.
  const unknown = { 'ton-testnet-kusd': route(0, { look: {} }) }
  assert.equal((await watch(unknown)).code, 22)
  writeFileSync(join(directory, 'known.json'), JSON.stringify({ 'ton-testnet-kusd': now - 2 * DAY }))
  assert.equal((await watch(unknown)).code, 21)
  assert.ok(Math.abs(Number(readFileSync(join(directory, 'looked'), 'utf8')) - Date.now()) < MINUTE)
  assert.equal((await start('../scripts/watch.mjs', [join(directory, 'none')], {})).code, 1, 'a look that does not work is another end')
})

test('every end of the watch has its own words, and the daily message comes only from a watch that runs', async () => {
  const got = [], state = folder(), address = join(state, 'address'), looked = join(state, 'looked')
  const server = createServer((request, response) => { let body = ''; request.on('data', part => { body += part }).on('end', () => { got.push(body); response.end() }) })
  after(() => { server.close(); server.closeAllConnections() })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  writeFileSync(address, `http://127.0.0.1:${server.address().port}/secret`)
  const alarm = (unit, code, ...looks) => start('../../solana/sccp/scripts/alarm.mjs', [unit, address, ...looks], { STATE_DIRECTORY: state, ...(code && { MONITOR_EXIT_STATUS: code }) })
  for (const [code, text] of [['24', /WITHIN 3 DAYS/], ['21', /WITHIN 7 DAYS/], ['22', /fee money is low/], ['1', /does not work/]]) {
    const { code: end, text: log } = await alarm('sccp-relayer-watch', code)
    assert.equal(end, 0, log)
    assert.match(got.at(-1), text)
    assert.match(got.at(-1), /^TON and Sepolia bridges of the Taira test network: /)
    assert.doesNotMatch(log + got.at(-1), /secret|127\.0\.0\.1/)
  }
  // The urgent one comes back every six hours, the last one every hour, the others once a day.
  for (const [code, hours] of [['24', 1], ['21', 6], ['22', 24]]) {
    const last = join(state, `sccp-relayer-watch-${code}.last`), before = got.length
    writeFileSync(last, String(Date.now() - hours * HOUR + 5 * MINUTE))
    await alarm('sccp-relayer-watch', code)
    assert.equal(got.length, before, code)
    writeFileSync(last, String(Date.now() - hours * HOUR - MINUTE))
    await alarm('sccp-relayer-watch', code)
    assert.equal(got.length, before + 1, code)
  }
  writeFileSync(looked, String(Date.now()))
  await alarm('relayer-daily', '', looked)
  assert.match(got.at(-1), /^TON and Sepolia.*the watch is running/)
  writeFileSync(looked, String(Date.now() - 2 * HOUR))
  await alarm('relayer-daily', '', looked)
  assert.match(got.at(-1), /DOES NOT RUN/)
  await alarm('relayer-test', '')
  assert.match(got.at(-1), /this is a test/)
  server.close()
})
