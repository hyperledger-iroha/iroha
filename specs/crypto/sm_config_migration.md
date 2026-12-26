# SM configuration and signing policy

## Node implementation

Build the daemon with the `sm` feature for SM2 verification. The optional
`sm-ffi-openssl` feature provides preview SM3/SM4 helpers. Run
`cargo test -p iroha_crypto --features sm` on each target architecture.

The node's `[crypto]` settings control local generation and implementation
choices. For example, a node can use these generation defaults.

```toml
[crypto]
default_hash = "sm3-256"
sm2_distid_default = "CN12345678901234"
```

These settings leave transaction hashing, the IVM's omitted SM2 distinguishing
identifier and signing permissions unchanged. The OpenSSL preview and
`sm_intrinsics` settings also leave the protocol rules unchanged.

## Ordinary signing and account controllers

For a new network, author the complete `crypto_admission_policy` in the
genesis manifest before signing. The following example permits two algorithms
for ordinary signatures and controllers.

```json
{
  "crypto_admission_policy": {
    "allowed_algorithms": ["ed25519", "sm2"]
  }
}
```

Use a nonempty list in strictly increasing algorithm tag order. Include every
algorithm the network needs. Controller curves derive from this same list.
Genesis root trust and consensus validator keys have separate requirements.
See the [genesis template](../../defaults/nexus/genesis.template.json) for
the surrounding manifest and the
[policy type](../../crates/iroha_data_model/src/crypto_admission_policy.rs)
for validation.

A running network reads the committed `crypto_admission_policy_v1`. Changes
must follow the network's governance rules. Do not regenerate genesis or
edit a validator's local configuration to authorize a signer.

## Verification

Query `GET /v1/node/capabilities` on every node. Check
`crypto.sm.enabled` for local verification support and
`crypto.sm.allowed_signing` for the committed signing policy. Check
`crypto.curves.allowed_curve_ids` for the derived controller curves.
Test ordinary transaction admission on a staging network with the intended
policy, including rejection of algorithms outside the list.

See the [rollout checklist](sm_operator_rollout.md) for telemetry and
packaging checks.
