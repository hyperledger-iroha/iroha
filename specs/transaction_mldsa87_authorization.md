# Governed ML-DSA-87 transaction authorization

A root selects the immutable signing definition before interpreting the signed transaction metadata field `iroha_transaction_authorization_definition`. Its value is a JSON string containing the definition ID as exactly 64 lowercase hexadecimal digits. Selection and the original member's authorized key enrollment come from committed State. The standard transaction verifier retains its original meaning for all metadata when the root uses its baseline definition.

A registered single-key account manages its own enrollment by signing a transaction containing only `SetMlDsa87TransactionKeyV1`. The instruction must name the current generation. The first installation creates generation one. Each rotation or revocation advances it once. Only revocation may consume the final representable generation, so every live enrollment has room for its owner to revoke it. The member must revoke a live key before unregistering or rekeying its account. An ordinary crypto policy update must keep that member's original algorithm admissible until revocation. A new enrollment or rotation also checks the ordered successor policy, so an earlier change in the same block cannot strand the key. A revoked row places no constraint on the algorithm policy. The revoked generation remains in `world.mldsa87_transaction_keys` under the original account ID, including after the same ID registers again. Snapshot restore checks both retained State cuts for the original storage and a registered member for every active key. Governance must retain the original revocation route while a key is active and the stored generations for replay protection after revocation.

Governance activates `iroha.transaction.mldsa87.v1` through a change set that installs the enrollment table, binds the key-management instruction and selects the `transaction_authorization_mldsa87_v1` execution service. The marker names the implementation bound to `iroha.transaction.mldsa87.key.set.v1` in the authenticated selection. A client can build an ordinary `TransactionBuilder` with the original authority, instructions and fee intent, call `sign_with_mldsa87_definition` with the selected implementation and enrolled members, and submit the resulting `SignedTransaction` through the existing transaction endpoint.

Torii and peer gossip verify marked external transactions against the committed root and its member enrollments before admission. Block validation checks the signed definition against the predecessor governing that block, including the predecessor of a same-height replacement. Execution authenticates the carrier under the block-start selection, then checks each enrolled generation on its transaction overlay. An earlier rotation or revocation in the same block therefore takes effect before a later transaction can use that key. Genesis and sealed carriers retain their original signature rules.

The existing Norito V1 transaction carries both the signed metadata and the member proof bytes. This signing definition assigns a fixed layout to the opaque signature field. A single account has one proof. A multisig controller uses the canonical ordering of original member identities, their original weights and threshold. Its primary proof must equal the first proof in the bundle byte for byte. Each selected transaction must have at least one ML-DSA-87 signer. Registered multisig accounts still use their governed propose and approve operations. A weighted proof authorizes direct submission only for the instruction envelopes that the root already permits for that multisig authority.

| Kind byte | Subsequent fields in order | Exact total bytes |
| --- | --- | --- |
| `00` | Signature of the original account algorithm over the ordinary transaction payload hash | 1 plus that algorithm's signature width, at most 3,310 |
| `01` | Eight-byte unsigned little-endian enrollment generation, 2,592-byte FIPS 204 public key, 4,627-byte FIPS 204 detached signature | 7,228 |

Generation zero, unknown kinds, padding, trailing data and wrong lengths are invalid. In the ML-DSA-87 frame the generation occupies offsets 1–8, the public key 9–2,600, and the signature 2,601–7,227 (all offsets zero-based and inclusive). The key and signature are the FIPS 204 fixed octet strings. The original account algorithm registry assigns tags 0 through 10. An ML-DSA-87 member still has an original controller identity from that registry.

The enrolled key digest is the Iroha hash of the concatenation of ASCII `iroha:transaction:ml-dsa-87:enrollment-key:v1`, one NUL byte and the exact public key. The FIPS 204 context is ASCII `iroha:transaction:ml-dsa-87:authorization:v1`. Use the context bytes exactly as written, with no trailing NUL. Its message is the 32-byte Iroha hash of the following fields concatenated in order.

1. ASCII `iroha:transaction:ml-dsa-87:signing:v1` and one NUL byte.
2. The 32-byte immutable signing definition ID.
3. The 32-byte ordinary typed transaction payload hash, covering the original authority, signed definition marker and complete transaction payload.
4. The 32-byte typed Norito hash of the original member's `iroha_crypto::PublicKey`.
5. The eight-byte little-endian enrollment generation.
6. The 32-byte enrolled public-key digest.

Classic members remain subject to the root's ordinary algorithm admission policy. The model verifies every signature and returns the ML-DSA-87 members in canonical order. Before authorizing execution or replay, State checks each of those original members, generations and key digests against its selected enrollment. In the baseline model, canonical requests and account signatures retain their original widths. The selected transaction's resource calculation accounts for its own proof frames, including the duplicated primary proof of a multisig transaction.

For an interoperability check, use definition bytes `23` repeated 32 times, payload hash bytes `67` repeated 32 times, original Ed25519 key `d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a`, generation `0x0102030405060708`, and public key bytes `2a` repeated 2,592 times. The original member hash is `cca55315483b059e33765dc80a6b63603bd1a34f094822245d84a4aa4aa2e59b`. The message passed to FIPS 204 in the signing context above is `d908ce0e244639fd9154c857f2b10407abd97349ef043b4823bd960285bdf417`.

## Transaction resource limits

At a height where the root admits the signing service, the maximum required transaction context for one privacy action is 15,149 fixed bytes plus 22,309 bytes per permitted signer. Add the action's canonical envelope length to obtain its transaction bound. With original V1 authorization the same calculation uses 7,193 fixed bytes and 14,470 bytes per signer. The measured selected bound includes the original account controller, every enrolled member's 7,228-byte proof, the duplicated primary signature, the signed definition marker and the canonical Norito length prefixes.

Activation, restored State, and committed parameter changes check the applicable bound against the transaction cap at each effective privacy-policy height. Private-settlement Register reserves the greater of its complete future Finalize and Abort frames using the active authorization. A staged lock retains the original 4 MiB cleanup ceiling and its 16 permitted signers through restriction or removal of the service.
