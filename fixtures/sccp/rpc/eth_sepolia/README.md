# Captured Ethereum Sepolia light-client and execution responses

Real public-RPC responses of the Sepolia testnet after its Gloas upgrade (epoch 353024, 6
October 2026). They drive the same light client as the mainnet recording in `../eth`: a
bootstrap, two sync-committee period changes, and a finalized receipt
(`specs/sccp.md` §4.13.3). They are the recorded Gloas headers of this repository; mainnet
reaches that fork on 26 January 2027.

`crates/iroha_sccp/tests/ethereum_light_client.rs` replays them at a controlled Taira time (the
finality update's signature slot plus 60 s), and
`crates/iroha_sccp_rpc/src/builders/ethereum/evidence_tests.rs` builds an advance and a proof
from them. No test reaches the network.

Recorded on 2026-12-31 by `../eth/capture.py`:

| Summary | Value |
|---|---|
| Bootstrap slot | `11909888` (sync-committee period 1453) |
| Updates | periods 1453 and 1454 (`start_period=1453&count=2`); they teach the committees of 1454 and 1455 |
| Finality update | signature slot `11912432`, finalized slot `11912352`, finalized execution block `E = 12446285` |
| Event block | `B = 12446245` (the block with the fewest transactions among the 64 before `E`) |
| Ancestry | headers `B + 1 ..= E` (`HeaderChain`) and `eth_getProof` of the EIP-2935 contract at `E`, slot `B mod 8191` (`HistoryContract`) |

A Gloas light-client header carries `execution_block_hash` and its branch instead of a payload
header. `bootstrap_block.json`, `update_block_0.json`, `update_block_1.json` and
`block_12446285.json` are the execution blocks that the bootstrap, the two updates and the
finality update name.

Sources: `https://ethereum-sepolia-beacon-api.publicnode.com` for the beacon light-client routes
and `https://ethereum-sepolia-rpc.publicnode.com` for the execution methods. `recorded.json`
indexes every exchange. Bodies are stored byte for byte, except that every block file drops its
`transactions` array (noted under `trimmed`); each header still re-encodes to its `hash`.

## Recapture

```text
python3 fixtures/sccp/rpc/eth/capture.py sepolia fixtures/sccp/rpc/eth_sepolia
```

Afterwards update `SEPOLIA_CAPTURE` in `crates/iroha_sccp/tests/ethereum_light_client.rs` and the
Sepolia recording in `crates/iroha_sccp_rpc/src/builders/ethereum/evidence_tests.rs`.
