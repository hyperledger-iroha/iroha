// Taira XOR to Solana and back, with the released commands on both sides.
//
// `integration_tests/tests/sccp_solana.rs` founds the Taira network and runs this file with the
// directory that describes it. Each step is what an operator, a relayer or a user does; nothing
// here signs for Taira's committee or writes state directly. Every key is made up, and nothing
// leaves the loopback interface.
//
// The cluster differs from Solana testnet in three ways, none of which the program or Taira's
// light client can use: a proxy answers `getGenesisHash` with testnet's hash, epochs are short
// enough to reach the next one within minutes, and one validator holds all stake. The slot numbers
// are chosen so that the cluster and the light client's compiled schedule agree on epochs 14 and 15.
//
// The trial begins and ends in two validator generations of Taira. The second mint is refused until
// the missing generation has been passed on. In between, every validator loses its Solana endpoint
// for some minutes, while Taira goes on making blocks.
//
// `SCCP_OUTAGE_DIR` names a directory that the driver of another route shares with this one. That
// driver writes `ready` when it wants to move value during the outage, waits for `down` and writes
// `done` afterwards.
//
// `SCCP_THEN` names a script that then runs with the same directory while both networks are still
// up. It finds the bridge in `bridge.json`, and its failure fails the trial.
import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { bridge as bind, burnBody, burnPayload, decodeBridge, SOLANA_TESTNET } from '../client/bridge.mjs'
import { certificateOf, Relayer } from '../client/relay.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const directory = resolve(process.argv[2])
const network = JSON.parse(readFileSync(join(directory, 'network.json'), 'utf8'))
const iroha = process.env.IROHA_BIN ?? join(root, '../../../target/debug/iroha')
const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
const web3 = require('@solana/web3.js'), { keccak_256 } = require('@noble/hashes/sha3')
const { Connection, Keypair, PublicKey } = web3
const keccak = bytes => Buffer.from(keccak_256(bytes))
const run = promisify(execFile)
const NETWORK = 'solana-testnet'

const SLOTS_PER_EPOCH = 63_751
const LAST_EPOCH_14_SLOT = 15 * SLOTS_PER_EPOCH - 1
const START_SLOT = LAST_EPOCH_14_SLOT - Number(process.env.SCCP_SAVE_SLOTS ?? 300)

const file = name => join(directory, name)
const started = Date.now()
const say = text => console.log(`${String(Math.round((Date.now() - started) / 1000)).padStart(5)} s  ${text}`)

/**
 * `TRIAL_PATIENCE` multiplies the waits, as in the drivers of the other routes, for a computer that does much else. Two
 * limits are part of what the trial proves and stay as they are: a transaction without Solana, and the return to Solana.
 */
const PATIENCE = Number(process.env.TRIAL_PATIENCE ?? 1)
assert(PATIENCE >= 1, 'TRIAL_PATIENCE is a factor of at least 1')

async function until(what, limit, test, patience = PATIENCE) {
  const seconds = limit * patience
  for (const end = Date.now() + 1000 * seconds; ;) {
    let last
    try { const value = await test(); if (value !== false && value != null) return value } catch (error) { last = error }
    if (Date.now() > end) throw Error(`${what} did not happen in ${seconds} s${last ? `: ${last.stderr ?? last.message}` : ''}`)
    await sleep(1000)
  }
}

/**
 * A validator gives up the proof of an old block with a 500 if a new block was appended while it read (interval.rs, "source changed"). The
 * same read is good a moment later. The command does not repeat it, so its user starts it again. Here that is done for journaled commands
 * only, at most five times, and only if this run left the journal of its own person as it was: a command writes there before it sends.
 */
