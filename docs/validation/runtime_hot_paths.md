# Runtime measurements for queries, networking, IVM and Norito

These local comparisons used the working tree at `542378a121` with its existing
edits, an Apple M2 Ultra and Rust 1.99.1. The machine was running concurrent
builds. Unless specified, times are median **thread CPU time** for the named
operation, with setup outside the timed region. A ratio is the before time
divided by the after time. These workloads overlap, so the ratios cannot be
combined into a node throughput or settlement estimate.

## Queries and storage

| Operation | Before | After | Ratio |
|---|---:|---:|---:|
| Find one account among 10,000 nonzero asset holders | 184.25 µs | 2.78 µs | 66.3× |
| Same query, missing ID | 188.67 µs | 2.68 µs | 70.4× |
| Same asset, first ten unfiltered results | 181.91 µs | 1.49 µs | 122× |
| Same asset, all 10,000 results | 1.78 ms | 1.51 ms | 1.18× |
| Find one account by ID and alias domain, 10,000 domain members | 281.56 µs | 5.89 µs | 47.8× |
| Same filter on asset holders | 381.60 µs | 5.95 µs | 64.1× |
| Account IDs and domains, four matching accounts | 304.59 µs | 27.07 µs | 11.3× |
| Domain only, first ten accounts | 276.34 µs | 280.12 µs | 0.99× |
| 64 IDs and 65 domains, 32 matching holders | 3.01 ms | 3.15 ms | 0.96× |
| Torii `in` filter, 1,024 strings, 256 rows | 3.62 ms | 220 µs | 16.5× |
| Same filter, 1,024 integers | 2.52 ms | 189 µs | 13.4× |
| Same filter, 32 strings | 42.80 µs | 16.99 µs | 2.52× |
| First string in a compiled list of 1,024, single lookup | 15.3 ns | 78.6 ns | 0.19× |
| Transaction metadata null check, mixed rows | 1,533 ns | 17.0 ns | 90.1× |
| Same check, missing key | 9.44 ns | 9.49 ns | 0.99× |
| SoraCloud status, 32,768 events, 64 apps, newest 20 | 3.18 ms | 13.21 µs | 241× |
| Same status for one app, newest 20 | 266 µs | 11.54 µs | 23.1× |
| Same status for one app, newest 500 | 257 µs | 242 µs | 1.06× |
| Count 4,096 B+tree entries, elapsed time | 7.25 µs | 92.0 ns | 78.8× |
| Count 32 B+tree entries, elapsed time | 134 ns | 84.0 ns | 1.59× |

The account comparison ran the query bodies on an existing `WorldView` in
33 paired batches. It checked ordered IDs, including zero balances, partitions
and duplicate candidates. Point queries probe the pair index. A caller that
stops early can now avoid materializing the remaining holders. The checked-in
`find_accounts_with_asset_id_literal_10k` benchmark also creates a State view
on each iteration and checks its fixture before timing.

The alias-domain comparison used the indexed holder implementation on both
sides. It timed query bodies over MV storage with a reduced World fixture,
10,000 members of one domain, two of another and 5,001 holders. Across five
runs of nine paired batches, 16 filters matched on candidate sets and ordered
results. A separate check using Core's full World with 130 accounts confirmed
all 16 cases. When either side of an ID and domain intersection contains at most
eight alternatives, the planner can probe the scope index directly. Wider
filters still enumerate members. The domain-only and wide cases show how
little that helps when the direct probes do not apply.

The Torii batches included membership validation, compilation and 256 row
lookups with 128 hits. The 27 interleaved samples excluded HTTP, parsing,
cursor hashing and row construction. Sorting the compiled list increased
compilation time for 1,024 strings from 29.5 to 97.4 µs and slowed hits on
the original first item. Faster duplicate checks and binary search outweighed
those costs for mixed batches. Tests checked `in`, `nin`, cursor ordering
and memory charges. Structured values and case-insensitive hex comparisons
keep their existing matching rules.

The metadata comparison used 93 paired samples of 128 committed transactions.
Half the rows contained a 327-byte invoice. Missing keys, nulls, quoted nulls
and booleans each made up one eighth. The predicate reads canonical JSON text
outside a decode scope. Under decode limits the parser still accounts for
resources and reports refusals.

SoraCloud measurements cover response construction with real MV storage,
excluding State acquisition, HTTP and serialization. Both arms used the same
updated storage iterator. Five runs of 11 alternating batches checked complete
outputs. Sparse matches can still require a history scan. The separate B+tree
test measures full iterator construction and counting across five runs.
Filtered and bounded range counts still traverse their inputs.

## Peer queue

| Enqueue burst of 512-byte payloads | Before | After | Ratio |
|---|---:|---:|---:|
| 31 peers × 128 mixed frames | 36.36 ms | 2.66 ms | 13.7× |
| Same burst with every peer on the retry ring | 44.48 ms | 11.93 ms | 3.73× |
| Same burst with 1,860 expirations | 17.26 ms | 2.76 ms | 6.25× |
| 4 peers × 32 mixed frames | 105 µs | 75 µs | 1.39× |

