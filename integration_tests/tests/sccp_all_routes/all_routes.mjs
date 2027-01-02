// Every SCCP route of one Taira network at the same time.
//
// `main.rs` founds the network and runs this file with the directory that describes it. Each route
// gets a directory of its own with a user of its own, because its driver checks that user's balance
// to the unit. The operator, the validators and their light clients are shared.
//
// The Solana driver takes the validators' Solana endpoint away for some minutes. Meanwhile the other
// two have to move value out and back. Each driver gets a directory SCCP_OUTAGE_DIR of its own. TON
// and Ethereum write `ready` there, wait for `down`, move value and write `done`; Solana cuts the line
// when both are ready and restores it when both are done.
//
// `SCCP_THEN` names a script that the Solana driver runs at its end, for example a drill in which the
// operator stops that route. TON and Ethereum then move value once more, with the same three marks in
// SCCP_DRILL_DIR, and `alone` tells the script that both have ended. It prints `EXPECTS <check...>`
// first and then `PROVEN <check> <detail>` or `FAILED <check> <detail>`.
//
// `checks.log` gets one line for each check, so that a route that failed can run again alone:
// `SCCP_ROUTES=solana` names the drivers to run, all three by default.
import { execFile, spawn } from 'node:child_process'
import { generateKeyPairSync } from 'node:crypto'
import { copyFileSync, createWriteStream, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

const root = join(dirname(fileURLToPath(import.meta.url)), '../../..')
const directory = resolve(process.argv[2])
const network = JSON.parse(readFileSync(join(directory, 'network.json'), 'utf8'))
const iroha = process.env.IROHA_BIN ?? join(root, 'target/debug/iroha')
const run = promisify(execFile)
async function cli(...args) {
  for (let attempt = 1; ; attempt += 1) {
    try { return (await run(iroha, ['--config', join(directory, 'user.toml'), '--fee-payer', 'authority', ...args], { maxBuffer: 64 << 20 })).stdout } catch (error) {
      // A validator refuses a read while others fill its memory for reads. Nothing was sent, so the same read may be asked again.
      if (args[0] !== 'ledger' || args[2] !== 'get' || !/Reached the limit of parallel queries/.test(error.stderr) || attempt >= 30) throw error
      say(`a validator refused a read (429), asked again: ${args.slice(0, 3).join(' ')}, attempt ${attempt}`)
      await sleep(1000)
    }
  }
}

/** Checks that belong to the stop of the Solana route by SCCP_THEN. */
const stopped = (...checks) => process.env.SCCP_THEN ? checks : []
/** What a driver proves, in its order, and the line in its log that says so. */
const ALL = [
  {
    name: 'ton', keys: ['ton_testnet', 'ton_testnet_kusd'], assets: { xor: '10000', kusd: '10000' }, command: ['sh', '-c', `${process.env.SCCP_TON_DRIVER} "$0"`],
    checks: ['light', 'deploy-XOR', 'deploy-KUSD', 'out-XOR', 'out-KUSD', 'back-XOR-command', 'back-KUSD-command', 'limit-refused-XOR', 'limit-passed-XOR', 'limit-refused-KUSD', 'limit-passed-KUSD',
      'visitors', 'crowd', 'outage-XOR', 'outage-KUSD', 'refused-before-sync-XOR', 'minted-after-sync-XOR', 'refused-before-sync-KUSD', 'minted-after-sync-KUSD', ...stopped('stop-XOR', 'stop-KUSD'), 'balance-XOR', 'balance-KUSD']
      .map(check => [check, new RegExp(`PROVEN ${check} `)]),
  },
  {
    name: 'solana', keys: ['solana_testnet'], assets: { xor: '2000' }, command: ['node', join(root, 'contracts/solana/sccp/tests/end_to_end.mjs')],
    checks: [
      ['deploy', /enacted register-route/], ['light', /enacted initialize-light-client/], ['limit-refused', /1000\.000000001 XOR are refused/], ['limit-passed', /Solana minted 1000 XOR/],
      ['back', /Taira released 10 XOR/], ['outage', /s without Solana: .* moved value/], ['recovered', /the same validators followed Solana again/],
      ['refused-before-sync', /refuses the mint of generation .* CommitteeNotAccepted/], ['minted-after-sync', /Solana minted 5 XOR/], ['back-after-sync', /Taira released 5 XOR/], ['balance', /done: 990 XOR/],
    ],
  },
  {
    name: 'ethereum', keys: ['ethereum_sepolia'], assets: { xor: '2000' }, command: ['node', join(root, 'contracts/evm/sccp/test/sccp_sepolia_trial.js')],
    checks: [
      ['light', /light client of the local Sepolia/], ['deploy', /enacted activate-route/], ['limit-refused', /1000\.000000001 XOR are refused/], ['limit-passed', /the contract minted at generation/],
      ['back', /Taira released 10 XOR/], ['outage', /moved value both ways during the outage/], ['refused-before-sync', /refuses the mint of generation .* CommitteeNotAccepted/],
      ['minted-after-sync', /committee-sync passed generation[^]*the contract minted at generation/], ['back-after-sync', /Taira released 5 XOR/],
      ...stopped(['stop', /moved value both ways during the stop/]), ['balance', /done: 990\.0 XOR/],
    ],
  },
]
const wanted = process.env.SCCP_ROUTES?.split(',') ?? ALL.map(({ name }) => name), ROUTES = ALL.filter(({ name }) => wanted.includes(name))
if (ROUTES.length !== wanted.length) throw Error(`SCCP_ROUTES names an unknown route: ${wanted}`)
if (wanted.includes('ton') && !process.env.SCCP_TON_DRIVER) throw Error('SCCP_TON_DRIVER names no command')

const started = Date.now()
const say = text => console.log(`${String(Math.round((Date.now() - started) / 1000)).padStart(5)} s  ${text}`)
/** One line for each check. */
const rows = []
const check = (name, state, detail = '') => rows.push(`${state.padEnd(8)} ${name.padEnd(34)} ${detail}`.trimEnd())

/** The directory of one route: the same network, seen by a new user who holds `assets`. */
async function participant({ name, assets }) {
  const own = join(directory, name)
  mkdirSync(own, { recursive: true, mode: 0o700 })
  for (const file of ['genesis.json', 'genesis.signed.nrt', 'operator.toml']) copyFileSync(join(directory, file), join(own, file))
  const { publicKey, privateKey } = generateKeyPairSync('ed25519')
  const [open, secret] = [publicKey.export({ format: 'der', type: 'spki' }), privateKey.export({ format: 'der', type: 'pkcs8' })]
    .map(key => key.subarray(-32).toString('hex').toUpperCase())
  const user = readFileSync(join(directory, 'user.toml'), 'utf8')
    .replace(/public_key = "[^"]*"/, `public_key = "ed0120${open}"`)
    .replace(/private_key = "[^"]*"/, `private_key = "802620${secret}"`)
  writeFileSync(join(own, 'user.toml'), user, { mode: 0o600 })
  const account = (await run(iroha, ['tools', 'address', 'convert', `ed0120${open}`])).stdout.trim()
  for (const [asset, quantity] of Object.entries(assets)) {
    await cli('ledger', 'asset', 'transfer', '--definition', network[asset], '--account', network.user, '--to', account, '--quantity', quantity, '--ensure-destination')
  }
  writeFileSync(join(own, 'network.json'), JSON.stringify({ ...network, user: account }, null, 2))
  return own
}

// --- The outage and the drill -------------------------------------------------------------------
const shared = ROUTES.length === ALL.length, movers = ['ton', 'ethereum'], ended = new Set()
const stops = { SCCP_OUTAGE_DIR: join(directory, 'outage'), ...process.env.SCCP_THEN && { SCCP_DRILL_DIR: join(directory, 'drill') } }
/** Pass the marks of one stop of Solana on. A driver that has ended keeps nobody waiting. */
function passOn(stop) {
  const marked = (name, what) => existsSync(join(stop, name, what)), mark = (name, what) => { if (!marked(name, what)) writeFileSync(join(stop, name, what), '') }
  if (movers.every(name => ended.has(name) || marked(name, 'ready'))) mark('solana', 'ready')
  const away = marked('solana', 'down')
  if (away || ended.has('solana')) for (const name of movers) mark(name, 'down')
  if (away && movers.every(name => ended.has(name) || marked(name, 'done'))) mark('solana', 'done')
  if (movers.every(name => ended.has(name))) mark('solana', 'alone')
}
for (const stop of Object.values(stops)) {
  rmSync(stop, { recursive: true, force: true })
  if (shared) for (const { name } of ALL) mkdirSync(join(stop, name), { recursive: true })
}
const passing = shared ? setInterval(() => Object.values(stops).forEach(passOn), 500) : undefined

/** Run the driver of one route, with its own log, and return how it ended. */
function drive({ name, command: [program, ...args] }, own) {
  const log = createWriteStream(join(own, 'log')), { SCCP_OUTAGE_DIR: _, SCCP_DRILL_DIR: __, ...environment } = process.env
  if (shared) for (const [variable, stop] of Object.entries(stops)) environment[variable] = join(stop, name)
  const driver = spawn(program, [...args, own], { stdio: ['ignore', 'pipe', 'pipe'], env: environment })
  for (const stream of [driver.stdout, driver.stderr]) {
    stream.pipe(log, { end: false })
    stream.on('data', text => { for (const line of String(text).split('\n').filter(Boolean)) say(`${name.padEnd(8)} ${line.slice(0, 160)}`) })
  }
  return new Promise(done => {
    const end = code => { ended.add(name); log.end(() => done({ name, code })) }
    driver.once('error', error => end(String(error)))
    driver.once('close', (code, signal) => end(code ?? signal))
  })
}

// --- Visitors of the bridge pages -----------------------------------------------------------------
const VISITORS = 20, answers = {}
let watching = true
const get = async (url, path) => fetch(new URL(path, url), { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(60_000) })
/** Twenty people open the page at the same time, again and again, while the routes work. */
async function visitors() {
  const paths = ['/v1/sccp/capabilities', '/v1/sccp/registry', '/v1/sccp/messages/recent?direction=outbound&limit=20', '/v1/sccp/committees/current', '/v1/sccp/light-clients']
  for (let round = 0; watching; round++) {
    const url = network.torii[round % network.torii.length]
    for (const path of paths) {
      for (const said of await Promise.all(Array.from({ length: VISITORS }, () => get(url, path).then(async answer => { await answer.arrayBuffer(); return answer.status === 200 ? '200' : `${answer.status} ${path}` }, error => `${error.name} ${path}`)))) answers[said] = (answers[said] ?? 0) + 1
    }
    for (let wait = 0; watching && wait < 30; wait++) await sleep(1000)
  }
}

/** The proof of the newest transfer of `key`, which every validator has to hand to anybody. */
async function publicProof(key) {
  const recent = JSON.parse(await cli('sccp', 'recent', '--direction', 'outbound', '--network', key.replaceAll('_', '-'))), id = recent.messages[0].detail.message_id.toLowerCase()
  for (const url of network.torii) {
    const answer = await get(url, `/v1/sccp/messages/${id}/proof`), text = await answer.text()
    if (answer.status !== 200 || !JSON.parse(text).certificate) throw Error(`${url} answers ${answer.status} to an anonymous reader of ${id}: ${text.slice(0, 160)}`)
  }
  return id
}
const units = text => { const [whole, part = ''] = text.split('.'); return BigInt(whole) * 1_000_000_000n + BigInt(part.padEnd(9, '0')) }
/** What Taira holds for a route is what the route owes. The drivers have compared the debt with the supply on the other side. */
async function settled(key) {
  const text = await cli('sccp', 'routes'), route = JSON.parse(text.slice(text.search(/^[[{]/m))).find(entry => entry.network.network === key)
  const asset = await cli('ledger', 'asset', 'get', '--definition', network[key.endsWith('_kusd') ? 'kusd' : 'xor'], '--account', route.escrow), escrow = units(/"?(?:value|quantity)"?:\s*"?([0-9.]+)/.exec(asset)[1])
  const liability = Object.values(route.revisions).reduce((sum, revision) => sum + BigInt(revision.liability), 0n)
  if (escrow !== liability) throw Error(`${key}: escrow ${escrow}, liability ${liability}`)
  return `escrow ${escrow} = liability ${liability}`
}

// One user after the other: all are paid by the same account.
const directories = []
for (const route of ROUTES) directories.push(await participant(route))
say('every route has its own user')
const looking = visitors()
const ends = await Promise.all(ROUTES.map((route, index) => drive(route, directories[index])))
clearInterval(passing)
watching = false
await looking

/** Why a check of TON or Ethereum says nothing: Solana was never away or stopped while they moved value. */
const without = what => shared && [[/^outage/, stops.SCCP_OUTAGE_DIR, 'Solana was never away'], [/^stop/, stops.SCCP_DRILL_DIR, 'the Solana route was never stopped']]
  .find(([checks, stop]) => checks.test(what) && !existsSync(join(stop, 'solana', 'down')))?.[2]
for (const [index, { name, checks, keys }] of ROUTES.entries()) {
  const { code } = ends[index], log = readFileSync(join(directories[index], 'log'), 'utf8'), left = checks.filter(([what, line]) => !line.test(log) && (shared || !/^outage|^recovered|^stop/.test(what)))
  for (const [what, line] of checks) {
    if (name !== 'solana' && without(what)) check(`${name}/${what}`, 'NOT RUN', without(what))
    else if (line.test(log)) check(`${name}/${what}`, 'PASS')
    else if (!shared && /^outage|^recovered|^stop/.test(what)) check(`${name}/${what}`, 'NOT RUN', 'needs all three routes')
    else check(`${name}/${what}`, what === left[0][0] ? 'FAIL' : 'NOT RUN', what === left[0][0] ? `the driver ended with ${code}: ${log.trim().split('\n').findLast(line => /rror/.test(line))?.trim().slice(0, 240) ?? 'see its log'}` : `${left[0][0]} failed`)
  }
  if (name === 'solana' && process.env.SCCP_THEN) {
    const expected = /^EXPECTS (.+)$/m.exec(log)?.[1].split(' ')
    if (!expected) check('drill', 'NOT RUN', 'the script never began')
    for (const what of expected ?? []) {
      const [, state, detail] = new RegExp(`^(PROVEN|FAILED) ${what}(?: (.*))?$`, 'm').exec(log) ?? []
      check(`drill/${what}`, { PROVEN: 'PASS', FAILED: 'FAIL' }[state] ?? 'NOT RUN', detail)
    }
  }
  if (code !== 0 && !left.length) check(`${name}/end`, 'FAIL', `the driver ended with ${code}`)
  for (const key of keys) for (const [what, test] of [['public-proof', publicProof], ['escrow-is-liability', settled]]) await test(key).then(said => check(`${key}/${what}`, 'PASS', said), error => check(`${key}/${what}`, 'FAIL', String(error.message).slice(0, 240)))
}
check('visitors', Object.keys(answers).length === 1 && answers['200'] ? 'PASS' : 'FAIL', `${VISITORS} at the same time: ${JSON.stringify(answers)}`)
for (const [index, { name }] of ROUTES.entries()) {
  const again = readFileSync(join(directories[index], 'log'), 'utf8').match(/a validator gave up a proof \(500/g)?.length ?? 0
  say(`${name.padEnd(8)} commands asked again after a 500 of bridge/finality: ${again}`)
}
writeFileSync(join(directory, 'checks.log'), rows.join('\n') + '\n')
console.log(rows.join('\n'))
process.exitCode = rows.every(row => row.startsWith('PASS')) ? 0 : 1
