// End-to-end test of the Solana destination on a disposable loopback validator.
//
//   scripts/build.sh && (cd program && cargo build --features host --bin sccp-hint)
//   SCCP_NODE_ROOT=<a package.json whose tree has @solana/web3.js> node tests/validator.mjs
//
// `SCCP_METADATA_PROGRAM=<file>` also tests the token's name against the cluster's own program:
//   solana program dump --url testnet metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s <file>
//
// `SCCP_PACKED=<file>` also runs the program that `scripts/pack-relayer.sh` made, kills it at work and starts it again.
//
// Certificates are signed by `tests/nexus.py` from the independent Python reference. Every key is
// made up here, and nothing leaves the loopback interface.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { hint } from '../client/hint.mjs'
import { durableNonce, Relayer } from '../client/relay.mjs'
import { Service } from '../client/service.mjs'
import { blockTree, components, marker, parseShred, RepairClient, setRoots, voteMessage } from '../client/repair.mjs'
import { be, bridge as bind, burnBody, burnPayload, decodeBridge, decodeLocator, decodeSet, encodeConfig, ERRORS, finalizedBody, setBody, SOLANA_TESTNET, voteRecord } from '../client/bridge.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
const web3 = require('@solana/web3.js')
const { keccak_256 } = require('@noble/hashes/sha3')
const { Keypair, Connection, PublicKey, SystemProgram, TransactionMessage, VersionedTransaction, ComputeBudgetProgram, NONCE_ACCOUNT_LENGTH } = web3
const keccak = bytes => Buffer.from(keccak_256(bytes))
const hex = s => Buffer.from(s, 'hex')

/** A process that answers one line for each line. */
function service(command, args) {
  const child = spawn(command, args, { stdio: ['pipe', 'pipe', 'inherit'] })
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]()
  return { child, ask: async line => { child.stdin.write(line + '\n'); const { value, done } = await lines.next(); assert(!done, command + ' ended'); return value } }
}

const alpenglow = process.argv.includes('--alpenglow')
const temp = mkdtempSync(join(tmpdir(), 'sccp-solana-'))
const payer = Keypair.generate(), relayer = Keypair.generate(), alice = Keypair.generate(), bob = Keypair.generate()
const program = Keypair.generate().publicKey, upgradeable = Keypair.generate().publicKey
const port = 20000 + Math.floor(Math.random() * 30000)
const so = join(root, 'out/sccp_solana.so')
const metadata = process.env.SCCP_METADATA_PROGRAM, METADATA = 'metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s'
const validator = spawn('solana-test-validator', [
  '--ledger', join(temp, 'ledger'), '--reset', '--quiet', '--bind-address', '127.0.0.1', '--rpc-port', String(port),
  '--faucet-port', String(port + 40), '--gossip-port', String(port + 41), '--dynamic-port-range', `${port + 50}-${port + 90}`,
  ...(alpenglow ? ['--alpenglow'] : ['--ticks-per-slot', '16']), '--mint', String(payer.publicKey),
  ...[program, upgradeable].flatMap(id => ['--upgradeable-program', String(id), so, String(payer.publicKey)]),
  ...(metadata ? ['--bpf-program', METADATA, metadata] : []),
], { stdio: ['ignore', 'pipe', 'pipe'] })
let validatorLog = ''
for (const s of [validator.stdout, validator.stderr]) s.on('data', d => { validatorLog = (validatorLog + d).slice(-4000) })
const nexus = service('python3', [join(root, 'tests/nexus.py')])
const hints = service(join(root, 'program/target/debug/sccp-hint'), [])
const connection = new Connection(`http://127.0.0.1:${port}`, 'confirmed')
const measured = {}
let checks = 0

const nx = async request => JSON.parse(await nexus.ask(JSON.stringify(request)))

/** Send and confirm; returns the compute units. An expected refusal is simulated and named. */
async function send(name, instructions, { signers = [relayer], refused } = {}) {
  const { blockhash, lastValidBlockHeight } = await connection.getLatestBlockhash()
  const message = new TransactionMessage({
    payerKey: signers[0].publicKey, recentBlockhash: blockhash,
    instructions: [ComputeBudgetProgram.setComputeUnitLimit({ units: 1_400_000 }), ...[instructions].flat()],
  }).compileToV0Message()
  const tx = new VersionedTransaction(message)
  tx.sign(signers)
  const size = tx.serialize().length
  assert(size <= 1232, `${name}: ${size} bytes`)
  const { value } = await connection.simulateTransaction(tx)
  const code = value.err?.InstructionError?.[1]?.Custom
  if (refused) {
    assert.equal(ERRORS[code] ?? JSON.stringify(value.err), refused, `${name}\n${value.logs?.join('\n')}`)
    checks++
    return
  }
  assert.equal(value.err, null, `${name}: ${ERRORS[code] ?? ''} ${JSON.stringify(value.err)}\n${value.logs?.join('\n')}`)
  const signature = await connection.sendTransaction(tx, { skipPreflight: true })
  const result = await connection.confirmTransaction({ signature, blockhash, lastValidBlockHeight })
  assert.equal(result.value.err, null, name)
  measured[name] = `${value.unitsConsumed} CU, ${size} bytes`
  checks++
  return signature
}

const clock = async () => {
  const { data } = await connection.getAccountInfo(new PublicKey('SysvarC1ock11111111111111111111111111111111'))
  return Number(data.readBigInt64LE(32)) * 1000
}
/** Send money to addresses before their accounts exist, as anybody can. */
const fund = (name, ...addresses) =>
  send(`money for ${name}`, addresses.map(toPubkey => SystemProgram.transfer({ fromPubkey: relayer.publicKey, toPubkey, lamports: 1_000_000 })))
const balance = async account => BigInt((await connection.getTokenAccountBalance(account)).value.amount)

