# SCCP v1 destination program for Solana

The program mints **Taira XOR** (`tXOR`, 9 decimals, SPL Token) against commit
certificates of Taira's committee and records burns for the way back.
[`specs/sccp.md`](../../../specs/sccp.md) §5.1 and §5.6 define its behaviour.

**Status:** the program passes its tests and a complete run on a local Agave
4.4.2 validator. It is not audited and not deployed. Taira does not support
Solana yet, so no route can use the program: see §13 of the specification.

There is no owner, administrator or bridge key. `init` refuses to create a
route while the program can still be upgraded. The token, associated token and
metadata programs that it calls are final on mainnet as well.

| Path | Role |
|---|---|
| `src/wire.rs` | Encodings of §3: header, certificate message, trees, payloads, controls |
| `src/field.rs`, `src/hash.rs` | BLS12-381 field arithmetic and hashing to G2 with checked hints |
| `src/route.rs` | Account layout and the state machine of §5.1 |
| `src/processor.rs` | Instructions and account checks; `tag` documents each one |
| `src/record.rs` | The permanent event records that Taira's validators attest |
| `src/token.rs`, `src/account.rs`, `src/sys.rs` | Token calls, the loader's parameters, syscalls and their stand-ins |
| `src/constants.rs` | Generated numeric constants |
| `tests/vectors.rs` | Replays `fixtures/sccp/solana_v1.json` and the shared committee transitions |
| `tests/program.rs` | Runs whole instructions with a stand-in for the Solana runtime |
| `local_validator.py` | Runs every instruction of the built program on a local Solana validator |

The crate is its own Cargo workspace. The deployed program has no dependency.

```sh
cargo test --locked --manifest-path contracts/solana/sccp/Cargo.toml
```

The constants and vectors come from the independent Python reference:

```sh
python3 scripts/sccp_reference/solana.py --check
```

A wallet computes the hints of a certificate with `hash::hints::for_message`.

Build for the Solana VM with platform-tools v1.59 and Agave's `cargo-build-sbf`:

```sh
cargo build-sbf --arch v3 --tools-version v1.59 -- --locked
```

The program must be SBPF v3 (`src/sys.rs` refuses to compile for another
version): Solana mainnet finalizes no older program, and `init` accepts only a
final one. The local run needs Agave 4.4 or later and Python's `cryptography`,
and reads the token metadata program from a public mainnet endpoint:

```sh
python3 contracts/solana/sccp/local_validator.py PROGRAM.so solana-test-validator
```
