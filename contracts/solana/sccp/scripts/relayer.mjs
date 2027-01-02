#!/usr/bin/env node
// The unattended relayer of one bridge between Taira and Solana testnet.
//
//   relayer.mjs <settings.json>
//
// {
//   "rpc": "https://…",                  a Solana testnet RPC
//   "websocket": "wss://…",              optional: where that differs from the usual address
//   "keypair": "/…/relay.json",           fee money, no power
//   "program": "…", "config": "<hex>",    as for relay.mjs
//   "taira": "https://…",                 a Taira node
//   "directory": "/…",                    for the state, the journal, the noted keys and status.json
//   "iroha": {                            the released command
//     "path": "/…/iroha", "config": "/…/relayer.toml",   with [sccp] journal_dir = "/…", an absolute path below "directory"
//     "exporter": "/…/exporter.toml",     an account with CanReadCertifiedOriginals, and the same journal_dir
//     "tls_root": "/…/node.der",          optional: the certificate of a private Taira node
//     "genesis": { "signed_genesis": "/…", "genesis_manifest": "/…", "genesis_public_key": "…", "genesis_hash": "…", "world_schema_hash": "…" }
//   },
//   "limits": {
//     "jobs_per_day": 200,                paid steps for the transfers of others: so many mints, refunds and claims
//     "reserve_sol": 0.65,                kept for the generations and the records of validators
//     "xor_per_day": 5, "low_xor": 5,     what the account on Taira may pay on one day, and what it keeps. Beyond that it claims and refunds
//                                         nothing for others. Mints cost no XOR and go on, and so does the handover of validators
//     "smallest_claim_xor": 0.1           smaller burns are left to their owners
//   }
// }
//
// The address of an RPC can hold a key, so nobody else should read the settings. The paths of keys and state may start with $CREDENTIALS_DIRECTORY and $STATE_DIRECTORY, which systemd sets.
//
// It needs @solana/web3.js and @noble/hashes: run it where they are installed, or name a package.json
// beside them in SCCP_NODE_ROOT. pack-relayer.sh makes one file that needs only Node.js, with a service for
// systemd. It checks the genesis hash before it signs anything.
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { readSettings, run } from '../client/run.mjs'

const require = createRequire(process.env.SCCP_NODE_ROOT ?? import.meta.url)
await run(readSettings(readFileSync(process.argv[2], 'utf8')), { web3: require('@solana/web3.js'), keccak_256: require('@noble/hashes/sha3').keccak_256 })
// The websocket of web3.js reconnects for ever, so leave explicitly.
process.exit(0)
