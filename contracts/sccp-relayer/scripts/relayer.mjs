#!/usr/bin/env node
// The unattended relayer of the bridges between Taira and TON testnet and Ethereum Sepolia (specs/sccp.md §7.4).
//
//   relayer.mjs <settings.json>
//
// {
//   "taira": "https://…",                   a Taira node
//   "directory": "/…",                      for the state and status.json
//   "iroha": {                              the released command
//     "path": "/…/iroha", "config": "/…/relayer.toml",   its account needs CanReadCertifiedOriginals and nothing else. The file
//                                           names journal_dir under [sccp], the bridges under [[sccp.deployments]] and servers under [sccp.endpoints]
//     "exporter": "/…/exporter.toml",       optional: another account for the reading
//     "tls_root": "/…/node.der",            optional: the certificate of a private Taira node
//     "genesis": { "signed_genesis": "/…", "genesis_manifest": "/…", "genesis_public_key": "…", "genesis_hash": "…", "world_schema_hash": "…" }
//   },
//   "ton_api": "https://…/api/v2",          an HTTP API of TON, for the balance and for new burns
//   "limits": {                             optional: what claims for others may cost on one day
//     "claims_per_day": 100, "xor_per_day": 5, "low_xor": 5,   below low_xor the account claims nothing more
//     "smallest_claim": 0.1                 in XOR or KUSD. Who burns less has to claim it
//   },
//   "routes": [{
//     "network": "ton-testnet",             or ton-testnet-kusd, or ethereum-sepolia
//     "revision": 1,
//     "servers": ["address:port:key", …],   two or more liteservers of TON, or https addresses of Ethereum. Two of them have to agree
//     "key": "/…/ton.key",                  fee money, no power. Both bridges on TON can use the same wallet
//     "wallet": "0:…",                      the address that this key pays from, 0x… on Ethereum
//     "low": 1,                             below this balance somebody is told, in GRAM or ETH
//     "from": 12450000                      only on Ethereum: the block in which the contract was made
//   }]
// }
//
// It needs only Node.js 22 or later. The settings, both client files and the keys belong to the user of the relayer, with the mode 0400.
import { readFileSync } from 'node:fs'
import { readSettings, run } from '../client/run.mjs'

await run(readSettings(readFileSync(process.argv[2], 'utf8')))