/** The relayer that runs by itself, against a stand-in for Taira's node and command. */
async function unattended({ relay, b, transfer, soon, h, certificate, config }) {
  const wanted = [[6000, 11, soon], [6001, 20_000_000_000, soon], [6002, 13, 1_000], [6003, 14, soon], [6004, 17, soon]] // The second exceeds the cap.
  const messages = []
  for (const [nonce, amount, deadline] of wanted) messages.push({ ...await transfer(nonce, amount, bob.publicKey, deadline), deadline, provable: nonce < 6003, state: 'recorded' })
  await nx({ op: 'block', height: 260, leaves: messages.map(m => m.leaf) })
  const claimed = new Map(), refunds = [], handovers = [], epoch = (await connection.getEpochInfo()).epoch
  let knownSet = epoch + 1
  const answer = async path => {
    const [, id, proof] = /^messages\/([0-9a-f]{64})(\/proof)?$/.exec(path) ?? []
    if (!id) return {
      next_outbound_nonce: 6005, next_from_nonce: null,
      records: messages.map(m => ({ message_id: h(m.id), record: { nonce: m.nonce, payload: hex(m.payload).toString('base64') }, state: { state: m.state, detail: { deadline_ms: m.deadline, provable: m.provable } } })),
    }
    if (!proof) return [...claimed.values()].includes(id) ? { direction: 'inbound', detail: { record: { status: { status: 'released', detail: {} } } } } : { direction: 'unknown', detail: null }
    const index = messages.findIndex(m => h(m.id) === id), m = messages[index]
    return nx({ op: 'bundle', id, payload: m.payload, deadline_ms: m.deadline, height: 260, index, at: 260, certificate })
  }
  const node = createServer(async (request, response) => {
    const path = new URL(request.url, 'http://node').pathname.replace('/v1/sccp/', '')
    response.end(JSON.stringify(path === 'committees/rotations' ? [] : path.startsWith('light-clients/') ? { light_client: { head: { latest_set_id: knownSet } } } : await answer(path)))
  })
  await new Promise(done => node.listen(0, '127.0.0.1', done))
  let later = 0, broken = true
  const directory = mkdtempSync(join(temp, 'service-')), said = []
  const open = limits => new Service({
    relayer: relay, torii: `http://127.0.0.1:${node.address().port}/`, instance: hex(certificate.instance), route: { profile: 'solana-testnet', revision: 1 }, directory,
    limits: { jobsPerDay: 100, reserve: 1e9, smallestClaim: 1_000, xorPerDay: 5, lowXor: 5, ...limits }, log: line => said.push(line), now: () => Date.now() + later,
    taira: {
      async claim(locator) {
        if (broken) { broken = false; throw Error('Taira is away') }
        const burn = service.state.inbound.open.find(o => o.locator === locator)
        assert.equal(String(b.locator(hex(burn.id), relay.me)), locator)
        assert(decodeLocator((await connection.getAccountInfo(new PublicKey(locator))).data).spentSlot > 0)
        claimed.set(locator, burn.message)
        return 'waiting'
      },
      async refund(id, locator) {
        assert(decodeLocator((await connection.getAccountInfo(new PublicKey(locator))).data).spentSlot > 0)
        refunds.push([id, locator])
        messages[2].state = 'refunded'
        return 'waiting'
      },
      async handOver(locator) { handovers.push(locator) },
      async held() { return 100 },
    },
  })
  const held = await balance(b.wallet(bob.publicKey))
  // Without money above its reserve, or beyond its daily limit, it mints nothing.
  let service = open({ jobsPerDay: 0 })
  await service.outbound()
  assert.equal(await balance(b.wallet(bob.publicKey)), held)
  assert.match(service.held.outbound, /limit of the day/)
  service = open({ reserve: 1e12 })
  await service.outbound()
  assert.match(service.held.outbound, /money is low/)
  // It mints, voids and refunds, and one message that fails holds up no other. Money on the address
  // of an event's record does not make it look recorded.
  const records = messages.map(({ id, nonce, amount }, i) => b.event(i === 2 ? b.eventId(2, Buffer.concat([be(nonce, 8), be(1, 8), id])) : b.eventId(5, finalizedBody({ id, nonce, amount }))))
  await fund('the records of messages', records[0], records[2])
  service = open()
  await service.outbound()
  assert.equal(await balance(b.wallet(bob.publicKey)), held + 11n)
  assert.deepEqual(refunds.map(r => r[0]), [h(messages[2].id)])
  assert.match(service.state.outbound.open[6001].error, /SupplyCapExceeded/)
  // A mint is done only when Solana has finalized it.
  await until('a finalized mint', async () => { await service.outbound(); return service.state.outbound.from === '6001' })
  assert.deepEqual([service.state.outbound.done, Object.keys(service.state.outbound.open)], [['6002'], ['6001']])
  assert.equal(await connection.getAccountInfo(new PublicKey(refunds[0][1])), null) // The deposit is back.
  assert.equal(refunds.length, 1)
  // It finds the burns of others among the finalized records, passes over tiny ones and claims each once.
  await until('two finalized burns', async () => (await relay.burnRecords()).length === 2)
  await service.inbound()
  assert.deepEqual([service.state.inbound.done.length + service.state.inbound.open.length, broken], [2, false])
  assert.deepEqual(service.state.inbound.open.map(o => [o.tries, o.error]).filter(([tries]) => tries), [[1, 'Taira is away']])
  // Another process goes on from the same state.
  service = open()
  await service.inbound()
  assert.equal(service.state.inbound.open.length, 1) // Not yet: it waits after a failure.
  later = 60_000
  messages[3].provable = true
  await service.inbound() // Claims it,
  await service.inbound() // and sees that Taira has released it.
  await until('another finalized mint', async () => { await service.outbound(); return service.state.outbound.done.includes('6003') })
  const burns = claimed.size
  assert.deepEqual([service.state.inbound.open, service.state.inbound.done.length, service.state.outbound.from], [[], 2, '6001'])
  assert.equal(burns, 2)
  for (const locator of claimed.keys()) assert.equal(await connection.getAccountInfo(new PublicKey(locator)), null)
  assert.equal(await balance(b.wallet(bob.publicKey)), held + 25n)
  await service.inbound()
  await service.outbound()
  assert.deepEqual([claimed.size, refunds.length, await balance(b.wallet(bob.publicKey))], [burns, 1, held + 25n])
  // Taira's nodes do not take the recorded validators over, so the relayer does after a while.
  await service.validators()
  assert.equal(readFileSync(join(directory, 'noted-keys.json'), 'utf8'), '[]') // Nobody changed a key.
  const ours = b.locator(b.setEventId((await relay.recordedSet(epoch + 1)).body), relay.me)
  assert.notEqual(await connection.getAccountInfo(ours), null)
  await service.handover()
  assert.equal(await connection.getAccountInfo(ours), null) // Taira has the set, so the deposit is back.
  knownSet = epoch
  await service.handover()
  assert.deepEqual(handovers, [])
  later += 5 * 3_600_000
  await service.handover()
  assert.deepEqual(handovers, [String(ours)])
  assert.notEqual(await connection.getAccountInfo(ours), null) // Until Taira has the set.
  knownSet = epoch + 1
  await service.handover()
  assert.equal(await connection.getAccountInfo(ours), null)
  // All tasks together, with a status for the operator.
  const running = service.run({ validators: 1, boundary: 1, handover: 1, generations: 1, outbound: 1, inbound: 1 })
  await sleep(3_000)
  service.stop()
  await running
  const status = JSON.parse(readFileSync(join(directory, 'status.json')))
  assert.deepEqual(Object.values(status.tasks).map(t => t.error), Array(6).fill(null), JSON.stringify(status))
  assert.equal(status.bridge.generation, '6')
  assert.equal(said.filter(line => line === 'minted message 6000').length, 1)
  checks += 28
  if (process.env.SCCP_PACKED) await packed({ relay, b, config, node, claimed, message: messages[4], claimable: burns })
  node.close()
  node.closeAllConnections()
}

/**
 * The packed program alone in a directory, as systemd starts it. Only the genesis hash that the cluster names is changed on
 * the way, because the program accepts no other cluster than testnet, and the command of Taira is a stand-in.
 */