Fifteen alternating pairs used the queue's production limits. A conservative
timestamp skips scans only while expiration is impossible. Scheduling cleanup
still runs. Another 40,000 operations compared outcomes, ordering, restored
frames and byte accounting across four TTLs. No network transport was timed.

## IVM

| Operation | Before | After | Ratio |
|---|---:|---:|---:|
| Clear tags spanning 4,096 private intervals, funded storage | 1.89 ms | 310 ns | 6,095× |
| Clear tags spanning 64 private intervals, local storage | 654 ns | 33.0 ns | 19.8× |
| Remove one of four private intervals, local storage | 13.36 ns | 13.33 ns | 1.00× |
| Preload 64 KiB of input | 5.31 µs | 725 ns | 7.32× |
| Load 1 MiB of code | 91.81 µs | 18.21 µs | 5.04× |
| Store one `u64` | 16.62 ns | 16.34 ns | 1.02× |
| Check and clear an already clean 32 KiB OUTPUT region | 10.26 µs | 316 ns | 32.5× |
| Clear OUTPUT with a stray first byte and zero cursor | 401 ns | 713 ns | 0.56× |
| Load a prepared program with clean OUTPUT | 17.61 µs | 6.92 µs | 2.55× |
| Write eight bytes and load the prepared program | 7.90 µs | 7.25 µs | 1.09× |

The tag stress case alternates four private and four public bytes over 32 KiB.
The isolated comparison includes preflight and interval mutation, excluding
the underlying guest byte copy. It used 21 batches, the actual storage owners
and stand-in VM error types. Clearing the entire run now shifts the tail at
most once. The ordinary memory benchmarks include copying and both dirty
bitmaps. Five runs of 31 batches checked the image and subsequent memory roots.

Three runs of 31 paired batches used an 844-byte prepared Kotodama program.
Both loaders used the updated dirty tracking. The zero-cursor check combines
all bytes with bitwise OR so the compiler can vectorize the scan. This costs
an extra 312 ns when the first byte is already nonzero and the cursor is zero.
Ordinary writes advance the cursor and bypass the scan. All 32,768 stray-byte
positions were checked separately. Memory, leaf sets, gas, program counter
and allocation counts agreed in the paired runs.

## Norito

| Operation | Before | After | Ratio |
|---|---:|---:|---:|
| Build a JSON array from 1,024 borrowed `u64` values | 88.89 µs | 4.44 µs | 20.0× |
| Build a JSON array from 1,024 booleans | 76.16 µs | 5.42 µs | 14.0× |
| Build an eight-field Torii JSON object | 2.64 µs | 543 ns | 4.86× |
| Encode 4,096 `u16` values with `to_bytes` | 64.61 µs | 3.16 µs | 20.5× |
| Encode 4,096 `u32` values with `to_bytes` | 68.51 µs | 4.77 µs | 14.4× |
| Encode 4,096 `u64` values with `to_bytes` | 61.56 µs | 5.55 µs | 11.1× |
| Stream 4,096 `u32` values to a writer | 463 µs | 297 µs | 1.56× |
| Encode 16 `u32` values with `to_bytes` | 374 ns | 153 ns | 2.44× |
| Stream a one-element `u32` vector, 15 pairs | 448 ns | 459 ns | 0.98× |
| Encode the codec benchmark's `Sample` record | 1.69 µs | 309 ns | 5.49× |

The JSON comparison used 50 samples across ten alternating rounds. Both
arrays fell from 1,033 allocations to nine. The object comparison exercised
Torii's JSON helpers with a panic on serialization errors. The tests compare
number variants as well as semantic values and include active decode limits.

Binary timings used process CPU time per complete canonical frame, including
output allocation, over five alternating pairs. The sample record includes
a name, an ID and 100 integers. Buffered writes batch fixed-width elements.
Streaming preserves the writer's call boundaries. Budgeted encodes retain
per-element accounting. Cross-build checks compared 120 complete frames
across compact, fixed and dense layouts, including floating-point bit patterns.

## Repeating the checks

Isolated comparisons compiled the changed Rust methods with optimization and
reused existing local dependencies. Some dependencies came from debug targets.
Run both source revisions with identical features and profiles on an idle host
for deployment sizing. The repository includes these focused benchmark entry
points for future comparisons.

```sh
cargo bench -p iroha_core --features bench,iroha-core-tests --bench queries -- find_accounts_with_asset_id_literal_10k
cargo bench -p iroha_torii --features bench,test-fixtures --bench collection_http_pages -- torii_collection_holder_engine
cargo test --release -p concread --test bptree_map benchmark_full_iterator_count -- --ignored --nocapture --test-threads=1
cargo bench -p norito --features bench-internal --bench json -- json_to_value
cargo bench -p norito --features bench-internal --bench codec -- norito_scalars
```
