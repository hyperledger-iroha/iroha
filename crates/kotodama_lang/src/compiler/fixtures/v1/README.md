# Kotodama compiler test fixtures

The `c001.ko` through `c196.ko` sources are the package-local, compile-time
fixtures consumed by `compiler.rs`. They are tracked at the current
`1db922ca891cf0f1ec8c8487b0975bc6a875c141` checkpoint: 196 files, 38,823
bytes, aggregate SHA-256
`67696695d5325f3c8e0299d7165062c90bd38724731a31337f180c6d2937472f`.
The aggregate hashes each lexical filename, a NUL separator, then its exact
bytes.

The exact opening `compiler.rs` preimage has SHA-256
`df6c8144a82b4e8d1cececf7561ca3dd188f162e5b2dd6c0a8ba0d4102c55365`.
`inventory.v1.tsv` maps every one of its 254 opening test wrappers,
including attributes and order, to either a retained wrapper or stable typed
registry case IDs. The static Kotodama source-registry guard checks fixture
packaging, hashes, one consumer per fixture, and exact logical inventory parity.

The audited 21,051-line closing source has SHA-256
`9abd164d3edd7170e99e80271a04fa26c47077612a4fc699f022e5fe539870d5`.
The inventory, SHA-256
`870abc4f92d54620fe7fb4656a916082f830227ad9fdfbfbe0497b47ba08e8d9`,
maps 244 opening owners to 292 stable case IDs. Seventeen concrete internal
runners replace 203 internal libtest wrappers. Ten opening wrappers remain:
the nine names selected outside the fixture/inventory/status evidence and the
one wrapper carrying an additional lint attribute. The external-name scan
covered workflows, scripts, code, and documentation; no other executable
selector was found. The exact ordered 203 internal case IDs hash to
`dad2afbb6e63ad0790983d83e8c51dbdac9bf43932323cc5c01f361d6dd0f451`.