async function packed({ relay, b, config, node, claimed, message, claimable }) {
  const home = mkdtempSync(join(temp, 'packed-')), at = name => join(home, name), directory = at('state'), torii = `http://127.0.0.1:${node.address().port}`
  let away = false, wire = 0
  const cluster = createServer(async (request, response) => {
    let text = ''
    for await (const part of request) text += part
    if (away) return response.writeHead(503).end()
    const { method, id } = JSON.parse(text)
    if (method === 'getGenesisHash') return response.end(JSON.stringify({ jsonrpc: '2.0', id, result: SOLANA_TESTNET.genesis }))
    if (method.startsWith('send')) wire++
    response.end(await (await fetch(connection.rpcEndpoint, { method: 'POST', headers: { 'content-type': 'application/json' }, body: text })).text())
  })
  await new Promise(done => cluster.listen(0, '127.0.0.1', done))
  copyFileSync(process.env.SCCP_PACKED, at('relayer.mjs'))
  mkdirSync(at('keys'))
  writeFileSync(at('keys/solana.json'), JSON.stringify([...relayer.secretKey]), { mode: 0o600 })
  writeFileSync(at('iroha'), `#!/bin/sh
all="$*"
echo "$all" >> ${at('commands')}
case "$all" in
  *export-cut*) out=\${all#*--output }; echo cut > "\${out%% *}"; echo '{"at_height":5}' ;;
  *" ledger asset list "*) echo '{"items": [{"asset": "6TEAJqbb8oEPmLncoNiMRbLEK6tw", "quantity": "100"}]}' ;;
  *" claim "*) locator=\${all#*--tx-hash }; echo "\${locator%% *}" >> ${at('claims')}; echo '{"state": "awaiting_reconciliation"}' ;;
esac
`)
  chmodSync(at('iroha'), 0o755)
  const genesis = { signed_genesis: '/g', genesis_manifest: '/m', genesis_public_key: 'k', genesis_hash: 'h', world_schema_hash: 'w' }
  writeFileSync(at('settings.json'), JSON.stringify({
    rpc: `http://127.0.0.1:${cluster.address().port}`, websocket: `ws://127.0.0.1:${port + 1}`, keypair: '$CREDENTIALS_DIRECTORY/solana.json', program: String(program), config: config.toString('hex'),
    taira: torii, directory: '$STATE_DIRECTORY', iroha: { path: at('iroha'), config: '/c', exporter: '/e', genesis }, limits: { smallest_claim_xor: 0.000001 },
  }))
  const lines = path => existsSync(path) ? readFileSync(path, 'utf8').trim().split('\n') : []
  // Taira's stand-in releases a burn as soon as the command has claimed it.
  claimed.clear()
  const release = setInterval(() => {
    if (!existsSync(join(directory, 'state.json'))) return
    for (const burn of JSON.parse(readFileSync(join(directory, 'state.json'))).inbound.open) if (lines(at('claims')).includes(burn.locator)) claimed.set(burn.locator, burn.message)
  }, 200)
  let output = '', child
  const start = () => {
    child = spawn(process.execPath, ['relayer.mjs', 'settings.json'], { cwd: home, env: { PATH: process.env.PATH, CREDENTIALS_DIRECTORY: at('keys'), STATE_DIRECTORY: directory }, stdio: ['ignore', 'pipe', 'pipe'] })
    for (const stream of [child.stdout, child.stderr]) stream.on('data', data => { output += data; if (process.env.VERBOSE) process.stdout.write(data) })
    child.over = new Promise(done => child.once('exit', (code, signal) => done(code ?? signal)))
  }
  const says = text => until(`"${text}"`, () => { if (child.exitCode !== null) throw Error(`the packed program ended:\n${output}`); return output.includes(text) })
  const held = await balance(b.wallet(bob.publicKey))
  try {
    away = true
    start()
    await says('the start waits')
    away = false
    message.provable = true
    // It dies as soon as it has sent the mint or anything else for it, before it has noted that.
    const sent = wire
    await until('a first transaction', () => wire > sent)
    child.kill('SIGKILL')
    assert.equal(await child.over, 'SIGKILL')
    writeFileSync(join(directory, 'cut-1-0.nrt'), 'left')
    output = ''
    start()
    await until('all transfers', async () => {
      if (child.exitCode !== null) throw Error(`the packed program ended:\n${output}`)
      const state = existsSync(join(directory, 'state.json')) && JSON.parse(readFileSync(join(directory, 'state.json')))
      return state && state.inbound.open.length === 0 && state.inbound.done.length === claimable && state.outbound.done.includes('6004')
    }, 240)
    assert.equal(await balance(b.wallet(bob.publicKey)), held + 17n, 'one mint')
    assert.equal(new Set(lines(at('claims'))).size, claimable)
    for (const locator of claimed.keys()) assert.equal(await connection.getAccountInfo(new PublicKey(locator)), null)
    child.kill('SIGTERM')
    assert.equal(await child.over, 0, output)
    const status = JSON.parse(readFileSync(join(directory, 'status.json')))
    assert.deepEqual(Object.values(status.tasks).map(task => task.error), Array(7).fill(null), JSON.stringify(status))
    assert.deepEqual(readdirSync(directory).filter(name => name.startsWith('cut-')), [])
    for (const name of readdirSync(directory)) assert.equal(statSync(join(directory, name)).mode & 0o077, 0, name)
    assert(!output.includes(readFileSync(at('keys/solana.json'), 'utf8')))
    checks += 8
    measured['packed relayer'] = `killed once, ${wire - sent} transactions sent, ${lines(at('commands')).length} commands`
  } finally {
    clearInterval(release)
    child?.kill('SIGKILL')
    cluster.close()
    cluster.closeAllConnections()
  }
}

/** Repeat `test` until it holds, for a minute or as long as given. */
async function until(what, test, seconds = 60) {
  for (const end = Date.now() + 1000 * seconds; !await test();) {
    if (Date.now() > end) throw Error(`${what} did not happen`)
    await sleep(500)
  }
}

/** The token's name, which wallets read from another program that somebody else can upgrade. */
async function describe(b, me) {
  const changed = at => { const ix = b.describe(me); ix.keys[at] = { ...ix.keys[at], pubkey: Keypair.generate().publicKey }; return ix }
  await send('name another mint', changed(2), { refused: 'BadAccount' })
  await send('name through another program', changed(4), { refused: 'BadAccount' })
  // A program gets an account writable if one place in its list says so: here that would be the mint.
  const mintAsMetadata = b.describe(me)
  mintAsMetadata.keys[3] = { ...mintAsMetadata.keys[3], pubkey: b.mint }
  await send('name inside the mint', mintAsMetadata, { refused: 'BadAccount' })
  const extra = b.describe(me)
  extra.data = Buffer.concat([extra.data, Buffer.from('x')])
  await send('choose the name', extra, { refused: 'BadInstruction' })
  const mint = (await connection.getAccountInfo(b.mint)).data
  const before = await connection.getBalance(me)
  await send('describe', b.describe(me))
  measured['describe'] += `, ${(before - await connection.getBalance(me)) / 1e9} SOL`
  assert((await connection.getAccountInfo(b.mint)).data.equals(mint))
  const { data, owner } = await connection.getAccountInfo(b.metadata), text = data.subarray(65)
  const length = text.readUInt32LE(0), name = text.subarray(4, 4 + length), symbol = text.subarray(8 + length, 8 + length + text.readUInt32LE(4 + length))
  const clean = bytes => bytes.toString().replace(/\0+$/, '')
  assert.deepEqual([String(owner), String(new PublicKey(data.subarray(1, 33))), String(new PublicKey(data.subarray(33, 65)))], [METADATA, String(b.address), String(b.mint)])
  assert.deepEqual([clean(name), clean(symbol)], ['Taira XOR', 'XOR'])
  // Name 36, symbol 14 and address 204 bytes, fee 2, no creators 1, then: sold once, mutable.
  assert.deepEqual([...data.subarray(65 + 36 + 14 + 204, 65 + 36 + 14 + 204 + 5)], [0, 0, 0, 0, 0])
  await send('describe twice', b.describe(me), { refused: '{"InstructionError":[1,{"Custom":0}]}' }) // The account exists.
  checks += 4
}

