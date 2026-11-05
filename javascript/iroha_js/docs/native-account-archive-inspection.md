# SORA Nexus native account archive inspection

`ToriiBrowserClient.inspectAccountIdentity` continues to issue the existing opaque
in-memory account identity. Its authenticated native response now requires
`account_id_norito_base64`: the complete canonical native Norito AccountId frame.
Predecessor response shapes fail closed. Requests retain a 4096-byte limit; HTTP
success and error bodies are bounded to 16384 bytes, and decoded account frames
to 4096 bytes.

The frame reader requires the current native AccountId schema identity, NRT0
version, canonical layout flags, reserved byte, exact payload extent and CRC64.
It retains a detached bare payload in a separate private WeakMap. It does not
reinterpret `canonical_hex`, parse an I105 literal, encode an account, or expose
the retained archive on the public handle or existing internal identity record.

The internal `requireToriiNativeAccountArchiveMatch(identity, binding, bytes)`
requires the actual SDK-issued handle and exact account, branded network and
canonical authenticated Torii base URL (including path). It compares the private
archive against copied exact bytes decoded from a native original, raising on
mismatch and returning `true` on equality. Copied, JSON-roundtripped, caller-built
or foreign-module handles cannot establish identity. Callers must supply bytes
freshly decoded from the exact native original, not an untrusted projected view.

Inspection relies on the configured authenticated native service for semantic
literal/controller/archive coherence. Frame integrity checks do not reproduce
the Rust account codec or prove that an arbitrary callback's coherent-looking
response came from that service. A match proves this narrow native identity join;
it does not establish registration, institutional membership, quorum, quote
validity, fresh signing permission, monetary execution or finality.

The Rust fixture emits the single-key and multisignature account frames used by
the SDK tests. Both use the AccountId type identity
`60e81473aed0a1276f1c5776d0f69c38`. The scope fixtures contain the exact native
bytes for Global, DataSpace(0), and DataSpace(u64::MAX).
