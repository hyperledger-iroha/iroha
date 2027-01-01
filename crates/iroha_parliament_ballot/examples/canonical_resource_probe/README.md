# Canonical candidate resource probe

This one-shot engineering diagnostic measures the actual candidate vote-validity
entry: complete canonical envelope and authenticated-context decoding, checked
`ScopedBallotContextV1` construction, actual stamp and proof verification, and
destruction of the owned inputs and verifier values. It calls
`check_block_ballot_v1`; it does not decide casting-window/nullifier execution,
append a corpus, authenticate chain history or create a protocol effect.
Registration is outside this diagnostic's scope.

```
canonical_resource_probe ENVELOPE CONTEXT \
  --network 'hash:<UPPERCASE_HEX>#<CHECKSUM>' \
  --body <64-lowercase-hex-digits> --fatal-fd FD \
  [--heap-limit N] [--units N] [--input-bytes N] [--measure cold | --journal NEW_PATH]
```

`ENVELOPE` is `AnonymousBallotEnvelopeV1::encode_canonical_bounded()`.
`CONTEXT` is `anonymous_ballot::framing::enc(&AuthenticatedBallotContextV1)`.
The caller supplies the trusted network and sealed body identity separately.
Those fixed scalar identities live in counted control storage, outside the
serialized-input byte debit.
The context's derived values and scope are recomputed; that computation does
not itself authenticate the context's chain provenance.

Context decoding uses `AuthenticatedBallotContextV1::decode_canonical_bounded`:
the outer byte cap precedes decoding, each sequence permits at most 1,000
elements, and the combined sequence count is at most 1,010. Its 327,680-byte
cumulative nominal codec allocation allowance covers decoder charges, not
physical heap or workspace. Structural validation then enforces the policy's
ten distinct ordered bodies. Generic Norito decoding does not supply these
schema-specific limits. Structurally invalid canonical contexts fail at
`context_decode`; the remaining scope and digest checks still follow.

Envelope decoding permits no sequence elements and exactly 233,012 bytes of
nominal allocation for its sole proof copy. Both typed decoders preserve local
allocator/enclosing-budget refusals separately from malformed input and schema
violations. The block verifier reports a local shortage as unavailable, without
declaring the ballot invalid. Nominal decoder charges exclude control owners,
allocator overhead and error scratch; the arena diagnostic measures its own
separate allocation scope.

