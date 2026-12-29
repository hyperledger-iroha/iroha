# Iroha 1.6 daemon upgrade acceptance

This opt-in Linux test runs actual old and candidate `irohad` processes. It
does not use ITF, an installed PostgreSQL service, existing Iroha data, or
published host ports. Build with `TESTING=ON`. Use a candidate runtime image
compatible with the build's glibc, libstdc++ and any other dynamic libraries.
The host needs Bash, GNU coreutils, jq and Docker.

```sh
cmake --build build --target irohad iroha-cli upgrade_probe
docker pull hyperledger/iroha:1.6.0
docker pull ubuntu:26.04
docker pull postgres:16
test/system/upgrade/run.sh rocksdb build
test/system/upgrade/run.sh postgres build
test/system/upgrade/run.sh postgres-native build
test/system/upgrade/run.sh postgres build startup
test/system/upgrade/run.sh postgres build failed-commit
```

For the legacy Burrow case, use an amd64 runner with Go installed and a
Burrow-enabled candidate (replaying `CallEngine` needs the VM):

```sh
docker pull hyperledger/iroha-burrow@sha256:9a2f531d29b043e2df6db33042b3323b4f51654b842442e39f88905cc29fdd81
go install github.com/golang/protobuf/protoc-gen-go@v1.5.4
export PATH="$(go env GOPATH)/bin:$PATH"
cmake -S . -B build -DUSE_BURROW=ON
cmake --build build --target irohad iroha-cli upgrade_probe
test/system/upgrade/run.sh postgres build legacy-burrow
```

CI: run these as exit-code gates after the Linux Release build, not in the
default unit-test suite. Pin `OLD_IMAGE`, `OLD_BURROW_IMAGE`, `POSTGRES_IMAGE` and `RUNTIME_IMAGE`
to approved image digests on the runner. The harness never pulls implicitly.
Containers and the internal network are identified by a per-run UUID; stores
and generated keys live in a new private subdirectory of the build directory.
The exit trap deletes those resources; retain stdout/stderr for evidence.

## What is compared

Four old nodes share a newly signed genesis, then commit a real transaction
at height 2. Each node is stopped. **Before rebuilding**, the candidate starts
alone against peer 0's unchanged directory, config and old WSV on **all three
layouts**, without genesis, drop, overwrite or a schema-version bypass. It
must serve the same height, hash, balance and committed old transaction and
must not reapply any blocks. The other stopped nodes are untouched. For just
this first, short check, pass `reuse` as the third argument.

Next, PostgreSQL with `block_store_path` rebuilds
its WSV from the old flat files; RocksDB rebuilds its WSV from the old RocksDB
block store. The rebuild on those paths uses `--drop_state` but
**not** `--overwrite_ledger`, `--genesis_block` or a forced schema version.

**PostgreSQL-native blocks need a different procedure.** `--drop_state` drops
the entire working database: never apply it to the only copy of `blocks`.
The `postgres-native` rebuild retains the source databases, initializes an empty
candidate database offline at the *original* genesis (`--exit_after_init`),
then restores `pg_dump --data-only -t public.blocks` from the stopped old
node into the candidate's emptied blocks table in a single transaction.
Normal startup verifies genesis against that store and replays its suffix.
Old WSV tables are not imported during the rebuild. Always back up the entire
ledger and check restoration on a copy before upgrading. No scenario certifies
mixed-version consensus, a live database migration, Ursa or general VM compatibility.

The target's cold store stays offline at height 2 while **1,003** real
single-transaction blocks (one coin each) are committed. A disposable
standby using a **copy** of the target's stopped store keeps all four voting
slots available during backlog production. PostgreSQL uses a separate cloned
database. The standby must agree with the other three live peers at the target
and stop **before** the original store is restarted. Two instances with the
same key never run simultaneously. No transactions are submitted during catch-up.
During rejoin, a test relay forwards real quorum vote bundles rather than
single votes, pins the first requested loader source unavailable, and streams
subsequent requests from the actual alternative source(s). The joiner's log
must show block 3 applied after the failure *within the same synchronization
outcome*. Replay and downloads share a 1,000-block commit window. A separate
successful stream must start at height 1003, immediately after the first window.
All peer, proxy and Torii communication stays on the private network.

