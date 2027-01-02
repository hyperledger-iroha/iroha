# Account off-chain signing keys

An account can register a separate **signing key** for Torii canonical requests and
Connect raw requests. The controller still authorizes transactions and structured
operations. Signed queries and Connect approvals require the single-key controller.
A wallet signs dApp-chosen bytes only with the signing key over the off-chain envelope.

## Why

Iroha Connect `SignRequestRaw` asks a wallet to sign dApp-chosen bytes. Wallets signed those
bytes with the account's transaction key, and a transaction signature is a signature over the
32-byte `HashOf<TransactionPayload>`. A dApp could send that hash, or grind one that passes a
wallet's "readable text" check, and receive a valid transaction signature. Torii canonical-request
authentication used the same key over the same path.

## State and instruction

The release addition `iroha.account.signing_key.v1`
(`crates/iroha_core/src/runtime/catalog/additions.rs`) adds:

- `world.account_signing_keys`: `AccountId -> AccountSigningKeyRecordV1 { generation, public_key }`;
- `world.account_signing_key_reservations`: `AccountId -> AccountSigningKeyReservationV1
  { account, generation, active }`, every key that is or was a signing key, keyed by the
  single-key `AccountId` the key would control;
- the instruction `SetAccountSigningKeyV1 { account, signing_key }`
  (`iroha.account.signing_key.set.v1`).

Until a governed change set or a founding recipe activates the addition, the instruction resolves as
`definition_inactive`, both tables stay empty and out of snapshots, and every account
authenticates off chain with its controller exactly as before.

`SetAccountSigningKeyV1` (`crates/iroha_core/src/smartcontracts/isi/account_signing_key.rs`):

- only the account itself (the transaction authority) changes its signing key, and only while it
  is registered;
- `Some(key)` installs or rotates, `None` revokes; every change raises `generation` by one;
- for a single-key account, installation checks the candidate against the account commitment.
  For multisig, it checks every member in the controller record. Installation fails if the
  record is absent.
- a key that is a member of the account's controller, controls a registered account, or is
  reserved (active or retired, for any account) is refused, so a key is a signing key once.

A controller change (rekey or recovery) gives the account a new `AccountId`, which has no
signing key until it installs one; the old key stays reserved.

Verifiers read the key from `GET /v1/accounts/{account_id}/signing-key` (Torii,
`crates/iroha_torii/src/account_signing_keys.rs`): `{ "public_key": "ed0120…", "generation": n }`,
or `404 account_signing_key_not_found`.

## Activation on a native root

The [release catalog](../crates/iroha_core/src/runtime/catalog.rs) compiles a standalone
implementation for the baseline services and storage. It uses the baseline interfaces and
storage plus the signing-key interface and its two tables. It does not require the endorsed
proposal instruction or any game-partition instruction or table. The existing implementation
for roots that activated the ordered additions stays available under its original identity.

For the baseline with anonymous Parliament installed, the catalog selects the same
implementation that Parliament would produce by replacing the standalone owner. Each
implementation names its exact services profile. The signing-key change leaves existing
bindings, restrictions and services intact. The native schema inventory includes both
standalone paths, the intermediate Parliament state and the SoraFS authority successor of
the standalone baseline. A single signing-key table cannot stand in for the pair.

On [Taira 2536](runtime/taira_parliament_bootstrap_v1.md) the owner decision pins the
baseline predecessor and covers only anonymous Parliament. Activate Parliament first.
Draft `iroha.account.signing_key.v1` separately against the resulting selection. Check that
the change adds only the two tables, the interface and its implementation, publishing only
missing definitions. Follow the [governed upgrade procedure](runtime_upgrades.md) for
proposal, approval, notice, validator support and activation. Verify the active instruction
binding before submitting a wallet registration. A fee quote does not verify that binding.

