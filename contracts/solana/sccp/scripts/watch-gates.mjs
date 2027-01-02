#!/usr/bin/env node
// Warns before Solana changes what the proofs of this bridge rely on (specs/sccp_solana.md §5.3). It only reads.
//
//   watch-gates.mjs [known-gates.json] [rpc url]
//
// A feature of Solana starts as an account of the feature program and becomes active at the start of an epoch. So an account that
// nobody has looked at yet is the last sign before a change, and it can come seconds before. One that waits already can
// become active as soon as the validators run a version that knows it, without any new sign here. The first sign is a release of
// Agave, which a person has to read. The names of features say nothing here, because the
// proposals that end this route have no final key yet. It also adds up the stake that runs versions whose vote program nobody
// has read (§5.4). The list names every version that somebody has read, because the next one with a similar name can differ.
//
// It ends with 0 if there is nothing new, 21 if a feature changes, 22 if only much stake runs unread versions, and 23 if it could not
// find out. Node ends with 1 itself if this script is broken, so that number names no change. The alarm tells all these apart, so that
// one does not hide another. After each look that found out it leaves the time in STATE_DIRECTORY, for the daily sign of life.
// `watch-relayer.mjs` looks after the relayer.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { setTimeout as pause } from 'node:timers/promises'

const FEATURES = 'Feature111111111111111111111111111111111111'
/** Seconds after which the newest block says nothing about today. */
const MAX_AGE = 15 * 60
/** A public RPC refuses a call now and then. That is no alarm. */
const TRIES = 4, PAUSE = Number(process.env.WATCH_PAUSE_MS ?? 5_000)
const [file = new URL('../service/known-gates.json', import.meta.url), rpc = 'https://api.testnet.solana.com'] = process.argv.slice(2)

async function once(method, params) {
  const response = await fetch(rpc, {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }), signal: AbortSignal.timeout(30_000),
  })
  const { result, error } = await response.json()
  if (error) throw Error(`${method}: ${error.message}`)
  return result
}

async function call(method, params = []) {
  for (let i = 1; ; i++) {
    try { return await once(method, params) } catch (error) { if (i === TRIES) throw error }
    await pause(PAUSE * i)
  }
}

/** The list, if nothing that this script relies on is missing in it. */
function readList() {
  const list = JSON.parse(readFileSync(file, 'utf8')), texts = value => Array.isArray(value) && value.length > 0 && value.every(one => typeof one === 'string')
  if (!list.genesis || !list.looked_at || !texts(list.versions_read) || !texts(list.gates) || !(list.unread_limit >= 0 && list.unread_limit < 1) || typeof list.pending !== 'object') throw Error(`${file} is incomplete`)
  return list
}

try {
  const known = readList(), gates = new Set(known.gates), warnings = []
  const genesis = await call('getGenesisHash'), slot = await call('getSlot', [{ commitment: 'finalized' }]), age = Date.now() / 1000 - await call('getBlockTime', [slot])
  const accounts = await call('getProgramAccounts', [FEATURES, { encoding: 'base64' }]), nodes = await call('getClusterNodes'), votes = await call('getVoteAccounts')
  if (genesis !== known.genesis) throw Error(`the cluster is ${genesis}, but the list is of ${known.genesis}`)
  if (!(age < MAX_AGE)) throw Error(`the newest block of the RPC is ${Math.round(age / 60)} minutes old`)
  const shown = new Set(accounts.map(({ pubkey }) => pubkey)), gone = known.gates.filter(gate => !shown.has(gate))
  if (gone.length) throw Error(`the RPC does not show ${gone.length} of the ${known.gates.length} known features, for example ${gone[0]}`)
  for (const { pubkey, account } of accounts) {
    const active = Buffer.from(account.data[0], 'base64')[0] === 1, waits = known.pending[pubkey]
    if (!gates.has(pubkey)) warnings.push(`new feature ${pubkey}, ${active ? 'ACTIVE ALREADY' : 'active from the next epoch if the validators know it'}: https://github.com/anza-xyz/agave/search?q=${pubkey}`)
    else if (waits && active) warnings.push(`feature ${pubkey} is active now. It was waiting on ${known.looked_at}: ${waits}`)
    else if (!waits && !active) warnings.push(`feature ${pubkey} is not active, and the list does not say what it waits for`)
  }
  const versions = Object.fromEntries(nodes.map(node => [node.pubkey, node.version ?? 'unknown'])), read = new Set(known.versions_read), unread = {}
  let all = 0, share = 0
  for (const { nodePubkey, activatedStake } of [...votes.current, ...votes.delinquent]) {
    const version = versions[nodePubkey] ?? 'unknown'
    all += activatedStake
    if (read.has(version)) continue
    share += activatedStake
    unread[version] = (unread[version] ?? 0) + activatedStake
  }
  if (!(all > 0)) throw Error('the RPC shows no stake')
  const percent = stake => `${(100 * stake / all).toFixed(1)} %`, list = Object.entries(unread).sort(([, a], [, b]) => b - a).map(([version, stake]) => `${version} ${percent(stake)}`).join(', ')
  const changes = warnings.length
  if (share > known.unread_limit * all) warnings.push(`${percent(share)} of the stake runs versions whose vote program nobody has read: ${list}`)
  console.log(`${new Date().toISOString()}: ${accounts.length} features, ${percent(share)} of the stake on unread versions${list && ` (${list})`}`)
  if (warnings.length) {
    console.log(warnings.map(warning => `WARNING: ${warning}`).join('\n'))
    console.log('If one of them removes durable nonces, lets a block keep a transaction with an invalid nonce, lets votes come before execution or changes vote accounts, or if nobody can say what it does: pause the route and freeze the light client at once, and look afterwards (specs/sccp_solana.md §5.3).')
    process.exitCode = changes ? 21 : 22
  }
  if (process.env.STATE_DIRECTORY) writeFileSync(join(process.env.STATE_DIRECTORY, 'looked'), String(Date.now()))
} catch (error) {
  console.error(`WARNING: nobody knows whether Solana changes: ${error.message}`)
  // A full disk must not hide what the look has found.
  process.exitCode ||= 23
}
