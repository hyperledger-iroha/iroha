# Rust transport fixtures for the Makoto observer

The native observer described in `../iroha-makoto/bins/iroha3_peer/README.md` (relative to the Iroha root) connects and maintains its history through its own Makoto implementation. The examples here provide Rust comparison traffic and offline bootstrap inputs.

Build the transport against the same Rust release and feature set used by the
service peer. The adapter uses the Rust SoraNet handshake, signed peer identity
and Sumeragi queues. The Makoto observer reads the canonical Sumeragi messages
and owns certificate verification and its local history.

```sh
cargo build --release -p iroha_core --example makoto_peer_transport
target/release/examples/makoto_peer_transport observer.toml genesis.signed.nrt SERVICE_BLS_PUBLIC_KEY
```

Use a dedicated node configuration with `sumeragi.role = "observer"`, its own
node and transport keys, the independently pinned genesis hash and signing key,
and the service peer in `trusted_peers`. A `data_dir` uses the daemon's normal
node-file loader. Provision its identity files with node initialization. The
service peer must admit the observer's P2P identity. Validator keys in the
signed genesis roster are rejected as observer identities.

Each stdin or stdout record starts with a four-byte little-endian byte count,
followed by one complete Norito `WireMessage`. Requests are sequential.
A `SyncRequest` returns one `SyncResponse` with consecutive metadata beginning
at the requested height. For an available entry a `PayloadRequest` identifies
the entry by instance, height and certified hash. It returns each distinct
`PayloadChunk` once in arrival order, until all rows in that entry's signed
table have been received. The caller validates the manifest, row digests and
assembled payload. Both the direct transport identity and signed origin of each
reply must match the configured service peer. With this request protocol the
adapter has no route for signing or sending consensus votes.

The loopback example serves the checked-in certified history through two
ephemeral SoraNet actors. To compare its output to Rust's canonical records:

```sh
cargo build -p iroha_core --example makoto_peer_loopback
work=$(mktemp -d)
target/debug/examples/makoto_peer_loopback --export "$work/vectors"
target/debug/examples/makoto_peer_loopback <"$work/vectors/requests.bin" >"$work/received.bin"
cmp "$work/vectors/responses.bin" "$work/received.bin"
```
