# Captured Solana answers

`local_validator_v1.json` holds unchanged JSON-RPC answers of an Agave 4.4.2 validator at
`finalized` commitment. They were captured on 31 December 2026 after a run of
`contracts/solana/sccp/local_validator.py`, so the SBPF v3 build of the program
(`contracts/solana/sccp`) wrote the records. The validator, the keys and the committee were made
for that run only.

`answers` is keyed by the address of the account that was read. `genesis` is the answer to
`getGenesisHash`, and `refused` answers an address of the wrong length. The account
`US517G5965aydkZ46HS38QLi7UQiSojurfbQfKCELFx` does not exist. `owner` burned with nonce 0.

`crates/iroha_sccp_rpc/src/solana.rs` tests its reader and its address derivation against them.
