// Records the validators of consecutive epochs on a local validator with short epochs: each set
// stays readable through its own epoch, and its account then takes a later one. Then two validators
// close their vote accounts as soon as their stake counts, one of them before the unattended relayer
// ever read it, and the relayer records both anyway.
//
//   scripts/build.sh && SCCP_NODE_ROOT=<package.json with @solana/web3.js> node tests/epochs.mjs [sets | closed]
//
// The two parts need nothing of each other, so they can run at the same time.
// It needs `solana` and `solana-test-validator` on the path.

import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'
import { bridge as bind } from '../client/bridge.mjs'
import { Relayer } from '../client/relay.mjs'
import { Service } from '../client/service.mjs'
import { NOTED_KEYS } from '../client/taira.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
const web3 = require('@solana/web3.js')
const { keccak_256 } = require('@noble/hashes/sha3')
const keccak = bytes => Buffer.from(keccak_256(bytes))

const EPOCHS = 4, part = process.argv[2]
assert([undefined, 'sets', 'closed'].includes(part), 'name the part sets or closed, or none for both')
const temp = mkdtempSync(join(tmpdir(), 'sccp-epochs-'))
const signer = web3.Keypair.generate(), program = web3.Keypair.generate().publicKey
const port = 20000 + Math.floor(Math.random() * 30000)
const validator = spawn('solana-test-validator', [
  '--ledger', join(temp, 'ledger'), '--reset', '--quiet', '--bind-address', '127.0.0.1', '--rpc-port', String(port),
  '--faucet-port', String(port + 40), '--gossip-port', String(port + 41), '--dynamic-port-range', `${port + 50}-${port + 90}`,
  '--ticks-per-slot', '16', '--slots-per-epoch', process.env.SLOTS ?? '256', '--mint', String(signer.publicKey),
  '--upgradeable-program', String(program), join(root, 'out/sccp_solana.so'), 'none',
], { stdio: 'ignore' })
validator.on('exit', (code, signal) => { if (!done) console.log(`the validator ended: ${code ?? signal}`) })
let done = false
const connection = new web3.Connection(`http://127.0.0.1:${port}`, 'confirmed')
const epochNow = async () => (await connection.getEpochInfo('confirmed')).epoch

async function main() {
  for (const started = Date.now(); ;) {
    try { if (await connection.getSlot() > 2) break } catch {}
    assert(Date.now() - started < 90_000 && validator.exitCode === null, 'the validator did not start')
    await sleep(300)
  }
  const b = bind(web3, keccak, program, Buffer.alloc(133))
  const relayer = new Relayer({ web3, keccak, connection, signer, b, log: process.env.VERBOSE ? console.log : undefined })
  if (part !== 'closed') await consecutive(relayer, b)
  if (part !== 'sets') await closedAccounts(relayer)
}

async function consecutive(relayer, b) {
  const sets = new Map(), content = async epoch => (await relayer.recordedSet(epoch))?.body.toString('hex')
  for (let last = -1; sets.size < EPOCHS;) {
    const now = await epochNow()
    if (now === last) { await sleep(500); continue }
    assert(last === -1 || now === last + 1, 'an epoch passed without a recording')
    last = now
    const { epoch, validators } = await relayer.recordSet()
    assert.deepEqual([epoch, validators], [now + 1, 1])
    sets.set(epoch, await content(epoch))
    // The set of the epoch that runs now is still there. The one before it made room.
    if (sets.size > 1) assert.equal(await content(now), sets.get(now))
    if (sets.size > 2) assert.equal(await content(now - 1), undefined)
    console.log(`epoch ${now}: recorded the validators of epoch ${epoch}`)
  }
  assert.equal(new Set(sets.values()).size, EPOCHS)
  assert.notEqual(String(b.setAccount(signer.publicKey, 1)), String(b.setAccount(signer.publicKey, 2)))
}

/** Wait until the next epoch begins, and return it. */
async function nextEpoch() {
  for (const now = await epochNow(); ; await sleep(200)) { const epoch = await epochNow(); if (epoch > now) return epoch }
}

/**
 * Nobody earns credits before they vote, so Solana lets a new validator close its account at any
 * time. Its stake still counts, but no list has its address any more.
 */