The current envelope is exactly 233,455 bytes. The maximal structurally valid
context is 130,995 bytes, including all ten bodies and the largest permitted
bond, for a combined 364,450 bytes. The default-policy 1,000-seat
fixture has a 130,963-byte context. Use `--max-context` to exercise the
remaining 32 bytes with a real stamp and proof. The
[resource contract](../../../../specs/parliament_ballot_resource_contract.md#verification-and-debit-boundary)
derives the complete wire formula; model tests exercise its prefix transitions,
body subsets, bond widths, maximal roundtrip and malformed inner counts.

Each file is retrieved as a bounded regular file and closed before invocation.
Its immutable staging owner remains live through worker join, outside the
verifier workspace. The worker independently checks actual envelope length at
most 262,144 and context length at most 163,840. It atomically debits one unit
and their actual combined length before either arena copy. A linear token
rechecks both lengths individually, even if their total is unchanged. Success,
rejection, invalid context and local resource failure retain the whole debit.
Defaults are one unit, 425,984 input bytes and a 32 MiB heap limit.

Either positional argument can be `--borrowed-oversize`: the supervisor then
creates a genuine caller buffer one byte beyond that input's cap, and the
worker refuses it before copying either input. A file literally named that
string is addressed as `./--borrowed-oversize`. File retrieval and caller
capacity are outside the charged interval; their timing is not bounded.

The example directly reuses the existing `resource_contract/arena.rs` and
`native.rs`, and `memory_entry/fatal.rs`, without changing those sources or
transferring their old binary evidence. Its new budget supplies the fatal
protocol's same combined cap and one-unit semantics. The fixed mapping contains
32 MiB heap, 1 MiB allocator metadata, 8 MiB supplied native stack, 64 KiB
control and two native-page guards; the separate shared fatal page is also
counted. No default arena allocation falls back to System. All owned input,
context, proof/error and result values end before routing is disabled.
Surviving allocations after thread join are a child error, never a successful
cleanup claim. The published mapping remains allocated until process exit.

The canonical decoder's first use installs a global panic hook with an owned
capture. Inside the charged interval, this diagnostic preserves the exact
original hook, forwards its behavior while decoding runs, then drops the
installed hook and restores the original. The operation is caught before
restoration because Rust prohibits changing hooks during unwinding; any caught
panic payload is dropped while routing is active and yields `verification_panic`
as a local error. This does not prewarm or alter the production decoder. Its
initialized hook marker cannot be reset, which is an additional reason to use
one fresh process per request.

Use a fresh process with no concurrent application work. This process-global
allocator switch is not an embeddable node service. Runtime/TLS allocations
can bypass the default allocator; loader, thread infrastructure and the
supervisor are separate. A bounded mapping or a successful finite observation
does not establish all-input completion, complete native coverage or a 64 MiB
qualification certificate. `complete_workspace_certificate` and
`profile_qualified` remain false. Acceleration identity is recorded by the
external build command/features; the example cannot infer a dependency's Cargo
feature state and does not mislabel it with a local `cfg`.

The supervisor passes a fresh zeroed page through inherited descriptor `FD`
(at least 3): regular, unlinked, owner-only 0600, writable, exactly one native
page. It must neither mutate/truncate nor inspect the page until child death.
The four native-endian u64 words remain magic `0x5041524c46415431`, state,
units and bytes. State is 1 at setup, 2 after admission, 3 on arena exhaustion.
Every remaining page byte stays zero. Exhaustion performs only atomic
publication and `_exit(73)`, with no stdout, formatting or unwinding.

Exit meanings:

| Code | Meaning and control state |
| --- | --- |
| 0 | `accepted`, stage `complete`: full stamp/proof validity; state 2 |
| 1 | `rejected`: invalid envelope/stamp/proof; state 2 |
| 2 | `admission_rejected`: component size or available budget; state 1, zero debit |
| 3 | CLI or staging input error before reservation; state 1 if installed |
| 4 | Local setup/context/verifier error; inspect stage and control/debit |
| 73 | Resource exhaustion, state 3 and full debit; no child JSON required |
| 74 | Unclassified internal/ownership/control failure; never proof rejection |

Panic, signal, timeout, missing marker or contradictory debit is incomplete
observation. Neither abnormal termination nor `_exit` promises Rust destructor
cleanup. Normal reports have `validity_only=true` and `protocol_effect=false`;
`accepted` names this validity request, not a committed ballot.

## Allocation observations

The campaign uses `--journal NEW_PATH`. The [journal](workspace/journal.rs)
uses the final 57,344 bytes of the existing control mapping after two
4,096-byte slots. It holds at most 3,584 events. Each 16-byte event records
a layout size, alignment exponent, heap offset and allocation or release
flag as two little-endian words. It contains no input bytes or process
addresses. The worker writes a fresh owner-only file after join. Event
overflow or an out-of-stack sample exits 74. The supervisor checks the
journal against leftmost buddy placement, matched frees, counters and
zero remaining owners. Staging failures and fatal exhaustion have no
completed journal. Missing required or unexpected journals fail the case.

| Field | Meaning |
|---|---|
| `arena_peak_requested_bytes` | Greatest simultaneous sum of requested layout sizes |
| `arena_peak_block_bytes` | Greatest simultaneous sum of rounded buddy blocks |
| `arena_total_block_bytes` | Journal-only cumulative rounded bytes, including repeated use of the same space |
| `arena_max_block_end` | Greatest block end relative to the heap base, including gaps and rounding |
| `stack_observed_bytes` | Deepest allocator-event stack sample in the journal run |

The lower `--heap-limit` constrains simultaneous live blocks. It does not
cap their addresses. An allocator sample cannot bound depth between events.
Compare the ordered requests with the [typed model](../../../../scripts/parliament_ballot_worker_allocations.py).
At 1,000 seats with ten bodies and a 17-byte two-limb bond, the complete
model predicts 126 requests for 7,769,565 bytes cumulatively, rounded to
9,276,096 buddy bytes. The conditional occupied-prefix ceiling is
12,994,048 bytes across the modeled shapes. These are source calculations.

On Apple silicon macOS only, journal mode also installs the [native
observer](workspace/native_requests.rs) before pthread creation and removes
it after join. It refuses occupied `malloc_logger` or `__syscall_logger`
slots, requires callbacks for a 193-byte allocation and a 16,384-byte
mapping, then clears the counters. It accumulates allocation sizes, the
new size of each realloc and mapping requests without subtracting frees
or unmaps. Invalid callbacks, overflow and totals above
`native_allowance_bytes` (64 MiB less the reserved mappings) are
operational errors. Callbacks occur **after acquisition**. Unreported
runtime storage, TLS and loader costs remain open. Other hosts lack these
observations. `native_storage_enforced` remains false.

## Cold observations

`--measure cold` excludes `--journal`. Both options refuse a process with
`SITE_COUNTER_FILE` or `DYLD_INSERT_LIBRARIES` set, including empty values.
The cold run uses neither the
native observer nor the separate breakpoint counter. Its
`cold_verification_ns` clock starts after retrieval and fatal-page
installation, before the workspace call. It includes mapping, thread setup,
stack validation, admission, copies, all proof work, cleanup, join and
ownership checks. The supervisor records launch through exit separately.
The default report omits the clock. Timing does not change a debit or
proof verdict.

[The cold runner](../../../../scripts/check_parliament_ballot_cold.py) takes the
same worker, build record, fixture and output arguments as the campaign below,
plus `--samples 31`. Supply both 1,000-seat fixtures generated with
`--max-context`. Include late-invalid 3- and 500-seat fixtures for all six
cases. Each late-invalid pair must share the exact context, choice and
proof with its valid fixture except for the generator's one-bit coefficient
change. The nonce and Norito checksum can differ. Use a build record with
explicit `profile` set to `release` and
`qualification` set to false. The cold runner requires two files beside that
record, bound by its `features_sha256` and `source_manifest_sha256` fields.

* `features.json` projects the Cargo compiler artifacts to `package`,
  `manifest` (checkout-relative for local packages), `target` and `features`.
  The compiled ledger checks both examples, ballot, proof, VOLE and the
  vendored AES package, including exact local manifests and feature sets.
* `source.sha256` lists local build inputs in the format of
  `shasum -a 256` with checkout-relative paths. Include the workspace lock,
  manifests, dependency sources, examples and build inputs. Each listed
  digest is compared before launch and after the last call.

These checks detect drift and inconsistent reports. Source completeness
and the correspondence of the binaries to those build records still need
review. Each call runs in a new supervised process.
The accelerated diagnostic fails on any verification at or above 250 ms.
Malformed evidence, missing calls and source or binary drift fail in both modes.
OS cache state, scheduling, thermal conditions and baseline identity require
separate controls. Registration uses the separate proof worker.

## Reproduction

### Compiled worker evidence on Apple silicon

Use an idle Mac with Xcode, the pinned Rust toolchain, Python 3.11+ and the
locked Cargo dependencies already cached. Choose a new directory under a
private parent outside the checkout. From the workspace root run

```sh
python3.12 -B scripts/prepare_parliament_ballot_workers.py --workers "$WORKERS"
```

The driver builds each mode serially in a private target and records Cargo
artifacts, local sources, compiler and flags for all three examples. It mines
the six public fixtures once, including both maximum contexts, and runs each
mode on the same files. Each of the four strict gates has its own stdout,
stderr and exit record. The optional stages are `build`, `counter`, `fixtures`,
`capture`, `registration` and `check` in that order. Each stage writes fresh
files. Use a new directory after input drift or a failed build. Keep the
retained executables, build and counter records, campaign manifests and
their members as independent regular files. Replay refuses symbolic and
hard links even when the bytes match. The inventory of checkout sources
is separate from these recorded files.

Keep `fixtures.json`, `mining.json`, all six `mine-*` transcripts and
the original public fixture directories. The driver and the ledger
[replay the generator records](../../../../scripts/parliament_ballot_worker_fixtures.py)
against both builds. They reconstruct the full authorization from the
envelope, check the context and recompute the stamp payload and exact
leading-zero count. This check establishes no chain history or voter
eligibility.

After the primary campaign, `capture` writes a separate `refusals/`
directory in each mode. The [supplement](../../../../scripts/parliament_ballot_worker_refusals.py)
replays all six original journals per mode. For each new peak in live
rounded bytes, including both input copies, it tests a limit one byte
below that peak. A limit equal to the final peak must reproduce the
accepted or late-invalid outcome and the same allocation trace.
Each accepted fixture also gets five semantic refusals and two wrong
proof lengths with recomputed frame checksums. The supplement supplies
each input once as a missing file and once as a directory.
All four retrieval errors must identify the failed input and leave
the debit and arena allocation count at zero.
The ledger checks the exact copy and drop order and rejects any
intervening reuse of either input address. It replays the
commands, child output, fatal control pages and journals. The number
of calls depends on the recorded peaks. These calls stay outside the
cold samples.
The independent site counter also runs the seven reframed controls for
each valid fixture, bringing the counter series to 78 cases per mode.
The three derived-field mismatches all return `context_check`. The
ledger distinguishes them by reconstructing the exact changed field
and checking its allocation and Keccak prefix.

The `registration` stage uses the standalone release `resource_contract`
executables from the [timing build](../../../iroha_parliament_ballot_proof/examples/QUALIFICATION.md#paired-cold-measurements-on-apple-silicon).
It starts that serial build if `timing/` is absent. Keep the same directory
and run the timing driver's `--stage measure` and `--stage reconcile`
separately after the canonical cold calls. Do not rebuild over the capture.
The instrumented process contributes no elapsed-time observations.
Reconciliation reads the standalone Cargo message streams again and
checks each selected example, profile, feature set, path and executable
digest. Keep the raw logs and binaries as separate, unlinked files.

Each mode stores `registration/identity.json`, the seven candidate
`TEST_RECORD` inputs, ordered control pages, commands, raw child replies
and `SHA256SUMS`. The ledger reconstructs the public inputs, checks each
debit and compares the counts with the schedule for the actual field widths.
Both malformed lengths stop after the first profile. Work and byte refusals
and exhaustion on the input copy precede profile construction. The valid and
late-invalid cases run the registration verifier once and the vote verifier
zero times. The portable counters check both halves of each scalar field
product in the disassembly and compare actual inner-loop hits with the
schedule. A zero vector count alone cannot establish portable work.
This covers the proof backend on the observed inputs.

The same stage runs the separate [signed registration diagnostic](../canonical_registration.rs).
Each mode retains a public body and five sets of instruction, signed frame
and transaction wire bytes in `signed-registration/inputs/`. The
[reader](../../../../scripts/parliament_ballot_signed_sites.py) compares
the two modes and checks the canonical frames, the coefficient mutation,
the raw exits, control pages and site counts. Both the valid and the
re-signed late-invalid input must pass admission and reach exactly one
registration verification. A different signer, a different body and
an altered wire must stop at their respective guards. Every admission-only
control must have zero proof work. No measured prefix is subtracted.
These local signed fixtures cannot stand in for State authorization,
credential custody, journal coverage or an all-input bound.

The image reader checks Xcode's import and fixup tables against each
other and the Mach-O sections. The native ledger reports the main
image's static thread-local template, descriptors and offsets. A new
provider, relocation form or thread-local layout requires review. The
template cannot establish the runtime cost of creating a thread.

The separate cold series requires successful `build` and `fixtures`
stages. It keeps the first launch and takes 31 samples for each fixture
in each mode. Every accelerated verification must be below 250,000,000 ns.
Portable and supervised times are reported separately.

```sh
python3.12 -B scripts/prepare_parliament_ballot_workers.py --workers "$WORKERS" --stage cold --samples 31
```

Keep `site_counter.dylib`, `site_counter_test` and `counter.json` at the
worker root alongside the shared fixtures and both mode directories. The
counter record binds both C sources, both native files and all seven
compiler and self-test transcripts. Replaying the ledger checks commands,
observer paths, environment, output, exit status and both control pages.
The instrumented site runs load `site_counter.c` as a private diagnostic library
only in the local probe, the two named standalone registration workers and
the counter self-test. Before collection, the driver checks all six
adjacent breakpoints on the initial thread and a new pthread. A hit requires
an EL0 hardware breakpoint followed by an EL0 single step on that thread
at the next sequential instruction. The self-test requires stale-page
refusal and an armed taken-branch control with zero hits and a distinct
refusal code. A host that cannot install or validate the breakpoints
cannot supply site evidence. The counter's thread and mapping are outside
the separate memory and timing runs.

The [shape replay](../../../../scripts/parliament_ballot_worker_shapes.py)
uses 1,320 derived contexts per mode. It checks all 998 roster sizes with
the widest policy and the other 161 policy shapes at each extreme. The
derived fields are recomputed while the old stamp is retained to exercise
rejection at `stamp`. This checks a prefix of the allocation sequence.
The six genuine fixtures exercise the proof path. Neither a matching
journal nor site counts close the native memory and stack obligations.

### Individual portable diagnostics

Use a 64-bit Linux or macOS host and Python 3.11 or later. From a retained source
checkout, build the examples into a dedicated target directory.

```sh
CARGO_TARGET_DIR="$PWD/target/parliament-canonical-portable" cargo build --jobs 1 --locked --release \
  -p iroha_parliament_ballot \
  --example canonical_resource_fixtures --example canonical_resource_probe --example canonical_registration
```

Record the actual build command, compiler/target, dependency features and build
log. A `portable` label requires verifying that the backend's `accel` feature
was absent; an accelerated build must be identified as `accel`. Capture the
exact source inputs, manifests, lockfile and patched dependencies in a retained
source manifest, with its digest. Pin both example binaries by SHA-256. Do not
reuse a build record from an earlier binary or source snapshot.

The campaign requires a JSON `--build-record` with `worker_sha256` equal to the
probe executable's SHA-256 and `mode` equal to `portable` or `accel`. Include the
source-manifest identity and actual build details in that record or bind their
retained records by digest. The script checks the executable digest and mode
label; it does not independently authenticate those source/build assertions.
A minimal digest-and-mode record alone is not proof of source correspondence.

The generator's CLI is
`canonical_resource_fixtures OUTPUT_DIR SEATS THREADS [valid|late-invalid] [--max-context]`.
It accepts seats 3, 500 and 1000, defaults to `valid`, and refuses an existing
output directory. Seats 3 and 500 use the default Policy Jury (target 500);
1000 uses the Confirmation Jury (target 1000). With `--max-context`, the
generator requires 1000 seats, includes all ten bodies, sets the minimum
citizenship bond to `u128::MAX` and checks the exact context length before
proving. Otherwise it uses the default policy. The manifest records
`maximum_context`, `body_role` and `target_seats`. Its secrets and proving tape are deterministic public test
material, unsuitable for real credentials. Each fixture proves and verifies an
honest candidate ballot. The late-invalid variant then changes the first
coefficient byte, requires backend `ChallengeMismatch`, and mines a new stamp
over that exact changed authorization. Every stamp uses the unchanged standard
28-bit difficulty. Mining can take time; parallel scheduling can change the
winning nonce and attempt count. Failures retain partial output for inspection.

Create the six public fixtures under a fresh parent. Use the same files in
both modes. The context lengths for 3, 500 and 1,000 seats are 1,352,
65,963 and 130,995 bytes. Both 1,000-seat cases must charge one unit and
364,450 bytes. The final numeric argument below selects four mining threads.

```sh
fixture_root="$(mktemp -d "${TMPDIR:-/tmp}/parliament-canonical.XXXXXX")"
example_dir="$PWD/target/parliament-canonical-portable/release/examples"
generator="$example_dir/canonical_resource_fixtures"
for variant in valid late-invalid; do
  "$generator" "$fixture_root/s3-$variant" 3 4 "$variant" || exit 1
  "$generator" "$fixture_root/s500-$variant" 500 4 "$variant" || exit 1
  "$generator" "$fixture_root/s1000-$variant" 1000 4 "$variant" --max-context || exit 1
done
```

Each completed directory contains canonical `context.norito`,
`authorization.norito`, `envelope.norito` and a Norito JSON `manifest.json` with
the trusted network/body literals, public roster recipe, lengths and actual
cryptographic results. Run the campaign from the same retained source checkout:

```sh
python3 scripts/check_parliament_ballot_canonical_resources.py \
  --worker "$example_dir/canonical_resource_probe" \
  --build-record /absolute/path/to/build-record.json \
  --fixture "$fixture_root/s3-valid" \
  --fixture "$fixture_root/s500-valid" \
  --fixture "$fixture_root/s1000-valid" \
  --fixture "$fixture_root/s3-late-invalid" \
  --fixture "$fixture_root/s500-late-invalid" \
  --fixture "$fixture_root/s1000-late-invalid" \
  --output "$fixture_root/campaign" --timeout 120
```

The campaign manages the fatal descriptor and launches a fresh worker per
case. The timeout applies to one worker invocation and excludes fixture
mining. It retains the executable, scripts, inputs, stdout, stderr,
fatal-page evidence, journals, per-case results, `summary.json` and
`SHA256SUMS`. Each valid original has 17 controls covering caps, budgets,
malformed input, trusted identities and exhaustion. Each late-invalid
original contributes one case. Passing requires all six fixture identities
and all **57 cases per mode**. A timeout or inconsistent evidence is an
operational failure. The [historical 55-case campaigns](../../../../docs/validation/parliament_ballot_canonical_resources/README.md)
used an earlier fixture set and their own executables.

Reproduce the focused checks for parser bounds, reservations, staging,
outcome classification, hook cleanup, fatal control, arena behavior,
journaling and native stack placement from the workspace root.

```sh
cargo test --jobs 1 --locked -p iroha_parliament_ballot \
  --example canonical_resource_probe --example canonical_resource_fixtures --example canonical_registration
python3.12 -B -m pytest -q scripts/tests/check_parliament_ballot_canonical_resources_test.py \
  scripts/tests/parliament_ballot_memory_supervisor_test.py
```

Even a successful campaign leaves chain-history authentication, all-input and
all-native-allocation coverage, complete workspace certification, profile and
production qualification false. These are finite validity/resource
observations; independent review and required hardware evidence remain open.

TODO: establish complete native-memory coverage and all-input sufficiency,
independent unsafe review and required target measurements. Production
qualification remains unchanged.
