# Tests

## Dynamic validator membership (Linux)

For [#3320](https://github.com/hyperledger-iroha/iroha/issues/3320), build
with `TESTING=ON` and RocksDB. From the repository root, using Bash, jq,
GNU coreutils and Docker:

```sh
cmake --build build --target irohad iroha-cli upgrade_probe
docker pull ubuntu:26.04  # or set RUNTIME_IMAGE to match the build ABI
docker build -t iroha-locust-test:latest test/load  # pinned public Python SDK
timeout 240 test/system/peer-membership/run.sh build
```

The test generates keys and signs a one-validator genesis. It commits `1.00`
coin on that validator, submits `AddPeer`, then starts the joiner with the
same genesis, an empty store, and both addresses in `initial_peers`. Before
any further submission, the joiner must serve the same height-3 tip, balance
and `COMMITTED` status for `AddPeer`. A signed `CreateAsset` must then reach
`COMMITTED`, with `GetAssetInfo` returning `joined#test` on both peers. The
shared upgrade probe compares the full height-4 block payload hash and
requires a height-overflow error at 5, not just a matching earlier block.

Each run uses an internal Docker network without host ports. Logs, public
configs, binary and ledger evidence remain under `build/iroha-membership-*/evidence`;
the exit trap removes containers, network, keys and stores. `SDK_IMAGE` and
`RUNTIME_IMAGE` may be set to prebuilt image digests; the test never pulls.
This qualifies Linux containers, not the historical Windows/WSL environment.

For the [#3145](https://github.com/hyperledger-iroha/iroha/issues/3145)
control, use `timeout 300 test/system/peer-membership/run.sh build compare-ports`.
It runs the same daemon binaries, genesis, disposable keys, configs and SDK
commands on **two fresh networks and sets of stores**. Only the endpoint
registered in `AddPeer` changes; even the joiner's `initial_peers` is unchanged.
With `peer1:50051` the original validator must log a round-4 vote send, a
consensus RPC failure on port 50051 and a 1/2 vote. The SDK must observe an
acknowledged, nonterminal `CreateAsset` over 15 seconds, while signed tip
queries still find the original validator at 3 and the joiner at genesis.
With `peer1:10001` the joiner must catch up before submission, both peers
must pass the height-4 asset checks above, and YAC must count 2/2 votes for
that exact block hash. This distinguishes a wrong service endpoint from
a generally unreachable container, without claiming a historical YAC fix
or attributing #3320 to the same cause.

On Linux x86-64 at `3daf466b4d` (RocksDB, Python SDK 1.6.0.2), the
standalone run committed `joined#test` on both peers at height 4,
hash `c97c5759675f2b3baafab8cd09212298ceff1e35ea8be6656487bdc22b4f4c4b`.
In the paired run the wrong port left the asset transaction at
`ENOUGH_SIGNATURES_COLLECTED` and YAC at `(4,0)`, 1/2 votes. The correct
port produced 2/2 at `(4,5)` and both peers served height 4, hash
`20257ffa33ec8d4410ad63d856437d682b171f0f19303946f1fa8b254fcbd267`.
New runs have fresh keys, timestamps and hashes.

## Linux release packages

After the Release build and `cpack` have produced the three component `.deb`
files, run the following in a **fresh disposable Ubuntu job container as root**:

```sh
test/packaging/make-upgrade-debs.sh build build/upgrade-test
test/packaging/check-debs.sh build build/upgrade-test \
    vcpkg-build/installed/x64-linux "${features:-normal}"
```

The first command reruns the real DEB generator outside the publishable
`build/*.deb` set. Its legacy fixtures have the original `iroha-*` identities,
no `Conflicts`/`Replaces`, and the actual daemon, shepherd and SDK file lists.
They model the historical metadata; they are not historical release assets.
The second checks each Release component's identity and alternatives, compiles
and runs a signed-transfer consumer from the staged SDK `.deb`, and exercises
APT: install the legacy set, replace it with the requested variant's RC, and
upgrade all three components to final without a downgrade or removal. It
checks the new owners of the installed binaries and SDK archive. The
producer and consumer can run in separate containers: only the `.deb`
files, matching third-party vcpkg prefix and `test/packaging` are needed
on the consumer side. Test each variant in its own clean container.
To exercise different RC and final binaries, pass a third argument to
`make-upgrade-debs.sh`: a separate build directory containing the RC
payload and the corrected Debian packaging rules.

This qualifies **newly generated** `1.6.1~rc2` → `1.6.1` packages; it does
not rewrite the historical release. The published `1.6.1.rc2` Debian
version sorts *after* the published final `1.6.1`: APT treats that specific
pair as a downgrade, not an upgrade.
See the [one-time APT replacement procedure](../docs/source/maintenance/debian-rc2.rst)
for installations of those historical packages.
See also the [variant identity transition](../docs/source/maintenance/debian-variants.rst)
before upgrading an existing Burrow or Ursa node.

### AppImage packaging

The [packager](../packaging/appimage/make-appimage.sh) pins two distinct
inputs: `appimagetool` builds the image, while the x86-64 ELF from
[type2-runtime](https://github.com/AppImage/type2-runtime/releases/tag/20251108)
runs on the user's machine. When updating the runtime, select a dated release,
verify the asset's SHA-256 against its release metadata, and update the
version and digest together. Do not rely on the tool's `continuous` download.
The `APPIMAGETOOL` override changes the builder only, not the runtime pin.

<!-- TODO l4l 06/03/18: IR-1078 -->

## Peak memory of committed block reads (Linux)

With `TESTING=ON` and `BENCHMARKING=ON`, build `bm_committed_block_reads`
and run each mode in a fresh process:

```sh
/usr/bin/time -v build/benchmark_bin/bm_committed_block_reads bounded
/usr/bin/time -v build/benchmark_bin/bm_committed_block_reads single-batch
```

Both runs decode the same 4,999 historical Sxxanet blocks and check callback
height order. On the local x86-64 qualification run both delivered 8,653,937
protobuf bytes. Peak process RSS was 15,668 KiB with the production reader
(100 blocks per fetch) versus 108,704 KiB when retaining one batch. This
measures the block-read/notification path, not total daemon or database RSS.
