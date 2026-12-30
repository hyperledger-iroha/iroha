# RAM-LFE execution-proof completion

Status: the [canonical V1 contract](#canonical-v1-contract) below is implemented
as types, commitments and a cleartext reference interpreter. It requires a
proved [normalizing lowering](#normalizing-lowering) under one
[fixed public schedule](#fixed-public-schedule) for each class profile. That
lowering has a cleartext definition and an affine RNS-BGV evaluator under a
fixed padded 64-output arithmetic schedule with public noise planning. The
[experimental affine verifier](#private-affine-projections) links [client encryption](#private-affine-input),
the hidden program, the output ciphertext and [single-key opening](#experimental-affine-identifier-derivation).
[Key registration](#affine-key-registration) requires 1,024 proofs totaling
6.86 GB once per policy. Each claim then requires 498 proofs totaling 2.46 GB
before framing and commitments. The randomized checks and VOLE backend
remain experimental. A [local sanitizer](#local-affine-sanitization) uses a
separate schedule. Its public proof and honest sampling remain open.
One generic nonlinear evaluator implements the fixed bounded and Refresh-class
arithmetic schedules. Their committed normalization and execution proofs
and production qualification
remain unfinished.
Taira supports [registered signed BFV programs](#registered-programs-on-taira)
and the separate [public RNS-BGV evaluation](#taira-affine-evaluation).
Proof mode remains unavailable. This contract tracks the remaining [ZK03 work](zk_first_release_goals.md)
under the [delivery plan](zk_delivery_plan.md).

## Registered programs on Taira

Use only public, synthetic inputs and disposable test keys. The exact BFV
profile leaks information and has no qualified security level. The exception
uses the [Taira chain ID](../crates/iroha_primitives/src/chain_id.rs)
`fc56984b-2be7-431d-840e-21514d1883f0` from State, including during snapshot
restoration. The account address prefix, request body and local configuration
cannot enable this on another chain.

1. Derive test material with [`taira_bfv_key_material`](../crates/iroha_crypto/src/ram_lfe/taira_bfv.rs),
   capacity 63, a fresh resolver secret of at least 32 bytes and
   `norito::encode_canonical(&program_id)` as associated data. Keep the secret,
   hidden program and resolver signing key in the runtime. For
   `bfv-affine-v1` use `bfv_affine_policy_commitment`. For
   `bfv-programmed-v1` bind the exact tape and relinearization key with
   `try_bfv_programmed_public_parameters_with_program` and
   `bfv_programmed_policy_commitment_with_program`. Both authorities use ML-DSA-87.
2. The owner registers the signed policy and activates it. The
   [Core handlers](../crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs)
   validate the backend, parameter frame and verification mode. Configure
   the matching resolver with an explicit positive receipt lifetime of at
   most 120000 ms.
3. The owner signs `POST /v1/ram-lfe/programs/{program_id}/execute` with the
   sole JSON field `input_ciphertext_hex`. Its uppercase hex encodes the
   canonical 64-slot Norito frame from `encrypt_taira_bfv_input`. The Rust
   client exposes `Client::execute_taira_bfv_program`. The
   [resolver](../crates/iroha_torii/src/identifier_resolution/taira_bfv.rs)
   returns a canonical ciphertext frame as `opaque_output` in uppercase hex.
   The signed receipt binds the genesis-derived network identity, published
   commitment, program ID, ciphertexts, parameters, evaluation key and lease.
   To verify the result, send the returned `receipt` object and the value of
   `opaque_output` as `output_hex` to `POST /v1/ram-lfe/receipts/verify`.
   The receipt cannot authorize an identifier claim.

### SoraCloud FHE on Taira

The [job test](../crates/iroha_core/src/smartcontracts/isi/soracloud_taira_fhe_tests.rs)
constructs a governed exact-lift policy, writes two ciphertexts, executes
`RunSoracloudFheJob` and checks the stored sum. Use
[`taira_public_test_keypair_v1` and `taira_public_test_ciphertext_v1`](../crates/iroha_crypto/src/fhe_bfv/taira.rs)
for these jobs. Every participant knows the opening key. Registered verifier
keys and [Taira STARK attachments](../crates/iroha_core_zk/src/stark/taira_fhe.rs)
bind the public statements. Validators also reconstruct the BFV relations
with that public key material. The same permissions, provenance, version,
resource, replay and audit checks apply. One-round encrypted-zero refresh
requires `taira_public_test_refresh_key_v1`, `TAIRA_PUBLIC_TEST_REFRESH_SEED_V1`
and a matching bootstrap-key statement. Validators replay the transcript and
check its zero opening. Full bootstrap still requires its independent refresh
and execution evidence. This path supplies no private witness proof,
production qualification or application privacy.

The Taira STARK transcript `iroha:taira:soracloud:bfv:public-opening:shared-paths:v1`
uses one canonical encoding for shared binary FRI paths. Each fold carries
the full left path, the right direction bits and only the first right sibling.
The right path shares the remaining siblings with the left path. The output
path is empty on the wire. At index `j` it is the next fold's left path for
even `j` and right path for odd `j`. The last output is the root. The verifier
bounds the geometry, reconstructs the paths from the last fold back to the
first and checks every opening. A refresh charges both key proofs to the
block byte budget and counts both verifications.

## Taira affine evaluation

`POST /v1/ram-lfe/taira/affine` accepts a canonical account signature over a
Norito JSON [request](../crates/iroha_torii_shared/src/ram_lfe.rs) of at most
256 bytes. The [handler](../crates/iroha_torii/src/ram_lfe_taira.rs) checks the
Taira chain UUID, I105 discriminant 369 and the exact genesis identity in
`network_id`. The `challenge` is **public** and contains 32 synthetic bytes as
64 lowercase hex digits. Use the [CLI command](../crates/iroha_cli/README.md)
with a registered account. A node admits one evaluation at a time, including
work still running after a disconnect.

For each call the [evaluator](../crates/iroha_crypto/src/ram_lfe/taira.rs)
generates fresh local keys, encrypts the packed input under the N32768 q6
RNS-BGV review profile, checks a ciphertext square with relinearization and
evaluates a one-query, 256-instruction affine tape on the original encryption.
It verifies the memory commitment, opened output and padding. For zero-based
index `i` in 0..31 the public result is
`((i + 1) * challenge[i] + 32 + i) mod 257`. The
[client](../crates/iroha/src/client/taira_affine.rs) checks all 32 scalars,
the challenge, network, profile identity, output level and Galois count.

The node handles encryption and opening itself. A matching response can also
be computed in clear and supplies no remote execution proof. The result has
`production_qualified = false`. This path creates no policy, claim, SoraCloud
job, or settlement receipt and accepts no application keys or ciphertexts.

## Current implementation and trust boundary

The retained diagnostic [crypto interpreter](../crates/iroha_crypto/src/ram_lfe.rs) validates the
secret-bound policy, hidden program, registered parameters and encrypted input,
then executes the branchless tape. The closed
[BFV profile](../crates/iroha_crypto/src/fhe_bfv.rs) bounds it to 64 encrypted input
slots, four registers, 32 state lanes, 256 instructions, 64 outputs and
multiplicative depth 16. It has no refresh, so it admits exactly the tapes of
the canonical `bounded.v1` class. It evaluates a tape instruction by
instruction; the canonical contract requires the
[normalizing lowering](#normalizing-lowering) instead. Its ring degree is 64,
plaintext modulus is 257 and ciphertext modulus is `257 * 2^48`.
The public backend tags are `bfv-affine-v1` and `bfv-programmed-v1`; they identify
the evaluator's semantics. Retired `sha3-256` tags are rejected. Exact hash and
initializer choices are specified by the compiled protocol and profile descriptor.

The exact-lift profile is insecure: reducing its public-key equation modulo 257
removes its plaintext-multiple noise. Signatures and execution proofs cannot
repair this encryption defect. Production evaluators and identifier paths
reject both BFV tags before private work. Signed Taira programs use separate
entry points. The HKDF PRF remains available. Remaining exported
low-level BFV utilities still require retirement or a secure replacement.

The separate authenticated-owner HKDF path evaluates the owner's normalized
cleartext input, returns opaque PRF material and binds the network, program,
private input nonce and original bounded opening lease. Phone claims additionally
require an independent pinned canonicality attestor. Core registration and
restored claims enforce the same signed HKDF policy contract. Restored policy
registries reject keys that contradict their embedded identifier or program identity,
including entries with no current claim. This path does not
provide encrypted-input execution or the canonical V1 execution and opening proofs.

The authenticated-owner path requires ML-DSA-87 for the resolver, output
opening authority and any phone canonicality attestor. The phone attestor
must be independent of both other authorities. Each signs the ASCII domain,
a single zero byte and the complete compact V1 bare Norito payload, in order.
The FIPS 204 context is empty. The domains are `iroha.ram_lfe.execution.v1`,
`iroha.ram_lfe.opening.v1`, `iroha.identifier.resolution.v1` and
`iroha.identifier.phone_retail_canonicality.v1`. The resolver signature
alone does not verify the opening, phone evidence, policy or expiry.

Provision independent resolver and nullifier keys from OS entropy. Import and
evaluation reject short (under 32 bytes) and all-zero keys. Length cannot
establish 256 bits of entropy. Use `RamLfeSecret::generate` for new material.
The 128-bit quantum target also depends on the complete construction.
The live identifier hashes, account authentication, network transport,
ledger and proof system have separate security assumptions. These changes
do not qualify that composition or establish quantum confidentiality.

Taira BFV execution produces ciphertext. On the owner HKDF path, the pinned
opening authority signs a separate opening over the opaque output hash.
Neither signature proves decryption. The experimental verifier checks a `RamLfeOpeningV1` with
decryption and PRF proofs outside ledger admission.

The [Core receipt helper](../crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs)
refuses proof mode before parsing any proof or key. The
[identifier consumer](../crates/iroha_core/src/smartcontracts/isi/identifier.rs)
uses the same proof-mode refusal, independently of policy registration and receipt preflight.
An otherwise valid replay-binding proof cannot establish program execution.
Policy validation also applies during
[state restoration](../crates/iroha_core/src/state/deserialize_core.rs).

What each path does today. Every row names symbols and the one file that
defines them. A test in `iroha_crypto` (`ram_lfe::specification_tests`) fails
when a named symbol leaves its file, when a call order stated here changes, or
when an SDK row no longer matches its file.

<!-- ram-lfe-current-paths -->
| Symbols | File | Current behaviour |
| --- | --- | --- |
| `taira_bfv_key_material`, `encrypt_taira_bfv_input`, `evaluate_taira_bfv_with_hidden_program` | `crates/iroha_crypto/src/ram_lfe/taira_bfv.rs` | Taira-only BFV inputs and encrypted outputs. |
| `taira_bfv_execution_metadata` | `crates/iroha_data_model/src/ram_lfe.rs` | Bind the registered BFV commitment to the serving genesis. |
| `RamLfeBackend::require_production_support` | `crates/iroha_crypto/src/ram_lfe.rs` | Refuses the two BFV backends with the insecure-profile error. Accepts the HKDF backend. |
| `require_supported_program_policy`, `issue_execution_receipt`, `issue_claim_receipt` | `crates/iroha_torii/src/identifier_resolution.rs` | Refuses both BFV backend fields before private runtime lookup or receipt signing. |
| `execute_owner_prf` | `crates/iroha_torii/src/identifier_resolution/owner_prf.rs` | Requires signed HKDF and the pinned resolver and opening keys before evaluating the authenticated owner's normalized input in cleartext. Clears the request input before handling the result. The output bytes are the opaque PRF digest. |
| `derive_owner_prf` | `crates/iroha_torii/src/identifier_resolution/owner_prf.rs` | Re-evaluates the exact owner input, checks the original bounded opening lease and signature, and authenticates an independent pinned phone attestor before deriving the identifier. |
| `owner_prf_opening` | `crates/iroha_torii/src/identifier_resolution/owner_prf.rs` | Checks the opening key and original lease before signing, then rechecks that same lease before delivery. |
| `PROOF_RELATION_UNAVAILABLE`, `validate_program_policy`, `validate_execution_receipt_at` | `crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs` | Proof-mode policies and receipts are refused before any proof or key is parsed. |
| `RamLfeVerificationMode::Signed` | `crates/iroha_crypto/src/ram_lfe.rs` | Signed BFV execution is confined to registered Taira test programs. |
| `RamLfeReceiptAttestation::Signed`, `RamLfeOutputOpening::verify_signature` | `crates/iroha_data_model/src/ram_lfe.rs` | Signed receipt types still exist. An opening is a signature by the policy's opening key. |
| `sign_attestation_payload`, `validate_output_opening` | `crates/iroha_torii/src/identifier_resolution.rs` | The Torii runtime signer and the signature check of an opening. |
| `PhoneRetailCanonicalityAttestationV1`, `phone_retail_attestor_public_key` | `crates/iroha_data_model/src/identifier.rs` | Phone canonicality is a signature by a pinned attestor. |
| `ToriiRamLfeExecuteRequest`, `executeRamLfeProgram` | `IrohaSwift/Sources/IrohaSwift/ToriiClient.swift` | Swift carries owner-input requests and the HTTP adapters for the routes. It has no input-encryption helper. |
| `RamLfeExecuteRequest::ownerInput` | `kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/client/RamLfeExecuteRequest.kt` | Kotlin carries owner-input requests, and its HTTP client has the adapters for the routes. It has no input-encryption helper. |
| `RamLfeEncryptionUnavailableError`, `encryptIdentifierInputForPolicy` | `javascript/iroha_js/src/toriiClient.js` | The JavaScript input-encryption helper throws before it reads its arguments. |
| `encode_identifier_resolution_receipt_payload`, `verify_identifier_resolution_receipt` | `python/iroha_torii_client/identifier_receipts.py` | Python checks signed receipt encoding and signatures. Its native statement helper checks V1 request bindings and returns commitments only. It has no input-encryption helper. |
| `ToriiRamLfeOutputOpening`, `ToriiIdentifierResolveRequest` | `csharp/src/Hyperledger.Iroha.Sdk/Torii/IdentifierResolveRequest.cs` | The C# request model sends an encrypted envelope that the owner route rejects. It has no input-encryption helper. |

Production qualification still requires secure encryption and a complete
execution relation. The public Taira tests cannot establish either property.
The table lists the paths this contract replaces. The complete machine-readable
consumer inventory, with every importer and every SDK file, is the
[ownership inventory](fhe_ownership_inventory.json) of the delivery plan's task
C.1. Its own checker, `scripts/check_fhe_ownership_map.py`, compares it with
the source.

The experimental affine relation uses the extended FAEST-256s VOLE
backend. No proof engine is selected for production. The BFV full-bootstrap
verifier requires full execution material and its public-padding-only verifier
rejects. Arithmetic correctness alone cannot establish encryption security
or circuit privacy.

## Canonical V1 contract

This section is normative for RAM-LFE roles, leakage, program classes, plaintext
semantics, the normalizing lowering with its fixed public schedule,
commitments and the cleartext reference. Code:
[`iroha_crypto::ram_lfe`](../crates/iroha_crypto/src/ram_lfe.rs) modules
`class`, `canonical`, `reference` and `normal_form`, and
[`iroha_data_model::ram_lfe`](../crates/iroha_data_model/src/ram_lfe.rs).
The sections after it describe the superseded diagnostic backend and the work
that remains.

### Roles and collusion

| Role | Holds | Never holds |
| --- | --- | --- |
| Program owner and evaluator | Hidden tape, program key, public evaluation keys. Registers the policy, computes on ciphertexts and proves execution. | Plaintext input, decryption capability, PRF secret. |
| Encryption-key owner | Generates the encryption key pair for one profile and publishes the encryption and evaluation keys. | Hidden tape, program key. |
| Authorized opener | Decryption capability (one authority, or a threshold committee) and the identifier PRF secret. Proves decryption and PRF derivation for one receipt. | Hidden tape, program key. |
| Client | Plaintext input and encryption coins. Proves its ciphertext is well formed. | Hidden tape, program key, any secret key. |
| Validators | Committed policy, receipts, openings and proofs. | Any secret. |

The program owner and the evaluator are one trust domain: the evaluator cannot
compute without the tape and the program key. With a single opening authority,
the encryption-key owner and the opener are one party. A threshold committee
splits that party; it does not remove it.

Collusion assumptions, stated without a guarantee where none exists:

- **Evaluator alone.** Sees ciphertexts and learns no input beyond what the
  encryption profile leaks. It knows the function, so nothing hides the function
  from it. It cannot make validators accept a result for another function,
  policy, input or beneficiary once the execution relation exists. It can
  encrypt candidate inputs itself and ask for their openings through accounts
  it controls. That online enumeration is bounded by the
  [query limit](#query-limit): at most `per_beneficiary` identifiers for one
  account and at most `total` over all its accounts.
- **Opener alone.** Whoever can decrypt outputs can decrypt inputs: input
  confidentiality against the opener does not exist with a single authority, and
  with a committee it holds only below the threshold. A single opening
  authority can decrypt every ciphertext it obtains, whether or not an opening
  was authorized, so against it the count that matters is accepted executions,
  not accepted openings. With the inputs it can decrypt, the opener holds input
  and output pairs of the function. It must learn nothing else about the
  function; that needs circuit-private evaluation, which ordinary homomorphic
  evaluation does not give.
- **Evaluator and opener together.** No confidentiality remains: they recover
  every input, hold the function and can enumerate identifiers offline. The
  contract gives no guarantee against this coalition.
- **Clients, alone or together.** They choose inputs adaptively and receive
  opened outputs. This is oracle access to the function, bounded by the query
  limit and the leakage contract below. A client may pass an opened result on;
  authorization decides who receives it, not who learns it afterwards.
- **Validators, alone or with any other role.** They add only public data to
  what that role already holds.

The identifier PRF secret stays with the opener. An evaluator that knows the
function still cannot map candidate low-entropy inputs to identifiers offline,
and an opener that holds the PRF secret does not know the function.

Five guarantees are separate, and evidence for one establishes none of the
others:

| Guarantee | Established by |
| --- | --- |
| Input confidentiality | The encryption profile and the client's well-formedness proof. |
| Hidden-function privacy | The blinded function commitment and circuit-private evaluation. |
| Proof zero knowledge | The execution relation's proof system. |
| Output authorization | The [query limit](#query-limit) the function identity commits, and the fixed rule that only a receipt's beneficiary may request its opening. |
| Authenticated opening | The decryption and PRF proofs for one receipt. |

### Leakage contract

Public to everyone: the policy record (class, plaintext-semantics digest, the
two hiding function commitments, the query limit, profile, key commitments,
relation identity); for each execution the network, program, beneficiary,
associated-data digest, initialized-memory commitment, both ciphertext
commitments, expiry and replay scope and nonce; for each opening the receipt
commitment, a hiding output commitment and the two key commitments; submission
order and time.

Never public: the tape, its instruction count, opcodes, indexes and immediates,
the output count, the program key, the state lanes, the plaintext input, the
plaintext output and every refresh point. The
[normal form](#normalizing-lowering) of the tape is as private as the tape: its
gates, their kinds, number and order, and every coefficient. Evaluation and
proof shapes follow one [fixed public schedule](#fixed-public-schedule) for
each class profile, padded to the class maximum; a private count never selects
a smaller one.

No commitment confirms a guess. The function, initializer and
initialized-memory commitments each take the program key or a blinding derived
from it, and the output commitment takes a fresh opener blinding. A party that
learns candidate lanes from an opened output cannot test them against the
initialized-memory commitment, because it cannot derive the blinding.

What stays linkable, by construction:

- A function identity is one value wherever it is registered. Two policies, two
  programs and every encryption-key rotation that name the same class, tape,
  program key and query limit show the same function identity. This is the
  identity the query limit counts.
- Reusing one program key for two different functions is not visible: the
  function commitment and the initializer commitment each differ for every
  class and tape.
- Two function identities with the same class, tape and program key and
  different query limits show the same function commitment and the same
  initializer commitment; only the function identity differs.
- Two policies that commit the same key, profile or relation bytes show the
  same commitment for it.
- Executions with the same associated data show the same associated-data
  digest and have the same state lanes. Their initialized-memory commitments
  differ, because each is blinded for its own execution context (network,
  program, replay scope and nonce), so the commitment adds no link.
- The same ciphertext bytes give the same ciphertext commitment.

Output leakage: one accepted execution discloses at most 64 scalars of F257,
which is less than 513 bits (`2^512 < 257^64 < 2^513`,
`RAM_LFE_V1_OUTPUT_LEAKAGE_BITS`), to the opener and to the beneficiary that
receives the opened result. Nothing else about the input, the function or the
state lanes may reach them.

What they receive is the 64 output slots an
[opening commits](#commitments): the ordered output followed by zeros. The
number of outputs the tape emitted is known to the program owner, who holds
the tape, and an opening conveys it to nobody else. From the 64 scalars the
opener and the beneficiary can infer only that this number reaches at least
the last nonzero slot; a trailing zero the tape emitted is indistinguishable
from padding. Validators and everyone else see the hiding output commitment
and no scalar.

Oracle leakage: a function identity accepts at most `total` executions on one
network over its whole life, so accepted executions disclose at most
`513 * total` bits about it (`RamLfeQueryLimitV1::output_leakage_bound_bits`).
The bound is a count of output bits. It is not a statement that a function with
a smaller budget stays secret:

- 65 suitably chosen valid queries recover the complete input-to-output map of
  an `affine.v1` function for one associated-data value: the empty input, 63
  zero bytes and the 63 unit byte strings of length 63 span every admitted
  input. They do not recover the tape, the program key, or the intercept of
  another associated-data value. The linear part is the same for every
  associated-data value, so each further value costs one more query. A test
  performs exactly this recovery against the cleartext reference.
- A simpler function leaks faster. One opened output of a function that adds a
  state lane to each input slot discloses every lane for that associated data.
- A policy whose function must stay hidden from its clients therefore commits a
  `total` below what its function needs to be determined, and an `affine.v1`
  policy with `total` of 65 or more does not hide its input-to-output map from
  its clients.

Outside the bound, with no guarantee inherited from it:

- A ciphertext that never became an accepted receipt. A single opening
  authority can decrypt it, and an evaluator can produce it, off the protocol.
- Another function identity. A new identity has a new budget and new state
  lanes, but it does not erase what earlier queries disclosed: two identities
  with related tapes share their linear coefficients. The contract makes no
  secrecy claim across independently budgeted identities or across networks.

A client can submit a ciphertext whose plaintext is outside the admitted input.
`SelectEqZero` is the zero test only on canonical scalars, so such an input can
extract function information beyond the bound. Every input ciphertext therefore
needs a well-formedness proof bound to the same input commitment as the
receipt. A zero-knowledge proof of execution hides nothing that the ciphertexts,
the opened output, the access pattern or timing already disclose.

### Query limit

`RamLfeQueryLimitV1` is a field of the function identity, so one function
identity has exactly one limit and the policy and receipt commitments bind it.
Another limit is another function identity with other state lanes.

| Field | Counts | Charged when |
| --- | --- | --- |
| `total` (u64, nonzero) | Accepted receipts of the function identity. | A receipt is accepted. |
| `per_beneficiary` (u32, nonzero, at most `total`) | Accepted openings for one beneficiary account. | An opening of a receipt of that beneficiary is accepted. |

- **Counted unit.** One accepted receipt is one query. A receipt is opened at
  most once, so openings never exceed receipts and no separate total of
  openings exists.
- **Scope.** One function identity on one authoritative network. Counts
  aggregate across every program registration and policy that names the
  identity, every encryption-key rotation, every associated-data value and both
  replay scopes. Nothing resets a count.
- **Lifetime and atomicity.** Counts are lifetime counts in committed State. A
  charge is applied in the same atomic transition that accepts the receipt or
  the opening; a rejected transaction charges nothing.
  `RamLfeQueryLimitV1::charge_receipt` and `charge_opening` are the counting
  rule: each takes the persisted count and returns the next count or the
  exhausted error.
- **Who may request an opening.** Only the receipt's beneficiary, as the
  authenticated authority of the requesting transaction
  (`RamLfeReceiptV1::verify_opening_requester`). An account named by the prover
  or by the opener is not sufficient. The opened result is delivered to that
  beneficiary only. This is a fixed rule of V1, not a policy field.
- **Tightening.** A consumer may refuse a query the limit admits, for example
  by a rate over time. It never admits one the limit refuses.

`per_beneficiary` bounds what one account derives. It does not bound a party
that controls many accounts; only `total` does. An honest opener, and each
member of a threshold committee, contributes to an opening only after
validators accepted the request. The contract cannot stop a single opening
authority from decrypting on its own.

### Exact plaintext semantics

The machine has four registers and 32 state lanes over F257. Registers start at
zero. **State lanes initialize within each execution** from the program key, the
function identity and the associated data. `StoreState` lasts until the tape
ends. No value of one execution is an input of another. Persistent
cross-request mutable state needs its own authenticated prior-state and
next-state order and is outside this contract.

Input is a byte string of at most 63 bytes: slot 0 is the length, slots
`1..=length` are the bytes and every other slot is zero. An output is a scalar
in `0..=256`, never truncated to a byte, and is a snapshot taken when its
`Output` executes.

The descriptor below is the contract. Its digest is the `plaintext_semantics`
field of every function identity. Tests compare these exact bytes with
`RAM_LFE_V1_PLAINTEXT_SEMANTICS_DESCRIPTOR`, rebuild every line except the
opcode lines from the compiled constants, and evaluate each opcode line itself:
its parameter order against the tape codec, its meaning against the cleartext
reference and its rank rule against the class accounting.

<!-- ram-lfe-v1-plaintext-semantics -->
```text
iroha.ram_lfe.plaintext_semantics.v1
field=F257;scalar=0..256;arithmetic=mod257
registers=4;register-init=0;state-lanes=32;state-init=per-execution;state-persistence=none
input-slots=64;input=slot0:length(0..63),slots1..length:byte(0..255),rest:0
instructions=1..256;outputs=1..64;output=ordered-scalar(0..256)-snapshot;immediate=0..256
tape=48-bytes-per-instruction;words=6*u64le;unused-words=0
opcode=0:LoadInput(dst,slot):dst=input[slot];rank=0
opcode=1:LoadState(dst,lane):dst=state[lane];rank=state[lane]
opcode=2:StoreState(lane,src):state[lane]=src;rank=src
opcode=3:LoadConst(dst,imm):dst=imm;rank=0
opcode=4:Add(dst,lhs,rhs):dst=lhs+rhs;rank=max(lhs,rhs)
opcode=5:AddPlain(dst,src,imm):dst=src+imm;rank=src
opcode=6:SubPlain(dst,src,imm):dst=src-imm;rank=src
opcode=7:MulPlain(dst,src,imm):dst=src*imm;rank=src
opcode=8:Mul(dst,lhs,rhs):dst=lhs*rhs;rank=max(lhs,rhs)+1
opcode=9:SelectEqZero(dst,cond,zero,nonzero):dst=nonzero+(1-cond^256)*(zero-nonzero);rank=max(cond+10,zero+1,nonzero+1)
opcode=10:Output(src):append(src);rank=src
class=affine.v1;opcodes=0,1,2,3,4,5,6,7,10;max-rank=0;max-refreshes=0
class=bounded.v1;opcodes=0,1,2,3,4,5,6,7,8,9,10;max-rank=16;max-refreshes=0
class=refresh.v1;opcodes=0,1,2,3,4,5,6,7,8,9,10;max-rank=16;max-refreshes=64
refresh=plaintext-identity;schedule=lazy;trigger=result-rank>max-rank;targets=distinct-nonzero-rank-operand-registers;order=operand;effect=rank:=0,in-place
initializer=blake3-derive-key-xof;context=iroha.ram_lfe.v1.initial_state;frame=iroha_crypto::ram_lfe::RamLfeInitializationInputV1;fields=function_identity,associated_data_hash,program_key;stream-bytes=1024;lane=32-bytes-unsigned-big-endian-mod257;lane-order=ascending
associated-data=0..512-bytes
```

### Program classes

All three classes are mandatory. A class restricts which tapes a policy may
commit to. It never changes what an admitted instruction computes.

| Class | Instructions | Rank limit | Refreshes |
| --- | --- | ---: | ---: |
| `affine.v1` | `LoadInput`, `LoadState`, `StoreState`, `LoadConst`, `Add`, `AddPlain`, `SubPlain`, `MulPlain`, `Output`. No ciphertext multiplication. | 0 | 0 |
| `bounded.v1` | All eleven, including `Mul` and the complete `SelectEqZero`. | 16 | 0 |
| `refresh.v1` | All eleven, with refresh between rank-bounded segments. | 16 between refreshes | at most 64 |

Rank is the canonical dependency weight of ciphertext multiplications, by the
rule of each opcode in the descriptor. `SelectEqZero` retains weight ten for a
condition and one for each branch: eight condition squares, the canonical unit
product and selection product. In the Refresh runtime, closed zero-future and
embedded-one invariants make the unit product redundant, leaving nine physical
steps. This optimization changes no rank, class membership or descriptor hash.
Rank passes through registers and through state lanes. **Rank is not a noise
budget.** Additions and plaintext multiplications consume noise at constant
rank; the leveled noise and work plan belongs to the encryption profile.
[Logical rank and physical noise](#logical-rank-and-physical-noise) states what
rank does and does not bound.

`refresh.v1` keeps the eleven instructions; there is no refresh opcode. Refresh
is the identity on plaintext. Its schedule is a function of the tape: when the
result of a `Mul` or `SelectEqZero` would exceed the rank limit, each distinct
operand register with nonzero rank is refreshed in place, in operand order,
before the instruction executes, and the result rank is recomputed. A register
that appears twice is refreshed once, and a destination that aliases an operand
receives the recomputed rank. The schedule is private with the tape and is not
chosen by the evaluator; the execution relation must constrain it inside the
padded shape. It is logical accounting: it decides membership and places the
refresh gates of the normal form, and it is never the physical refresh
schedule, which the [fixed public schedule](#fixed-public-schedule) fixes for
the class profile. Adding an encryption of zero is not a refresh.

The declared class is part of the function identity. The same tape and key under
two classes are two functions, so a proof for one class cannot serve another.
The tape owner `HiddenRamFheProgram` admits every structurally valid tape;
`RamLfeClassV1::membership` decides the class and returns the private rank,
multiplication and refresh accounting. Its errors name hidden instruction
positions and belong to the program owner, never to a public refusal.

Candidate shape, recorded before any measurement: 64 input slots, 64 outputs,
four registers, 32 state lanes, 256 instructions, rank 16, 64 refreshes. Any
measurement names this shape. A changed bound changes the descriptor and every
function identity, and the affected measurements are repeated.

### Logical rank and physical noise

**Logical rank bounds ciphertext multiplication depth, not physical noise.**
The rank rules of the descriptor count the dependency depth of ciphertext
multiplications and nothing else. Rank does not count:

- **Plaintext operations.** `Add`, `AddPlain`, `SubPlain` and `MulPlain` leave
  rank unchanged and each grows the noise of a ciphertext. One multiplication
  by a hidden constant multiplies a worst-case noise bound by up to
  `(257 - 1) / 2 = 128`, seven bits, at constant rank, and every class admits
  a run of 254 of them on one loaded input at rank 0.
- **The number of ciphertext multiplications.** Rank 16 does not mean at most
  sixteen multiplication operations. A `bounded.v1` tape of 255 independent
  `SelectEqZero` instructions has rank 10 and 2,550 ciphertext
  multiplications; one of 255 independent `Mul` instructions has rank 1.
- **Everything else an encrypted evaluation does**: key switches, modulus
  switches, masks, broadcasts, output zeroing, sanitization and refresh.

Rank therefore decides class membership. It decides no level, no modulus chain
and no failure probability, and the limit 16 is a recorded candidate, not a
property of any encryption profile.

**Instruction-by-instruction evaluation of the existing candidates does not
hold the maximum shape.** The
[RNS-BGV cost model](ram_lfe_encryption_replacement.md#rns-bgv-starting-candidate)
of delivery-plan task C.3 lowers every tape instruction onto the scheme by
itself, with a lazy level policy and exact worst-case bounds, and plans nine
tape families of the [candidate shape](#program-classes) on its three starting
candidates. No candidate holds every family planned for it:

<!-- ram-lfe-maximum-shape-need -->
| Class | Candidate | Main primes in the candidate | Main primes every planned family would need |
| --- | --- | ---: | ---: |
| `affine.v1` | `bgv.f257.n14.q6x50.p2x60` | 6 | 38 |
| `bounded.v1` | `bgv.f257.n16.q22x50.p2x60` | 22 | 52 |
| `refresh.v1` | `bgv.f257.n16.q32x50.p2x60` | 32 | 52 |

The families each candidate refuses, with the instruction at which the plan
runs out of modulus. Every one of them is a member of the candidate's class,
and each contains a long run of constant multiplications:

<!-- ram-lfe-maximum-shape-counterexamples -->
| Candidate | Family | Logical rank | Refused at instruction | Main primes the family needs |
| --- | --- | ---: | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` | `affine.scale_chain` | 0 | 36 | 38 |
| `bgv.f257.n14.q6x50.p2x60` | `affine.scale_then_outputs` | 0 | 36 | 29 |
| `bgv.f257.n16.q22x50.p2x60` | `affine.scale_chain` | 0 | 147 | 38 |
| `bgv.f257.n16.q22x50.p2x60` | `affine.scale_then_outputs` | 0 | 147 | 29 |
| `bgv.f257.n16.q22x50.p2x60` | `bounded.scaled_rank_chain` | 16 | 147 | 52 |
| `bgv.f257.n16.q32x50.p2x60` | `affine.scale_chain` | 0 | 217 | 38 |
| `bgv.f257.n16.q32x50.p2x60` | `bounded.scaled_rank_chain` | 16 | 217 | 52 |

`affine.scale_chain` is one input load, 254 sequential constant
multiplications and one output; `affine.scale_then_outputs` is 191 of them and
64 outputs; `bounded.scaled_rank_chain` is 238 of them below sixteen squarings.
The longest run of constant multiplications each candidate holds beside 64
outputs, after a chain of the given rank, against the longest run the class
admits there:

<!-- ram-lfe-plaintext-run-limits -->
| Candidate | After rank 0 | After rank 10 | After rank 16 |
| --- | ---: | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` | 30 of 191 | not admitted | not admitted |
| `bgv.f257.n16.q22x50.p2x60` | 142 of 191 | 70 of 181 | 28 of 175 |
| `bgv.f257.n16.q32x50.p2x60` | 191 of 191 | 140 of 181 | 98 of 175 |

A test compares the three tables with the recorded
[cost summary](fhe_bgv_cost_summary.json); a change of the summary changes
them in the same change. The numbers are worst-case plans of
a costing harness. They are counterexamples, not a qualification. The
candidates are unqualified. What is estimated about their security, and what
is not, is recorded with the
[candidates](ram_lfe_encryption_replacement.md#rns-bgv-starting-candidate);
meeting a security target and holding a class are separate conditions, and no
estimate repairs the class fit.

The contract does not answer this by enlarging a modulus chain, and it adds no
plaintext-depth limit to a class: the admitted tapes, the class rules, the
descriptor and every function identity stay as they are. It answers it by the
lowering below.

### Normalizing lowering

A V1 tape is never evaluated on ciphertexts instruction by instruction. It is
evaluated through its **normal form**, by a **normalizing lowering** that is
proved to preserve the cleartext reference. The lowering is mandatory for all
three classes.

It changes no canonical type. The function identity commits the tape, the
class is decided on the tape by `RamLfeClassV1::membership`, and the
plaintext-semantics descriptor is the one above. A normal form has no
canonical encoding and enters no commitment.

**Normal form.** An execution has these columns:

| Columns | Value |
| --- | --- |
| 0 | The constant one. |
| 1 to 64 | The 64 input slots. |
| 65 to 96 | The 32 lanes the execution was initialized with. |
| 97 + g | The result of gate g, in gate order. |

An **affine form** is one coefficient of F257 for each column, reduced to
`0..=256`. Its value is the sum of coefficient times column value modulo 257.
A **gate** takes affine forms over the columns before it and adds one column:

<!-- ram-lfe-v1-normal-gates -->
| Gate | Operand forms | Result | Ciphertext multiplications |
| --- | --- | --- | ---: |
| `Mul` | lhs, rhs | `lhs * rhs` | 1 |
| `SelectEqZero` | cond, zero, nonzero | `nonzero + (1 - cond^256) * (zero - nonzero)`, the expansion of the descriptor | 10 |
| `Refresh` | operand | The operand. It is the identity on plaintext. | 0 |

An **output** is an affine form. A normal form is its gates in order and its
1 to 64 outputs in order.

**Normalization** is a deterministic function of the tape and its class
accounting. Each register and each lane holds an affine form: a register
starts as the zero form and lane `l` as column `65 + l`. The instructions are
taken in tape order, each by the role of its opcode:

<!-- ram-lfe-v1-normal-roles -->
| Opcode | Role | Effect on the forms |
| --- | --- | --- |
| `LoadInput` | folded | The destination becomes the column of the input slot. |
| `LoadState` | folded | The destination becomes the form the lane holds. |
| `StoreState` | folded | The lane becomes the form the source holds. |
| `LoadConst` | folded | The destination becomes the constant form of the immediate. |
| `Add` | folded | The destination becomes the sum of the two forms, column by column. |
| `AddPlain` | folded | The destination becomes the source form with the immediate added to its constant coefficient. |
| `SubPlain` | folded | The destination becomes the source form with the immediate subtracted from its constant coefficient. |
| `MulPlain` | folded | The destination becomes the source form with every coefficient multiplied by the immediate. |
| `Mul` | boundary | One `Mul` gate over the forms of both sources. The destination becomes the gate's column. |
| `SelectEqZero` | boundary | One `SelectEqZero` gate over the forms of the three sources. The destination becomes the gate's column. |
| `Output` | snapshot | The form the source holds is appended to the outputs. |

A **folded** instruction leaves no operation of its own: a run of any number
of them between two boundaries becomes the coefficients of the forms that read
it. Every coefficient is computed exactly in F257 and is reduced before any
encrypted evaluation, which multiplies by its centered representative of
magnitude at most 128.

The lowering must preserve:

- **State updates.** `StoreState` and `LoadState` are resolved in tape order.
  A lane holds the form that was stored, not what the source register became
  afterwards, and a later store replaces an earlier one. The forms refer only
  to the columns of this execution, so nothing reaches another execution.
- **Output snapshots.** An output is the form its register held when its
  `Output` executed. A later write to the register does not change it. The
  outputs keep their order and their count.
- **Aliasing.** Every source is read before the destination is written, as in
  the reference. A destination may be any of its sources and a source may be
  named more than once.
- **Nonlinear boundaries.** Every `Mul` and every `SelectEqZero` stays exactly
  one gate, in tape order, with the formula of the descriptor. No gate is
  merged, split, reordered, replaced by a cheaper one or removed. That holds
  for a gate whose operands are constants, for one whose operands folded to
  zero and for one whose result nothing reads.
- **Refresh points.** For `refresh.v1`, every point of the canonical schedule
  is one `Refresh` gate over the form of the scheduled register, placed
  immediately before the instruction that required it. The register then holds
  the gate's column. Another register or lane that holds the same form is not
  refreshed.

What the lowering removes is what need not survive: the instruction count,
which folded opcodes a run used, which registers and lanes carried a value,
and the number, length and placement of plaintext runs. Plaintext runs that
give the same forms leave no trace: two tapes whose gates have the same kinds
and the same operand forms, in order, and whose output forms are equal have
one normal form, whatever instructions produced those forms.

**A normal form is not canonical for the function a tape computes.** Two tapes
that compute one function can have different normal forms:

- A scaling moved across a gate stays in the coefficients.
  `LoadInput(0,1); Mul(1,0,0); Output(1)` and
  `LoadInput(0,1); MulPlain(0,0,2); Mul(1,0,0); MulPlain(1,1,193); Output(1)`
  both output the square of input slot 1, because `2 * 2 * 193` is 1 modulo
  257. The operand forms of the first carry the coefficient 1 and its output
  form the coefficient 1; those of the second carry 2 and 193.
- A nonzero scaling of a `SelectEqZero` condition selects the same branch and
  stays in the condition form.
- A gate nothing reads and a gate over constants stay gates.

Nothing may therefore rest on equal functions having equal normal forms. What
an evaluated ciphertext discloses about the coefficients is bounded by the
sanitization of `NL-L7` and by nothing in the lowering.

**Depth.** The multiplication depth of a column is zero for the constant, an
input slot, a lane and a `Refresh` gate. The depth of a form is the highest
depth of a column with a nonzero coefficient. A `Mul` gate has the higher
depth of its two forms plus one; a `SelectEqZero` gate has the highest of the
condition plus ten and each branch plus one. The depth of a normal form is at
most the logical rank of its tape, and can be lower when a coefficient folds
to zero. The class is decided on the tape and never on the normal form: a tape
outside its class is refused even when its normal form would be shallower.

**Shape.** The largest normal form of a class is a function of the class
alone. Every member tape normalizes within it, and every bound is reached by a
member tape.

<!-- ram-lfe-v1-normal-shape -->
| Class | `Mul` and `SelectEqZero` gates | `Refresh` gates | Outputs | Columns | Depth | Ciphertext multiplications |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `affine.v1` | 0 | 0 | 64 | 97 | 0 | 0 |
| `bounded.v1` | 255 | 0 | 64 | 352 | 16 | 2,550 |
| `refresh.v1` | 255 | 64 | 64 | 416 | 16 | 2,550 |

The depth of `refresh.v1` is the depth between two refreshes. The last column
counts every gate as a `SelectEqZero`, which is what hiding a gate's kind
costs when gates are evaluated one by one.

**The bounds are reached together, except the outputs.** One member tape of
255 `SelectEqZero` instructions and one output reaches every other bound of
its class at once: for `refresh.v1` 255 nonlinear gates, 64 refreshes, 416
columns, depth 16 and 2,550 ciphertext multiplications, and for `bounded.v1`
255 nonlinear gates, 352 columns, depth 16 and 2,550 ciphertext
multiplications. Only the output bound and the gate bound exclude each other,
because an output and a nonlinear gate are one instruction each and a tape has
at most 256: a tape with 64 outputs has at most 192 nonlinear gates, and it
still reaches the refresh and depth bounds. The fixed public schedule provides
every gate, refresh and output slot whatever the tape uses, so the noise and
the work to derive are those of all bounds of a row together.

**What this does for noise, and what it does not.** In a normal form a value
passes through one coefficient on its way from a column to the next gate or to
an output, however long the plaintext run of the tape was. A form has at most
416 terms of centered magnitude at most 128. The worst-case noise of a
normalized evaluation is therefore a function of the class shape and the
profile, not of the plaintext instructions of a tape. The affine arithmetic
plan now derives that function from the existing exact BGV transfers, including
all padded rows, key switches and output masks. It excludes the still-missing
circuit-privacy sanitizer. The cost summary retains its historical projection
of the affine candidate at 3 main primes; it is not a fresh measured
maximum-shape resource result. Folding does not
make the existing candidates adequate: task C.3 derives and measures the
worst-case noise and work of the complete padded construction, including key
switches, masking and sanitization.

The evaluator holds the program key, so it knows the lanes of an execution in
cleartext. It may fold the constant column and the lane columns of a form into
one constant for that execution. The lanes change with the associated data;
the normal form does not.

`ram_lfe_reference_normalize_v1` is the plaintext definition of this section
(see [cleartext reference](#cleartext-reference)). It is a cleartext oracle.
An affine encrypted normal-form algorithm exists; complete qualified normalization remains open.

### Fixed public schedule

The encrypted evaluation of a normal form follows **one fixed public schedule
for each class profile**: each pair of a class and an encryption profile that
a policy can name. The policy's `profile` and `relation` commit it; a prover
or an evaluator chooses none of it.

- **A function of the public profile only.** The schedule fixes the level of
  every ciphertext at every step, every ciphertext size, the evaluation keys
  it requires and their sizes, the number, kind and position of every key
  switch, modulus switch, ciphertext multiplication, mask and broadcast, the
  refresh slots, the sequence of operations and of memory and key accesses,
  the shape and size of the proof and the size of every message.
- **Padded to the class maximum.** The schedule provides for the largest
  normal form of the class in the table above. A tape with fewer gates,
  outputs or refreshes, with shorter forms or with zero coefficients runs the
  same schedule. No hidden count selects a shorter schedule, a lower level, a
  smaller ciphertext, a skipped operation or an early exit.
- **Multiplications are concealed.** The number and the placement of the
  ciphertext multiplications of a tape are hidden by the padding, and so is
  the kind of every gate. Rank 16 does not mean at most sixteen multiplication
  operations: the schedule of `bounded.v1` covers 255 nonlinear gates at
  depth 16.
- **Dummy work and hidden routing preserve semantics.** Padding is dummy work
  (a gate slot no gate of the tape uses, an output slot beyond the output
  count, a refresh slot without a logical refresh) and hidden routing (which
  column feeds which slot). Neither changes a column or an output of the
  normal form, and the unused output slots are zero. Their noise and their
  work are inside the bound: the worst-case noise bound and the work, memory
  and proof budgets are those of the complete padded schedule, with every key
  switch, mask, dummy operation and sanitization step, and never those of one
  tape.
- **No visible failure.** Because the bound is that of the padded schedule,
  every member tape and every well-formed input evaluates within it. An
  evaluation never fails, is refused, is retried or takes another path because
  of the tape.
- **The private refresh accounting stays private.** The lazy schedule of the
  class accounting (`RamLfeClassReportV1::refresh_points`) is a function of the
  hidden tape. It decides membership and gives the `Refresh` gates of the
  normal form. It must not become an observable physical schedule: the
  physical refresh slots, their number and their positions are fixed by the
  profile, the logical refreshes are routed into them privately, and an unused
  slot performs a dummy refresh.
- **A fixed schedule alone does not establish circuit privacy.** It hides
  what the shape of the computation would disclose. It does not hide what the
  evaluated ciphertext carries: its noise depends on the hidden coefficients
  and on the values routed through it even when every level and size is
  fixed. Hidden-function privacy against the opener needs the circuit-private
  evaluation and sanitization of task R.11, established for the normalized
  evaluation under this schedule.

No class profile is qualified or selected
([open question 2](#open-construction-questions)). The `bgv_affine` module of
`iroha_crypto::ram_lfe` supplies the affine arithmetic candidate: owner-side
preparation splits each of the 64 padded affine output forms into encrypted
input coefficients and a plaintext offset. The packed routing plan uses only the
first 64 slots in the shared BSGS/Horner map. The evaluator knows the 32 initial
lanes and computes each output's offset as its constant plus its lane dot
product modulo 257. It adds all 64 offsets in one packed plaintext operation.
The public map and the offset both have zero upper rows. Unused encrypted input
slots cannot affect memory or output. Every request reads all 64 offset rows
and all 32 lanes, including private zero coefficients.

The public F257 precision selects a two-byte width for all 4,096 retained
map coefficients. The offset owner retains 2,112 u16 coefficients. Together
they use 12,416 bytes. Preparation fills the map through its clearing row of
129 u32 values. The public 64-by-64 support
excludes group diagonals 129 and 255. The tested 8-baby/16-giant split uses
22 Galois applications and 126 plaintext products. For routing input bound V,
key-switch bound K at the routing level, and vector l1 bound L, the output
bound is `L * (126 * V + 192 * K) + 15 * K + 256`. The last 256 covers the
routing bias and the per-request offset. The plan derives all intermediate
bounds from the public layout.

The local `RamLfeBgvAffineFunctionV1` preparation verifies the committed
identity against its program key and tape once. For each request it checks
the input and evaluation keys against the plan, derives the initial memory
from the function identity and associated data, and returns the ciphertext
and the execution-context-bound commitment to those lanes. The
[experimental proof plan](#private-affine-projections) uses 64 public
broadcasts instead of the BSGS/Horner split. Its verifier checks the memory
commitment inside every column proof.

The local client uses `RamLfeBgvAffinePlanV1::encrypt` to check the policy,
profile and public key before packing the admitted input into 64 slots and
zeroing the other 64 slots. It encrypts with fresh OS entropy and switches
to the plan's source level. Only that constructor can supply the input to
the policy-bound evaluator. An input under another policy is rejected.

For local receipt construction, `RamLfeBgvAffineFunctionV1::bind_policy`
compares the prepared function with the registered function, checks the plan
against the profile, and binds the profile's `BgvParameters::canonical_bytes`
and both public key encodings (`PublicKey::to_bytes` and
`EvaluationKeys::to_bytes`) to the policy. The resulting evaluator borrows
the profile and evaluation keys across requests. Each evaluation commits
the input and returned output using `Ciphertext::to_bytes`. These checks
require trusted local inputs. They establish neither key well-formedness
nor circuit privacy, and do not enable remote proof admission.

Public affine and nonlinear plan constructors compare the complete parameters
with `BgvCandidate::review_parameters` for the requested class before planning.
The local review rings use F257 with N32768/q6 for affine, N65536/q22 for
bounded and N131072/q32 for refresh. Matching a ring supplies neither
production admission nor a working bootstrap schedule. The bounded noise and
refresh precision requirements still apply. Smaller and experimental rings
are arithmetic controls in private tests.

The default plan accepts the original fresh top-level input. At plan creation
it selects the lowest level that admits the complete padded arithmetic, and at
execution it switches the actual ciphertext before routing. An explicit
source-level plan accepts the precise shape derived by switching a fresh
ciphertext to that level. This is a public arithmetic choice for the profile.
All tapes share it. The input checks cover the planned shape and required
Galois key kinds and profiles. The [client proof](#private-affine-input)
applies to the fresh input of the separate proof schedule. The packed
routing plan still requires independent input and key validation.
Routing retains its public scratch budget
of up to 15 cached/temporary ciphertext residue buffers beyond its output.
This routing plan supplies no circuit-privacy sanitizer, execution or input
proof, security approval or complete resource qualification. The explicit
`bgv_affine_maximum_tests` exercise two 256-instruction tapes on N32768/q6
and the N16384/q6 and N16384/q4 arithmetic controls. The dense-input and 64-output tapes
each run once at the top level and once at the automatically selected level.
The tests compare all 128 decrypted slots with independent scalar expectations
and check the centered inner-product norm through an independent CRT oracle.
Elapsed times describe only those runs. Owner-side preparation is outside a request;
the fixed shape does not establish time/access privacy.
The `bgv_nonlinear_compiler` module owns one compiler bound to the original
admitted `bounded.v1` or `refresh.v1` normal form. It copies canonical gate
operands and ordered output snapshots into class-sized clearing storage; it
does not reinterpret the tape or rewrite stored aliases. Public class, stage,
effective F257/128-slot geometry and every exact row-support segment are checked
before private coefficient reads. The `bgv_nonlinear` module consumes its bounded
maps through the existing generic arithmetic schedule. Each of 255 canonical boundaries retains ten
physical positions, with result `10*g+9`; sixteen layers route 21 input banks
to 60 operand banks and evaluate all 2560 `A*B+C` positions. The extra input
bank holds the request-specific 64-input/32-lane/one embedding.
Output snapshots project to 64 ordered slots followed by 64 zeros. Every state
and base-bank level transfer is public. Dummy/carry rows obey the same fixed
support schedule as every private program, with exact per-bank transfers. A supplied profile/schedule must
admit every intermediate; the selected bounded candidate still refuses the
known complete schedule. The unqualified N128/q26 fixture is arithmetic evidence,
not a production parameter selection or a security/resource qualification.
The sole nonlinear entry point consumes `RamLfeBgvPackedInputV1`, whose
constructor accepts admitted byte input, performs effective-F257 slot encoding,
checks and encrypts the scalar plaintext under its borrowed local key, then
canonically switches to the explicit public source level. Complete fresh-to-source
admission precedes private slot reads. The evaluator checks its exact prepared-plan identity, source shape,
key origin and complete key union before reading request memory or private maps.
The identity token is process-local preparation provenance, not authentication
of an external statement. Bounded and Refresh classes use one generic execution
kernel; the bounded-only public runtime and raw-ciphertext entry point are retired.

The closed input constructor guarantees slots 64..127 are zero. Initialization
therefore adds only the memory/one embedding, without an input-mask product.
Canonical `add_plain_scalar` returns its unchanged source and actual result by
moving both owners, allowing the private input wrapper to retain only its original
packed token. The result retains scalar membership but never byte-input admission.
The compiler's final projection guarantees upper 64 output slots are zero, so evaluation returns its
actual publicly switched result without a final mask. These omissions remove
real products and their noise/work; no bound is reset and no arbitrary local
ciphertext can regain packed-input provenance.

The same closed scalar owner passes through every initialization, switch,
route, product, sum and refresh. Its message lies in the scalar subalgebra at
effective F257 precision; ciphertext residues and master-precision noise may
remain dense. Every physical plan explicitly selects
`BootstrapMessageSpace::ScalarSlots`. The one canonical bootstrap executor
retains full-degree homomorphic decryption and strict dense-secret carry
admission, then extracts and recomposes coefficient bank zero through its fixed
even-only trace. No raw/general-local source gains this capability, and exact
source readmission still applies to every descriptor. Only the final public
output consumes the capability into an ordinary local ciphertext. These local
construction facts provide no imported input/key proof or circuit privacy.

The bounded physical-refresh schedule still lowers and bootstraps all 21 banks
initially and after each of 16 layers:357 calls,320 ciphertext products and 17
routes. The unselected N128/F257/E3 q20x60 witness retains its top-level input,
routing level 4, product level 1 and refresh source level 0. Without the redundant
masks its derived final level 0 bound is `1094861248`, with `16638609472`
canonical arithmetic units and `2059780864` scalar-word operations. This N128
witness has `d=1`: scalar selection retains its actual identity operations and
therefore changes neither those derived counts nor supplied preparation payload.
Current typed metadata includes the selected-mode owners and tags. All three
complete bounded encrypted fixtures passed in the captured wave29 campaign
described below; the counters retain their declared scopes and do not establish
whole-application qualification.

Canonical `BootstrapPlan::new` owns one immutable preparation. `admit_source`
retains each exact new descriptor only after rechecking source context, strict
carry and every selected-stage/per-call ceiling. The nonlinear runtime shares
one actual core, counts every descriptor separately and never widens a source
bound to force reuse. A class-specific physical-call ceiling bounds the number
of descriptors. Split typed metadata and supplied retained preparation payload
are charged once per actual shared allocation. The bounded witness has 21 exact
descriptors and derives 26,776,480 retained preparation payload bytes and
27,180,642 bytes including compiler and row preparation. The plan accounts
separately for typed metadata and its other declared resource scopes.

Refresh-class coefficient lowering retains all 319 mixed canonical gate
ordinals (255 nonlinear boundaries plus at most 64 logical Refresh boundaries)
and 416 canonical columns. Three state banks store one result per mixed
ordinal, with a fourth base bank. Every public ordinal has nine physical steps:
one Select-condition square (zero dummy target for other kinds), seven further
squares, and a final `A*B+C` result. Initial, Square and Final are the three
unique maps; Square repeats seven times. The final row implements `Mul=L*R`,
`Select=(1-c^256)*(zero-nonzero)+nonzero`, logical `Refresh=0*0+operand`, or zero
padding. Four input banks route to three operand banks; one product updates
only the public target bank. Earlier slots within that bank pass through C;
the other two state banks and the base move as unchanged ciphertext owners.
Every future slot stays structural zero and the base's embedded one stays one.
These closed invariants make the Unit product redundant. Arbitrary encrypted
state has no constructor into this domain; no runtime plaintext inspection
establishes these invariants. Canonical rank ten, class admission and descriptor
hash remain unchanged. Saved lanes, aliases, dead boundaries, multiple logical
refreshes and early output snapshots retain their original canonical forms.

The Refresh compiler retains 543,870 private bytes and uses a 2,052-byte clearing
row. Its 957 unique stage maps plus projection retain 981,056 coefficient bytes.
Their public layout graphs occupy 5,098,896 bytes on a 64-bit target. The plan
owns 319 public Square maps; the private program owns 638 Initial/Final maps and
projection. Public-map preparation never constructs or reads a private compiler.
All 2,871 physical steps execute, with Square reuse admitted only after complete
exact mixed input-shape equality. Three honest zero banks start at the routing
level. One initial base bootstrap and one target bootstrap per step give 2,872
bootstraps, 2,871 products and 2,872 routes. The diagnostic routing-level-4,
product-level-1 schedule performs 28,714 individual modulus switches.
Private stage/target tags and bank ordinals reject mismatches before arithmetic;
the exact-plan identity remains a process-local binding, not an external proof.

The unselected N128/F257/E3 q20x60 Refresh witness accepts an actual level 0
packed input and retains 640 exact source descriptors under one shared core.
It derives final level 0 bound `1094861248`, `73234637760` canonical arithmetic
units and `5767183744` scalar-word operations. Supplied retained preparation
payload is 23,022,032 bytes and preparation peak is 23,567,954 bytes. The plan
accounts separately for typed metadata, runtime residues and the other declared scopes.
These are public schedule calculations, not production cost qualification.
Scalar tests compare emitted rows and all carried banks with the normalizer and
reference VM. Encrypted diagnostics use the canonical kernel, including maximum
counts, independent full-ring phases at cross-bank boundaries and 64 ordered
snapshots. The first gate checks all four banks after each of nine steps and
compares unchanged ciphertext residues for each carried owner.

TODO(R.9): complete committed lowering/execution proofs, authenticated
input/key/opening and operation-v1 delivery, circuit privacy, selected secure
parameters and original full-size application resource limits. A separate
unselected N256/q23 diagnostic has a complete public noise recurrence with two exact source descriptors and final
level-zero bound `2181235200`. The N128 and N256 first-gate fixtures each run
conditions 256 and zero with unequal branches 17 and 99. Each case executes
10 bootstraps and 36 independent all-bank phase checks; N256 checks all 256
coefficients, including off-stride zeros. A separate ignored N256 full cross-bank
tape exercises canonical evaluation through target banks one and two and final
projection, with independent all-bank phases at gates 127/128/255/256/318.

The wave29 records below belong to the external `dist/zk-delivery-handoff/`
bundle. Report filenames are relative to `reports/algorithm-resume-root-2026-10-29/`
and audit paths are relative to `candidates/` within that bundle.

Both first-gate drivers passed for both conditions in the captured wave29
campaign. The complete N128 maximum-319, nonzero-cross-bank and 64 distinct ordered
snapshot tapes passed (`target-bank-full-r9-01.json`,
`target-bank-full-r9-01.log`). The separate complete N256
cross-bank tape also passed (`target-bank-full-r9-d2-01.json`,
`target-bank-full-r9-d2-01.log`). Each tape evaluation executes all
2,871 steps and 2,872 bootstraps through canonical evaluation, including
independent all-bank phase checks at gates 127/128/255/256/318 and final
ordered projection. These are unselected small-ring arithmetic diagnostics.

The wave29 component summary `wave-29-native-summary.json`
(SHA-256 `f8f5ace9c16ca10071d80b8652343583d69b3154c3e6576d541b5d254bf3a5cc`) records all three complete bounded
encrypted fixtures, 375 ordinary FHE tests (14 ignored), 275 RAM-LFE tests
(10 ignored), both expanded first-gate drivers and the current 640-source
N65536 public planner as passing. The independent audit
`wave29-native-independent-audit-2026-10-31/manifest.json`
binds every result to its captured source and Git controls. These are the
test bytes before the subsequent test-only lint cleanup; their source pins
remain unchanged. The separate post-cleanup summary
`wave-29-post-cleanup-summary.json` and audit
`wave29-post-test-cleanup-native-audit-2026-11-01/focused-current-complete.json`
record passing focused all-target strict Clippy, 376 ordinary FHE tests
(15 ignored) and 275 RAM-LFE tests (10 ignored), with source/Git captures held.
Its exact records and logs are `target-bank-clippy-05`, `target-bank-fhe-02`
and `target-bank-ram-lfe-02` under the same report directory. Earlier strict
failures remain preserved. These newer checks do not rerun or replace the
maximum-tape receipts.

The separate genuine N65536/F257/E3 q23 `ScalarSlots` diagnostic now passes
honest key generation, encryption, bootstrap and one square/repeated-refresh
cycle (`scalar-fullsize-bootstrap-01.json`,
`scalar-fullsize-bootstrap-01.log`,
`wave-29-fullsize-bootstrap-summary.json` and the independent audit
`fullsize-scalar-native-independent-audit-2026-11-01/review.json`).
Both bootstraps use the same closed scalar owner and shared preparation, with
full dense homomorphic decryption and strict carry. At seven checkpoints,
production inner-product words plus independent `BigInt` CRT check all 65,536
message coefficients and phase bounds against independent inverse-Vandermonde
messages, including all off-stride zeros. Direct secret convolution independently
checks 135 fixed coordinates per actual limb: all 128 scalar-stride positions
and seven off-stride/boundary probes. It is sampled independent convolution,
not a full independent convolution of every coefficient. The finite setup caps
are 5,395,972,096 retained-residue bytes, 13,631,488 returned-secret bytes and
524,288 plaintext bytes; all three one-under refusals execute before key setup.
The captured aarch64 macOS run completes in 139.225 seconds including Cargo.
The test intentionally opens phases under separate secret custody; its `BigInt`
buffers are not guaranteed cleared, and this supplies no production-custody
qualification. It does not execute the full N65536 RAM-LFE application or
qualify the original application resource limits.
These component results establish no selected security, complete application,
other-platform or release qualification.
Historical N65536 full-`Ring` work figures and previous all-bank schedules do not
describe this target-bank scalar execution.

The bounded matrices use the same shared routing owner with immutable public row
support. Let `F_g` contain all 97 base coordinates and the final physical slots
of the `g` earlier canonical boundaries. The conservative support, identical at
every layer, is:

| Physical step | A support | B support | C support |
| --- | --- | --- | --- |
| 0 | `F_g` and self | `F_g` | empty |
| 1..7 | predecessor and self | predecessor and one | empty |
| 8 | predecessor and self | one | empty |
| 9 | `F_g`, predecessor and self | `F_g` | `F_g` |

The ten permanent padding positions and all bias columns have empty support.
The projection's first 64 rows each retain all 352 canonical coordinates; its
remaining rows are structural zero. This retains `519+5*g` coefficients per
boundary, or 294,270 u16 values per layer and 22,528 in the projection. Together
the prepared maps retain 9,461,696 private bytes. Every supported private zero is
retained. Preparation rejects any nonzero outside the public support; no actual
gate kind, depth, coefficient, deadness or output count selects the layout.

One shared layer layout contains 8,920 ordered arithmetic-progression segments
and 7,681 row offsets; the projection contains 128 segments and 129 offsets.
On a 64-bit target, both layouts together occupy 372,704 resident public payload
bytes, including the immutable layout data, Arc control words and 20,496 bytes
of public activity bits. These bits classify each supported matrix coordinate
under the actual odd-unit slot action modulo256; they are shared layout data,
never derived from private coefficient values. All sixteen
layer plans and maps share one layout allocation. Per-object handles, other public plan/shape metadata and allocator headers are
excluded. One clearing 10,756-byte row scratch is budgeted
separately during preparation; the compiler's 393,406-byte private source and
borrowed normal form are separate from those individual payload figures.
The aggregate nonlinear plan additionally admits compiler-plus-row preparation
alongside all retained class maps/layouts and the one shared bootstrap
payload plus every exact source descriptor. A complementary typed metadata ceiling covers enclosing owners,
public vectors, shape-bound capacities, routing-search and preparation overlap.
Actual retained capacities and private-map container reservations are checked
before private compiler construction. The sole `from_normal_form` factory
then prepares the maps and drops its temporary compiler. Whole-process RSS,
allocator overhead and caller-owned normal form/profile/keys remain outside
these scopes. Complete declared arithmetic and scalar-word ceilings count all
physical refresh calls in addition to every outer layer; encoding, preparation,
copying/clearing and proof work retain separate scopes. The immutable layout
must match between map and plan before any private coefficient read. Dense affine rows use the same
owner, lookup representation and evaluator. The evaluator skips only diagonals
absent from that immutable support, and empty Horner subtrees. Every supported
private zero performs the same operations as a nonzero coefficient. Empty
subtrees are algebraic absence, not ciphertexts with fictitious zero bounds;
all output banks retain the genuine trivial bias embedding with bound128.
Every output has its own exact public transfer bound, and the bounded wrapper
propagates twenty distinct state bounds through the A/B/C triples. It does not
widen them to a common bound or reduce a bound after evaluation.

For the existing N128/q26 arithmetic fixture, each layer uses 68,643 plaintext
products instead of 161,280; projection uses 2,632 instead of 2,688. The full
schedule without the redundant input/output masks uses 1,100,920 plaintext products,
1,101,240 ciphertext additions, 11,844 Galois applications, 320 ciphertext
products and 1,425 single-prime switches. The full baby cache remains and is
charged; only nonempty giant leaves receive inverse transforms. After the first
diagonal initializes a leaf, each further diagonal accumulates its product
directly into the two evaluation-domain components. With `S` slots, ring
degree `N` and `D=N/S`, a diagonal is `f(X^D)`. At a negacyclic evaluation
point its value depends only on the exponent modulo `2S`. Bit reversal
places the `D` copies of each value together. Interpolation and centered
lifting therefore need only two reusable `S`-word vectors, processing one
RNS prime at a time. Each diagonal transform costs `(S/2) log2(S)`
butterfly multiplications per limb. Cached ciphertext transforms and the
two component products still cover the full ring. The bias is embedded
directly at stride `D` in the coefficient basis. An odd Galois element `a`
reads slot `a*j + (a-1)/2 mod S` at destination `j`. Its inverse modulo
`2S` is the low-bit projection of its odd-word inverse. A complete public
support covers every odd diagonal, and its retained offsets are exactly
row-major even when the public rows contain multiple segments. All counts and
per-output shapes are derived before private preparation from public layout,
profile, levels and selected split. The seven keys are still preflighted even
when a public layout uses fewer of them. Other public layouts/splits have their
own exact counts. No private-value pruning or alternate evaluator is present.
Tests compare same-split exact ciphertext residues with a full dense oracle,
independent scalar results, every supported private read and the new exact
operation/transform counts, including empty and one-sided subtrees. The bounded
rows retain the independent canonical/reference scalar equivalence tests. Complete encrypted bounded
fixtures remain explicitly scheduled ignored tests; all three passed in the
captured wave29 campaign above. Tasks R.7/R.9 still require
production bounded/refresh admission and the full C.3 obligations
([open question 5](#open-construction-questions)).

### Obligations of the normalizing lowering

Each obligation has an owner in the [delivery plan](zk_delivery_plan.md). The
last column names the tests that check it today. They are tests of the
cleartext oracle in `iroha_crypto` (`ram_lfe::normal_form`); a test fails when
a row names a test that does not exist or a task the plan does not have.
`none` means that nothing checks the obligation yet: it is an obligation of
the tasks named, not a claim.

The `NL-S` rows are the semantic-equivalence obligations. The execution
relation must prove them against the cleartext reference: task R.3 for
`affine.v1`, extended by R.7 to the `Mul` and `SelectEqZero` gates and by R.9
to the `Refresh` gates. The `NL-L` rows are the leakage obligations that
follow from the fixed public schedule.

<!-- ram-lfe-normalizing-lowering-obligations -->
| Id | Obligation | Owner | Checked today by |
| --- | --- | --- | --- |
| `NL-S1` | **Reference equality.** For every class, every member tape, every lane vector and every admitted input, the normal form evaluates to the ordered output of the cleartext reference: the same scalars, the same count, the same order. The equality does not depend on admission: it holds for every 64 scalars of F257 in the input slots. | R.0 | `normal_form_equals_the_reference_on_randomized_tapes_of_every_class`, `normal_form_equals_the_reference_on_every_maximum_shape_family`, `every_instruction_may_alias_its_operands` |
| `NL-S2` | **Machine equality.** The forms the registers and the lanes hold after the last instruction evaluate to the last row of the reference trace, so every state update is resolved exactly. | R.0 | `state_updates_aliasing_and_output_snapshots_are_resolved_exactly`, `normal_form_equals_the_reference_on_randomized_tapes_of_every_class` |
| `NL-S3` | **Boundaries.** Every `Mul`, every `SelectEqZero` and every scheduled refresh is exactly one gate, in execution order. The ciphertext multiplications of the gates are those of the class accounting, and the depth is at most the logical rank. | R.0 | `nonlinear_instructions_stay_gates_in_tape_order`, `refresh_points_become_identity_gates_of_the_canonical_schedule`, `logical_rank_bounds_the_multiplication_depth_of_the_normal_form` |
| `NL-S4` | **Class on the tape.** Normalization refuses exactly the tapes class membership refuses, with the same error, and a tape has the same normal form under every class that admits it. | R.0 | `normalization_is_gated_by_the_declared_class`, `normal_form_equals_the_reference_on_every_maximum_shape_family` |
| `NL-S5` | **Reduced coefficients.** Every coefficient is exact and canonical, and a plaintext run of any length contributes one coefficient for each column. Runs that give the same forms leave no trace; a normal form is not canonical for the function of its tape. | R.0 | `plaintext_runs_fold_into_one_reduced_coefficient`, `plaintext_runs_that_give_the_same_forms_leave_no_trace`, `a_normal_form_is_not_canonical_for_the_function_of_its_tape`, `centered_scalar_is_the_least_magnitude_representative` |
| `NL-S6` | **Encrypted equality.** The output ciphertext of the encrypted evaluation decrypts to the output of `NL-S1` in the 64 padded output slots, with the unused slots zero, for every member tape up to the maximum shape. Those 64 slots are the vector an opening commits. | R.3, R.7, R.9 | none |
| `NL-S7` | **Proved, not asserted.** The execution relation proves, for the tape the function commitment commits, that the evaluated normal form is the normalization of that tape and that the tape is a member of the committed class. A normal form supplied as an unconstrained witness is not accepted. | R.3, R.7, R.9 | none |
| `NL-L1` | **One shape for each class.** Every member tape normalizes within the shape of its class, and every bound of the shape is reached: all of them by one tape, except that 64 outputs leave at most 192 nonlinear gates. | R.0 | `class_shape_is_a_function_of_the_class_and_every_bound_is_reached`, `rank_sixteen_does_not_bound_the_number_of_ciphertext_multiplications` |
| `NL-L2` | **One schedule for each class profile.** Levels, ciphertext sizes, evaluation keys, key switches, refresh slots and operation, access and proof shapes are identical for every member tape. | R.3, R.7, R.9 | none |
| `NL-L3` | **Padded bound.** The worst-case physical noise and the work of the complete padded schedule, with dummy work, key switches, masking and sanitization, are derived and measured at the maximum shape. No evaluation of a member tape fails. | C.3, R.3, R.7, R.9 | none |
| `NL-L4` | **Dummy work and routing.** Dummy operations and hidden routing change no column and no output, and the unused output slots are zero. | R.3, R.7, R.9 | none |
| `NL-L5` | **Private refresh accounting.** The physical refresh slots are fixed by the profile. The number and the placement of the logical refreshes of a tape are not observable. | R.9 | none |
| `NL-L6` | **Time and access.** What an observer outside the evaluator can time or measure for one execution does not depend on the tape. Work whose duration depends on the tape, such as normalizing it in cleartext, is not observable for a request. | R.11 | none |
| `NL-L7` | **Circuit privacy.** The leakage bound of the normalized evaluation under the fixed schedule is established with its sanitization and its maximum-shape physical noise. A fixed schedule is not a substitute. | R.11 | none |

Until the rows without a check are met, no class is usable. This contract
registers no production policy and makes no security claim for the existing
candidates.

### Commitments

Every commitment is one fixed domain followed by one canonical Norito frame
(`norito::encode_canonical`) of a named record. Field order is the order
listed. Enum variants encode in declaration order. Each frame row below is
compared with the definition in code by a test: the borrowed frames record
their field order where they are declared, and the public records are read
from their schema.

Canonical V1 commitments here retain all 48 bytes of SHA3-384. Hash the
domain bytes followed directly by the canonical frame (or the indicated
descriptor). The domains are prefix-free. This width targets 128 bits of
generic quantum collision resistance. It does not widen the ledger identities
inside a frame or change the separate live HKDF receipt format.

| Commitment | Domain | Frame fields, in order |
| --- | --- | --- |
| Plaintext semantics | `iroha.ram_lfe.v1.plaintext_semantics` | The descriptor bytes above, unframed. |
| Function identity `RamLfeFunctionIdV1` | `iroha.ram_lfe.v1.function_identity` | `RamLfeFunctionIdentityV1`: `class`, `plaintext_semantics`, `function`, `initializer`, `query_limit` |
| Query limit, inside the function identity | none of its own | `RamLfeQueryLimitV1`: `total`, `per_beneficiary` |
| Policy `RamLfePolicyCommitmentV1` | `iroha.ram_lfe.v1.policy` | `RamLfePolicyV1`: `function`, `profile`, `encryption_key`, `evaluation_key`, `opening_key`, `prf_key`, `relation` |
| Profile `RamLfeProfileIdV1` | `iroha.ram_lfe.v1.profile` | Byte string. |
| Relation `RamLfeRelationIdV1` | `iroha.ram_lfe.v1.relation` | Byte string. |
| Encryption key | `iroha.ram_lfe.v1.key.encryption` | Byte string. |
| Evaluation keys | `iroha.ram_lfe.v1.key.evaluation` | Byte string. |
| Opening key | `iroha.ram_lfe.v1.key.opening` | Byte string. |
| PRF key | `iroha.ram_lfe.v1.key.prf` | Byte string. |
| Input ciphertext | `iroha.ram_lfe.v1.ciphertext.input` | Byte string. |
| Output ciphertext | `iroha.ram_lfe.v1.ciphertext.output` | Byte string. |
| Associated data | `iroha.ram_lfe.v1.associated_data` | Byte string of 0..512 bytes. |
| Execution context `RamLfeExecutionContextIdV1` | `iroha.ram_lfe.v1.execution_context` | Byte string: the canonical frame of `RamLfeExecutionContextV1`: `network`, `program_id`, `replay` |
| Replay, inside the receipt and the execution context | none of its own | `RamLfeReplayV1`: `domain`, `nonce` |
| Receipt `RamLfeReceiptCommitmentV1` | `iroha.ram_lfe.v1.receipt` | `RamLfeReceiptV1`: `policy`, `network`, `program_id`, `beneficiary`, `associated_data`, `initialized_memory`, `input_ciphertext`, `output_ciphertext`, `expires_at_ms`, `replay` |
| Opening `RamLfeOpeningCommitmentV1` | `iroha.ram_lfe.v1.opening` | `RamLfeOpeningV1`: `receipt`, `output`, `opening_key`, `prf_key` |
| Any byte string above | the domain of its role | `RamLfeOpaqueBytesInputV1`: `length`, `digest` |

For a byte string in the last row, `length` is a u64 and `digest` is the full
SHA3-384 of the bytes. The outer hash includes the role domain. Every byte string
except associated data must be nonempty. A key commitment covers the public form of its key. The
opening and PRF secrets never enter a commitment. Each role has its own type, so
a commitment cannot be used in another role.

For the local BGV candidate, the evaluation-key byte string concatenates the
canonical switching-key frames in relinearization and ascending Galois order.
The profile identity in each frame determines its digit count, degree and limb
widths. Packed kind tags 2 and 3 identify the relinearization and Galois layouts
in the profile's fixed NTT evaluation order.
The candidate format is specified in [the encryption replacement design](ram_lfe_encryption_replacement.md#rns-bgv-starting-candidate).

For private preimages the SHA3-384 input is the context's ASCII bytes
followed directly by the canonical frame. The frame streams into a clearing
hash state. Commitments and the derived memory blinding are raw 48-byte
values. The initial lane generator retains its separate BLAKE3 XOF.

| Value | Context | Frame fields, in order |
| --- | --- | --- |
| Function `RamLfeFunctionCommitmentV1` | `iroha.ram_lfe.v1.function_commitment` | `RamLfeFunctionCommitmentInputV1`: `plaintext_semantics`, `class`, `program_key`, `instruction_count`, `tape` |
| Initializer `RamLfeInitializerCommitmentV1` | `iroha.ram_lfe.v1.initializer_key` | `RamLfeInitializerKeyInputV1`: `plaintext_semantics`, `class`, `function_commitment`, `program_key` |
| State lanes, 1,024 output bytes | `iroha.ram_lfe.v1.initial_state` | `RamLfeInitializationInputV1`: `function_identity`, `associated_data_hash`, `program_key` |
| Memory blinding, 48 secret bytes | `iroha.ram_lfe.v1.memory_blinding` | `RamLfeMemoryBlindingInputV1`: `function_identity`, `associated_data_hash`, `execution_context`, `program_key` |
| Initialized memory `RamLfeInitializedMemoryCommitmentV1` | `iroha.ram_lfe.v1.initialized_memory` | `RamLfeInitializedMemoryInputV1`: `function_identity`, `associated_data_hash`, `blinding`, `lanes` |
| Ordered output `RamLfeOutputCommitmentV1` | `iroha.ram_lfe.v1.ordered_output` | `RamLfeOrderedOutputInputV1`: `blinding`, `output_count`, `scalars` |

`instruction_count` and `output_count` are u16. `lanes` and `scalars` are
consecutive little-endian u16 values. `function_commitment` is the 48 raw bytes
of the function commitment. The state lanes are the extendable output of their
row, reduced as the descriptor states.

The **program key** is 32 uniformly random bytes. It blinds the tape commitment:
a digest of the tape alone would let anyone test a guessed program. It also
seeds the state lanes and the memory blinding. The initializer commitment takes
the class and the function commitment as well as the key, so it is different
for every class and tape and a program key used for two functions is not
visible in it. It takes the function commitment and not the function identity,
which contains the initializer itself.

The **memory blinding** is derived for each execution from the program key, the
function identity, the associated-data digest and the execution context. It is
never published and never leaves a clearing owner. Without it the
initialized-memory commitment would be a plain digest of public values and the
lanes, and a client could confirm lanes it computed from an opened output. The
execution context is built from execution fields (network, program, replay
scope and nonce) and never from the receipt commitment, because the receipt
contains the commitment it blinds. The execution relation must prove the
derivation of the blinding as well as of the lanes.

The **output blinding** is 32 fresh random bytes chosen by the opener for each
opening, so a low-entropy output cannot be guessed from its commitment.

Every secret of this contract lives in one heap allocation for its whole life:
the program key, the output blinding, the memory blinding, the reference input,
the initialized lanes and the reference machine. Moving an owner moves a
pointer. The allocation is cleared on drop, on an error return and during
unwinding, and tests observe the cleared cells on each of the three paths.
Copies a caller keeps and scalars the compiler holds in registers are not
covered.

**Function identity.** `RamLfeFunctionIdentityV1` holds the class, the
plaintext-semantics digest, the function commitment, the initializer commitment
and the query limit. It contains no encryption, evaluation, opening or PRF key
and no network, program or owner. It is therefore unchanged by rotation of any
key, and so are the state lanes, the opened output of every execution and the
query counts. `RamLfePolicyV1::rotate_encryption_keys` replaces the encryption,
evaluation and opening keys together and keeps the function identity, profile,
PRF key and relation.

**Policy.** `RamLfePolicyV1` is the one policy record. Validators take all seven
fields from committed State. A prover supplies none of them, so it cannot select
a weaker relation, another class, another query limit or a replacement key.

**Receipt.** `RamLfeReceiptV1` is the public statement of one execution.
`policy` is the commitment to the complete authoritative policy, `network` is
the `NetworkId` (the hash of the genesis header) and `beneficiary` is an
`AccountId`. Expiry is mandatory. `replay` is a scope, `Execution` or
`IdentifierClaim`, and a 32-byte nonce that must be unused in that scope; a
receipt made for one scope is not valid in the other.
`RamLfeReceiptV1::verify_authority` compares the policy commitment, the network
and the program with the values a validator derived itself. The policy record
names no program, so two programs registered with the same policy are told
apart by the program compared there.
`RamLfeReceiptV1::execution_context` returns the execution fields the memory
blinding binds.

`RamLfeRequestV1::from_ciphertext` binds the original associated data and
ciphertext together with the beneficiary, execution context and exclusive
expiry. `RamLfeReceiptV1::from_affine_evaluation` checks the context used for
memory initialization and carries the resulting commitments into the receipt.
`verify_request` compares every submitted field and rejects the receipt at or
after expiry. The [Core preflight](../crates/iroha_core/src/smartcontracts/isi/ram_lfe/preflight.rs)
also checks the network, registered function, replay scope and query counts
through a read-only view. Its pending inputs grant no authorization and
consume no nonce, credential or quota.

**Opening.** `RamLfeOpeningV1` is the public statement of one opening.
`RamLfeOpeningV1::new` takes both keys from the policy and rejects a receipt of
another policy. Only the receipt's beneficiary may request it
([query limit](#query-limit)). `RamLfeOpeningV1::verify_request` checks
the authenticated requester, the exact receipt and both registered keys.
Recipients can use `verify_opened_output` to compare the full padded vector
and its blinding with the commitment.

**Opened output.** Every V1 opening commits the 64 decrypted output slots: the
ordered output of the execution followed by zeros
(`RamLfeOrderedOutputV1::padded_for_opening`). The ordered-output frame of an
opening therefore always has `output_count` 64. This is an acceptance rule for
openings, not an invariant of a type: the frame, the output commitment and the
ordered-output owner are unchanged and still admit 1 to 64 scalars, and the
cleartext reference keeps exactly the scalars the tape emitted, in order. The
opener never holds the tape and cannot tell a trailing zero the tape emitted
from padding, so it has no other vector to commit. An opening conveys the
number of outputs the tape emitted to nobody; the program owner, who holds the
tape, is the only party that knows it. The same 64 slots are what the
decryption proof binds to the output ciphertext, what the output commitment
commits and the output component of the identifier-PRF derivation. The hiding
commitment shows validators no count, so the decryption proof of task R.8
enforces the rule. A differential check against the cleartext reference
compares the opened slots with the reference output padded with zeros to 64.
Tests show the rule on a short output, on trailing zeros the tape emitted and
on 64 outputs.

A receipt or an opening is a statement, not evidence. The execution relation
proves the first. Decryption and PRF proofs prove the second. No opener,
resolver or committee signature over either statement replaces those proofs.

### Private affine projections

The experimental [projection circuit](../crates/iroha_core_zk/src/ram_lfe_proof/execution.rs)
checks one column of the affine map without the client's plaintext. Column
zero gives the offset after initialization. Columns 1 through 64 give the
coefficients of the corresponding input slots with all offsets set to zero.
The circuit pads each 64-value column with 64 zeros, applies the same F257
packing transform used for the opening and commits with SHA3-384 to ASCII
`iroha.ram_lfe.v1.affine_packed_column`, a fresh private 32-byte blinding
and the 128 coefficients in stride order as little-endian u16 values.
The 288-byte statement binds the receipt commitment, function commitment,
initializer, initialized memory, output commitment and column index in a
zero-padded 48-byte field.

The circuit checks a contiguous private tape of 1 through 256 instructions.
It reconstructs the canonical unpadded function frame, including its length
and CRC, under a fixed circuit shape. It checks the initializer and memory
commitments, derives the 32 lanes from the BLAKE3 output, enforces operand
ranges and register and memory transitions, and requires 1 through 64 writes
to the ordered output. Unused slots are zero.

The [frame circuit](../crates/iroha_core_zk/src/ram_lfe_proof/execution/frames.rs)
places the tape at the longest frame's offsets. The machine constrains
inactive rows to zero. Only one- and two-instruction frames move the tape
when the length prefix shrinks. The circuit binds the two displaced rows
once and uses each selected bit at both its old and new offset. Together
with the 64 checksum bits, this takes 832 auxiliary bits per projection.
The private last-row flags still select the exact header, CRC, SHA3 padding
and final digest. All 256 lengths use the same number of permutations.

The [encrypted execution verifier](../crates/iroha_core_zk/src/ram_lfe_proof/execution/encrypted.rs)
reconstructs `RamLfeBgvAffinePlanV1::for_proof` on the affine F257 review
profile. It checks the policy, request, key and ciphertext commitments and
requires a fresh level 5 input shape. It switches to level 1 and reproduces
the 64 masked broadcasts with seven Galois steps per input slot. The packed
routing plan cannot substitute for this schedule.

The [challenge generator](../crates/iroha_core_zk/src/ram_lfe_proof/batch.rs)
binds the receipt and all 65 ordered column commitments. For each of two
retained primes and six rounds it derives independent dense rows for
components zero and one. The verifier projects both components of the
claimed output and adds the two inner products in the prime field. For
each public broadcast it multiplies each row by the corresponding
broadcast polynomial evaluated at the inverse indeterminate, then adds the
two results. This is the transpose of negacyclic convolution. Only the 128
positions at stride 256 multiply hidden plaintext coefficients. The offset
uses the row for component zero.

Four consecutive
[product proofs](../crates/iroha_core_zk/src/ram_lfe_proof/execution/link.rs)
each open 16 packed columns and the offset. Only the last adds the offset.
Salted commitments link intermediate residues from zero to the projected
output. The 1,056-byte statement binds the receipt, challenge digest, a
48-byte address (little-endian u64 prime, round byte, block byte, zero
padding), 17 column commitments and both endpoints. All 65 projections
precede the 48 products in prime, round and block order. The separate
client stream proves input validity. The [registration proof](#affine-key-registration)
checks the encryption and broadcast key equations. This stream still exposes
the evaluated ciphertext without sanitization.

#### Private affine input

The [client](../crates/iroha_core_zk/src/ram_lfe_proof/input.rs) encrypts once
under the registered public key. The native encryptor lends its sampled
mask and both errors to a single-use prover. Only the client needs these
values. The verifier checks the fresh ciphertext shape and reproduces
the policy, registered key and input ciphertext commitments.

The first stream element carries a blinded message commitment and 128
ordered coin commitments. The SHA3-384 message preimage is the prefixed
`input.message` label, a nonzero 32-byte blinding and the private 64-byte
frame. Its first byte is the length from 0 through 63. The following
bytes are data up to that length, then zeros. The circuit checks the
length and padding, appends 64 zero slots and packs the 128 scalars in
F257. Block `i` uses packed coefficient `i` at polynomial position `256i`.
The other positions in that block contribute zero.

Each SHA3-384 coin preimage contains the prefixed `input.block` label,
little-endian u64 block index, a nonzero 32-byte salt and 256 two-byte
records. Bits 0 and 1 are mutually exclusive mask indicators for +1 and
−1. Bits 2 through 7 and 8 through 13 hold signed six-bit errors bounded
in absolute value by 21. Bits 14 and 15 must be zero.

For each prime and round, independent rows project
`b*m + 257e0 + centered(P) - c0` and `a*m + 257e1 - c1` and the circuit
checks their sum. Here `(b,a)` is the public key, `m` is the ternary mask
and `P` is the packed message. The verifier transposes both public-key
convolutions. The 128 transitions use the [same commitment chain](../crates/iroha_core_zk/src/ram_lfe_proof/transition.rs)
and 288-byte statement layout as decryption, with the `input.carry`
domain and the client message commitment. Both endpoints commit to zero.
These checks demonstrate the existence of bounded coins. They do not
establish unbiased sampling, key generation or phone ownership.

### Affine key registration

The [registration verifier](../crates/iroha_core_zk/src/ram_lfe_proof/key_generation.rs)
checks the exact affine profile, relation, public key, opening key and
evaluation frame against the authoritative policy. Its only successful
result is a `VerifiedKeys` value bound to the complete policy commitment.
A different policy, including a rotation of the PRF key, requires fresh
registration. The verifier receives no secret key or private seed.

The [key owner](../crates/iroha_crypto/src/ram_lfe/bgv_affine.rs) retains
the sampled public-key error and the three digit errors for each of the
seven broadcast automorphisms. It [rechecks the equations](../crates/iroha_fhe/src/bgv/keys/decryption_witness.rs)
before lending the witness. The proof uses the canonical coefficient order
after inverse NTT. With `P` the product of the two special primes, it checks

- `b + a*s = 257e` on all six main primes for the encryption key.
- `b_j + a_j*s = 257e_j + g_j*s(X^k)` on all six main and both special
  primes for each switching digit. The gadget `g_j` equals `P` modulo
  the two main primes assigned to digit `j` and zero elsewhere.

The unused relinearization key is bound by the evaluation frame commitment.
Its square equation falls outside the affine relation. Key equations prove
well-formedness under one ternary secret with errors in −21 through 21.
Honest sampling, circular security and the provenance of the key generator
remain separate obligations.

A secret image is SHA3-384 over `iroha.ram_lfe.v1.key.secret`, a nonzero
32-byte private salt and 128 ordered pairs of bits. The low bit denotes +1,
the high bit −1, and both set is invalid. Four pairs fit in each byte,
least significant pair first. The opener retains the salts in `KeyBlinds`.
Every four successive [proof blocks](../crates/iroha_core_zk/src/ram_lfe_proof/key_generation/relation.rs)
open one common image, each using 32 consecutive positions. A block also
opens SHA3-384 over `iroha.ram_lfe.v1.key.errors`, the little-endian u64
block index, a nonzero 32-byte salt and 22 rows of 32 error bytes. The
public-key row comes first, then the Galois rows in plan and digit order.
The low six bits encode a signed error and the upper two bits must be zero.

For each prime and round the verifier adds independent projections of all
applicable equations. It transposes the negacyclic products and the signed
permutation for `X -> X^k`. The 48 running residues follow main then special
prime order, with round varying fastest. The carry domain is
`iroha.ram_lfe.v1.key.carry`. Each private link has a 32-byte salt and 48
little-endian u64 residues. Both endpoints have zero salt and zero residues.
Each 288-byte statement binds the batch digest, zero-padded block index,
error commitment, secret commitment and both carry images. The public
verifier requires the exact ordered stream and rejects trailing data.
The [registration test](../crates/iroha_core_zk/src/ram_lfe_proof/key_generation/tests.rs)
checks all 48 projected equations using signed integer arithmetic on the
full key set and compares the first carry with the circuit trace.

### Local affine sanitization

The [local evaluator](../crates/iroha_crypto/src/ram_lfe/bgv_affine/sanitization.rs)
uses its own relation ID and evaluation commitment. It retains the public
evaluation material and 40 independent encryptions of zero under the same
secret. The commitment covers their canonical frames in generation order.
The evaluator fixes the policy on its first accepted call and charges each
attempt before private work, up to the lower of the policy total and
`2^20`. This local counter does not enforce State replay or beneficiary limits.

The evaluator performs the 64 broadcasts at level 4. The
[native transformation](../crates/iroha_fhe/src/bgv/sanitization.rs)
then adds each zero sample multiplied
by a fresh polynomial with signed 40-bit coefficients to both components.
It then adds 257 times an independent signed 192-bit flood to component
zero and switches to level 1. The planner checks the phase headroom before
any release. The opener receives only the randomized output. A test
reconstructs both components at positions 0, N/2 and N−1 from a public
test tape and a dense encrypted input using direct negacyclic products and
centered divisions.

The source derives a conditional ciphertext-only bound for equal plaintexts
under honest uniform masks and independent ideal coins. That argument
excludes malicious key selection, timing, observable failures and exposure
of intermediate data. The separate public registration and claim streams
do not verify this transformation or the 40 extra samples. Neither path
is available for Core proof-mode admission.

### Challenge derivation for registration and claims

All labels are ASCII prefixed by `iroha.ram_lfe.v1.`. The SHA3-384 input is
`batch_commitments`, the length-prefixed relation label and statement,
the count and all ordered 48-byte commitments. Lengths in bytes and counts
are little-endian u64 values. The `affine_input_batch` statement concatenates
the policy commitment, execution context ID, associated-data hash and
input ciphertext commitment (48 bytes each), exclusive expiry in
milliseconds as a little-endian u64, length-prefixed canonical Norito
beneficiary and blinded message commitment. The
`affine_product_batch` statement is the
receipt commitment. The `affine_decryption_batch` statement concatenates
the opening and packed plaintext commitments. Its ordered commitment
list contains the 256 registered secret images followed by the 256
phase-block images. The `affine_key_generation` statement is the policy
commitment and its list contains the 256 secret images followed by the
1,024 error-block images.

Each SHAKE256 input is `batch_weights`, that digest, prime and zero-based
round as little-endian u64 values, a role byte and the degree as a
little-endian u64. Roles 0 and 1 select the two ciphertext components in
client encryption and execution. Decryption uses role 1. Registration uses
role 0 for the public key on main primes and roles 1 through 21 in plan
and digit order for the switching keys. Read little-endian
u64 words, discard words below `2^64 mod q` and reduce the rest modulo
the prime `q`. Reject if twice the degree plus 32 words do not suffice.

For a fixed nonzero residual in one prime field, a uniform independent
row has zero inner product with probability `1/q`. Conditioning on all
but one weight with a nonzero coefficient leaves exactly one accepted
value. Six independent rows give `q^-6` for that fixed residual. This
calculation assumes fixed openings and uniform challenges. It does not
qualify the Fiat–Shamir composition, adaptive queries, hiding or the
underlying proof system.

### Experimental affine identifier derivation

The [local opener](../crates/iroha_crypto/src/ram_lfe/bgv_affine.rs) generates
one BGV key set. The encryption and opening roles commit to the same canonical
public key frame under separate domains. The opening key accepts only a result
from the policy-bound evaluator. It checks the policy, evaluation statement,
key commitments, ciphertext shape and exact frame before decrypting. The
opener checks F257 precision, scalar embedding and the zero upper half.
The [local decryption check](../crates/iroha_fhe/src/bgv/keys/decryption_witness.rs)
retains the sampled public-key error with the opening key. It checks the
ternary secret, its transform, the error bound and public-key equation.
At the ciphertext level it checks the centered phase bound, the decryption
equation at every retained prime and every decoded plaintext coefficient.
Only the dedicated prover owner can supply the private witness to the
[decryption circuit](../crates/iroha_core_zk/src/ram_lfe_proof/decryption/relation.rs).
Before deriving any row, the opener commits to 256 ordered blocks of 128
coefficients. Each SHA3-384 input contains the prefixed `decryption.block`
label, little-endian u64 block index, an independent nonzero 32-byte salt
followed by the 64-byte opening of the registered secret image and
128 signed little-endian 64-bit phases. The circuit recomputes the exact
registered image from the same indicators used in decryption. The pinned
plan bounds the absolute phase by 4,666,572,550,426,329,344. The
encoder checks both phase limbs before narrowing. Every block checks the
signed bounds and reduces each phase modulo 257 by alternating the signs
of its little-endian bytes, treating the top byte as signed. Stride
positions must equal the corresponding committed packed coefficient.
All other positions must decode to zero.

For each of the two retained primes and six rounds, project
`c0 + c1*s - phase`. The verifier
transposes the public masks and includes the public constants exactly once.
The 12 running sums are reduced after each block. SHA3-384 over the prefixed
`decryption.carry` label, 32-byte salt and 12 canonical little-endian u64
residues links successive blocks. The prover randomizes intermediate salts.
The first and last images use zero salt and zero residues. Each 288-byte
statement binds the challenge digest, little-endian u64 block index padded
to 48 bytes, record commitment, packed commitment and both carry images.

The [derivation prover](../crates/iroha_core_zk/src/ram_lfe_proof.rs) checks the
original request, beneficiary, identifier replay domain, exclusive expiry and
registered PRF material. It requires the exact receipt reconstructed from that
local result. Its private inputs are an independent 48-byte key, a fresh
32-byte output blinding and 64 ordered F257 scalars. The
[circuit](../crates/iroha_core_zk/src/ram_lfe_proof/circuit.rs) constrains both
secrets to be nonzero, checks every scalar is in 0 through 256 and enforces
four equations over the same private inputs.

- The registered key material is SHA3-384 of ASCII
  `iroha.ram_lfe.v1.identifier_key` followed by the key. The policy commits
  to these 48 public bytes using `RamLfePrfKeyCommitmentV1::commit`.
- The opening binds the [ordered output commitment](#commitments) above,
  including the fixed count of 64. The circuit derives the complete Norito
  frame, including the CRC64, from the same canonical frame and linear checksum
  update used for the affine projections.
- The [packing circuit](../crates/iroha_core_zk/src/ram_lfe_proof/packing/transform.rs)
  appends 64 zero slots and interpolates the 128 F257 coefficients with the
  inverse negacyclic transform at root 3. It commits to ASCII
  `iroha.ram_lfe.v1.affine_packed_plaintext`, the same 32-byte blinding
  and each coefficient as a little-endian u16 using SHA3-384. The opener
  independently commits to those coefficients at stride N/128 in the actual
  decrypted plaintext after checking that every off-stride coefficient is zero.
- The identifier is HMAC-SHA3-384 under that same key over ASCII
  `iroha.ram_lfe.v1.identifier`, the 48-byte function identity and the
  128 bytes of little-endian scalars, concatenated in this order. Fresh
  blinding changes the opening commitment without changing the identifier.

The [VOLE transcript](../crates/iroha_core_zk/src/ram_lfe_proof/backend.rs)
binds the opening commitment, function identity, public key image, output
commitment, identifier and packed plaintext commitment in that order. Each
is 48 bytes. The opening commitment binds the receipt and its policy. The
288-byte statement is specific to the derivation domain.

`OpeningContext::verify_claim` requires `VerifiedKeys` and checks three ordered streams under the same
authority, request, receipt and key. The local opener
emits an `OpeningPart::Derivation` header before the first `OpeningPart::Block`.
The verifier checks the header, then reads the complete client stream,
the execution stream and each decryption block in order. It returns the
identifier only after all three streams end at their exact lengths.
Missing, repeated or misplaced headers invalidate the stream.
The prover still requires a local evaluator result. A standalone remote
opener needs authenticated delivery of that result. The
[backend workload](../crates/iroha_core_zk/src/ram_lfe_proof/backend.rs)
fixes the following sizes. Emitted constraints exclude Booleanity.
[Weighted digit selection](../crates/iroha_core_zk/src/ram_lfe_proof/arithmetic.rs)
uses three pairs of bits per signed error. Each phase uses ten unsigned
six-bit digits and one signed four-bit digit. Registration, input, product
and decryption sum the weighted residues in a balanced binary tree. Each
leaf starts at the width of the prime. Every merge retains the carry and
widens by one bit. An unpaired node advances by zero extension. Only one
partial sum per level stays live between insertions. Reduction begins with
the high 49 bits for a main prime or 59 bits for a special prime, so the
starting value is already below the modulus.

| Relation | Proofs | Witness bits per proof | Emitted constraints per proof | Bytes per proof |
| --- | ---: | ---: | ---: | ---: |
| Registration (once per policy) | 1,024 | 2,433,720 | 2,428,418 | 6,703,668 |
| Client encryption | 128 | 1,850,712 | 1,846,860 | 5,100,396 |
| Projection | 65 | 3,037,600 | 3,048,356 | 8,364,338 |
| Encrypted product | 48 | 1,731,448 | 1,731,399 | 4,772,420 |
| Decryption | 256 | 1,465,616 | 1,457,337 | 4,041,382 |
| Identifier | 1 | 268,032 | 268,610 | 748,026 |

Registration requires 6,864,556,032 proof bytes. Each claim adds
2,460,950,636 proof bytes, giving 9,325,506,668 bytes for registration
and the first claim before framing and commitments.
The extended FAEST-256s row uses 21 correction strings and
one masked witness. The other fields add 10,938 bytes per proof. This
choice reduces transmitted bytes at the cost of expanding 61,440 leaves
per proof. The relation descriptor and every transcript bind the selected
row. No decoder accepts a second profile.

The [full-degree tests](../crates/iroha_core_zk/src/ram_lfe_proof/affine_test.rs)
compare the full ciphertext against independent integer arithmetic, check
the projection chains, exercise client, product and decryption proofs and
reject incomplete streams. The opt-in `complete_affine_claim_stream`
test verifies registration first and then connects all three claim
producers to the public verifier through synchronous
channels, counts every proof and byte by relation and checks the derived
identifier. Each stage processes at most four proof jobs at once.
Run the complete stream from the workspace root with

```sh
cargo test --locked -p iroha_core_zk -p iroha_zkp_vole --features iroha_zkp_vole/accel \
  --config profile.test.package.iroha_fhe.opt-level=3 \
  --config profile.test.package.iroha_zkp_vole.opt-level=3 \
  --config profile.test.package.iroha_core_zk.opt-level=2 \
  --config profile.test.package.iroha_parliament_ballot_proof.opt-level=3 \
  --lib complete_affine_claim_stream -- --ignored --nocapture
```

For the identifier proof, the [independent Python replay](../scripts/check_ram_lfe_derivation.py)
builds the 288-byte statement and 268,032-bit witness from the public
test inputs. It checks the [derivation circuit](../scripts/ram_lfe_derivation_relation.py)
against native SHA3, HMAC, Norito framing and direct interpolation. The
replay verifies the archived Python reference checksums, batches the AES
counter blocks, reproduces the complete proof with the public test tape
and reconstructs the verifier transcript from the statement and proof.
Rust checks the same SHA3-384 proof digest and rejects changes to all ten
proof fields. To run both implementations with the script dependencies
installed, use

```sh
python3 -B scripts/ram_lfe_derivation_packing.py
python3 -B scripts/check_ram_lfe_derivation.py
cargo test --locked -p iroha_core_zk --lib ram_lfe_proof::backend::tests::
cargo test --locked -p iroha_core_zk -p iroha_zkp_vole --features iroha_zkp_vole/accel \
  --lib ram_lfe_proof::backend::tests::
```

All six relations exceed the
[backend's published hash ranges](../crates/iroha_zkp_vole/src/params.rs).
Even the identifier row has hash input lengths of 268,038 and 536,643
against limits of 4,096 and 8,192. The backend test
`extended_hash_terms_cover_registration_and_all_claim_relations` evaluates the
length-dependent formulas documented by `ProofParams::new`. For one fixed
comparison per proof with uniform hash seeds, let `l` be the witness bit
count, `C` the total constraints including Booleanity and `n` the row count.
Summing over one registration and one claim gives

- VOLEHash, `sum(n * (2^64 + (l + 5)^5)) / 2^1088 < 2^-971`
- ZKHash, `sum(n * (2^64 + (C + 1)^2)) / 2^320 < 2^-245`

These terms cover only the stated fixed comparisons. They leave adaptive
queries, transcript security, hiding and composition with the randomized
projection checks outside the calculation. Independent backend qualification
and a practical aggregate remain open. The phone-control relation separately
requires the canonical unpadded number and provider credential. No Core
admission path uses these streams.

### Cleartext reference

`ram_lfe_reference_execute_v1` runs a tape of a declared class on plaintext with
explicit lanes. `ram_lfe_reference_evaluate_v1` checks that a program key and
tape open a function identity, derives the lanes for that call and runs the
tape. Both return the ordered output, the initialized lanes, the class
accounting with the refresh schedule and a private per-instruction trace.
Registers and lanes exist only inside one call.

It is the oracle for an encrypted evaluator and for an execution relation. It
runs on plaintext, so it is a tool for the program owner and for tests, not an
evaluator, and it is not constant time. Tests pin vectors for every opcode at
the field edges, the complete `SelectEqZero` formula for every condition, the
initializer stream and one full evaluation. One test runs an eleven-opcode tape
through this reference and through the diagnostic encrypted interpreter on the
same lanes and compares the decrypted outputs.

`ram_lfe_reference_normalize_v1` is the plaintext definition of the
[normalizing lowering](#normalizing-lowering). It takes a tape of a declared
class, refuses what class membership refuses, and returns the private normal
form (`RamLfeNormalFormV1`). That owner holds the gates with their operand
forms, the output forms, the forms the registers and lanes hold at the end,
the multiplication depth and the class accounting.
Gate `g` can read only the `97 + g` columns that already exist. The owner
packs three rows of that width per gate and reserves their triangular sum
once per class. The maximum gate-operand payload is 342,720 bytes for
`bounded.v1` and 489,984 bytes for `refresh.v1`. Output and machine rows
retain the full class width.
`RamLfeNormalFormV1::evaluate` and
`evaluate_final_state` run it on plaintext. `RamLfeNormalShapeV1::of` is the
largest normal form of a class and `RamLfeNormalRoleV1::of` the role of an
opcode. Tests require the normal form to equal the reference exactly, in the
ordered output and in the final machine: on randomized member tapes of every
class, a quarter of them at the maximum length of 256 instructions, each on
admitted inputs and on arbitrary scalars of F257 in the 64 input slots, on the
nine maximum-shape families of the cost model under every class that admits
them, and on tapes built for state aliasing, operand aliasing, output
snapshots, cancelled coefficients, dead gates and refresh points.

The nine families are mirrored in the tests of the oracle from the tape
builders of the cost model
(`crates/iroha_fhe/tests/support/machine.rs`, module `families`). One test
compares their class, instruction count, output count and peak rank, and the
shape limits, with the recorded [cost summary](fhe_bgv_cost_summary.json).
Another pins a digest of the code of those builders and of the table that
names them, so a changed family fails a test of the oracle until the mirror is
compared again. The summary records no digest of a family tape; recording one
belongs to task C.3.

The normalizer is a cleartext oracle for the program owner and for tests, like
the reference. It reads the hidden tape and is not constant time. Its buffers
are heap allocations of fixed capacity that are cleared when they drop. A
class refusal is returned before any buffer exists, so the only error returned
while a buffer holds data is an allocation failure. Tests observe the cleared
scalars when a form and its evaluations end, when a refused reservation
returns an error after the refresh schedule and the initial symbolic machine
of a normalization or the plaintext column values of an evaluation were
written, and during unwinding. After its last reservation a normalization
returns no error, so no error is returned while a folded form holds data. The
affine BGV evaluator consumes this oracle with a padded arithmetic schedule;
its complete proof, privacy and qualification remain open.

`RamLfeOrderedOutputV1::padded_for_opening` gives the 64 slots an
[opening commits](#commitments) for a reference output.

### Open construction questions

These are not decided by this contract. Each names its owner in the
[delivery plan](zk_delivery_plan.md).

1. **In-relation hash (R.3).** The experimental projection circuit checks the
   program key, tape, initializer, lanes and memory blinding. The production
   proof engine and its resource envelope remain open. The
   [Poseidon role table](ram_lfe_semantic_commitments.md) is a proposed
   alternative. Adopting another hash replaces the descriptor, these frames and
   every pinned vector together; it never adds a second accepted commitment.
2. **Encryption profile (C.3).** The experimental affine path commits to
   canonical BGV descriptor, key and ciphertext frames. Production selection
   and qualification of these encodings and parameters remain open.
3. **Circuit privacy (R.11).** The [local candidate](#local-affine-sanitization)
   still needs independent review, authenticated sample generation and a
   public proof covering the complete transformation and its release bounds.
4. **Client well-formedness (R.11).** The [experimental client proof](#private-affine-input)
   binds the canonical byte frame and both encryption equations to the
   registered public key and original request. The fixture-only equation
   oracle independently checks the native encryption. Honest key and
   randomness provenance, authenticated registration and production
   qualification remain open.
5. **Fixed public schedules (C.3, R.3, R.7, R.9, R.11).** Unselected affine
   and complete bounded/Refresh arithmetic schedules are implemented
   under explicit public levels and resource ceilings. No class profile has a
   qualified [schedule](#fixed-public-schedule). The largest normal forms and
   their class limits remain fixed above; complete profile admission still
   requires worst-case noise/work, authenticated ciphertext/key/proof sizes,
   full-size encrypted execution, execution proofs and circuit privacy.
6. **Opening and PRF (R.8).** The [experimental affine derivation](#experimental-affine-identifier-derivation)
   binds the single-key decryption blocks to the committed 64 slots and identifier.
   The production key profile, proof volume, identifier carrier, opening
   expiry rule and ledger verification remain open.
   `RamLfeOrderedOutputV1::from_bgv_plaintext` also accepts threshold-decrypted
   plaintexts. It checks the same precision, scalar embedding and padding.
7. **Query-limit enforcement (R.8, R.11, R.12).** The limit, its scope and its
   counting rule are specified [above](#query-limit). Where State keeps the
   per-identity and per-beneficiary counts and the set of opened receipts, and
   how a threshold committee checks an accepted request before it contributes,
   are decided where they are enforced.
8. **Refresh (R.9, C.8).** The shared local bootstrap implements genuine
   full-degree homomorphic decryption, explicit `Ring` or closed `ScalarSlots`
   coefficient selection and complete upper-digit extraction for each selected
   bank. Earlier unselected `Ring` N256/F257 arithmetic tests exercise repeated
   honest square/refresh with independent full-ring phase checks. The scalar
   target-bank successor passes the captured N128/N256 component workloads
   described above. The separate N65536 bootstrap/repeat diagnostic also passes
   under its stated test scope.
   These results do not qualify a RAM-LFE application profile. The logical
   rank limit 16 and maximum 64 refreshes remain unchanged. The sole nonlinear runtime maps private logical
   `Refresh` gates into a fixed public schedule with explicit physical noise/work
   admission. Full-size encrypted application execution, original application
   resources and the bound execution proof remain open; see the [current implementation](ram_lfe_encryption_replacement.md).
9. **Threshold opening (R.10).** What the opening-key commitment covers for a
   committee and its epochs is not specified.
10. **Receipt consumers (R.12, R.4).** The time source for expiry, the replay
    set and whether two replay scopes suffice are decided where the receipt is
    consumed.
11. **Proof of the normalizing lowering (R.3, R.7, R.9).** The affine
    projection relation checks each transition for one column. The product
    proofs bind every column to the broadcast schedule. A practical aggregate
    and proofs of the bounded and refresh lowerings remain open.
    The cleartext oracle fixes the required semantics.
12. **Whether folding suffices (C.3).** Folding removes the growth of
    plaintext runs. Whether a candidate of this kind holds the padded maximum
    shape of each class after folding, with key switches, masking and
    sanitization, is not known. The affine arithmetic has a complete public
    noise plan; the public proof for sanitization and complete nonlinear schedules remain unfinished.
    A candidate that does not hold it is replaced by construction
    work. No class becomes optional and no limit is added to a class.

## Provider-backed phone control

Status: the records, commitments and verification rules of this section are
implemented as types and tests, in
[`iroha_crypto::ram_lfe`](../crates/iroha_crypto/src/ram_lfe/phone_control.rs)
(number commitment, provider key identity, signature rule) and
[`iroha_data_model::phone_control`](../crates/iroha_data_model/src/phone_control.rs)
(challenge, credential, provider policy). No Core, Torii or SDK path consumes
them. The phone path of the
[current-path inventory](#current-implementation-and-trust-boundary) is
unchanged: it still names the pinned canonicality attestor and still refuses.
The private relation is task R.2, State enforcement and the removal of the
attestor are task R.4, and the one-call flow is task R.5 of the
[delivery plan](zk_delivery_plan.md). Until R.2 and R.4 exist a phone claim
stays refused.

### What control evidence is

A phone claim binds a number to an account, and a payment addressed to the
number then reaches that account. Three facts are separate, and evidence for
one establishes none of the others:

| Fact | Established by |
| --- | --- |
| The encrypted input is one canonical E.164 number. | The private relation over the input ciphertext (R.2). |
| No other live binding holds the number. | The keyed nullifier and the exclusive live binding in State (R.2, R.4). |
| The claimant controls the number. | A provider credential, specified here. |

Canonical format and uniqueness do not show control. Anyone who knows a number
can encrypt it in canonical form, and without control evidence the first such
claim would take the number. A phone claim without valid control evidence is
rejected.

The user selected verification-provider credentials as the control evidence.
The evidence is checked by rule against committed State. No reviewer approves a
claim, and the canonicality attestor is neither kept nor brought back as a
gate: a signature that says "this ciphertext holds a canonical number" is not
evidence of control and is not part of this contract.

A credential replaces no proof of the
[canonical V1 contract](#canonical-v1-contract). Execution, decryption and
identifier derivation are still proven, and no provider signature stands in
for any of them. The credential is not proven inside a relation either:
validators verify the provider signature directly, and the relation of R.2
proves what the signature cannot say, namely that the committed number is the
encrypted input.

### Flow

1. The client normalizes the number to canonical E.164, draws a fresh blinding
   and computes the [number commitment](#number-commitment).
2. Over the provider's authenticated and confidential channel the client sends
   the number, the blinding, a fresh client nonce and the values the credential
   will be bound to: network, identifier namespace, policy commitment and
   beneficiary account.
3. The provider recomputes the commitment from the number and the blinding. It
   adds a fresh provider nonce and a fixed expiry. This fixes the challenge
   record. Only then does it send a one-time code to the number by SMS, or ask
   the carrier.
4. When the claimant answers correctly in time, the provider signs one
   credential for exactly that challenge record.
5. The client presents the challenge record and the signed credential with its
   claim, together with the private proof of R.2.

The provider learns the number, the blinding, the beneficiary account, the
network and the namespace. It sees no ciphertext, no receipt and no
nullifier, and it does not hold the identifier PRF secret. Validators, the
evaluator and the ledger see the commitment and never the number. The opener
can decrypt the input, as the [roles](#roles-and-collusion) already state.

A presented credential is public. It shows that this provider confirmed, at
this time, that this account controls some number. It does not show which.

### Number commitment

The credential carries a hiding commitment to the number so that the relation
of R.2 can tie the credential to the encrypted input without disclosing the
number. The relation recomputes the commitment, so the digest is the hash the
shared proof backend computes in its own field, as the
[primitive decision rule](zk_primitive_workloads.json) requires for a digest
that is recomputed inside a relation.

The commitment is the six-lane digest `GoldilocksDigest384V1` of `fastpq_isi`
over one typed frame (`GoldilocksDigest384FrameV1`):

<!-- phone-control-number-commitment -->
| Frame part | Value |
| --- | --- |
| catalog | `iroha-privacy-exact12-v1` (`FASTPQ_CATALOG_V1`) |
| protocol | `iroha.ram_lfe.v1.phone_control` |
| profile | `goldilocks-digest384-v1`, the label of the digest identity |
| role | `number-commitment` |
| phase | empty |
| level, index, counter | 0 |
| field 0 | 16 bytes: the canonical E.164 ASCII bytes, zero-padded on the right |
| field 1 | 32 bytes: the blinding |

- **Number field.** Canonical E.164 is `+`, a nonzero digit and one to
  fourteen more digits: 3 to 16 bytes. It contains no zero byte, so the padding
  is unambiguous. The field is exactly RAM-LFE input slots `1..=16` of the
  canonical input; slot 0 holds the length and every later slot is zero. The
  set of admitted numbers is the set the keyed nullifier derivation admits; a
  test compares the two.
- **Blinding.** 32 bytes from the client's cryptographic random source, fresh
  for every challenge and never reused. A phone number has at most fifty bits
  of entropy, so an unblinded digest would let anyone test a guess. Two
  commitments to one number under two blindings are unrelated, so credentials
  do not link claims. The keyed nullifier links them, inside State and without
  the number, and it is derived from the canonical unpadded number alone, never
  from the blinding.
- **Value.** 48 bytes: six little-endian Goldilocks words in lane order. Every
  decoder rejects a word at or above the field modulus and never reduces one.
  The provider signs the digest identity and all 48 bytes.
- **Witnesses.** The number and the blinding live in clearing heap owners at
  the client and at the provider, and the digest clears its scratch.

The number `+15551234567` under a blinding of 32 bytes `0x42` commits to
`087ebe46155a3b3b006b68ed8dbe85eba1758ea13d0765454ca2c591d86ecf8b0f34b3a95ef9eee079e95cf27e3d1c43`.

The digest is **unqualified**. The
[digest security record](fastpq_compact_digest_security.md) establishes no
collision, preimage or hiding bound for the six-lane construction. Binding of
the commitment needs its collision resistance. Hiding needs it to behave as a
random function of the blinding. Neither is established, and this contract
does not claim them.

The choice depends on the profile freeze of task H.2, which selects the
in-relation digest of the shared backend. The commitment therefore carries a
typed digest identity, `PhoneNumberCommitmentDigestV1`. Exactly one identity is
implemented, and a decoder rejects every other tag. If H.2 selects another
digest, it replaces this identity, the frame above and the pinned vector
together. Two identities are never accepted side by side.

What the relation of R.2 must prove about the commitment. None of it is
implemented:

- It knows a number field and a blinding whose exact framed digest is the six
  signed words, which are public inputs.
- The number field equals input slots `1..=16` of the plaintext of the
  receipt's input ciphertext. Slot 0 is the length of the number. The bytes
  are `+`, a nonzero digit and one to fourteen more digits. Every slot after
  the number is zero.
- The keyed nullifier is derived from the same canonical unpadded number under
  the registered PRF key.

A verified credential says nothing about a ciphertext until that relation
exists.

### Records and frames

Every commitment and the signed message is one fixed domain followed by one
canonical Norito frame (`norito::encode_canonical`) of a named record, as in
the [commitments](#commitments) of the V1 contract. Field order is the order
listed, and tests compare each row with the definition in code. No domain of
this table or of the V1 tables is a prefix of another.

| Value | Domain | Frame fields, in order |
| --- | --- | --- |
| Number commitment | the typed frame above | `PhoneNumberCommitmentV1`: `digest`, `value` |
| Provider key identity `PhoneControlProviderKeyIdV1` | `iroha.ram_lfe.v1.phone_control.provider_key` | `PhoneControlProviderKeyInputV1`: `algorithm`, `public_key` |
| Provider policy commitment `PhoneControlProviderPolicyCommitmentV1` | `iroha.ram_lfe.v1.phone_control.provider_policy` | `PhoneControlProviderPolicyV1`: `identifier_policy`, `max_credential_lifetime_ms`, `max_binding_lifetime_ms`, `longer_credentials_expire_by_ms`, `keys` |
| Provider key, inside the provider policy | none of its own | `PhoneControlProviderKeyV1`: `public_key`, `active_from_ms`, `state` |
| Challenge identity `PhoneControlChallengeIdV1` | `iroha.ram_lfe.v1.phone_control.challenge` | `PhoneControlChallengeV1`: `provider`, `network`, `identifier_policy`, `policy`, `beneficiary`, `number`, `client_nonce`, `provider_nonce`, `expires_at_ms` |
| Message the provider signs | `iroha.ram_lfe.v1.phone_control.credential` | `PhoneControlCredentialV1`: `provider`, `network`, `identifier_policy`, `policy`, `beneficiary`, `challenge`, `number`, `issued_at_ms`, `expires_at_ms` |
| Signed credential | none of its own | `PhoneControlSignedCredentialV1`: `credential`, `signature` |
| Control evidence of one claim | none of its own | `PhoneControlEvidenceV1`: `challenge`, `credential` |

The provider key identity commits the algorithm tag and the public key bytes.
The provider key and challenge identities and the provider policy commitment
use the full SHA3-384 of their domain and canonical frame. The signature covers
the domain bytes followed directly by the complete credential frame.

### What the credential binds

| Field | Binds | A validator compares it with |
| --- | --- | --- |
| `provider` | The provider key, by the commitment to its algorithm-tagged public key. | A key of the committed provider policy of the namespace. |
| `network` | The genesis-derived `NetworkId`. | Its own network. |
| `identifier_policy` | The identifier namespace the claim is made in. | The namespace of the claim. State resolves the program of that namespace, and the receipt must name that program. |
| `policy` | The commitment to the complete RAM-LFE policy: function identity, profile, every key and the relation. | The policy State holds for the program of the namespace, which is also the policy of the receipt. |
| `beneficiary` | The `AccountId` that showed control and receives the binding. | The account the claim binds, which is also the beneficiary of the receipt. |
| `challenge` | The identity of the challenge record. It is the nonce. | The presented challenge record. State consumes it once. |
| `number` | The number commitment: digest identity and 48 bytes. | The public input of the relation of R.2. |
| `issued_at_ms`, `expires_at_ms` | The validity interval, in milliseconds since the Unix epoch. | Consensus time, the committed lifetime bounds and the lifecycle of the key. |

The challenge record binds the provider key, network, namespace, policy,
beneficiary, number commitment and expiry again, with the client nonce and the
provider nonce. The credential must repeat each shared field exactly, and its
expiry must equal the expiry of the record.

Changing any bound field invalidates the evidence. Tests substitute each field
in the credential, in the challenge record and in the authoritative context at
once, so that only the provider signature still names the original value, and
verification fails on the signature. The same substituted statement is
admitted once the named provider really signs it.

Rotation of the encryption key changes the policy commitment. An outstanding
credential then matches no policy, and the client repeats the challenge.

Provider keys must use ML-DSA-87. A provider uses a dedicated key for
credentials. Verification checks the complete domain and canonical credential
frame with a 2,592-byte public key and a 4,627-byte detached signature. Other
suites are refused for registration, signing and verification.

### Validity, replay and expiry

`now_ms` is the consensus time of the block that admits the claim. It comes
from committed State and never from the clock of a node. The source is
selected with [open question 10](#open-construction-questions).

- **Interval.** A credential is admissible while
  `issued_at_ms <= now_ms < expires_at_ms`. The expiry is exclusive: the
  credential is admitted at `expires_at_ms - 1` and rejected at
  `expires_at_ms`. There is no skew allowance. A provider whose clock runs
  ahead issues credentials that become admissible later, and one whose clock
  runs behind issues credentials that expire sooner.
- **Lifetime.** The interval is not empty, and
  `expires_at_ms - issued_at_ms <= max_credential_lifetime_ms`, the bound the
  provider policy commits. "Short-lived" means bounded by that committed
  value. The contract fixes no number of minutes.
- **Binding bound.** A binding never outlives its credential. The credential
  and the provider policy bound the binding by the earlier of `expires_at_ms`
  and `issued_at_ms + max_binding_lifetime_ms`, counted from the issue time
  and not from the admission. The policy keeps
  `max_binding_lifetime_ms <= max_credential_lifetime_ms`, because a larger
  value could never apply. The committed credential lifetime is therefore also
  the longest time a number stays bound without fresh control.
- **Earliest applicable expiry.** The expiry of a binding is the earliest of
  that bound and the expiry of everything else the binding rests on: the
  receipt, the opening, the keys and the policy. No bound extends another. The
  result must be strictly after the admission time, or the claim is rejected;
  in particular a credential admits nothing once
  `now_ms >= issued_at_ms + max_binding_lifetime_ms`.
- **Renewal.** The same account renews with a fresh challenge and a fresh
  credential. A renewal replaces the expiry with the earliest bound of the new
  evidence, also when that is earlier, and replaces the provider key and the
  admission time kept for [revocation](#provider-policy-in-committed-state).

Challenge replay is prevented in two places.

At the provider, which validators cannot observe and which is part of the
[trust in the provider](#issuer-compromise): the one-time code is bound to one
challenge record, is accepted once, has a short answer deadline and a bounded
number of attempts, and the provider nonce is fresh.

On the ledger, by rule:

- State consumes `(network, challenge)` in the same atomic transition that
  admits the claim. A second claim with the same challenge is rejected,
  whoever submits it and whichever credential it carries. A rejected
  transaction consumes nothing.
- A credential cannot move to another beneficiary, network, namespace or
  policy: each is signed, and each is committed by the challenge identity.
- A party that copies a presented credential cannot use it. The challenge is
  consumed, and the party knows neither the number nor the blinding the
  relation of R.2 needs.
- State may forget a consumed challenge from its recorded expiry on. The
  recorded value is the expiry of the credential and not the bound of the
  binding, which may be earlier: until the credential expiry the provider can
  sign a second credential for the same record, and only the entry rejects
  it. The expiry is a field of the challenge record and the credential must
  repeat it, so one challenge identity has one expiry for ever. After the
  entry is pruned, every credential that names the challenge is expired, and
  the same challenge cannot return with a later expiry.

### Provider policy in committed State

`PhoneControlProviderPolicyV1` is the provider trust policy of one identifier
namespace. Validators take every field from committed State. A claimant and a
provider supply none. The owner of the identifier policy registers it and
changes it through authorized State transitions (R.4), and only through the
transitions listed below. Each takes the consensus time of the block that
applies it where its rule depends on time, and the rules assume that this time
never decreases. It holds at most 32 keys, in every state.

<!-- phone-control-provider-key-lifecycle -->
| State | A credential under the key is issued with | Existing bindings |
| --- | --- | --- |
| `Active` | `active_from_ms <= issued_at_ms` | Unaffected. |
| `Retired` from `retired_from_ms` | `active_from_ms <= issued_at_ms < retired_from_ms` | Unaffected. Retirement is an issuance boundary. A credential issued earlier stays admissible until it expires. |
| `Revoked` with `compromised_from_ms` | Nothing. Every credential under the key is rejected, whatever its issue time. | A binding is evicted when the credential that supports it was admitted at ledger time `>= compromised_from_ms`. |

`active_from_ms` is kept in every state. Every key transition narrows what is
admitted. None makes a rejected credential admissible, and none restores an
evicted binding:

- **Registration.** A key is trusted from its registration on:
  `active_from_ms` is not earlier than the consensus time of the registering
  transition. An identity that is present in any state is not registered
  again.
- **Rotation.** The owner registers the new key and retires the old one. Both
  may be active for an overlap. A retirement is never backdated:
  `retired_from_ms` is not earlier than the consensus time of the retiring
  transition. A retired key may only retire earlier, and again not earlier
  than the time of that transition, so a retirement whose instant has arrived
  is final. Every credential admitted under a retired key was therefore issued
  at or before `retired_from_ms`. A key that may have signed without the
  consent of its provider in the past is not retired into the past. It is
  revoked.
- **Revocation.** It is terminal for the key identity. A compromised key can
  backdate `issued_at_ms`, so the issue time decides nothing: every credential
  under the key is rejected, and eviction uses the ledger time at which the
  supporting credential was admitted, which the key cannot forge. For a
  renewed binding that is the admission of the latest renewal. When the onset
  of a compromise is unknown, the cutoff is conservative and covers every
  admission the compromise may affect. A cutoff may lie in the past and may
  only move earlier.
- **Removal.** A retired key is removed once
  `now_ms >= max(retired_from_ms + max_credential_lifetime_ms, longer_credentials_expire_by_ms)`.
  Every credential admitted under it was issued at or before
  `retired_from_ms` and lives at most the credential lifetime it was admitted
  under. Its expiry is exclusive, so it has expired at that instant, and so
  has every binding, because no binding outlives its credential. Until then
  the record exists, so the key of a live binding can always be revoked. A
  revoked key is never removed.
- **Lifetimes.** `set_lifetimes` is the only change of
  `max_credential_lifetime_ms` and `max_binding_lifetime_ms` after the policy
  is registered. The new bounds apply to every later admission, and a raised
  bound admits credentials the lower one refused. A binding that exists keeps
  the expiry it was admitted with. When the credential lifetime is lowered at
  consensus time `now_ms`, every credential admitted under the previous value
  expires at or before `now_ms` plus that value. The policy keeps the latest
  such instant in `longer_credentials_expire_by_ms`, which is zero until the
  first lowering, so that the lower value never shortens the wait before a
  removal. A lowering whose instant overflows is rejected. Raising a lifetime
  and any change of the binding lifetime record nothing.
- **Capacity.** A retired key frees its slot when it is removed. A revoked key
  never does, because its identity must stay known to stay untrusted. Each
  revocation therefore takes one of the 32 slots for good.
  After 32 revocations every slot holds a revoked key: the namespace can
  register no key and admits no claim, and its remaining bindings run to
  their expiry. This contract defines no way back. Whether State may replace
  the provider policy of a namespace is decided by R.4, and a replacement must
  not silently trust a revoked identity again.

The rules that reach State are functions of the records
(`PhoneControlEvidenceV1::verify`, `PhoneControlAdmissionV1::consume_challenge`
and `earliest_expiry_ms`, `PhoneControlProviderKeyV1::evicts_binding`, and the
key and lifetime transitions of the policy). Each takes the persisted value
and returns the next value or an error, and tests exercise each at its
boundary. One test runs every order and schedule of an admission, retirements
and lifetime changes over a small range of instants and checks that no key is
removable while a credential admitted under it is live. Where State keeps the
provider policy, the consumed challenges and the key and admission time of
each binding is decided by R.4. The record does not enforce that State uses
the transitions and passes consensus time. That is part of R.4.

### Number recycling and reassignment

Carriers reassign numbers. A binding is evidence about the past: it shows who
controlled the number at `issued_at_ms`.

- **A live binding stays exclusive.** Newer control evidence from another
  account does not evict it. The claim of the other account is rejected until
  the binding expires or is revoked.
- **Bounded expiry.** Every binding expires, at the latest
  `max_binding_lifetime_ms` after its credential was issued. The previous
  holder of a reassigned number cannot renew, because renewal needs fresh
  control.
- **Revocation.** The account that holds the binding, or the owner of the
  identifier policy on a dispute, ends it early through the existing
  `RevokeIdentifier` authority.
- **After expiry or revocation** the number is free. The
  first valid claim admitted in ledger order takes it. Obtaining a credential
  reserves nothing, and a former holder has no priority.

Exposure: after a number changes hands, payments addressed to it still reach
the previous holder until the binding expires or is revoked, for at most the
remaining life of the binding. The owner of the namespace chooses that window
with `max_binding_lifetime_ms`. This contract does not shorten it by detecting
reassignment.

### Issuer compromise

The provider is trusted for one statement: the beneficiary answered a fresh
challenge sent to the committed number. Nothing on the ledger can check that
statement. The provider learns the number of every claimant it serves and can
keep a record of numbers and accounts. The contract does not prevent that.

A party that holds a registered provider key, or a provider that signs without
a challenge, can issue a credential for any number and any account. With it,
that party can:

- claim any number that has no live binding, and receive the payments
  addressed to it, until the binding expires or is revoked;
- choose `issued_at_ms` freely, also in the past.

It cannot:

- evict a live binding, which stays exclusive;
- use a credential on another network, namespace, policy or account than the
  one it signed, or use one challenge twice;
- forge an execution, decryption or derivation proof. It still has to produce
  the proofs of a real claim for the number it takes;
- outlast revocation. Once the key is revoked, every credential under it is
  rejected and every binding admitted from the cutoff on is evicted.

Exposure runs from the compromise to the revocation and is bounded by the
bindings admitted in that window. A namespace with several providers is
exposed to the weakest of them: one key suffices for a claim. The contract has
no threshold of providers.

### SIM takeover

A party that receives the SMS of a number, through a SIM swap, a ported number,
an intercepted message or a compromised handset, passes a genuine challenge.
The provider then issues a genuine credential, and no rule of this contract
can tell that claim from the claim of the subscriber. With it, that party can
claim the number when it has no live binding, including the moment a binding
of the subscriber expires, and then receives the payments addressed to it. The
subscriber cannot renew while that binding is live.

It cannot evict a live binding of the subscriber. The exposure of a subscriber
who keeps a binding live is therefore the renewal: whoever controls the SMS
when the binding has ended can take the number.

Recovery is revocation by the owner of the identifier policy, and expiry. A
carrier check in place of SMS, where a provider offers one, changes who can
pass the challenge and not this analysis. Payments already made to a
fraudulent binding are not undone by revocation.

## Encryption replacement requirements

The [implementation plan](ram_lfe_encryption_replacement.md) records the current
rounded-path noise limit, the RNS-BGV starting candidate that now owns genuine
RNS arithmetic in `iroha_fhe`, packing constraints and ordered implementation
steps. Neither the existing BFV arithmetic nor that candidate is a selected
replacement: no profile is qualified and nothing consumes the candidate.

The replacement must protect both encrypted inputs and the hidden function.
Ordinary HE input confidentiality does not by itself establish circuit privacy
against a key owner inspecting evaluated ciphertexts. This distinction is explicit
in [Hwang, Min and Song's BFV analysis](https://eprint.iacr.org/2025/203).
Choosing a library is also not sufficient to justify malicious-input security:
[OpenFHE's security notes](https://openfhe-development.readthedocs.io/en/latest/sphinx_rsts/intro/security.html)
state the semi-honest scope of its ordinary HE APIs. These are requirements for
the new protocol, not endorsements of an unreviewed construction.

The roles and their collusion assumptions are specified
[above](#roles-and-collusion).
Bind admitted keys and ciphertexts to the precise well-formedness relation;
account for malicious parameters, inputs, repeated queries and visible failures.
Select circuit privacy or an appropriate sanitization construction with explicit
assumptions and quantified leakage. Do not claim that ZK about evaluation hides
information already present in its public ciphertext output.

Parameter selection must jointly cover security, correctness and maximum
program work, as described by the
[HE implementation guidelines](https://eprint.iacr.org/2024/463). Pin the complete
RNS chain, distributions, failure probability, operation/noise bounds and query
budget to the selected profile. Existing degree-64 and single-modulus arithmetic
limits are diagnostic implementation facts, not security targets for a replacement.

The developer facade must choose a supported fixed profile from the compiled program,
own private keys and secure randomness, and preflight bounded resources before
private work. Developers supply their program and data; they do not select ring
dimensions, noise distributions, transcript layouts or deterministic encryption
seeds. Keep key generation, input encryption, evaluation, plaintext opening and
proof verification as distinct typed operations with explicit authorities.

## Required relation

The verifier-owned statement is the canonical `RamLfeReceiptV1`. Validators
derive its policy commitment, network and program from committed State and take
the beneficiary, context, ciphertexts, expiry and replay nonce from the
transaction.
The superseded `RamLfeExecutionReceiptPayload` binds neither the full policy,
the network, the beneficiary, the initialized memory nor a replay nonce, and no
relation may be built over it. A proof must not transfer between two function
identities, two policies or two requests.

Private witnesses must establish the policy's secret commitment, exact hidden
program encoding, initialized register reads, every instruction and memory
transition, output ordering, and exact BFV modular arithmetic and relinearization.
All coefficient, index, quotient, remainder and depth bounds belong in the
relation. Host-side interpreter checks alone cannot establish these facts.

The relation proves the [normalizing lowering](#normalizing-lowering), not an
instruction-by-instruction evaluation. For the tape behind the function
commitment it establishes class membership on the tape, that the evaluated
normal form is the normalization of that tape, and that the encrypted
evaluation follows the [fixed public schedule](#fixed-public-schedule) of the
committed class profile and decrypts, in the 64 padded output slots, to what
the cleartext reference outputs followed by zeros.
These are the `NL-S` rows of the
[obligations](#obligations-of-the-normalizing-lowering). A normal form, a
routing or a refresh placement supplied as an unconstrained witness is not
acceptable. The proof has one shape for each class profile.

The canonical hidden program is a validated immutable shared owner. Its sole
`HiddenRamFheProgramV1` frame contains fixed profile metadata followed by 1..256
48-byte instruction slots: six little-endian u64 words per instruction, with
all unused words zero. The typed builder writes into one bounded clearing tape;
the explicit byte/config readers enforce the same format and reject retired
enum-sequence frames. The owner checks structure only; class membership is a
separate check. The relation must constrain every tag, operand, reserved word,
bound and class limit in this exact encoding. Generic archive decoding is
deliberately unavailable for this secret owner.

The retained diagnostic initializer uses a fixed BLAKE3 derive-key XOF schedule.
A borrowed canonical Norito frame binds the initializer descriptor, policy hash,
secret and associated data. Because it binds the policy hash, its lanes change
when an encryption key rotates; the canonical V1 initializer binds the function
identity instead and uses the same stream and reduction.
Exactly 1,024 bytes become 32 consecutive big-endian
256-bit values, each reduced modulo 257 by 32 fixed byte folds. No library range
sampler or rejection loop defines protocol semantics. The published profile's
mandatory `initializer_descriptor_hash` commits the framing, contexts, dimensions
and bounds. Superseded profiles are rejected rather than assigned another mapping.

Secret commitment and private tape hashing now use separate BLAKE3 contexts and
clearing owned hash/XOF state. The outer policy and tape digests remain properly
typed Iroha Blake2b hashes of public commitments. Policy, program and dependent
output vectors change explicitly; parameter and evaluation-key algorithms do not.
The outer policy commits the canonical `PolicyCommitmentInputV1` frame, in field
order: backend, normalized public-parameter bytes and secret commitment. The PRF
uses the canonical `HkdfRequestInputV1` frame: policy hash, public parameters,
associated data and normalized input. These explicit first-release identities
replace ambient-layout tuples. Borrowed interpreter fields and owned reference
fixtures must produce identical frames; no reference-schema alias is introduced.
Torii hashes the canonical ciphertext frame independently of ambient decoder
flags.
The execution trace comes from the sole interpreter and owns clearing snapshots
of its registers and memory. It is private prover input, not execution evidence.
The future circuit must constrain these exact hash/Norito/fold semantics and all
machine transitions; arbitrary initialized-state witnesses remain unacceptable.

## Implementation and acceptance criteria

1. Replace the insecure exact-lift encryption profile with one whose parameters,
   distributions and failure bounds are derived for the complete workload
   (delivery plan task C.3). Define the replacement statement, witness and
   bounded derivation; retain canonical Norito encoding without a legacy decoder
   or alternate relation.
2. Evaluate through the normalizing lowering under the fixed public schedule
   of the class profile. Emit an owned, clearing execution trace from the
   encrypted evaluator and compare it with the cleartext reference and with
   the cleartext normal form, which supply the independent vectors for all
   eleven instructions and the maximum shapes. Trace generation alone is not
   proof completion.
3. Implement the complete fixed-profile relation over the proof engine selected
   under [open question 1](#open-construction-questions), with a dedicated
   relation identity, canonical key owner and typed verifier. Constrain
   encoding/hash preimages, the initial-state derivation and the memory-blinding
   derivation as well as the machine transitions. Do not use unconstrained
   native arithmetic callbacks.
4. Pass real native positive proofs and direct-witness negatives for altered
   secret/policy/program/parameters/keys, input/output/associated data/receipt,
   omitted or repeated transitions, invalid register or memory access, modular
   aliases, wrong relinearization and incorrect `SelectEqZero`, and for a
   normal form that is not the normalization of the committed tape, a wrong
   coefficient, a moved or dropped gate, a wrong routing and a schedule other
   than the profile's. Demonstrate maximum-shape correctness and the
   worst-case physical noise of the padded schedule independently of logical
   rank. Measure maximum
   proof size, prover/verifier work and memory, test error and unwind witness
   erasure, and record every admission limit the relation changes. An
   independent review of soundness and hiding yields findings and repairs; it
   is not a permission to use the relation.
5. Integrate a canonical Torii producer without caller-selected circuits or keys,
   and one purpose-specific verifier shared by stateless and identifier receipt
   consumers. Test registration, restoration and receipt mutations, including
   on a four-validator network. The genuine verifier replaces the
   unavailable-relation refusal in the change that delivers it: no activation
   step, qualification record or approval stands between the implemented
   relation and its use, and deleting the refusal without the relation is not a
   delivery. Enforce the query limit and the beneficiary-only opening request in
   the same consumers. An execution proof is not a decryption proof: the opening
   needs its own decryption and PRF proofs, and no signature replaces them.

Current source review and implementation status are also summarized in the
[audit matrix](zk_audit_matrix.md). There is no safe adapter-only completion or
payload-hash proof substitute for these requirements.