After the [governed Time and Ironwood upgrade](ironwood_activation_runbook.md#public-taira-2536),
the compact trigger witness identifies three to six active binding owners.
The lifecycle bundle produces the trigger records, Parliament owns its four interfaces,
and a separate implementation owns `iroha.account.signing_key.set.v1`. When selected,
read delegation adds one owner for four operations, keyless citizen referenda
add one owner for three, and [application polls](application_polls.md) add one
owner for `iroha.set_key_value`. Core checks the selected signing-key interface and
implementation against the release catalog. The Python SDK checks the services,
lifecycle implementation and hash of the complete ordered bindings against the
catalog-generated entry. A different signing-key interface or owner fails verification.

A root founded with SCCP accounting selects the standalone owner too. It may add the signing
keys before or after anonymous Parliament, citizen referenda and keyed State; the order does
not change the resulting selection. The schema inventory includes the accounting root with the two key
tables, with and without Parliament and referenda.

## The off-chain envelope

Each signature made with a registered signing key covers (`iroha_data_model::account::signing_key`):

```text
"iroha:offchain:v1\0"            18 bytes
purpose                          u8: 1 ConnectRaw, 2 ToriiCanonicalRequest
network_id                       [u8; 32], the genesis hash
account_len, account             u32 LE, canonical account-address bytes
generation                       u32 LE, the signing key's generation
tag_len, domain_tag              u32 LE, UTF-8
bytes_len, bytes                 u64 LE, the signed bytes
```

The envelope is at least 71 bytes and starts with a fixed prefix, so it never equals a 32-byte
transaction or query hash, and a signature made for one purpose, network, account, key
generation or tag never verifies for another. The signer chooses the purpose; a requester never
does. Shared vectors: `fixtures/account/offchain_signing_vectors.json` (checked by the Rust data
model and the JavaScript SDK).

## Torii canonical requests

For an account with a signing key, `X-Iroha-Signature` is the signing key's signature over the
envelope with purpose `ToriiCanonicalRequest`, tag `iroha:torii:canonical-request:v1` and bytes =
the canonical request message (`crates/iroha_torii/src/app_auth.rs`). Signatures and witnesses
of its controller are refused, including for multisig accounts, which then authenticate with the
signing key alone. Accounts without a signing key authenticate with their controller as before.
DA ingest still requires controller signatures on the DA authorization itself; a request
authenticated with the signing key carries them from the account's controller members
(`crates/iroha_torii/src/da/ingest.rs`).

## Iroha Connect

- A wallet signs `SignRequestRaw { domain_tag, bytes }` with the signing key over the envelope:
  purpose `ToriiCanonicalRequest` when `domain_tag` is `iroha:torii:canonical-request:v1` (after
  checking that the bytes are a canonical request and showing it), otherwise `ConnectRaw`
  (`iroha_torii_shared::connect_sdk::sign_raw_request`).
- A wallet signs `SignRequestTx { tx_bytes }` only after decoding the payload, with the transaction
  key over its hash (`crates/iroha_torii_shared/examples/connect_wallet.rs`).
- A dApp verifies a raw reply against the key it read from committed state
  (`connect_sdk::verify_raw_request_signature`; JavaScript `createConnectAppSession`,
  `createConnectCanonicalRequestAuth`).
- The approval signature stays with the controller: its preimage is a wallet-built, tagged
  structure (`connect_sdk::build_approve_preimage`), not requester-chosen bytes.

## Wallet recipe

1. Derive the signing key from the wallet secret on its own hardened path (or generate it), never
   reusing the transaction key: for example `m/44'/<coin>'/<account>'/1'` when the transaction key
   is `m/44'/<coin>'/<account>'/0'`.
2. Submit `SetAccountSigningKeyV1::install(account, signing_public_key)` signed by the account's
   controller, and record the resulting generation (`1` for the first key).
3. For each Connect raw request, build the envelope with the account, network, generation, tag and
   bytes, and sign it with the signing key. Sign canonical requests the same way with purpose
   `ToriiCanonicalRequest`. Never sign raw bytes with the transaction key.
4. To rotate, install a fresh key (generation + 1); to stop off-chain signing, revoke. A replaced or
   revoked key is reserved forever.

## Follow-up

- Registering an account, explicitly or implicitly, whose controller is a reserved signing key is
  not refused yet; that needs a rebind of the baseline registration handlers, which this release
  cannot dispatch. Such an account gains nothing, because no envelope signature is a valid
  transaction signature.
- No governed parameter yet requires a signing key for off-chain authentication; accounts without
  one keep controller authentication.
- Connect approvals, signed queries and the structured controller authorizations (private
  settlement, DA, SoraFS, Musubi, SoraCloud, SoraNet, oracles, KAGEMUSHA) stay with the controller.
- The Swift, Kotlin/Java and Python canonical-request signers and Connect wallets still sign with the
  controller key.

The founding recipes `runtime_sccp_testnets_private_payments_foundation_v1`,
`runtime_sccp_testnets_private_payments_polls_foundation_v1`,
`runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1` and
`runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1` select this addition,
the signed vault deposits below and private payments from the first block
(`live_runtime_upgrades.md` §3.4). The release compiles the handler against the Ironwood bundle as
well, so an Ironwood root can also add the keys by change set.

## Signed vault deposits

`iroha.runtime.signed_vault_deposit.v1` is a separate runtime addition for contracts that
hold a global asset in their own account. It adds no table, instruction or binding. A root
contract call reads the reserved input `signed_vault_deposit_v1` once and receives the asset
definition and amount that this transaction's signer paid into the contract's account.

Core issues the receipt only for a signed batch of exactly two items: a native transfer of a
global asset from the signer to the called contract's own account, then that call. The
transfer must already have succeeded. Any other batch, a trigger, a nested call and a call
to another contract receive nothing, and reading the input there is a permission fault. The
receipt belongs to one invocation. It is never stored and cannot reach a later transaction.

If the call traps, rejects or returns `Result::err`, the whole transaction is rejected and the
payment does not happen. This also holds if the contract never read the receipt. Without a
receipt, a returned error keeps its ordinary meaning: two payments before one call, or any
payment while the query is restricted, stay in the contract's account.

The receipt does not name the payer, who is always the signer of the batch. The same query lets
a root contract call read the global balance of its own account, as it stands before the
effects that the call itself has queued.

Once selected, the input name stays reserved. A change that would remove the query lapses,
and nodes do not attest it. This release refuses the query on Taira 2536, whose order of
governed changes was fixed without it. Beside private payments (Ironwood) the query reads the
tables that Ironwood defined. This release drafts no change that adds Ironwood or the trigger
lifecycle to a root that already selected the query, so select those first.