async function main() {
  for (const started = Date.now(); ;) {
    try { if (await connection.getSlot() > 2) break } catch {}
    if (Date.now() - started > 90_000 || validator.exitCode !== null) throw Error('validator did not start\n' + validatorLog)
    await sleep(300)
  }
  await send('fund', [relayer, alice].map(k => SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: k.publicKey, lamports: 20e9 })), { signers: [payer] })

  // --- Deployment -----------------------------------------------------------------------------
  const network = '11'.repeat(32), instance = '77'.repeat(32)
  const start = await clock()
  const small = [1, 4], large = [10, 31], other = [50, 4]
  const k4 = await nx({ op: 'keys', committee: small }), k31 = await nx({ op: 'keys', committee: large })
  const fields = {
    tairaNetworkId: hex(network), consensusInstance: hex(instance), networkTag: SOLANA_TESTNET.tag, routeRevision: 1,
    maxWrappedSupply: 10_000_000_000n, generation: 1, committeeRoot: hex(k4.root), startHeight: 90, untilMs: start + 3_600_000,
  }
  const config = encodeConfig(fields)
  const b = bind(web3, keccak, program, config)
  const me = relayer.publicKey
  await send('bad config', bind(web3, keccak, program, encodeConfig({ ...fields, untilMs: 1 })).initialize(me), { refused: 'BadConfig' })
  await send('unknown network', bind(web3, keccak, program, encodeConfig({ ...fields, networkTag: 0x44 })).initialize(me), { refused: 'WrongChain' })
  await send('upgradeable program', bind(web3, keccak, upgradeable, config).initialize(me), { refused: 'ProgramUpgradeable' })
  // `--bpf-program` keeps an authority of zeros, so remove it like a deployment does.
  const loader = new PublicKey('BPFLoaderUpgradeab1e11111111111111111111111')
  await send('remove the upgrade authority', new web3.TransactionInstruction({
    programId: loader, data: Buffer.from([4, 0, 0, 0]), // SetAuthority without a new authority
    keys: [
      { pubkey: PublicKey.findProgramAddressSync([program.toBuffer()], loader)[0], isSigner: false, isWritable: true },
      { pubkey: payer.publicKey, isSigner: true, isWritable: false },
    ],
  }), { signers: [payer] })
  // Lamports sent to the address first must not stop the deployment.
  await send('prefund the bridge address', SystemProgram.transfer({ fromPubkey: me, toPubkey: b.address, lamports: 1_000_000 }))
  await send('initialize', b.initialize(me))
  await send('initialize twice', b.initialize(me), { refused: 'AlreadyInitialized' })
  const mint = (await connection.getParsedAccountInfo(b.mint)).value.data.parsed.info
  assert.deepEqual([mint.mintAuthority, mint.freezeAuthority, mint.decimals, mint.supply], [String(b.address), null, 9, '0'])
  if (metadata) await describe(b, me)
  const state = async () => decodeBridge((await connection.getAccountInfo(b.address)).data)
  assert.equal((await state()).high, 89n)

  // --- Certificates ---------------------------------------------------------------------------
  const common = { network, destination: b.address.toBuffer().toString('hex') }
  const certify = async fields => {
    const c = await nx({ op: 'certificate', network, instance, validity_ms: 1_800_000, ...fields })
    const answer = hex(await hints.ask(c.message))
    assert.deepEqual(hint(hex(c.message)), answer)
    return { qc: hex(c.qc), header: hex(c.header), signature: hex(c.signature), hint: answer }
  }
  const transfer = async (nonce, amount, recipient, deadline_ms) => {
    const t = await nx({ op: 'transfer', ...common, nonce, amount, deadline_ms, recipient: recipient.toBuffer().toString('hex') })
    return { ...t, id: hex(t.id), nonce, amount, recipient }
  }
  const proof = async (t, height, index, at = height) => {
    const p = hex((await nx({ op: 'proof', height, index, at })).proof), payload = hex(t.payload)
    return Buffer.concat([be(payload.length, 2), payload, p])
  }
  const soon = start + 3_000_000
  const first = [
    await transfer(0, 5_000_000_000, bob.publicKey, soon), await transfer(1, 2_000_000_000, alice.publicKey, soon),
    await transfer(2, 1_000_000_000, bob.publicKey, 1_000), await transfer(3, 3_000_000_001, bob.publicKey, soon),
  ]
  await nx({ op: 'block', height: 100, leaves: first.map(t => t.leaf) })
  const c100 = await certify({ committee: small, height: 100, timestamp_ms: start, generation: 1 })

  await send('checkpoint without its committee', b.submitCheckpoint(me, c100), { refused: 'BadAccount' })
  await send('wrong committee keys', b.registerCommittee(me, hex(k4.root), hex(k31.keys).subarray(0, 192)), { refused: 'BadAccount' })
  await send('unsorted committee keys', b.registerCommittee(me, hex(k4.root), Buffer.concat([hex(k4.keys).subarray(48), hex(k4.keys).subarray(0, 48)])), { refused: 'BadCommittee' })
  await fund('a committee', b.committee(hex(k4.root)))
  await send('register 4 keys', b.registerCommittee(me, hex(k4.root), hex(k4.keys)))
  await send('register again', b.registerCommittee(me, hex(k4.root), hex(k4.keys)), { refused: 'NothingToDo' })
  const flip = (c, field, at) => { const copy = Buffer.from(c[field]); copy[at] ^= 1; return { ...c, [field]: copy } }
  await send('a wrong hint', b.submitCheckpoint(me, flip(c100, 'hint', 0)), { refused: 'BadHint' })
  await send('a hint of zeros', b.submitCheckpoint(me, { ...c100, hint: Buffer.alloc(288) }), { refused: 'BadHint' })
  const forged = await certify({ committee: other, height: 100, timestamp_ms: start, generation: 1 })
  await send('a signature of other keys', b.submitCheckpoint(me, { ...c100, signature: forged.signature }), { refused: 'BadSignature' })
  await send('another committee', b.submitCheckpoint(me, forged), { refused: 'BadAccount' })
  await send('a signature that is no point', b.submitCheckpoint(me, flip(c100, 'signature', 95)), { refused: 'BadSignature' })
  const forgedHeader = flip(c100, 'header', 80)
  await send('a changed header', b.submitCheckpoint(me, { ...forgedHeader, hint: hex(await hints.ask(message(forgedHeader, instance))) }), { refused: 'BadSignature' })
  await send('use before the checkpoint', b.finalize(me, 100, first[0], await proof(first[0], 100, 0)), { refused: 'UnknownCheckpoint' })
  await send('checkpoint, 3 of 4 signers', b.submitCheckpoint(me, c100))
  await send('checkpoint replay', b.submitCheckpoint(me, c100), { refused: 'NothingToDo' })
  assert.equal((await state()).high, 100n)

  // --- Mint -----------------------------------------------------------------------------------
  const p0 = await proof(first[0], 100, 0)
  await send('mint to a stranger', b.finalize(me, 100, { ...first[0], recipient: relayer.publicKey }, p0), { refused: 'BadAccount' })
  const wrongAmount = Buffer.from(p0); wrongAmount[2 + 55] ^= 1
  await send('a changed amount', b.finalize(me, 100, first[0], wrongAmount), { refused: 'BadProof' })
  await send('trailing proof bytes', b.finalize(me, 100, first[0], Buffer.concat([p0, Buffer.from([0])])), { refused: 'BadInstruction' })
  await send('mint, new wallet', b.finalize(me, 100, first[0], p0))
  assert.equal(await balance(b.wallet(bob.publicKey)), 5_000_000_000n)
  const minted = b.eventId(5, finalizedBody(first[0]))
  const mintRecord = (await connection.getAccountInfo(b.event(minted))).data
  assert.deepEqual([mintRecord.subarray(8, 40), mintRecord[40], mintRecord.subarray(41)], [b.address.toBuffer(), 5, finalizedBody(first[0])])
  await send('mint without its record', b.finalize(me, 100, { ...first[1], amount: 1 }, await proof(first[1], 100, 1)), { refused: 'BadAccount' })
  await send('mint twice', b.finalize(me, 100, first[0], p0), { refused: 'AlreadyConsumed' })
  await send('void a minted nonce', b.voidExpired(me, 100, 0, first[0].id, p0), { refused: 'DeadlineNotReached' })
  await send('mint, second', b.finalize(me, 100, first[1], await proof(first[1], 100, 1)))
  await send('mint after the deadline', b.finalize(me, 100, first[2], await proof(first[2], 100, 2)), { refused: 'DeadlinePassed' })
  await send('mint above the cap', b.finalize(me, 100, first[3], await proof(first[3], 100, 3)), { refused: 'SupplyCapExceeded' })

  // --- Void -----------------------------------------------------------------------------------
  const p2 = await proof(first[2], 100, 2)
  await send('void with another nonce', b.voidExpired(me, 100, 5, first[2].id, p2), { refused: 'BadNonce' })
  await send('void an expired message', b.voidExpired(me, 100, 2, first[2].id, p2))
  await send('void twice', b.voidExpired(me, 100, 2, first[2].id, p2), { refused: 'AlreadyConsumed' })
  await send('void frozen while live', b.voidFrozen(me, 10, 5), { refused: 'NotFrozen' })

  // --- Control and an older block through a staged history proof --------------------------------
  const pause = await nx({ op: 'control', ...common, nonce: 1, track: 1, paused: 1, fast_pause_until_ms: 0 })
  const resume = await nx({ op: 'control', ...common, nonce: 2, track: 1, paused: 0, fast_pause_until_ms: 0 })
  await nx({ op: 'block', height: 101, leaves: [pause.leaf] })
  const late = await transfer(4, 1_000_000_000, bob.publicKey, soon)
  await nx({ op: 'block', height: 102, leaves: [late.leaf, resume.leaf] })
  for (let h = 103; h < 140; h++) await nx({ op: 'block', height: h, leaves: ['ab'.repeat(32)] })
  const c140 = await certify({ committee: small, height: 140, timestamp_ms: start, generation: 1 })
  await send('checkpoint without messages', b.submitCheckpoint(me, c140))
  const controlProof = async (c, height, index) => Buffer.concat([hex(c.head), hex((await nx({ op: 'proof', height, index, at: 140 })).proof)])
  await send('pause', b.applyControl(140, await controlProof(pause, 101, 0)))
  const old = await proof(late, 102, 0, 140)
  await send('mint while paused', b.finalize(me, 140, late, old), { refused: 'MintingIsPaused' })
  await send('resume', b.applyControl(140, await controlProof(resume, 102, 1)))
  await send('a stale control', b.applyControl(140, await controlProof(pause, 101, 0)), { refused: 'StaleControl' })
  assert.deepEqual([(await state()).parliamentPaused, (await state()).controlNonce], [false, 2n])
  await send('stage a proof', [b.writeBuffer(me, 7, old.length, 0, old.subarray(0, 300)), b.writeBuffer(me, 7, old.length, 300, old.subarray(300))])
  await send('write into the buffer of another', { ...b.writeBuffer(alice.publicKey, 7, old.length, 0, old.subarray(0, 9)), keys: [{ pubkey: alice.publicKey, isSigner: true, isWritable: true }, { pubkey: b.buffer(me, 7), isSigner: false, isWritable: true }, { pubkey: SystemProgram.programId, isSigner: false, isWritable: false }] }, { signers: [alice], refused: 'BadAccount' })
  await send('mint from an older block, staged proof', b.finalize(me, 140, late, { buffer: b.buffer(me, 7) }))
  await send('close the buffer', b.closeBuffer(me, 7))
  assert.equal(await connection.getAccountInfo(b.buffer(me, 7)), null)

  // --- Burn and witness -------------------------------------------------------------------------
  const home = Buffer.alloc(50, 0x5a)
  const burn = (nonce, amount, owner = alice) => {
    const payload = burnPayload(SOLANA_TESTNET, 1, nonce, amount, owner.publicKey.toBuffer(), home)
    const body = burnBody(keccak, SOLANA_TESTNET, new PublicKey(SOLANA_TESTNET.genesis).toBuffer(), hex(network), payload), id = b.eventId(1, body)
    return { payload, body, id, ix: b.transferToTaira(me, owner.publicKey, nonce, amount, home, b.event(id)) }
  }
  const both = { signers: [relayer, alice] }
  const out = burn(12345678901234n, 750_000_000)
  await send('burn nothing', burn(1, 0).ix, { ...both, refused: 'BadAmount' })
  await send('burn more than held', burn(1, 2_000_000_001).ix, { ...both, refused: JSON.stringify({ InstructionError: [1, { Custom: 1 }] }) })
  await send('witness of a burn that did not happen', b.createWitness(me, out.id, me), { refused: 'BadAccount' })
  await send('burn', out.ix, both)
  assert.equal(await balance(b.wallet(alice.publicKey)), 1_250_000_000n)
  await send('burn with a used nonce', out.ix, { ...both, refused: 'BadNonce' })
  const record = (await connection.getAccountInfo(b.event(out.id))).data
  assert.deepEqual([record.subarray(8, 40), record[40], record.subarray(41)], [b.address.toBuffer(), 1, out.body])
  const seen = await nx({ op: 'inbound', network, payload: out.payload.toString('hex') })
  assert.equal(seen.id, h(out.body.subarray(0, 32)))
  assert.deepEqual([seen.nonce, seen.amount, seen.sender, seen.recipient], ['12345678901234', '750000000', alice.publicKey.toBuffer().toString('hex'), home.toString('hex')])
  await send('prefund a witness', SystemProgram.transfer({ fromPubkey: me, toPubkey: b.witness(out.id, me), lamports: 1_000_000 }))
  await prove('transfer', b, out.id)
  await send('witness of another relayer', b.createWitness(alice.publicKey, out.id, alice.publicKey), { signers: [alice] })
  // Only the owner of a witness writes its locator, and only the witness of that address counts.
  const noted = async () => h((await connection.getAccountInfo(b.locator(out.id, me))).data), note = await noted()
  const locate = change => { const ix = b.locate(out.id, me); change(ix.keys); return ix }
  await send('the locator of another relayer', locate(keys => { keys[0].pubkey = alice.publicKey }), { signers: [alice], refused: 'BadAccount' })
  await send('the locator without a signature', locate(keys => { keys[0].isSigner = false }), { signers: [alice], refused: '{"InstructionError":[1,"MissingRequiredSignature"]}' })
  await send('the locator under another witness', locate(keys => { keys[1].pubkey = Keypair.generate().publicKey }), { refused: 'BadAccount' })
  assert.equal(await noted(), note)
  await send('a witness twice', b.createWitness(me, out.id, me), { refused: JSON.stringify({ InstructionError: [1, { Custom: 0 }] }) })
  assert.equal((await connection.getAccountInfo(b.witness(out.id, me))).data.length, NONCE_ACCOUNT_LENGTH)
  await prove('mint', b, minted)

  // --- Validator set ----------------------------------------------------------------------------
  const { current } = await connection.getVoteAccounts()
  const votes = await Promise.all(current.map(async v => {
    const address = new PublicKey(v.votePubkey), { data } = await connection.getAccountInfo(address)
    return voteRecord(address.toBuffer(), data, BigInt(v.activatedStake))
  }))
  if (alpenglow) assert(votes.some(v => v.subarray(64, 112).some(x => x !== 0)))
  const { epoch } = await connection.getEpochInfo()
  const set = setBody(keccak, epoch + 1, votes), addresses = votes.map(v => new PublicKey(v.subarray(0, 32)))
  const append = (votes, restart) => b.appendSet(me, epoch + 1, votes, restart)
  await send('continue a set that never began', append(addresses, false), { refused: 'BadAccount' })
  await send('a set account of the other epochs', b.appendSet(me, epoch, [], true), { refused: 'BadAccount' })
  await send('begin a set', append([], true))
  await send('an incomplete set', b.finishSet(me, setBody(keccak, epoch + 1, [])), { refused: 'IncompleteSet' })
  // The RPC names staked accounts that Solana does not admit to the epoch.
  await send('add the vote accounts', append([...addresses, me].sort((x, y) => Buffer.compare(x.toBuffer(), y.toBuffer())), false))
  const holder = async () => decodeSet((await connection.getAccountInfo(b.setAccount(me, epoch + 1))).data)
  const mine = await holder()
  assert.deepEqual([mine.epoch, mine.records.map(h), h(mine.body), mine.recorded], [epoch + 1, votes.map(h), h(set), false])
  await send('add a vote account twice', append(addresses, false), { refused: 'BadAccount' })
  await send('record under another content', b.finishSet(me, setBody(keccak, epoch + 3, votes)), { refused: 'BadAccount' })
  const relay = new Relayer({ web3, keccak, connection, signer: alice, b })
  await send('another relayer reads the set', b.appendSet(alice.publicKey, epoch + 1, addresses, true), { signers: [alice] })
  assert.equal(await relay.recordedSet(epoch + 1), null)
  await fund('the record of the set', b.epochAccount(epoch + 1), b.event(b.setEventId(set)))
  assert.equal(await relay.recordedSet(epoch + 1), null)
  await send('record the set', b.finishSet(me, set))
  await send('record the set twice', b.finishSet(alice.publicKey, set), { signers: [alice], refused: 'NothingToDo' })
  await send('replace the recorded set', append([], true), { refused: 'NothingToDo' })
  assert.deepEqual(await holder(), { ...mine, recorded: true })
  // Another relayer adds only its witness.
  await fund('a witness', b.witness(b.setEventId(set), alice.publicKey), b.locator(b.setEventId(set), alice.publicKey))
  const recorded = await relay.recordSet()
  assert.deepEqual([recorded.epoch, recorded.validators, recorded.id], [epoch + 1, votes.length, b.setEventId(set)])
  const spent = async () => decodeLocator((await connection.getAccountInfo(recorded.locator)).data).spentSlot
  const once = await spent()
  await sleep(500)
  assert.deepEqual(await relay.recordSet(), recorded) // Only spends the nonce again.
  assert.notEqual(await spent(), once)
  checks += 5
  assert.deepEqual((await connection.getAccountInfo(b.event(b.setEventId(set)))).data.subarray(8), Buffer.concat([Buffer.alloc(32), Buffer.from([6]), set]))
  await prove('validator set', b, b.setEventId(set), { epoch: epoch + 1, votes: votes.map(h) })

  // --- Rotation to the largest committee --------------------------------------------------------
  const rotation = await certify({ committee: small, height: 150, timestamp_ms: start, generation: 1, next: large })
  // The record of a rotation commits to the installation time, which the relayer reads and retries.
  const rotated = await rotate('rotation', b, rotation, state)
  const installed = await state()
  assert.deepEqual([installed.generation, installed.start, installed.root, installed.untilMs], [2n, 151n, k31.root, BigInt(start + 1_800_000)])
  await send('an old generation', b.submitCheckpoint(me, await certify({ committee: small, height: 155, timestamp_ms: start, generation: 1 })), { refused: 'CommitteeNotAccepted' })
  await send('an old checkpoint', b.finalize(me, 100, first[3], await proof(first[3], 100, 3)), { refused: 'CommitteeNotAccepted' })
  const keys = hex(k31.keys)
  await send('stage 31 keys, part 1', b.writeBuffer(me, 8, keys.length, 0, keys.subarray(0, 900)))
  await send('stage 31 keys, part 2', b.writeBuffer(me, 8, keys.length, 900, keys.subarray(900)))
  await send('register 31 keys', b.registerCommittee(me, hex(k31.root), { buffer: b.buffer(me, 8) }))
  const newest = await transfer(5000, 1, bob.publicKey, soon)
  await nx({ op: 'block', height: 160, leaves: [newest.leaf] })
  const c160 = await certify({ committee: large, height: 160, timestamp_ms: start, generation: 2 })
  await send('checkpoint, 21 of 31 signers', b.submitCheckpoint(me, c160))
  await send('mint under the new committee', b.finalize(me, 160, newest, await proof(newest, 160, 0)))

  // --- The relayer --------------------------------------------------------------------------------
  const queued = []
  for (let i = 0; i < 5; i++) queued.push(await transfer(5001 + i, 1_000 + i, bob.publicKey, soon))
  await nx({ op: 'block', height: 170, leaves: queued.map(t => t.leaf) })
  for (let height = 171; height < 180; height++) await nx({ op: 'block', height, leaves: ['ab'.repeat(32)] })
  const bundle = (i, at) => nx({
    op: 'bundle', id: h(queued[i].id), payload: queued[i].payload, deadline_ms: soon, height: 170, index: i, at,
    certificate: { network, instance, validity_ms: 1_800_000, committee: large, height: at, timestamp_ms: start, generation: 2 },
  })
  const held = await balance(b.wallet(bob.publicKey))
  // The block itself, then a later block, whose proof needs a buffer account.
  await fund('the record of a mint', b.checkpoint(170), b.event(b.eventId(5, finalizedBody(queued[0]))))
  for (const [i, at] of [[0, 170], [4, 180]]) {
    const minted = await relay.mint(await bundle(i, at), hex(instance))
    assert.deepEqual([minted.nonce, minted.amount], [BigInt(5001 + i), BigInt(1_000 + i)])
    checks++
  }
  await relay.mint(await bundle(4, 180), hex(instance)) // Already minted, so it does nothing.
  assert.equal(await balance(b.wallet(bob.publicKey)), held + 2_004n)

  // --- Taira's daily generations ------------------------------------------------------------------
  // Four generations pass while nobody relays, one of them with the same keys. The bridge takes them only in order.
  const more = [[small, large], [small, small], [large, small], [small, large]].map(([next, committee], i) => ({ next, committee, height: 200 + 10 * i, generation: 2 + i }))
  const page = await Promise.all(more.map(async r => ({ certificate: (await nx({ op: 'bundle', id: '00', payload: '', deadline_ms: 0, height: 170, index: 0, at: r.height,
    certificate: { network, instance, validity_ms: 1_800_000, timestamp_ms: start, ...r } })).certificate })))
  const asked = [], rotations = async after => { asked.push(after); return page.slice(Number(after) - 2) }
  const later = await transfer(5010, 77, bob.publicKey, soon)
  await nx({ op: 'block', height: 250, leaves: [later.leaf] })
  const lateBundle = await nx({ op: 'bundle', id: h(later.id), payload: later.payload, deadline_ms: soon, height: 250, index: 0, at: 250,
    certificate: { network, instance, validity_ms: 1_800_000, committee: small, height: 250, timestamp_ms: start, generation: 6 } })
  await assert.rejects(relay.mint(lateBundle, hex(instance)), { code: 'CommitteeNotAccepted' }) // What happens without them.
  await assert.rejects(relay.sync(async () => page.slice(1), hex(instance)), /is at generation 2/) // A gap.
  await relay.mint(lateBundle, hex(instance), rotations)
  assert.deepEqual([(await state()).generation, (await state()).root, asked], [6n, k4.root, [2n]])
  assert.equal(await balance(b.wallet(bob.publicKey)), held + 2_004n + 77n)
  assert.equal((await relay.sync(rotations, hex(instance))).generation, 6n) // Nothing newer: no transaction.
  checks += 5

  // The relayer burns its own tokens and spends the witness, all that Taira needs for a claim.
  const own = await balance(b.wallet(alice.publicKey)), gone = await relay.burn(SOLANA_TESTNET, config, 1_000n, home)
  assert.equal(await balance(b.wallet(alice.publicKey)), own - 1_000n)
  const written = (await connection.getAccountInfo(b.event(gone.event))).data.subarray(73), told = await nx({ op: 'inbound', network, payload: h(written) })
  assert.deepEqual([told.amount, told.sender, told.recipient], ['1000', h(alice.publicKey.toBuffer()), h(home)])
  assert.equal(String(gone.locator), String(b.locator(gone.event, alice.publicKey)))
  // A spend without a note makes the next note wrong, so the relayer spends once more.
  const nonceOf = async () => (await connection.getNonce(b.witness(gone.event, alice.publicKey))).nonce
  const unspent = await nonceOf(), place = async () => decodeLocator((await connection.getAccountInfo(gone.locator)).data)
  await sleep(1000)
  await send('spend without a note', SystemProgram.nonceAdvance({ noncePubkey: b.witness(gone.event, alice.publicKey), authorizedPubkey: alice.publicKey }), { signers: [alice] })
  assert.notEqual(await nonceOf(), unspent)
  const stale = await place(), used = await nonceOf()
  assert.equal(await relay.setNonce(stale.nonceSlot, used), false)
  await relay.witness(gone.event)
  const cured = await place()
  assert(stale.nonceSlot < cured.originSlot && cured.originSlot < cured.spentSlot && cured.spentSlot === cured.nonceSlot)
  assert.equal(await relay.setNonce(cured.nonceSlot, await nonceOf()), true)
  checks += 7

  await unattended({ relay, b, transfer, soon, h, certificate: { network, instance, validity_ms: 1_800_000, committee: small, height: 260, timestamp_ms: start, generation: 6 }, config })

  await prove('rotation', b, rotated)

  // --- Equivocation freezes the bridge ----------------------------------------------------------
  await nx({ op: 'block', height: 250, leaves: ['cd'.repeat(32)] })
  const conflict = await certify({ committee: small, height: 250, timestamp_ms: start, generation: 6 })
  await send('two headers at one height', b.submitCheckpoint(me, conflict))
  assert.deepEqual([(await state()).equivocated, (await state()).untilMs], [true, 0n])
  await send('checkpoint after the latch', b.submitCheckpoint(me, c160), { refused: 'Equivocated' })
  await send('void frozen over a minted nonce', b.voidFrozen(me, 0, 10), { refused: 'AlreadyConsumed' })
  await send('void frozen across pages', b.voidFrozen(me, 2040, 10), { refused: 'BadRange' })
  await send('void frozen', b.voidFrozen(me, 5, 256))
  await prove('void', b, b.eventId(3, Buffer.concat([be(5, 8), be(256, 8), Buffer.alloc(32)])))
  await send('burn after the latch', burn(2, 250_000_000).ix, both)
  const supply = BigInt((await connection.getTokenSupply(b.mint)).value.amount)
  assert.equal(supply, await balance(b.wallet(alice.publicKey)) + await balance(b.wallet(bob.publicKey)))
  assert.equal((await state()).opCount, process.env.SCCP_PACKED ? 18n : 17n) // The packed program minted one more.
}