const MOVED = /sumeragi\.finality_proof\.read; status: 500 Internal Server Error; response body: internal_server_error/
const JOURNALED = ['send', 'burn', 'claim', 'finalize', 'committee-sync', 'deploy']
/** Each person has a journal of their own: what one of them writes says nothing about the command of another. */
for (const who of ['user', 'operator']) writeFileSync(file(`${who}.toml`), `${readFileSync(file(`${who}.toml`), 'utf8')}\n[sccp]\njournal_dir = "journal-${who}"\n`)
/** Every file of the journal of `who` with its size and time. Blocks that were only checked, and locks, sign nothing. */
const journal = (who, root = file(`journal-${who}`)) => !existsSync(root) ? '' : readdirSync(root, { recursive: true }).filter(name => !/(^|\/)(checked-blocks-[^/]*|lock)(\/|$)/.test(name)).sort()
  .map(name => { const { size, mtimeMs } = statSync(join(root, name)); return `${name} ${size} ${mtimeMs}` }).join('\n')
/** Run `iroha` as `who` and return its data. Like for any script, its remarks go to `stderr`. */
const cli = async (who, ...args) => (await command(who, ...args)).stdout
async function command(who, ...args) {
  for (let attempt = 1; ; attempt += 1) {
    const before = journal(who)
    try {
      return await run(iroha, ['--config', file(`${who}.toml`), '--fee-payer', 'authority', ...args.map(String)], { maxBuffer: 64 << 20, cwd: directory })
    } catch (error) {
      const reason = (error.stderr || error.stdout || error.message).trim()
      // A validator refuses a read while others fill its memory for reads. Nothing was sent, so the same read may be asked again.
      if (args[0] === 'ledger' && args[2] === 'get' && /Reached the limit of parallel queries/.test(reason) && attempt < 30) {
        say(`a validator refused a read (429), asked again: ${args.slice(0, 3).join(' ')}, attempt ${attempt}`)
        await sleep(1000)
        continue
      }
      if (args[0] === 'sccp' && JOURNALED.includes(args[1]) && MOVED.test(reason) && attempt <= 5 && journal(who) === before) {
        say(`a validator gave up a proof (500, a block came in between), nothing was sent, asked again: ${args.slice(0, 2).join(' ')}, attempt ${attempt}`)
        await sleep(1000)
        continue
      }
      throw Object.assign(Error(`iroha ${args.slice(0, 4).join(' ')}: ${reason}`), { stderr: error.stderr })
    }
  }
}
/** The first JSON value in the output of a command. */
const json = text => JSON.parse(text.slice(text.search(/^[[{]/m)))
const sccp = async (who, ...args) => json(await cli(who, 'sccp', ...args))
/** An amount of XOR as decimal text, in units of 10^-9, so that every comparison is exact. */
const units = text => { const [whole, part = ''] = String(text).split('.'); return BigInt(whole) * 1_000_000_000n + BigInt(part.padEnd(9, '0')) }
/**
 * What Taira keeps when the recipient of a transfer claims it alone (`specs/sccp.md` §4.12.4): it charges no fee for the
 * transaction and takes the fixed `inbound_self_claim_fee` from the amount. The network has to name the fee that the
 * specification gives. The fee goes to the fee sink of the genesis; a recipient who is that account gets the whole amount.
 */
const SELF_CLAIM_FEE = units('0.01')
async function keptFrom(recipient) {
  const fee = await until('the parameters of SCCP', 60, async () => {
    const answer = await fetch(new URL('/v1/sccp/capabilities', network.torii[0]))
    if (!answer.ok) throw Error(await answer.text())
    return BigInt((await answer.json()).parameters.inbound_self_claim_fee)
  })
  assert.equal(fee, SELF_CLAIM_FEE, 'the self-claim fee of the specification')
  const sinks = JSON.parse(readFileSync(file('genesis.json'), 'utf8')).transactions
    .map(transaction => transaction.parameters?.custom?.root_fees_v1?.payload.fee_sink_account_id).filter(Boolean)
  assert.equal(sinks.length, 1, 'the genesis names one fee sink')
  return sinks[0] === recipient ? 0n : fee
}

/** Whether the genesis asks a fee for transactions. A sender pays it in XOR, so a transfer takes the fee too. */
const charged = JSON.parse(readFileSync(file('genesis.json'), 'utf8')).transactions.some(transaction => {
  const fees = transaction.parameters?.custom?.root_fees_v1?.payload
  return fees && ['base_fee', 'per_byte_fee', 'per_instruction_fee', 'per_gas_unit_fee'].some(name => Number(fees[name]) > 0)
})
/** If the network says by which keys its validators certify (`committee`), a certificate has to name exactly those. */
const plain = key => (typeof key === 'string' ? key.replace(/^0x/, '') : Buffer.from(key).toString('hex')).toLowerCase()
function checkCommittee(keys) {
  if (network.committee) assert.deepEqual(keys.map(plain).sort(), [...network.committee].sort(), 'the committee of the certificate')
}
/** What a transfer cost beyond its `amount`: nothing, or on a network with fees more than nothing and less than 5 XOR. */
function feeOf(before, after, amount) {
  const fee = before - units(amount) - after
  assert(charged ? fee > 0n && fee < units(5) : fee === 0n, `a transfer of ${amount} XOR cost ${fee} units of 10^-9 XOR beside it`)
  return fee
}

/**
 * A cut of Taira's state, which every command authenticates from the signed genesis. A user saves
 * it with `iroha sccp export-cut`, which accepts HTTPS only, so the test harness reads it here.
 */
let cuts = 0
async function origin() {
  // Torii can answer 503 for a moment, for example while its state is busy. Another request helps.
  const response = await until('a certified cut', 60, async () => {
    const answer = await fetch(network.cuts)
    if (!answer.ok) throw Error(await answer.text())
    return answer
  })
  const snapshot = file(`cut-${cuts++}.nrt`)
  writeFileSync(snapshot, Buffer.from(await response.arrayBuffer()))
  return ['--signed-genesis', file('genesis.signed.nrt'), '--genesis-manifest', file('genesis.json'),
    '--genesis-public-key', network.genesis_public_key, '--genesis-hash', network.genesis_hash,
    '--world-schema-hash', network.world_schema_hash, '--at-height', response.headers.get('x-height'), '--world-snapshot', snapshot]
}

/**
 * Run a journaled command of the user until Taira's result is proven. A cut cannot prove a later
 * transaction, so the first run submits and the same command with a newer cut confirms; it never
 * submits twice.
 */
const confirmed = (what, seconds, ...args) => until(what, seconds, async () => {
  const output = await cli('user', 'sccp', args[0], ...await origin(), ...args.slice(1))
  return /"state": "confirmed"/.test(output)
})

/** Enact SCCP actions as the operator of this test network. */
async function enact(name, actions) {
  writeFileSync(file(`${name}.json`), JSON.stringify(actions))
  await cli('operator', 'sccp', 'governance', 'propose', '--actions', file(`${name}.json`))
  say(`enacted ${name}`)
}

// --- Solana -------------------------------------------------------------------------------------
const keys = file('keys')
rmSync(keys, { recursive: true, force: true })
mkdirSync(keys, { recursive: true, mode: 0o700 })
const relayer = Keypair.generate(), holder = Keypair.generate(), program = Keypair.generate().publicKey
writeFileSync(join(keys, 'relayer.json'), JSON.stringify([...relayer.secretKey]), { mode: 0o600 })
const so = join(root, 'out/sccp_solana.so')
const publicPort = Number(new URL(network.solana_rpc).port), port = publicPort > 50_000 ? publicPort - 20_000 : publicPort + 2_000
rmSync(file('ledger'), { recursive: true, force: true })
const validator = spawn('solana-test-validator', [
  '--ledger', file('ledger'), '--reset', '--quiet', '--alpenglow', '--bind-address', '127.0.0.1', '--rpc-port', String(port),
  '--faucet-port', String(port + 40), '--gossip-port', String(port + 41), '--dynamic-port-range', `${port + 50}-${port + 90}`,
  '--slots-per-epoch', String(SLOTS_PER_EPOCH), '--warp-slot', String(START_SLOT), '--mint', String(relayer.publicKey),
  '--upgradeable-program', String(program), so, String(relayer.publicKey),
], { stdio: ['ignore', 'pipe', 'pipe'] })
let validatorLog = ''
for (const s of [validator.stdout, validator.stderr]) s.on('data', d => { validatorLog = (validatorLog + d).slice(-4000) })

let reachable = true
const proxy = createServer(async (request, response) => {
  if (!reachable) return request.socket.destroy()
  try {
    const body = []
    for await (const part of request) body.push(part)
    const calls = JSON.parse(Buffer.concat(body)), asked = new Set([calls].flat().filter(c => c.method === 'getGenesisHash').map(c => c.id))
    const answers = await (await fetch(`http://127.0.0.1:${port}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(calls) })).json()
    for (const answer of [answers].flat()) if (asked.has(answer.id)) answer.result = SOLANA_TESTNET.genesis
    const reply = JSON.stringify(answers)
    response.writeHead(200, { 'content-type': 'application/json' }).end(reply)
  } catch (error) { response.writeHead(502).end(String(error)) }
}).listen(publicPort, '127.0.0.1')

const connection = new Connection(network.solana_rpc, { commitment: 'confirmed', wsEndpoint: `ws://127.0.0.1:${port + 1}` })
/** The relayer command, which any participant can run. */
async function relay(...args) {
  const { stdout, stderr } = await run('node', [join(root, 'scripts/relay.mjs'), ...args.map(String), '--rpc', network.solana_rpc,
    '--websocket', `ws://127.0.0.1:${port + 1}`, '--keypair', join(keys, 'relayer.json'), '--program', String(program)], { maxBuffer: 16 << 20 })
  for (const line of stderr.trim().split('\n').filter(Boolean)) say(`  ${line.slice(0, 110)}`)
  return JSON.parse(stdout)
}
async function send(instructions, signers) {
  const { blockhash, lastValidBlockHeight } = await connection.getLatestBlockhash()
  const tx = new web3.VersionedTransaction(new web3.TransactionMessage({ payerKey: signers[0].publicKey, recentBlockhash: blockhash, instructions: [instructions].flat() }).compileToV0Message())
  tx.sign(signers)
  const signature = await connection.sendTransaction(tx)
  const { value } = await connection.confirmTransaction({ signature, blockhash, lastValidBlockHeight })
  assert.equal(value.err, null)
  return signature
}

/** The newest Solana block that Taira's light client has accepted. */
const followed = async () =>
  (await sccp('user', 'light-client', 'status', '--network', NETWORK)).light_client.head.latest_finalized.source_height

/** Cut every validator of Taira off from Solana for at least three minutes, then connect them again. */
async function outage() {
  const shared = process.env.SCCP_OUTAGE_DIR, mark = name => join(shared, name)
  if (shared) await until('the route that moves value during the outage', 5400, async () => existsSync(mark('ready')))
  const direct = new Connection(`http://127.0.0.1:${port}`, 'finalized')
  const height = () => until('the height of Taira', 60, async () => {
    const answer = await fetch(new URL('/v1/sccp/capabilities', network.torii[0]), { headers: { accept: 'application/json' } })
    return (await answer.json()).committed_height
  })
  const from = await height(), began = Date.now(), seconds = () => Math.round((Date.now() - began) / 1000)
  reachable = false
  proxy.closeAllConnections()
  const last = await direct.getSlot()
  if (shared) writeFileSync(mark('down'), '')
  let blocks = 0
  while (seconds() < 180 || (shared && !existsSync(mark('done')))) {
    assert(seconds() < 3600 * PATIENCE, 'the other routes did not finish without Solana')
    const sent = Date.now()
    await cli('user', 'tx', 'ping', '--msg', `without Solana ${++blocks}`)
    assert(Date.now() - sent < 30_000, 'Taira slowed down without Solana')
    await sleep(15_000)
  }
  const grown = await height() - from
  assert(grown >= blocks)
  assert(await followed() <= last)
  say(`${seconds()} s without Solana: Taira made ${grown} blocks${shared ? ', and the other route moved value' : ''}`)
  reachable = true
  const back = await direct.getSlot(), since = Date.now()
  await until('Taira to follow Solana again', 900, async () => await followed() > back, 1)
  say(`the same validators followed Solana again after ${Math.round((Date.now() - since) / 1000)} s`)
}

async function main() {
  await until('the Solana cluster', 90, async () => {
    if (validator.exitCode !== null) throw Error(validatorLog)
    return await connection.getSlot() > START_SLOT
  })
  assert.equal((await connection.getEpochInfo()).epoch, 14)
  say(`Solana cluster at slot ${await connection.getSlot()}, epoch 14`)

  // The program loses its upgrade authority, as a deployment must.
  const loader = new PublicKey('BPFLoaderUpgradeab1e11111111111111111111111')
  await send(new web3.TransactionInstruction({
    programId: loader, data: Buffer.from([4, 0, 0, 0]),
    keys: [
      { pubkey: PublicKey.findProgramAddressSync([program.toBuffer()], loader)[0], isSigner: false, isWritable: true },
      { pubkey: relayer.publicKey, isSigner: true, isWritable: false },
    ],
  }), [relayer])
  await send(web3.SystemProgram.transfer({ fromPubkey: relayer.publicKey, toPubkey: holder.publicKey, lamports: 5e9 }), [relayer])

  // 1. In the epoch before: record the validators from which the light client starts, and save them.
  const recorded = await relay('record-set')
  assert.equal(recorded.epoch, 15)
  say(`recorded ${recorded.validators} validators of epoch 15`)
  rmSync(file('set.nrt'), { force: true })
  await until('the validator set', 60, () => cli('operator', 'sccp', 'solana', 'save-set', '--network', NETWORK, '--program', program, '--output', file('set.nrt')))
  say('saved the validators of epoch 15')

  // 2. The bridge, pinned to Taira's committee.
  // An idle network makes no blocks, and a certified cut needs one after genesis.
  await cli('user', 'tx', 'ping', '--msg', 'first block')
  let bytes = readFileSync(so), length = bytes.length
  while (bytes[length - 1] === 0) length--
  const programHash = createHash('sha256').update(bytes.subarray(0, length)).digest('hex')
  // The two validators with the least stake must cover the cap; each of the four staked 100,000 XOR.
  // Torii answers "temporarily busy" while it publishes a block.
  const describe = () => until('the bridge arguments', 60, async () => command('operator', 'sccp', 'solana', 'bridge', ...await origin(),
    '--network', NETWORK, '--program', program, '--program-hash', programHash, '--revision', '1', '--max-supply', '100000'))
  const config = (await describe()).stderr.match(/`Initialize` ([0-9a-f]{266})/)[1]
  const made = await relay('initialize', '--config', config)
  const b = bind(web3, keccak, program, Buffer.from(config, 'hex'))
  assert.equal(made.bridge, String(b.address))
  say(`bridge ${made.bridge}, mint ${made.mint}`)
  await until('the finalized bridge', 60, async () => connection.getAccountInfo(b.address, 'finalized'))
  await enact('register-route', json((await describe()).stdout))

  // 3. In the next epoch: start Taira's light client.
  await until('epoch 15', 600, async () => (await connection.getEpochInfo('finalized')).epoch === 15)
  say(`Solana epoch 15 at slot ${await connection.getSlot()}`)
  const bootstrap = await until('the bootstrap', 120, () => sccp('operator', 'light-client', 'bootstrap', 'build', '--network', NETWORK, '--solana-set', file('set.nrt')))
  await enact('initialize-light-client', bootstrap)
  await enact('activate-route', [{ action: 'activate_revision', payload: { network: { network: 'solana_testnet', profile: null }, revision: 1 } }])

  // Taira to Solana.
  const xor = async () => units((await cli('user', 'ledger', 'asset', 'get', '--definition', network.xor, '--account', network.user)).match(/"?(?:value|quantity)"?:\s*"?([0-9.]+)/)[1])
  // What a route keeps, from the public page of balances: a signed query shows an account only to who may read its data.
  const escrowed = account => until('the balance of the escrow', 60, async () => {
    const answer = await fetch(new URL(`/v1/accounts/${encodeURIComponent(account)}/assets?limit=100`, network.torii[0]))
    if (!answer.ok) throw Error(await answer.text())
    return units((await answer.json()).items.find(({ asset }) => asset === network.xor).quantity)
  })
  const held = async () => Number((await connection.getTokenAccountBalance(b.wallet(holder.publicKey))).value.uiAmountString)
  const state = async () => decodeBridge((await connection.getAccountInfo(b.address)).data)
  const taira = Buffer.from(config, 'hex').subarray(0, 32), instance = Buffer.from(config, 'hex').subarray(32, 64)
  const lock = async amount => {
    const before = await xor()
    await confirmed('the transfer', 120, 'send', '--network', NETWORK, '--amount', amount, '--recipient', holder.publicKey)
    const fee = feeOf(before, await xor(), amount)
    const id = (await sccp('user', 'recent', '--direction', 'outbound', '--network', NETWORK)).messages[0].detail.message_id
    const bundle = await until('the proof', 60, () => sccp('user', 'proof', '--message-id', id))
    const { generation } = certificateOf(bundle.certificate, instance)
    say(`Taira locked ${amount} XOR in message ${id}, certified by generation ${generation}${fee ? `, for a fee of ${fee} units of 10^-9 XOR` : ''}`)
    checkCommittee(bundle.certificate.committee)
    writeFileSync(file(`bundle-${amount}.json`), JSON.stringify(bundle))
    return { amount, bundle, generation }
  }
  const mint = async ({ amount, generation }, total) => {
    await relay('mint', '--config', config, '--bundle', file(`bundle-${amount}.json`), '--taira', network.torii[0])
    assert.equal(await held(), total)
    assert.equal((await state()).generation, generation)
    say(`Solana minted ${amount} XOR at generation ${generation}`)
  }
  // Solana to Taira.
  const burn = async (amount, recipient) => {
    const [before, tokens, { opCount }] = [await xor(), await held(), await state()]
    const burned = units(amount), owner = holder.publicKey
    const payload = burnPayload(SOLANA_TESTNET, 1, opCount, burned, owner.toBuffer(), recipient)
    const event = b.eventId(1, burnBody(keccak, SOLANA_TESTNET, new PublicKey(SOLANA_TESTNET.genesis).toBuffer(), taira, payload))
    await send(b.transferToTaira(owner, owner, opCount, burned, recipient, b.event(event)), [holder])
    assert.equal(await held(), tokens - amount)
    const { locator } = await relay('witness', '--config', config, '--event', event.toString('hex'))
    say(`Solana burned ${amount} XOR; locator ${locator}`)

    // Taira makes no block without a transaction. Its keepers must end that silence themselves.
    const slot = await connection.getSlot('finalized')
    await until('Taira to follow a Solana block without help', 240, async () => await followed() > slot)
    say('a quiet Taira followed Solana past the burn')

    await confirmed('the claim', 300, 'claim', '--network', NETWORK, '--tx-hash', locator, '--self-claim')
    const kept = await keptFrom(network.user), arrives = before + burned - kept
    await until('the credit', 60, async () => { assert.equal(await xor(), arrives); return true })
    say(`Taira released ${amount} XOR${kept ? ' and kept 0.01 XOR of it as the fee of a self-claim' : ', all of it: the user is the fee sink'}`)
  }

  // 4. In the first generation. One transfer carries at most 1,000 XOR, and exactly that passes.
  const untouched = await xor()
  let above
  await until('the refusal above the limit', 120, async () => {
    above = await cli('user', 'sccp', 'send', ...await origin(), '--network', NETWORK, '--amount', '1000.000000001', '--recipient', holder.publicKey)
      .then(() => true, error => { if (/carries at most 1000 /.test(error.message)) return false; throw error })
    return true
  })
  assert.equal(above, false, 'a transfer above the limit is not sent')
  assert.equal(await xor(), untouched)
  say('1000.000000001 XOR are refused')
  const first = await lock(1000), recipient = readSender(first.bundle)
  await mint(first, 1000)
  await burn(10, recipient)

  // 5. An outage, then the next generation. Validators renew their committee after
  // `committee_heartbeat_ms`.
  await outage()
  const current = async () => BigInt((await sccp('user', 'committee')).generation), known = (await state()).generation
  say(`waiting for the end of generation ${known}`)
  await until('the next validator generation', 5400, async () => await current() > known)
  assert.equal((await state()).generation, known) // The bridge has not heard of it.
  const second = await lock(5)
  assert(second.generation > known)
  const alone = new Relayer({ web3, keccak, connection, signer: relayer, b, log: say })
  await assert.rejects(alone.mint(second.bundle, instance), { code: 'CommitteeNotAccepted' })
  assert.equal(await held(), 990)
  say(`the bridge refuses the mint of generation ${second.generation} at generation ${known}: CommitteeNotAccepted`)

  // 6. The missing generation reaches the bridge, then the same mint succeeds.
  const synced = await relay('sync', '--config', config, '--taira', network.torii[0])
  assert(BigInt(synced.generation) >= second.generation)
  say(`sync passed generation ${synced.generation} on`)
  await mint({ ...second, generation: BigInt(synced.generation) }, 995)
  await burn(5, recipient)

  // 7. Nothing was created or lost.
  const supply = (await connection.getTokenSupply(b.mint)).value.uiAmountString
  const route = (await sccp('user', 'routes')).find(r => JSON.stringify(r).includes('solana_testnet'))
  writeFileSync(file('route.json'), JSON.stringify(route, null, 2))
  assert.equal(supply, '990')
  assert.equal(route.revisions['1'].liability, '990000000000')
  assert.equal(await escrowed(route.escrow), units(990))
  say(`done: ${supply} XOR on Solana, 990 XOR in escrow on Taira`)

  // 8. What the caller adds.
  const added = process.env.SCCP_THEN
  if (added) {
    writeFileSync(file('bridge.json'), JSON.stringify({
      program: String(program), config, rpc: network.solana_rpc, websocket: `ws://127.0.0.1:${port + 1}`, relayer: join(keys, 'relayer.json'),
    }))
    const then = spawn(process.execPath, [resolve(added), directory], { stdio: 'inherit' })
    const code = await new Promise((done, failed) => then.once('exit', done).once('error', failed))
    assert.equal(code, 0, `${added} failed after the trial`)
  }
  say(`after the trial: ${added ? `${added} passed` : 'no further script'}`)
}

/** The sender account of an outbound payload, which is also the user's canonical account. */
function readSender(bundle) {
  const p = Buffer.from(bundle.payload, 'base64')
  let at = 2 + 4 + 4 + 8 + 4 + 8 + 4
  const field = () => { const length = p.readUInt16BE(at + 1); at += 3 + length; return p.subarray(at - length, at) }
  field(); at += 16
  return field()
}

try {
  await main()
} catch (error) {
  console.error(error)
  process.exitCode = 1
} finally {
  validator.kill('SIGINT')
  proxy.close()
  proxy.closeAllConnections?.()
  await Promise.race([new Promise(done => validator.once('exit', done)), sleep(8000)])
  if (validator.exitCode === null) validator.kill('SIGKILL')
  process.exit()
}
