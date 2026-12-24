# Spartan wallet ML-DSA exchange

This experimental Android and Rust API adds ML-DSA-65 authentication to a
Spartan exchange. A recipient still verifies the original monetary proof.
There is no parallel balance, spend counter or settlement route. No network
definition, operating wallet profile or ledger acceptance rule selects this
API. The underlying recursive Pasta proof, P-256 credentials and account
authorization retain their existing assumptions. The exchange adds no
confidentiality or protection against rollback of custody state.

## Trust and enrollment

The application must obtain the current policy and issuer public key from an
independently authenticated source. The 32-byte parameter ID identifies the
installed relation. The 32-byte policy digest must commit to the allowed
installation generation, network, issuer authority and current revocations.
A parameter ID alone cannot identify a program generation. Reject missing or
stale policy, invalidate outstanding reviews when policy changes, and
reprovision both authorizations before continuing. Never take a trust root
from a payment record. Policy distribution and issuer service operation are
external dependencies.

1. Use `KagemushaAndroidPqKeyV1.create` with a fresh, nonzero 32-byte issuer
   challenge. Persist its opaque handle with the wallet's protected local
   metadata. Reopen with the independently pinned public key. The adapter
   requires Android API 37 and hardware keystore feature version 500 or
   higher, an original hardware-generated signing key and the wallet backup
   policy. It refuses an unavailable key. See the
   [Android ML-DSA requirements](https://developer.android.com/reference/android/security/keystore/KeyGenParameterSpec).
2. Submit the original attestation chain, public key, Spartan credential and
   `enrollmentProof` to the issuer. The issuer must authenticate enrollment
   and the original SPKI, chain, trusted roots, revocation, hardware policy,
   app identity and challenge. Verify the proof using
   `IrohaPeerSpartanPqAuthorityV1.verifyPossession` and consume the challenge
   once. Local readback alone cannot establish those guarantees. A JVM issuer
   service must install the matching `connect_norito_bridge` library for its
   platform on `java.library.path`. Without it the call throws
   `IllegalStateException` and admits nothing.
3. After admission the issuer signs `authorizationDigest` for each exact
   credential and key. Each participant needs both credential originals,
   the two device public keys and their issuer authorizations. An open
   Request does not commit to a particular payer. The current Android API
   requires both authorizations to construct the exchange.
4. Create `KagemushaSpartanPqWalletV1` over the admitted caller-owned
   `KagemushaSpartanWalletV1`. The local key determines the role.
   Native preparation independently verifies the issuer signatures and
   compares the complete local credential with the admission held by the
   selected slot. The application remains responsible for selecting and
   refreshing the authority. No on-chain issuer registry is introduced.

## Message contract

All signatures use pure ML-DSA-65 with empty context over a 48-byte signing
message. Public keys are 1,952 raw bytes and signatures are 3,309 bytes.
Kotlin and Rust verify them with the same native implementation.
Let `H` be SHA-384, `||` concatenation, `N` a single zero byte, `A` the
parameter ID, `D` the policy digest, `I` the issuer public key, `C` the
596-byte Spartan credential and `K` its ML-DSA public key. Domains are ASCII.

```text
authorization = H("IROHA-KAGEMUSHA-SPARTAN-PQ-ENROLLMENT-V1" || N ||
                  A || D || H(I) || H(C) || H(K))
possession    = H("IROHA-KAGEMUSHA-SPARTAN-PQ-POSSESSION-V1" || N ||
                  challenge || authorization)
endorsement   = H("IROHA-KAGEMUSHA-SPARTAN-PQ-V1" || N || stage ||
                  A || D || H(I) || H(C_receiver) || H(K_receiver) ||
                  payer_credential_hash || payer_key_hash ||
                  H(Request) || payment_hash || status_hash)
```

Each present hash covers the exact original bytes. Missing hashes are 48
zero bytes. Stages are single bytes. Each stage must verify independently.
Reauthorizing the same wallets under another policy or issuer cannot carry
an old Request, Payment or CreditStatus endorsement into that new policy.
Resolve outstanding debits under their original policy before rotation.

| Stage | Signer | Payer hashes | Payment hash | Status hash |
| --- | --- | --- | --- | --- |
| 1 Request | Receiver | absent | absent | absent |
| 2 Payment | Payer | present | present | absent |
| 3 CreditStatus | Receiver | present | present | present |

`IrohaPeerSpartanPqMessageV1` uses the Norito schema
`iroha.kagemusha.spartan.pq.Message.v1`, COMPACT_LEN only, uncompressed, no
padding. The two fields are length-prefixed raw bytes of the original
uncompressed Spartan v3 IPM1 message and its endorsement, in that order.
Decode with the expected kind. Checksum and framing validation convey no
authorization. A maximum 12,182-byte Payment produces a 15,535-byte outer
record. The ordinary peer limits remain unchanged. Use a separate bounded
record transport and reject unsigned input. Do not strip a failed
endorsement and retry with another profile.

## Wallet flow and recovery

* The receiver calls `issueRequest` and stores the durable request ID.
  The payer calls `prepareSend`, displays the returned native review, uses
  `beginDebitConfirmation` and completes the normal protected operation.
* Preserve the review's operation ID before execution. After durable release,
  call `releasedPayment` with the same request. Native verifies the payment,
  exact payer enrollment and quote before the hardware key signs. A null
  result has no deliverable output. On interruption retry the same ID.
  Never repeat a debit to replace a missing endorsement.
* The receiver calls `prepareReceive` with its request ID and both signed
  records. Native checks the exact persisted opening, signatures, originals
  and installed proof before the normal Receive review. Execute the review
  and recover `releasedCreditStatus` with the exact received Payment.
* The payer calls `verifyCreditStatus` against the same released Send.
  Only `CREDITED` allows `prepareArchiveSent`, which also requires an
  authenticated five-family installation with the ArchiveSent program.
  The four-family test below stops at verified credit. A verified `BURNED`
  conveys no right to refund or resend. A lost signing key after a durable
  debit can strand delivery. Preserve the operation and follow issuer
  recovery policy. Signatures can change on retry. Identity and replay
  checks use the unchanged original operation and IPM1 bytes.

The native implementation lives in
[`kagemusha_spartan_native::pq`](../crates/iroha_core_zk/src/kagemusha_spartan_native/pq.rs)
and the [account owner](../crates/iroha_core_zk/src/kagemusha_spartan_native/account.rs).
The added JNI methods require a matching native library. No app selects this
flow automatically.

## Local Load verification

The Rust owner exposes [`FutureRuntime::prepare_pq_load`](../crates/iroha_core_zk/src/kagemusha_spartan_native/pq/funding.rs)
for explicitly selected Loads. Keep the authenticated Global finality
verifier and the issuer-approved ML-DSA-65 roster for the grant height
separate from the evidence. The verifier must have advanced to that
decision. The owner checks the retained tip, signed transaction, successful
execution output, instruction and counted event inclusion against the
installed network, chain, enrolled account and saved Load plan. It derives
the original receipt and compact finality certificate and calls the ordinary
Load preparation path. Advance, durable release and replay checks still apply.

This separate Rust entry point adds a check at the funding wallet only.
It cannot prove to downstream recipients that an ancestor used this entry
point. Android does not select it. The account signature, original finality
checks and hardware approval are still required. The caller must enforce
roster provenance, freshness and revocation independently.

## Reproduce the two-wallet exchange

Use a fresh, private local directory for each run. Generate the signed
four-family programs with the [full recursive chain](../experiments/kagemusha-spartan/README.md#reproduce).
From the repository root, set `run_dir` to that run's absolute path, then run

```sh
export KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS="$run_dir/native-device"
export KAGEMUSHA_SPARTAN_PQ_ORIGINALS="$run_dir/pq-originals"
export KAGEMUSHA_SPARTAN_PQ_OUTPUT="$run_dir/pq-signed"
cargo test --manifest-path experiments/kagemusha-spartan/Cargo.toml --offline --release --lib \
  native::device_fixture::tests::export_spartan_pq_exchange \
  -- --ignored --exact --nocapture --test-threads=1
cargo test --locked --offline --lib -p iroha_core_zk \
  kagemusha_spartan_native::pq::real_exchange::signed_spartan_exchange \
  -- --ignored --exact --nocapture --test-threads=1
export IROHA_NATIVE_LIBRARY_PATH="<absolute directory of the same-source host connect_norito_bridge>"
(cd kotlin && ./gradlew --offline :core-jvm:replaySpartanPqExchange \
  --args="\"$KAGEMUSHA_SPARTAN_PQ_OUTPUT\"")
```

The first test uses two freshly proved wallet histories, fixture funding
and software receipts. The second authorizes fresh ML-DSA test keys and
requires a verified credit. It also checks a wrong signer and a freshly
endorsed reversal of the verdict with the original recursive proof. Only
public test evidence is exported. The JVM replay reads issuer inputs from
that trusted local test export, verifies both authorizations, round-trips
all three Norito records and checks the Rust signatures. Never configure a
real wallet from the test issuer or its exported trust inputs.

The separate `native::device_fixture::tests::measure_spartan_pq_first_leg`
test takes only the signed program directory. It times the original proof
operations with fresh entropy in one process. Android high-water memory
includes both wallets. Hardware approval, ML-DSA signing and durable wallet
storage are outside that measurement.

## Outstanding qualification

TODO: Supply an authenticated policy source, reviewed attestation and
issuance policy, signed installation and supported physical devices. Run the
same funded local test chain on both profiles with cold recovery, recording
Send and Receive latency through durable release, peak process memory and
end-to-end delivery. A 4 GB phone and measured Spartan baseline are required
for a speed claim. Separately qualify a quantum-resistant monetary proof,
funding, custody and settlement before making any end-to-end PQ claim.