const h = b => Buffer.from(b).toString('hex')
const captured = []

/** Create a witness of an event and send the transaction that a block can only contain if it exists. */
async function prove(name, b, id, more = {}) {
  const me = relayer.publicKey, address = b.witness(id, me)
  const opened = await send(`witness, ${name}`, b.createWitness(me, id, me))
  const nonce = await connection.getNonce(address)
  assert.equal(String(nonce.authorizedPubkey), String(me))
  // The nonce hides the hash of the parent block, which Taira needs to tell it from a block hash.
  const { value: [created] } = await connection.getSignatureStatuses([opened])
  const place = async () => decodeLocator((await connection.getAccountInfo(b.locator(id, me))).data)
  assert.deepEqual(await place(), { nonceSlot: created.slot, spentSlot: 0, originSlot: 0 })
  let holder
  for (let i = 0; !holder; i++) {
    holder = await connection.getBlock(created.slot, { commitment: 'confirmed', transactionDetails: 'none', rewards: false, maxSupportedTransactionVersion: 0 }).catch(() => null)
    if (!holder) { assert(i < 60, 'the block of the witness is not available'); await sleep(200) }
  }
  const before = new PublicKey(holder.previousBlockhash).toBuffer()
  assert.equal(new PublicKey(durableNonce(before)).toBase58(), nonce.nonce)
  await sleep(1500) // A nonce cannot advance twice under one blockhash.
  const advance = new VersionedTransaction(new TransactionMessage({
    payerKey: me, recentBlockhash: nonce.nonce,
    instructions: [SystemProgram.nonceAdvance({ noncePubkey: address, authorizedPubkey: me }), b.locate(id, me)],
  }).compileToLegacyMessage())
  advance.sign([relayer])
  const signature = await connection.sendTransaction(advance, { skipPreflight: true })
  for (let i = 0; ; i++) {
    const { value: [status] } = await connection.getSignatureStatuses([signature])
    if (status?.confirmationStatus === 'confirmed' || status?.confirmationStatus === 'finalized') {
      assert.equal(status.err, null)
      assert.deepEqual(await place(), { nonceSlot: status.slot, spentSlot: status.slot, originSlot: created.slot })
      break
    }
    assert(i < 60, 'the witness transaction was not included')
    // A busy cluster can drop it, and it is early if the blockhash is still the one of the nonce. The relayer sends it again as well.
    if (i % 10 === 9) await connection.sendTransaction(advance, { skipPreflight: true }).catch(() => {})
    await sleep(500)
  }
  checks += 2
  if (alpenglow) captured.push({ name, authority: h(me.toBuffer()), nonce_preimage: h(before), event: h((await connection.getAccountInfo(b.event(id))).data.subarray(8)), ...more, ...await certified(signature, advance) })
}

