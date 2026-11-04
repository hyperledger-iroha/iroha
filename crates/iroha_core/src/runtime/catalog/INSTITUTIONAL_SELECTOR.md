# Institutional selector source

`institutional_selector.json` is immutable release source consumed by `ReleaseCatalog::build`.
It is either `null` (no institutional candidate) or the complete strict native JSON encoding
of `InstitutionalFeeWindowPolicyV1`. The file is bounded to 64 KiB; the native model validates
the exact network, canonical ordered multisig accounts, schema and 86,400,000 ms window.

The default source intentionally qualifies no accounts. A candidate release must include its
reviewed FI/CBSI selector in its captured source before compilation and qualification. Do not
substitute environment variables, node-local runtime policy, aliases or guessed account IDs.
Changing this source changes the release's catalog, exact definitions and release identity.
It does not change the baseline or any committed selection. Publication, support attestation
and activation still use the existing governed change-set protocol.

All mapped implementations bind the new fee services profile. Their native handler lookup
uses the exact original module recorded by the builder, preserving any explicit rebinding
handlers. Unknown definitions remain unsupported. No frozen layout/catalog pin is regenerated.
