# Institutional native original readers

`inspectInstitutionalTransactionOriginalV1` reads one native maker or checker
transaction without constructing or signing it. The caller supplies its independent
NetworkId, deployment prefix, Ed25519 public key and exact retained terms frame.
The reader requires one Propose/Approve instruction, a nonzero transaction nonce,
nonzero TTL, empty metadata and absent attachments. It validates native frame
schemas, compact lengths, CRCs and complete extents, and binds the supplied terms
to the embedded maker bytes or checker terms commitment and payer archive.

`inspectInstitutionalSignedOriginalV1` accepts only the canonical native NRT0
SignedTransaction frame. It compares the extracted payload with the exact retained
payload, applies the same structural reader and verifies the Ed25519 signature
under the independently selected key. It never strips a frame heuristically or
reconstructs a signed original. Reading historical bytes does not renew a deadline
or permit a fresh signature.

Both APIs enforce a 256 KiB input bound and return lossless decimal integer fields.
Account, asset and execution-expectation identities are exact canonical archives,
not parsed I105 strings. A result does not establish literal user-intent equality,
proposal occurrence derivation, authenticated policy selection, signer membership,
current freshness, monetary execution or finality. Those joins remain mandatory
before a portal activates financial signing. Cancellation requires its separate
native quorum wrapper reader; direct member-signed Cancel is refused here.

Schema constants are pinned to actual compiled native maker and action captures,
not inferred from a JavaScript encoding. Positive signature tests use only retained
native fixture signatures. Byte mutation tests are rejection tests and confer no
native authority.

`inspectInstitutionalCancellationWrapperV1` reads the exact retained native
MultisigProposalValue frame, with a 64 KiB bound, and checks the selected network,
occurrence, one Cancel target, original lifetime and ordered distinct approvals.
`inspectInstitutionalCancellationTransactionOriginalV1` requires an explicit
`cancel_propose` or `cancel_approve` selection. It reads the native custom wrapper
JSON losslessly without numeric reserialization, binds the reviewed literal payer,
selected nonce or occurrence/fingerprint, and the exact native Cancel target.
Approval requires the retained wrapper and a signer absent from its original
approvals. Outer transaction nonces are nonzero and TTL is at most 60 seconds.

`inspectInstitutionalCancellationSignedOriginalV1` applies that same explicit
cancellation reader inside the shared strict NRT0 envelope verifier. It requires
byte equality with the retained payload and a valid Ed25519 signature under the
independently selected key. There is no frame, operation or version-byte fallback.
The signed original and payload are returned as detached exact copies; reading an
expired original does not renew it. The 256 KiB transaction bound also applies.

All cancellation results retain `status: "structural-only"` and
`unresolvedNativeJoins`: native cancellation occurrence derivation, native
instruction-vector fingerprint derivation, reviewed I105 payer equality with its
binary archive, and current registered multisig policy/distinct-signer/quorum
authority. Propose outputs named `expectedCancellationProposalIdHex` and
`expectedInstructionsHashHex` merely preserve caller selections. Signature
validity does not resolve these joins or authenticate an institutional quote.
These APIs do not enable financial signing, execution or finality for SORA Nexus.

Portable regression fixtures preserve the exact compiled native checker capture
(prefix 753) and action capture (prefix 369). The latter includes genuine retained
cancel_propose and cancel_approve test-key signatures. They qualify structural
reading and signature verification only, not monetary or production authority.

## Submit a retained institutional original

After authenticating the custody receipt, matching the active operator and binding the native commitment preimages, call `ToriiBrowserClient.submitVerifiedInstitutionalTransactionV1` with the receipt's exact operation, signed archive, unsigned payload, pipeline hash and signed archive SHA-256. Supply the original reader constraints, the independently selected HTTPS Torii origin, `method: "POST"` and `path: "/v1/pipeline/transactions"`. The client checks the original signature and requires its constructor's network, prefix and origin to match before it sends the native version-1 wire once. An optional AbortSignal covers dispatch and the response.

The client asks Torii for a minimal acknowledgement and requires an empty HTTP 202 body. It returns `{status: 202, pipelineHashHex}`. The hash comes from the exposed Torii identity headers after equality with the retained hash. It is null when the browser sees neither header. An error after dispatch can leave the submission outcome uncertain. Use the original hash for native finality recovery. A 202 acknowledges transport admission. Settlement requires certified execution evidence.