The client uses signed `GetBlock` at the expected **last** height (and checks
the explicit height-overflow error at the next), hashes the protobuf block
payload, checks the exact `GetAccountAssets` balance, and verifies the
transaction hash and `COMMITTED` Torii status. It repeats after a clean
candidate restart without a genesis or drop flag, including the original old
transaction's status. Finally it saves the fourth peer's stopped state,
commits one more transaction with a standby, and restarts the saved peer at
this new idle tip with no relay, faults, or further transactions.

**Availability is a separate assertion.** Pass `three-of-four` as the third
argument to omit both standbys and require the remaining validators to produce
the backlog on their own. This is not a guaranteed liveness configuration:
in a local native-PostgreSQL run all three remained at height 2, round
`(3,1)`, voting two nil and one proposal. Three votes were needed to commit,
but the absent fourth vote could still have changed the outcome, preventing
a conclusive rejection. The run was stopped before catch-up. Do not count
the default cold-store recovery test as proof that any three-of-four split
will progress. Both modes retain all tip, status, fallback and restart checks.

## Targeted PostgreSQL cases

* `legacy-burrow`: the normal pinned 1.6.0 daemon reports
  `1.6.0-3-gd92d2959`, without Burrow. `hyperledger/iroha-burrow:pr-3960`
  (digest pinned above) reports `1.6.0-hotfix-1-64-g02fb8023 burrow` and
  writes schema `1.6.0`. The three flat files in `legacy-burrow/` are actual
  blocks from this image, not SQL fixtures. The isolated one-peer genesis used
  the repository's **test-only** example keys and granted the admin
  `can_call_engine`. The old validator committed two signed Torii transactions:
  each added `1.00` and deployed EVM init code which logged byte `ab`, with
  topics `aa` (LOG1 at height 2), then `bb,aa` (LOG2 at height 3, 32-byte
  topics). Old `GetEngineReceipts` returned these logs. Independent old-daemon
  replays of the two prefixes produced these tips and balances:

  | Height | Old block hash | Balance | Old topic rows (no positions) |
  | --- | --- | --- | --- |
  | 2 | `e8d1c5e800bcfcd9838315aaa67f4b6b74e6731d379bb065c1615b4c8f6acf4d` | `1.00` | 1 |
  | 3 | `8647944ce1163613a5fc309281c5db380de6e888aadc9853d9b1248ab4feeb28` | `2.00` | 3 |

  Against these stopped databases on PostgreSQL 16, an isolated run of
  `PgConnectionInit::ensureBurrowTopicOrder` assigned position zero at
  height 2, succeeded a second time, and refused height 3 without changing
  the legacy columns or rows. This checks the migration itself, not daemon
  startup.

  Each test run uses the **old** binary to create two independent WSVs from
  these prefixes and shuts it down cleanly. The candidate must reuse the first
  in place and serve the preserved singleton receipt. It must exit nonzero on
  the second with the ambiguity diagnostic, leaving the old topic values and
  schema unchanged. Only then does a Burrow-enabled candidate rebuild a
  separate database from a copy of the old blocks and verify the tip,
  transaction status and both receipts in emission order.
* `startup`: a FIFO holds the restarting daemon's top-block read *after* its
  internal service binds and *before* its first round switch. The writer
  eventually returns the original, unchanged bytes. Two deterministic cases
  keep the other voters offline: a gRPC fixture sends signed votes for nil
  and, on a fresh process start, for conflicting proposals. The synchronizer
  must emit `EMPTY` / `REJECT` respectively, without fetching a block.
* The same `startup` invocation also tests **independent voting daemons**.
  For nil, three actual validators start while the fourth is held; the
  receiver must count 3/4 nil votes and emit `EMPTY` first. For rejection,
  the round's ordering-service issuer and a second validator each vote nil
  at `(3,0)`. After the issuer records both votes, the second voter stops.
  An ordinary Torii transaction reaches the issuer. The stopped voter
  restarts behind the FIFO while the two remaining validators start and
  vote on the same nonempty proposal. The issuer must see the inconclusive
  2-nil / 1-proposal split before the last validator starts. The receiver
  must record **two of each**, classify a proposal rejection, and emit
  `REJECT` as its first verdict while still held. After release it must see
  the transaction `COMMITTED` at the same height, hash and balance as the
  issuer. No YAC client or relay sends any votes in either live case.
  The rejection includes the receiver's **own genuine vote from before its
  restart**; it is not a claim that the three other validators can reject
  two alternatives while the fourth has never voted. It is a proposal
  rejection, not a disagreement on the block hash for one identical proposal.
  This tests that quorum distinction on PostgreSQL flat files, not a
  native-PG-specific repair.
