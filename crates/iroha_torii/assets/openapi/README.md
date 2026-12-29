# Canonical Torii OpenAPI asset

`torii.json` is the package-local, byte-for-byte authority served by Torii's
complete release feature profile. Its pinned preimage is revision
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`.

- byte length: `2,396,936`
- line count: `74,310`
- SHA-256: `bedcf2319a4f2fd861ded70907631c2b71a922d05fddbbf42bd56e46235f9345`
- ordering: exact canonical release-artifact byte order
- package consumer count: one production `include_str!` in `src/openapi.rs`
- release mirrors: `artifacts/openapi/torii.json` and
  `artifacts/openapi/versions/current/torii.json`, both byte-identical

`src/openapi/logical_case_inventory.tsv` pins the 69 opening logical OpenAPI
cases, their attributes, assertion counts, assertion-sequence hashes, and
coverage mode. Schema-only cases are covered by the immutable canonical bytes;
cross-component cases remain executable against route catalogs, constants,
serializers, decoders, and rejection metadata.
