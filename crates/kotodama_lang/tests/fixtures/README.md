# Kotodama diagnostic fixtures

These versioned package-local Norito JSON assets replace audited Rust test
tables without changing the source strings, expected diagnostics, or their
order. The opening checkpoint is
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`.

| Consumer | Opening Rust preimage | Closing Rust source | Asset | Cases | Bytes | Ordered-name SHA-256 |
| --- | --- | --- | --- | ---: | ---: | --- |
| `compile_fail_goldens.rs` | `ee8d9cfb6a0f3819a07a6ddb7cf4204fe99bf5463b296e51f59ffee55ecdd525` | `878a70ddf441c1e0c5e299d266ec71bf9991f869d2c267f593101f8b82165c19` | `compile_fail_goldens_v1.json` (`714bf268b6fdcc4f8db8a3d312a445acaf1e598e6c5865c92a703a2e180faacf`) | 59 | 17,958 | `f01349e5d56c7e0e0600d912dd38dd64b7d63295a6e1c5f0c2b6b794dc367f58` |
| `compile_fail_goldens.rs` | compiler `df6c8144a82b4e8d1cececf7561ca3dd188f162e5b2dd6c0a8ba0d4102c55365` plus semantic `cf69c6f8f0e9c96a71cdd1ac310ca01ebbfd113dd55dc745287d674aa460eb16` logical owners | same closing source above | `semantic_goldens_v1.json` (`7df4753228ffbe91fd6cfa072a410a6c0930bf3f9013df03a4f0dd43a6b8b1b7`) | 222 | 79,091 | `c60dec3a853899d87138d034cb1a85b13b3d6a6bc38579a1ed7eaeb99830e6f6` |
| `secret_security_diagnostics.rs` | `f81b80a52fced048d97c73fdd0b07053f93385b1285fc1a6090aa0e9de3d1e61` | `d066afcffd49aa4c3278e5a4a98d6babce513598ae97f7c26adb364b9c94d587` | `secret_security_diagnostics_v1.json` (`159eaef127b63091ca592c0e30361c643177092283d2b0281fd1133d2a062aa2`) | 13 | 4,367 | `8300f85b7ab5419e96f8c239977a39942465a6ee6033a8d1f628694f96bb4ebe` |

The compile-fail and secret-security names exactly match their opening static
tables. The semantic catalog retains the opening compiler/semantic owner order
and adds three audited invalid inline-ZK-builder rows that have no opening
wrapper. Every asset has exactly one `include_bytes!` consumer. The static
guard pins all source and asset bytes, schemas, ordering, provenance, package
membership, and consumer counts.