async function closedAccounts(relayer) {
  const { Keypair, StakeProgram, Authorized, SystemProgram, Transaction, VoteProgram } = web3, SOL = 1_000_000_000
  const send = (transaction, ...signers) => web3.sendAndConfirmTransaction(connection, transaction, [signer, ...signers], { commitment: 'confirmed' })
  const file = (name, { secretKey }) => { const path = join(temp, `${name}.json`); writeFileSync(path, JSON.stringify([...secretKey]), { mode: 0o600 }); return path }
  const directory = join(temp, 'service')
  let shift = 0
  mkdirSync(directory)
  const service = new Service({
    relayer, torii: 'http://127.0.0.1:9', instance: null, route: { profile: 'none', revision: 1 }, taira: {}, directory,
    limits: { jobsPerDay: 0, reserve: 0, smallestClaim: 0 }, log: process.env.VERBOSE ? console.log : undefined, now: () => Date.now() + shift,
  })
  /** A new validator with stake from the next epoch on. */
  async function newcomer(name) {
    const [vote, node, owner, stake] = Array.from({ length: 4 }, () => Keypair.generate())
    await send(new Transaction().add(SystemProgram.transfer({ fromPubkey: signer.publicKey, toPubkey: node.publicKey, lamports: SOL })))
    // The command makes the BLS key and its proof of possession.
    await promisify(execFile)('solana', [
      '--config', join(temp, 'none.yml'), '--url', connection.rpcEndpoint, '--keypair', file('payer', signer), '--commitment', 'confirmed',
      'create-vote-account', file(`${name}-vote`, vote), file(`${name}-node`, node), String(owner.publicKey),
    ])
    await send(new Transaction().add(
      // Solana admits only accounts that can pay 1.6 SOL for the epoch (SIMD-0357).
      SystemProgram.transfer({ fromPubkey: signer.publicKey, toPubkey: vote.publicKey, lamports: 2 * SOL }),
      StakeProgram.createAccount({ fromPubkey: signer.publicKey, stakePubkey: stake.publicKey, authorized: new Authorized(signer.publicKey, signer.publicKey), lamports: 10 * SOL }),
      StakeProgram.delegate({ stakePubkey: stake.publicKey, authorizedPubkey: signer.publicKey, votePubkey: vote.publicKey }),
    ), stake)
    return { vote, node, owner, address: String(vote.publicKey) }
  }
  async function leave({ vote, owner, address }) {
    const lamports = await connection.getBalance(vote.publicKey, 'confirmed')
    await send(VoteProgram.withdraw({ votePubkey: vote.publicKey, authorizedWithdrawerPubkey: owner.publicKey, lamports, toPubkey: signer.publicKey }), owner)
    assert.equal(await connection.getAccountInfo(vote.publicKey, 'confirmed'), null)
    assert(!(await relayer.listedVotes(true)).includes(address))
  }

  const joined = await nextEpoch()
  await service.validators()
  const read = await newcomer('read')
  shift = 10 * 60_000 // The next reading is due.
  await service.validators()
  const unread = await newcomer('unread')
  assert(service.sets.seen[read.address] !== undefined && service.sets.seen[unread.address] === undefined, 'the last reading came between the two')
  assert.equal((await relayer.recordedSet(joined + 1)).records.length, 1, 'the new stake does not count yet')

  const counted = await nextEpoch()
  assert.equal(counted, joined + 1, 'the epoch ended too early for this test')
  await Promise.all([leave(read), leave(unread)])
  // The lists alone are not enough, and the program notices that. Neither is what the relayer has read.
  await assert.rejects(relayer.recordSet(), error => error.code === 'IncompleteSet' && /1 of 1 accounts hold stake.*Name the missing vote accounts/.test(error.message))
  await assert.rejects(relayer.recordSet([read.address]), error => error.code === 'IncompleteSet' && /2 of 2 accounts hold stake/.test(error.message))
  await service.validators()
  await service.boundary()
  assert.equal(await epochNow(), counted, 'the epoch ended too early for this test')
  const { records } = await relayer.recordedSet(counted + 1)
  assert.equal(records.length, 3)
  const [{ epoch, notes }] = JSON.parse(readFileSync(join(directory, NOTED_KEYS), 'utf8'))
  assert.equal(epoch, counted + 1)
  for (const { vote, node, address } of [read, unread]) {
    // Nobody can tell from the record which key it had, so it counts and cannot sign.
    const record = records.find(record => record.subarray(0, 32).equals(vote.publicKey.toBuffer()))
    assert(record.subarray(64, 112).every(byte => byte === 0xff))
    assert(record.readBigUInt64BE(112) > 9n * BigInt(SOL))
    // The blocks up to the start show its key and the proof in the transaction that opened it, and Taira's builder gets both.
    const note = notes[0].find(note => note.vote === address)
    assert.equal(note.node, String(node.publicKey))
    assert.match(note.bls_key, /^[0-9a-f]{96}$/)
    assert.match(note.possession, /^[0-9a-f]{192}$/)
  }
  assert(service.sets.start.exact, 'the blocks up to the start were read')
  console.log(`epoch ${counted}: recorded two validators that had closed their accounts, one of which no reading saw`)
}

try {
  await main()
  console.log(`${EPOCHS} epochs passed`)
} finally {
  done = true
  validator.kill('SIGKILL')
  await sleep(300)
  if (process.env.KEEP) console.log(temp)
  else rmSync(temp, { recursive: true, force: true })
}
