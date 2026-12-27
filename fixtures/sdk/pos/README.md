# Signed POS example fixture

`manifest_v1.json` is shared by Swift and Android example unit tests. Its
operator is the public RFC8032 testvector1 key; all data is synthetic. It does
not establish device or monetary-authority qualification.

The envelope contains exactly `operator_public_key` (the operator's 32-byte
Ed25519 key, 64 lowercase hex digits), `operator_signature` (128 lowercase hex
digits) and `payload_base64` (canonical padded base64), sorted in compact ASCII
JSON with one final LF. Its signature covers the exact payload bytes; the key is
outside them. A parser first requires the account of the carried key to be the
payload's operator, byte for byte (`AccountId::new(key) == operator`,
`specs/account_id_commitment.md` section 6.2), and only then verifies the
signature under that key; it never reads a key out of the operator's ID. That payload
uses schema `iroha.example.pos-manifest.v1` and compact, sorted UTF-8 typed JSON
without slash escaping or a final LF. All displayed fields come from it.
Unknown/duplicate fields, alternate number spellings and unsigned outer fields
are rejected. The operator is a canonical single Ed25519 I105 account, the account of
the carried key.
