// Starts the relayer of the bridges to TON and Ethereum Sepolia from its settings, which scripts/relayer.mjs describes.
import { lstatSync, mkdirSync } from 'node:fs'
import { isAbsolute, resolve } from 'node:path'
import { checkClient } from '../../solana/sccp/client/run.mjs'
import { Command, isTon } from './command.mjs'
import { AGREED, LIGHT_CLIENTS, Routes } from './routes.mjs'

/** The longest run of a command. It waits up to 15 minutes for each of a few transactions, and Ethereum needs about that long. */
const PATIENCE = 60 * 60_000
const wrong = message => Object.assign(Error(message), { code: 'WrongSettings' })

/** The settings, after everything that a person can get wrong in them. No message quotes them, because a server's address can hold a key. */
export function readSettings(text) {
  const settings = JSON.parse(text), { taira, directory, iroha, routes } = settings
  for (const [name, value] of Object.entries({ taira, directory, iroha, routes })) if (!value) throw wrong(`the settings need ${name}`)
  for (const name of ['path', 'config', 'genesis']) if (!iroha[name]) throw wrong(`the settings need iroha.${name}`)
  if (!Array.isArray(routes) || !routes.length) throw wrong('the settings need at least one route')
  for (const { network, revision, servers, key, wallet, low, from } of routes) {
    if (!LIGHT_CLIENTS[network]) throw wrong(`a route needs a network: ${Object.keys(LIGHT_CLIENTS).join(', ')}`)
    const need = (well, what) => { if (!well) throw wrong(`${network} needs ${what}`) }
    need(Number.isInteger(revision) && revision > 0, 'the revision of its route')
    need(typeof key === 'string' && isAbsolute(key), 'the absolute path of the key of its fee wallet')
    need((isTon(network) ? /^0:[0-9a-f]{64}$/ : /^0x[0-9a-f]{40}$/i).test(wallet), `its fee wallet as ${isTon(network) ? '0:<64 hexadecimal digits>' : '0x<40 hexadecimal digits>'}`)
    need(typeof low === 'number' && low > 0, 'the balance below which its wallet is low')
    need(isTon(network) || Number.isInteger(from) && from > 0, 'the block in which its contract was made, as from')
    need(Array.isArray(servers) && new Set(servers).size === servers.length && servers.length >= AGREED, `at least ${AGREED} different servers, best of different operators`)
    need(servers.every(server => isTon(network) ? /^[^,\s]+:\d+:[^,\s]+$/.test(server) : /^https:\/\/[^,\s]+$/.test(server)), isTon(network) ? 'liteservers as address:port:key' : 'servers whose address begins with https://')
  }
  if (new Set(routes.map(({ network }) => network)).size !== routes.length) throw wrong('two routes have the same network')
  if (routes.some(({ network }) => isTon(network)) && !settings.ton_api) throw wrong('the settings need ton_api, for the balance of the wallet on TON and for the burns there')
  const { claims_per_day: jobsPerDay = 100, xor_per_day: xorPerDay = 5, low_xor: lowXor = 5, smallest_claim: smallest = 0.1 } = settings.limits ?? {}
  for (const [name, value] of Object.entries({ claims_per_day: jobsPerDay, xor_per_day: xorPerDay, low_xor: lowXor, smallest_claim: smallest })) if (!(typeof value === 'number' && value >= 0)) throw wrong(`limits.${name} is a number`)
  const { path, config, exporter = config, tls_root: tlsRoot, genesis } = iroha
  return { taira, directory, routes, tonApi: settings.ton_api?.replace(/\/+$/, ''), limits: { jobsPerDay, xorPerDay, lowXor, smallestClaim: Math.round(1e9 * smallest) }, iroha: { iroha: path, config, exporter, tlsRoot, genesis } }
}

/** The command takes only a key file that nobody else can read. Without this look the first try would say so, a day after the last success. */
export function checkKey(path) {
  const found = lstatSync(path, { throwIfNoEntry: false })
  if (!(found?.isFile() && found.uid === process.getuid() && [0o400, 0o600].includes(found.mode & 0o7777))) throw wrong(`the key file ${path} has to belong to the user of the relayer, with the mode 0400`)
}

export async function run({ taira, directory, routes, tonApi, limits, iroha }, paces) {
  const log = line => console.log(line)
  mkdirSync(directory, { recursive: true, mode: 0o700 })
  for (const client of new Set([iroha.config, iroha.exporter])) checkClient(resolve(directory, client)) // The command runs there.
  for (const { key } of routes) checkKey(key)
  const command = new Command({ ...iroha, torii: taira, directory, log, patience: PATIENCE })
  command.tidy()
  const relayer = new Routes({ routes, tonApi, limits, taira: command, torii: taira, directory, log })
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => relayer.stop())
  log(`relayer for ${routes.map(({ network }) => network).join(', ')}`)
  await relayer.run(paces)
}
