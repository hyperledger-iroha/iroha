# Torii node capabilities

`GET /v1/node/capabilities` advertises the runtime ABI, data model version,
signed transaction schema, cryptography settings and query capabilities.
This partial response omits `query`. It shows an x86-64 node with SM2
verification available, default local settings and a committed signing
policy that allows only Ed25519.

```json
{
  "abi_version": 1,
  "data_model_version": 5,
  "signed_transaction_schema_hash_hex": "7ab5ff9c572efb316deac478f19209c5",
  "crypto": {
    "sm": {
      "enabled": true,
      "default_hash": "blake2b-256",
      "allowed_signing": ["ed25519"],
      "sm2_distid_default": "1234567812345678",
      "openssl_preview": false,
      "acceleration": {
        "scalar": true,
        "neon_sm3": false,
        "neon_sm4": false,
        "policy": "scalar-only"
      }
    },
    "curves": {
      "registry_version": 1,
      "allowed_curve_ids": [1],
      "allowed_curve_bitmap": [2]
    }
  }
}
```

## Reading the response

- `abi_version` is the IVM ABI accepted at admission. Kotodama targets ABI V1.
- SDKs require `data_model_version` to equal `5` before submission.
  `signed_transaction_schema_hash_hex` identifies the Norito frame for
  `SignedTransaction`. That identity alone cannot distinguish the
  [account commitment layout](../account_id_commitment.md).
- `crypto.sm.allowed_signing` lists ordinary signing algorithms in canonical tag
  order from the committed `crypto_admission_policy_v1`. The same policy
  determines `crypto.curves.allowed_curve_ids` and `allowed_curve_bitmap`.
  Bit `i` represents [curve ID](../references/address_curve_registry.md) `i`.
  Ed25519 uses ID `1`, so its bit has value `2`.
- `crypto.sm.enabled` reports whether this node can verify SM2 signatures.
  In this example SM2 is implemented and the chain permits only Ed25519.
  `default_hash` and `sm2_distid_default` are node-local generation defaults.
  They have no effect on transaction hashing or admission. `openssl_preview`
  and `acceleration` describe local backend settings and capabilities.

See the [Torii response implementation](../../crates/iroha_torii/src/runtime.rs)
and [local configuration defaults](../../crates/iroha_config/src/parameters/defaults.rs).
`GET /v1/runtime/metrics` reports ABI and upgrade lifecycle metrics.