/** Read the block of a transaction from the repair port and prove the transaction in it. */
async function certified(signature, sent) {
  const [node] = await connection.getClusterNodes()
  const { result: [raw] } = await (await fetch(connection.rpcEndpoint, {
    method: 'POST', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'getClusterNodes' }),
  })).json()
  const [address, udp] = raw.serveRepair.split(':')
  const peer = new RepairClient({ address, port: Number(udp), identity: new PublicKey(node.pubkey).toBuffer() })
  const { value: [{ slot }] } = await connection.getSignatureStatuses([signature])
  for (let i = 0; await connection.getSlot('finalized') < slot + 6; i++) { assert(i < 100); await sleep(200) }
  const read = async at => {
    const raw = await peer.block(at), shreds = raw?.map(parseShred)
    if (!shreds) return null
    const parts = components(shreds).map(c => ({ ...c, marker: marker(c.bytes) }))
    const parent = parts.find(c => c.marker?.kind === 'header').marker
    return { raw, shreds, parts, parent, tree: blockTree(setRoots(shreds), parent.parentSlot, parent.parentId) }
  }
  const started = Date.now(), block = await read(slot)
  assert(block, 'the repair port did not serve the block')
  assert(block.shreds.every(s => s.version === raw.shredVersion))
  const served = await peer.parent(slot, block.tree.id)
  assert.deepEqual([served.count, served.parentSlot], [setRoots(block.shreds).length, block.parent.parentSlot])
  let final
  for (let at = slot + 1; at < slot + 6 && !final; at++) {
    const footer = (await read(at))?.parts.find(c => c.marker?.kind === 'footer')?.marker
    if (footer?.final?.slot === BigInt(slot)) final = footer.final
  }
  assert(final, 'no later block carries the certificate')
  assert(final.blockId.equals(block.tree.id), 'the certificate names another block')
  const [{ votePubkey, activatedStake }] = (await connection.getVoteAccounts()).current
  const vote = (await connection.getAccountInfo(new PublicKey(votePubkey))).data
  assert.deepEqual([vote.readUInt32LE(0), vote[144]], [3, 1])
  const blsKey = vote.subarray(145, 193).toString('hex')
  const wire = Buffer.from(sent.serialize())
  const part = block.parts.find(c => !c.marker && c.bytes.includes(wire))
  assert(part, 'the transaction is not in the block')
  const checkSignature = (kind, a) => nx({ op: 'verify', key: blsKey, signature: a.signature.toString('hex'), message: voteMessage(kind, final.slot, raw.shredVersion, final.blockId).toString('hex') })
  const signatures = final.notar ? [await checkSignature('final', final.final), await checkSignature('notar', final.notar)] : [await checkSignature('notar', final.final)]
  assert(signatures.every(s => s.valid), 'certificate signature')
  measured[`certified block ${slot}`] = `slot ${slot}, ${block.shreds.length} shreds, ${final.notar ? 'slow' : 'fast'} finality, transaction in shreds ${part.from}..${part.to}, read in ${Date.now() - started} ms`
  checks++
  peer.close()
  const footer = block.parts.find(c => c.marker?.kind === 'footer')
  const at = c => ({ from: c.from, to: c.to }), aggregate = a => ({ signature: h(a.signature), bitmap: h(a.bitmap) })
  return {
    slot, shred_version: raw.shredVersion, block_id: h(block.tree.id), certificate: { final: aggregate(final.final), notar: final.notar && aggregate(final.notar) },
    parent: { slot: String(block.parent.parentSlot), block_id: h(block.parent.parentId) },
    shreds: block.raw.map(h), component: at(part), footer: { ...at(footer), time_nanos: String(footer.marker.timeNanos) },
    transaction: h(wire), validators: [{ vote: h(new PublicKey(votePubkey).toBuffer()), bls_key: blsKey, stake: String(activatedStake) }],
  }
}

