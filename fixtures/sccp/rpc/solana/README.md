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

`transactions_v1.json` holds 11 signed transactions that the same program accepted in a second run,
each with its blockhash and the values that formed it. `payer` and `holder` have the seeds
SHA-256(`sccp local validator payer`) and SHA-256(`sccp local validator holder`), as in
`contracts/solana/sccp/local_validator.py`. The three `submit, new keys` rows and its two parts send
the certificate `buffered` through a buffer. The tests of `crates/iroha_sccp_wallet/src/pure/solana.rs`
build the same transactions.

`history_v1.json` holds what an endpoint answers about the route and the buffer of a third run of
the same program: `getSignaturesForAddress` for both, and `getTransaction` (`json`) for every
transaction in them, without the fields that no reader uses. `certificates` are the certificates in
the program's own logs of that run, newest first. `crates/iroha_sccp_rpc/src/solana/history.rs` has
to find the same ones in the instructions.