* `failed-commit`: a deferred constraint trigger on one disposable peer
  raises **at commit**, after the flat block file was persisted. The harness
  checks the file at height 3 and SQL applied height 2 before disarming the
  fault. The running peer must refuse replay after the uncertain commit and
  leave the SQL height at 2 through shutdown. On restart with the same WSV
  and no new submissions, the peer must recover the correct height, hash,
  balance and transaction status.

## Earlier rebuild/catch-up run (Linux x86-64, 2026-12-13)

The old binary reported `1.6.0-3-gd92d2959` (image digest
`sha256:5b73be58afa45caee2025410b8cdd880b80be184035cb3f29c6795159f78205c`).
The local Release worktree binary, Burrow disabled, reported
`1.6.1-42-gc3a4f72830`; executable SHA-256:
`ce2cf67782a7b22c9fb4b8a6e334d7a1ecce589a923d69a517fce345d25a19bb`.
PostgreSQL was 16.16. These are sample results, not an upstream CI attestation;
new genesis keys and timestamps produce different hashes on each run.

| Backend | Equal source / caught-up / restarted hash at 1005 | Direct idle rejoin at 1006 (prefix) |
|---|---|---|
| PostgreSQL native | `aae0c94765501922fbb652a0e32cf18323701f5953d4548aac207082c82cf2a2` | `ddadd825ebde` |
| PostgreSQL flat files | `de943e248dff80ce46dfa66fb953769c82623c7193aa2abe97bb019a71e2582b` | `3302c54b8975` |
| RocksDB | `702b3996ca793ff295b3fbd88cbee844fe46cf8cd66694e2160bc796d92a5c93` | `510ae45ad4a6` |

All three checked the old height-2 transaction, compared the full hashes and
balances (`1004.00` / `1005.00`), obtained `COMMITTED` for the expected
hashes, and served blocks starting at 3 and 1004 after rejecting the first
source. On PostgreSQL the injected commit failure left file 3 / WSV 2;
the candidate recovered hash `2ea3e1ff0909…`, balance `2.00` and `COMMITTED`
at 3. Before the replay fix this test failed on repeated duplicate inserts
and balance `1.00`. The isolated `ReplayedBlockMustMatchPersistentBlock`
regression also rejected a conflicting block and an already-applied duplicate.
In the deterministic signed-client cases, nil and proposal rejection
produced `EMPTY` and `REJECT` respectively; both starts retained height 2,
hash `0290136cf95b…`, balance `1.00` and the old `COMMITTED` status.
An additional RocksDB `three-of-four` run, with **no** standby, reached
1005 (`5e775c830c02…`) through fallback and restarted at the same tip;
its subsequent direct idle rejoin reached 1006 (`41c6a66b8778…`).

Two independently seeded runs of the **live-validator** startup scenarios
on the above Release binary observed the following. Both receivers logged
3/4 nil for `EMPTY`, then, in a different process start, both 2/4 buckets
for `REJECT` in `(3,0)` before releasing the initial-round barrier.

| Nil tip (height 2) | Issuer / restarting voter for rejection | Subsequently committed height-3 block | Torii transaction hash |
|---|---|---|---|
| `0bf73e604e36…` | peer2 / peer3 | `3522715dc76c8815ae30fb2d8e75dc05dfd942fb45f2a9119af65470cda7b252` | `bcf20d1691ab008840cb50ccf1e231ed6cc4efb5aad6ff28d2b387e057a30c70` |
| `beb725b4f974…` | peer3 / peer0 | `0239382d3795d7d98d10d02b253985a3d8e6794cae08a645385446f4ac73d808` | `05c2b7393eb8915af4794ed2af05217d5044b1ea6c07652908f512121f9f15fd` |

The complete `startup` command also passed after rebuilding at `8b1275147c`
(`1.6.1-48-g8b1275147c`; binary SHA-256
`026c189a91ea4b71ca9832535eddf6a0a2a80306fd20582d717584808cb19d5d`).
The live nil tip was `9ef1395dfb21…`. With issuer peer3 / receiver peer0,
the real 2–2 rejection preceded committed block `69aa96badc54…` and
transaction `6c1b5ba4366c…`.