/** `m` of a certificate, for a header that no committee signed. */
function message(c, instance) {
  const sha = (...parts) => { const h = require('node:crypto').createHash('sha256'); parts.forEach(p => h.update(p)); return h.digest() }
  const result = sha('iroha/sumeragi/result/v1', c.header, c.qc.subarray(80, 112))
  return sha('sumeragi/sig\x03', hex(instance), c.qc.subarray(0, 40), c.header.subarray(48, 56), c.qc.subarray(40, 80), result).toString('hex')
}

async function rotate(name, b, certificate, state) {
  const x = certificate.header, before = await state()
  for (let attempt = 0; ; attempt++) {
    const now = await clock()
    const stamp = Math.min(Number(x.readBigUInt64BE(56)), now) + Number(x.readBigUInt64BE(181))
    const body = Buffer.concat([x.subarray(48, 56), keccak(x), be(before.generation + 1n, 8), x.subarray(189), be(x.readBigUInt64BE(48) + 1n, 8), be(stamp, 8), be(now, 8)])
    const id = b.eventId(4, body)
    try { await send(name, b.submitCheckpoint(relayer.publicKey, certificate, b.event(id))); return id } catch (e) { if (attempt === 20) throw e; await sleep(100) }
  }
}

const started = Date.now()
let failure
try {
  await main()
  if (process.env.SCCP_CAPTURE) {
    // Most of a shred is padding: write it without the zeros before its last 152 bytes.
    const short = hex => `${hex.slice(0, -304).replace(/(00)+$/, '')}.${hex.slice(-304)}`
    const blocks = captured.map(b => ({ ...b, shreds: b.shreds.map(short) }))
    writeFileSync(process.env.SCCP_CAPTURE, JSON.stringify({ genesis_hash: await connection.getGenesisHash(), program: h(program.toBuffer()), blocks }, null, 1) + '\n')
  }
  console.log(Object.entries(measured).map(([k, v]) => `${k.padEnd(42)} ${v}`).join('\n'))
  console.log(`${checks} checks passed in ${Math.round((Date.now() - started) / 1000)} s`)
} catch (error) {
  failure = error
  console.error(error)
} finally {
  nexus.child.kill(); hints.child.kill(); validator.kill('SIGINT')
  await Promise.race([new Promise(r => validator.once('exit', r)), sleep(5000)])
  if (validator.exitCode === null) validator.kill('SIGKILL')
  rmSync(temp, { recursive: true, force: true })
}
// The websocket of web3.js reconnects for ever, so leave explicitly.
process.exit(failure ? 1 : 0)
