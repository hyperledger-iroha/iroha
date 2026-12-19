# Account identity and alias routing

`AccountId` is a domainless 50-byte commitment. [Account ID commitments](account_id_commitment.md)
defines the byte layout, commitment preimages, controller witnesses and admission order.
The controller can be verified against the ID. Reading an ID alone yields no public key
or signing policy. The network and any alias binding are separate from the identity.

### 1. Deterministic chain discriminant

`iroha_config::parameters::actual::Common` now exposes:

```rust
pub struct Common {
    pub chain: ChainId,
    pub chain_discriminant: u16, // globally coordinated
    // ... existing fields
}
```

- **Constraints:** Every peer and client in a deployment must use the same
  configured `u16` value. Changing it is a coordinated network configuration
  change because the expected I105 prefix changes.
- **Registry scope:** No public discriminant or CAIP registry participates in
  V1 parsing or admission. Operators coordinate allocations outside the
  runtime; the configured value is authoritative.
- **Usage:** Threaded through state admission, Torii, SDKs, and wallet APIs so
  every component can embed or validate it.

### 2. Canonical address codecs

| Account class | Header | Curve | Digest |
| --- | --- | --- | --- |
| Single key | `04` | registered nonzero ID | 48 bytes |
| Multisig | `0c` | `00` | 48 bytes |
| Protocol | `14` | `00` | 48 bytes |

Norito encodes the 50 bytes as a counted byte string. Text and JSON use canonical
I105. Check the exact sentinel against the expected chain discriminant as well as
checking the body checksum. The sentinel is outside the checksum. Decoding an ID
requires no signature algorithm implementation. Use the controller record or a
verified witness when a key or a policy is needed.

Parse aliases such as `merchant@banka.paynet` and `merchant@paynet` separately
through `AccountAlias`. An alias, a suffixed ID, a hex string or a Norito frame
is invalid as a public account literal. A signed transaction also binds the
network independently of how a wallet displays the address.

The [commitment vectors](../fixtures/account/id_commitment_vectors.json) specify
the preimages and literals. The [address vectors](../fixtures/account/address_vectors.json)
include Rust-produced Norito frames. See [section 10](account_id_commitment.md#10-test-vectors)
for the generators and independent checks.

### 3. Globally unique domains & normalization

See also: [`references/address_norm_v1.md`](references/address_norm_v1.md)
for the canonical boundary between universal accounts and explicit domain
records. `AccountId` and `AccountAddress` are domainless. A complete `DomainId`
is stored anywhere routing, alias ownership, or domain ownership requires
domain context; no account-address selector or configured default-domain value
participates in World state.

#### 3.1 Normalization & spoofing defenses

Norm v1 defines the canonical pipeline every component must use before an
explicit domain or alias label is persisted. The full walkthrough
lives in [`references/address_norm_v1.md`](references/address_norm_v1.md);
the summary below captures the steps that wallets, Torii, SDKs, and governance
tools must implement.

1. **Input validation.** Reject empty strings, UTF-8 inputs longer than 255
   bytes, whitespace, Unicode control characters (including NUL), Unicode
   bidirectional controls, and the reserved delimiters `@`, `#`, `$`. These
   are protocol-level `Name` invariants, enforced identically by constructors
   and Norito/JSON decoders before an identifier or metadata key is returned.
2. **Unicode NFC spelling gate.** Compute NFC only to verify the input spelling.
   Reject any input whose bytes would change (for example, reject
   `e\u{0301}` rather than rewriting it to `é`). Protocol-level `Name`
   constructors and decoders never collapse alternate spellings.
3. **UTS-46 routing canonicalisation.** For explicit domain and alias routing,
   run the already admitted exact-NFC label through UTS‑46 with
   `use_std3_ascii_rules = true`, `transitional_processing = false`, and
   DNS-length enforcement enabled. The result is a lower-case A-label sequence;
   inputs that violate STD3 rules fail here.
4. **Length limits.** Enforce the DNS-style bounds: each label MUST be 1–63
   bytes and the full domain MUST NOT exceed 255 bytes after step 3. SDKs
   should apply the same UTF-8 byte bound and character exclusions before
   signing; node-side decoding remains authoritative.
5. **Optional confusable policy.** UTS‑39 script checks are tracked for
   Norm v2; operators can enable them early, but failing the check must abort
   processing.

If every stage succeeds, the lower-case A-label string is stored as part of the
explicit domain or alias record. It is never embedded into an account address
or compressed through a process-local default. Invalid input is rejected with
structured `ParseError`s at the boundary where the name was supplied.

Canonical fixtures demonstrating these rules — including punycode round-trips
and invalid STD3 sequences — are listed in
`specs/references/address_norm_v1.md` and are mirrored in the SDK CI
vector suites tracked under ADDR‑2.

### 4. Nexus domain registry & routing

- **Registry schema:** Nexus maintains a signed map `DomainName -> ChainRecord`
  where `ChainRecord` includes the chain discriminant, optional metadata (RPC
  endpoints), and a proof of authority (e.g., governance multi-signature).
- **Sync mechanism:**
  - Chains submit signed domain claims to Nexus (either during genesis or via
    governance instruction).
  - Nexus publishes periodic manifests (signed JSON plus optional Merkle root)
    over HTTPS and content-addressed storage (e.g., IPFS). Clients pin the
    latest manifest and verify signatures.
- **Lookup flow:**
  - Torii receives a transaction referencing `DomainId`.
  - If the domain is unknown locally, Torii queries the cached Nexus manifest.
  - If the manifest indicates a foreign chain, the transaction is rejected with
    a deterministic `ForeignDomain` error and the remote chain info.
  - If the domain is missing from Nexus, Torii returns `UnknownDomain`.
- **Trust anchors & rotation:** Governance keys sign manifests; rotation or
  revocation is published as a new manifest entry. Clients enforce manifest
  TTLs (e.g., 24h) and refuse to consult stale data beyond that window.
- **Failure modes:** If manifest retrieval fails, Torii falls back to cached
  data within TTL; past TTL it emits `RegistryUnavailable` and refuses
  cross-domain routing to avoid inconsistent state.

### 5. Wallet and API behavior

Use the same complete I105 literal for copy, display and QR sharing. Show a
resolved alias separately. If space requires truncation, mark the omission,
retain both ends and offer the unabridged literal for copying. Screen readers
can group the body into four or eight characters and announce copy success.
Provide descriptive alt text for each QR preview.

Accept exactly the I105 alphabet, including half-width katakana and `ヰ` and `ヱ`.
Reject out-of-alphabet characters. Width folding, NFKC normalization or silent
IME corrections can change the bytes and invalidate the checksum.

`GET /v1/explorer/accounts/{account_id}/qr` declares UTF-8 with ECI 26 and
encodes one byte segment at error correction level M.
[QR vectors](../fixtures/account/id_commitment_qr_vectors.json)
cover the three named sentinels and both numeric extremes.
Wallets use the separate [payment request format](payment_qr.md) for an
amount, asset definition or description.

### Torii response formats

- `GET /v1/accounts` and `POST /v1/accounts/query` emit canonical I105 account
  literals in responses.
- Asset holder listings (`GET /v1/assets/{definition_id}/holders`) and their JSON
  envelope counterpart (`POST …/holders/query`) also emit canonical I105 account
  identifiers in `items[*].account_id`.
- **Testing:** Unit and integration coverage exercises encoder/decoder
  round-trips, wrong-chain failures, manifest lookups, Torii responses, and SDK
  I105 flows.
