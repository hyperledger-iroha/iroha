#!/usr/bin/env node
// Relay SCCP between Taira and Solana (specs/sccp_solana.md §5.6). It sends transactions and pays
// for them with the given keypair, which needs no other authority.
//
//   relay.mjs initialize --rpc <url> --keypair <file> --program <address> --config <hex>
//       Create the bridge and its mint. The program must have no upgrade authority.
//   relay.mjs describe --rpc <url> --keypair <file> --program <address> --config <hex>
//       Write the token's name and symbol for wallets, once and for good.
//   relay.mjs record-set [vote account…] --rpc <url> --keypair <file> --program <address>
//       Record the validators of the next epoch. Run it right after every epoch boundary. Name vote accounts
//       only if the program says `IncompleteSet`: the RPC does not list one that closed since the epoch began.
//   relay.mjs sync --rpc <url> --keypair <file> --program <address> --config <hex> --taira <url>
//       Bring the bridge to Taira's newest validators. Run it every day: the bridge takes the daily
//       generations only in order, and freezes for good 14 days after the newest one it knows.
//   relay.mjs mint --rpc <url> --keypair <file> --program <address> --config <hex> --bundle <file> --taira <url>
//       Mint a message from Taira's proof (`GET /v1/sccp/messages/{id}/proof`), after a `sync` up to it.
//   relay.mjs burn --rpc <url> --keypair <file> --program <address> --config <hex> --amount <XOR> --recipient <hex>
//       Burn XOR of the keypair's own wallet for a Taira account and make the burn provable. `--recipient` is
//       the account's canonical bytes, as `mint` prints them for the sender. Taira releases the XOR with
//       `iroha sccp claim --tx-hash <locator>`.
//   relay.mjs witness --rpc <url> --keypair <file> --program <address> --config <hex> --event <hex>
//       Make a recorded event provable on Taira, or provable again when its proof is too old.
//
// `--config` is the `Initialize` argument that `iroha sccp solana bridge` prints. The cluster must be
// Solana testnet unless `--genesis <hash>` names another one. `--websocket <url>` is needed only if
// the cluster's websocket is not next to its RPC address.
// SCCP_NODE_ROOT is a package.json whose tree has @solana/web3.js.
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { parseArgs } from 'node:util'
import { bridge, CONFIG_BYTES, SOLANA_TESTNET } from '../client/bridge.mjs'
import { Relayer, rotationsFrom, timed } from '../client/relay.mjs'

const text = { type: 'string' }
const { values: args, positionals: [command, ...rest] } = parseArgs({
  allowPositionals: true,
  options: { rpc: text, websocket: text, keypair: text, program: text, config: text, bundle: text, event: text, taira: text, amount: text, recipient: text, genesis: { ...text, default: SOLANA_TESTNET.genesis } },
})
const need = name => { if (!args[name]) throw Error(`${command} needs --${name}`); return args[name] }
const hex = (name, bytes) => {
  const value = need(name).replace(/^0x/, '')
  if (value.length !== 2 * bytes || /[^0-9a-f]/i.test(value)) throw Error(`--${name} must be ${bytes} bytes of hexadecimal`)
  return Buffer.from(value, 'hex')
}

const COMMANDS = ['initialize', 'describe', 'record-set', 'sync', 'mint', 'burn', 'witness']
if (!COMMANDS.includes(command) || (rest.length && command !== 'record-set')) throw Error(`use one of ${COMMANDS.join(', ')}`)
const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
const web3 = require('@solana/web3.js'), { keccak_256 } = require('@noble/hashes/sha3')
const keccak = bytes => Buffer.from(keccak_256(bytes))
const connection = new web3.Connection(need('rpc'), { commitment: 'confirmed', wsEndpoint: args.websocket, fetch: timed(60_000) })
const genesis = await connection.getGenesisHash()
if (genesis !== args.genesis) throw Error(`the cluster is ${genesis}, not ${args.genesis}`)
const signer = web3.Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(need('keypair'), 'utf8'))))
// A validator set belongs to the program and to no bridge.
const config = command === 'record-set' ? Buffer.alloc(CONFIG_BYTES) : hex('config', CONFIG_BYTES)
const b = bridge(web3, keccak, new web3.PublicKey(need('program')), config)
const relayer = new Relayer({ web3, keccak, connection, signer, b, log: line => console.error(line) })

const result = await {
  initialize: async () => {
    if (!await relayer.exists(b.address)) await relayer.send('initialize', b.initialize(relayer.me))
    return { bridge: String(b.address), mint: String(b.mint) }
  },
  describe: async () => {
    if (!await relayer.exists(b.metadata)) await relayer.send('describe', b.describe(relayer.me))
    return { mint: String(b.mint), metadata: String(b.metadata) }
  },
  'record-set': async () => {
    const { epoch, validators, id, locator } = await relayer.recordSet(rest.map(address => String(new web3.PublicKey(address))))
    return { epoch, validators, event: id.toString('hex'), locator: String(locator) }
  },
  sync: async () => {
    const { generation, untilMs } = await relayer.sync(rotationsFrom(need('taira')), config.subarray(32, 64))
    return { generation: String(generation), until: new Date(Number(untilMs)).toISOString() }
  },
  mint: async () => {
    const bundle = JSON.parse(readFileSync(need('bundle'), 'utf8'))
    const { nonce, amount, sender, recipient } = await relayer.mint(bundle, config.subarray(32, 64), rotationsFrom(need('taira')))
    return { nonce: String(nonce), amount: String(amount), sender: sender.toString('hex'), recipient: new web3.PublicKey(recipient).toBase58() }
  },
  burn: async () => {
    const text = need('amount'), parts = /^(\d{1,10})(?:\.(\d{1,9}))?$/.exec(text), to = need('recipient').replace(/^0x/, '')
    if (!parts) throw Error('--amount is not an amount of XOR')
    if (!/^([0-9a-f]{2})+$/i.test(to)) throw Error('--recipient must be hexadecimal')
    const amount = BigInt(parts[1]) * 1_000_000_000n + BigInt((parts[2] ?? '').padEnd(9, '0'))
    const { event, locator } = await relayer.burn(SOLANA_TESTNET, config, amount, Buffer.from(to, 'hex'))
    return { event: event.toString('hex'), locator: String(locator) }
  },
  witness: async () => ({ locator: String(await relayer.witness(hex('event', 32))) }),
}[command]()
console.log(JSON.stringify(result))
// The websocket of web3.js reconnects for ever, so leave explicitly.
process.exit(0)
