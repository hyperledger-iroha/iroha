// Starts the unattended relayer from its settings, which scripts/relayer.mjs describes.
import { accessSync, constants, lstatSync, mkdirSync, readFileSync } from 'node:fs'
import { dirname, isAbsolute, normalize, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { bridge, CONFIG_BYTES, SOLANA_TESTNET } from './bridge.mjs'
import { Relayer, timed } from './relay.mjs'
import { Service } from './service.mjs'
import { Taira } from './taira.mjs'

/** systemd hands over keys and the place for the state by these two names. */
const place = (path, env) => path.replace(/^\$(CREDENTIALS_DIRECTORY|STATE_DIRECTORY)(?=\/|$)/, (whole, name) => {
  if (!env[name]) throw Error(`the settings name ${whole}, which is not set`)
  return env[name]
})

/** The settings with every path resolved. Without `limits` the defaults of `limitsOf` count. */
export function readSettings(text, env = process.env) {
  const settings = JSON.parse(text)
  for (const name of ['rpc', 'keypair', 'program', 'taira', 'directory', 'iroha']) if (!settings[name]) throw Error(`the settings need ${name}`)
  for (const name of ['path', 'config', 'exporter', 'genesis']) if (!settings.iroha[name]) throw Error(`the settings need iroha.${name}`)
  const config = Buffer.from(settings.config ?? '', 'hex')
  if (config.length !== CONFIG_BYTES) throw Error('the settings need the 133 bytes of the bridge')
  limitsOf(settings.limits)
  const { path, config: client, exporter, tls_root: tlsRoot, genesis } = settings.iroha
  return {
    ...settings, config, keypair: place(settings.keypair, env), directory: place(settings.directory, env),
    iroha: { path, config: place(client, env), exporter: place(exporter, env), tlsRoot, genesis },
  }
}

/** The limits in the units of the service. A wrong one would hold nothing back, or everything without a word. */
export function limitsOf({ jobs_per_day = 200, reserve_sol = 0.65, xor_per_day = 5, low_xor = 5, smallest_claim_xor = 0.1 } = {}) {
  for (const [name, value] of Object.entries({ jobs_per_day, reserve_sol, xor_per_day, low_xor, smallest_claim_xor })) {
    if (!(typeof value === 'number' && value >= 0)) throw Error(`limits.${name} is a number`)
  }
  return { jobsPerDay: jobs_per_day, reserve: Math.round(1e9 * reserve_sol), xorPerDay: xor_per_day, lowXor: low_xor, smallestClaim: Math.round(1e9 * smallest_claim_xor) }
}

const wrong = message => Object.assign(Error(message), { code: 'WrongSettings' })

/**
 * The command keeps its journal, and the blocks of Taira that it has checked, beside its client file, unless that file says
 * otherwise. systemd hands that file over in a directory that nobody can write. The command creates the journal if only that is
 * missing. It refuses a path with `..`, and a journal that others may open.
 */
export function checkJournal(client) {
  const text = readFileSync(client, 'utf8').replace(/^\s*#.*$/gm, ''), line = /^\s*journal_dir\s*=\s*(["'])(.*?)\1/m.exec(text)
  if (!line && /journal_dir["']?\s*=/.test(text)) throw wrong(`journal_dir needs a line of its own under [sccp] in ${client}`)
  const named = line?.[2] || 'sccp-journal', path = isAbsolute(named) ? named : `${dirname(client)}/${named}`, journal = normalize(path)
  const unfit = why => wrong(`the command cannot use its journal ${path}: ${why}. Name one below the relayer's directory as journal_dir under [sccp] in ${client}`)
  if (path.split('/').includes('..')) throw unfit('it refuses a path with ..')
  const found = lstatSync(journal, { throwIfNoEntry: false })
  if (found && !(found.isDirectory() && found.uid === process.getuid() && (found.mode & 0o7777) === 0o700)) throw unfit('it has to be a directory of this user with the mode 0700')
  try { accessSync(found ? journal : dirname(journal), constants.W_OK) } catch { throw unfit('nobody can write there') }
  return journal
}

/**
 * What the command would refuse in its client file at every step, so the relayer says it once and does not start. A section
 * [basic_auth] makes a login for the web server in front of a node, and no private read takes a request with one, so there is
 * never a certified cut. Only the name of the section is looked for, and no message quotes the file.
 */
export function checkClient(client) {
  if (/^\s*(\[\s*)?(["']?)basic_auth\2\s*[\].=]/m.test(readFileSync(client, 'utf8'))) {
    throw wrong(`${client} has a section [basic_auth], and the command refuses every private read with such a login. Delete the section with its lines web_login and password`)
  }
  return checkJournal(client)
}

/** Repeat `work` until the networks answer. Only a wrong setting ends the relayer. */
export async function patiently(work, log, pause = 15_000) {
  for (; ; pause = Math.min(2 * pause, 10 * 60_000)) {
    try { return await work() } catch (error) {
      if (error.code === 'WrongSettings') throw error
      log(`the start waits: ${error.message}`)
      await sleep(pause)
    }
  }
}

export async function run({ rpc, websocket, keypair, program, config, taira: torii, directory, iroha, limits }, { web3, keccak_256 }, pause) {
  const keccak = bytes => Buffer.from(keccak_256(bytes))
  const log = line => console.log(line)
  mkdirSync(directory, { recursive: true, mode: 0o700 })
  for (const client of new Set([iroha.config, iroha.exporter])) checkClient(resolve(directory, client)) // The command runs there.
  const connection = new web3.Connection(rpc, { commitment: 'confirmed', wsEndpoint: websocket, fetch: timed(60_000) })
  const signer = web3.Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(keypair, 'utf8'))))
  const b = bridge(web3, keccak, new web3.PublicKey(program), config)
  const relayer = new Relayer({ web3, keccak, connection, signer, b, log })
  await patiently(async () => {
    const genesis = await connection.getGenesisHash()
    if (genesis !== SOLANA_TESTNET.genesis) throw wrong(`the cluster is ${genesis}, not Solana testnet`)
    if (!await relayer.exists(b.address)) throw wrong(`the bridge ${b.address} does not exist`)
  }, log, pause)
  const command = new Taira({ ...iroha, iroha: iroha.path, torii, directory, network: 'solana-testnet', log })
  command.tidy()
  const service = new Service({
    relayer, torii, directory, log, instance: config.subarray(32, 64), route: { profile: 'solana-testnet', revision: config.readUInt32BE(65) },
    taira: command, limits: limitsOf(limits),
  })
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => service.stop())
  log(`relayer ${signer.publicKey} for bridge ${b.address}`)
  await service.run()
}
