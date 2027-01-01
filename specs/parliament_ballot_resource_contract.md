# Ballot verification resource contract

**The standalone and canonical-input diagnostic workers are implemented.
Profile selection, production policy and activation qualification remain open.**
The owner requested research, a concrete proposal and implementation after
the [B6 audit](parliament_ballot_b6_requirement_audit.md) identified undefined
charge and workspace scopes. That instruction authorizes this engineering
contract. Design §12.2 authorizes development, testing and production integration
engineering alongside B6; cryptographic assumptions and launch evidence still
need their own qualification.

## Decision and research basis

Use one indivisible **verification reservation unit** for one complete cold
verification call. Use bytes as a separate resource dimension. Do not convert
AES calls, field operations and copied bytes into invented equivalent CPU
operations. The existing source inventories help review the bounded service;
they are not summed to produce this unit.

This follows the structure of native cryptographic precompile pricing:
[EIP-2537](https://eips.ethereum.org/EIPS/eip-2537) defines deterministic charges,
including malformed-length handling, separately from its worst-case pricing
requirement. [EIP-2565](https://eips.ethereum.org/EIPS/eip-2565) uses a deterministic
formula and benchmarks to justify its calibration. These are accounting
precedents, not adopted primitives, execution engines or security assumptions.
The proposed unit still needs a qualified worst-case cost before deriving
production throughput, block budgets or stamp difficulty.

For memory, a requested-allocation counter is insufficient. Rust's
[`GlobalAlloc`](https://doc.rust-lang.org/std/alloc/trait.GlobalAlloc.html)
contract permits allocations to be eliminated or moved to the stack and
forbids allocator unwinding. The standard library can also use
[`System` directly](https://doc.rust-lang.org/std/alloc/index.html).
[`Builder::stack_size`](https://doc.rust-lang.org/std/thread/struct.Builder.html#method.stack_size)
is a requested size that a platform may increase. Therefore the implementation
uses a fixed reclaiming arena and an explicitly supplied native stack mapping,
and reports runtime allocations outside that allocator as an open coverage
obligation. It never adds a requested stack size to requested heap and calls
the sum a complete memory certificate.

## Verification and debit boundary

The current [canonical-input worker](../crates/iroha_parliament_ballot/examples/canonical_resource_probe/README.md)
borrows two inputs: `Enc(AnonymousBallotEnvelopeV1)` and
`Enc(AuthenticatedBallotContextV1)`, with trusted network and body identifiers
supplied separately. It copies both inputs, decodes the canonical context,
checks its structure and derived fields, verifies the actual stamp and vote
proof, and destroys its owned values before returning fixed metadata. This is
vote validity only: it does not authenticate chain history or execute a casting
window/nullifier decision. No warm-cache discount applies.

The separate copy-in caps are 262,144 envelope bytes and 163,840 context bytes,
425,984 combined. The current envelope has a fixed canonical size of **233,455
bytes**. For every structurally valid context, let `S` be the sealed seats
(`3..=1000`), `N` the distinct ordered required bodies (`2..=10`), and `K` the
minimal signed byte length of the positive integral citizenship bond
(`1..=17`, since the bond is at most `u128::MAX`). With `u(x)` the unsigned
LEB128 prefix length, its complete frame size is
`803 + 130*S + 17*N + K + u(8 + 130*S) + u(8 + 17*N)`.
The maximum is **130,995 bytes**, so the maximal valid pair is **364,450
bytes**. This includes the pinned Norito header and every field prefix. The
nine-body fixture with a two-byte bond occupies 130,963 bytes. Both valid
and late-invalid `--max-context` fixtures reach the structural maximum.

The [typed context decoder](../crates/iroha_data_model/src/governance/anonymous_ballot/context.rs)
checks the outer cap before decoding, then limits each sequence to 1,000
elements, both sequences together to 1,010, and cumulative nominal Norito
allocation charges to **327,680 bytes**. The ten-body restriction is checked
structurally after decoding; generic Norito decode APIs do not inherit this
entry-specific policy. The charge includes sequence counts, span storage,
element payload charges, retained vectors and bounded numeric backing.
It is not physical heap or workspace: codec controls, allocator overhead,
validation/error scratch and the rest of verification require separate bounds.
Structural validation does not authenticate supplied digests. The
`EncodedBallotContextV1` constructor checks the same byte cap before allocating
its encoded output; its caller still owns structural validation and authentication.

The [typed envelope decoder](../crates/iroha_data_model/src/governance/anonymous_ballot/ballot.rs)
permits zero sequence elements and exactly **233,012 bytes** of cumulative
nominal allocation: its one fixed proof copy. Positional fields borrow input;
other scalar and fixed-byte values stay inline. Wrong field or proof lengths
fail before that copy. A failure after proof construction retains the nominal
charge even though the failed value's owner is dropped. These charges exclude
codec controls, allocator overhead and error storage, so this is not a physical
workspace certificate.

Both typed decoders retain Norito's original local refusal owner. Schema and
canonical-default ceilings are created inside the classification boundary and
remain invalid-input errors; an original enclosing budget or reported allocator
failure is local unavailability. Equal numeric ceilings do not determine origin.
Binary and JSON byte carriers preserve that distinction through nested decoding.
Admission and block checks must not turn a local decode shortage into malformed
ballot evidence or consume a nullifier. Independent replay applies the same rule
to sealed-list decoding. No wire representation or proof rule changes.

The [wire-size tests](../crates/iroha_data_model/src/governance/anonymous_ballot/context_wire_size_tests.rs)
cover the formula, prefix transitions, body subsets, bond widths, maximal
context roundtrip and fixed envelope size. The [context decoder controls](../crates/iroha_data_model/src/governance/anonymous_ballot/context_decode_tests.rs)
cover valid-header malicious counts, combined limits, early refusal and nested
carrier budgets. The [envelope controls](../crates/iroha_data_model/src/governance/anonymous_ballot/envelope_decode_tests.rs)
cover exact proof charges, malformed fields, late failure and nested binary/JSON
refusal provenance. The [envelope-refusal receipt](../docs/validation/parliament_ballot_canonical_resources/envelope-refusal-receipt.json)
records the earlier 55-case campaigns on its own inputs and executables.
It supplies historical boundary evidence. The current worker requires
fresh build, allocation, site and refusal evidence.

The earlier [in-memory worker](../crates/iroha_parliament_ballot_proof/examples/memory_entry/README.md)
accepts one bounded standalone `TEST_RECORD`, with trusted row and role.
Its evidence remains specific to that source and format. Both workers retrieve
bounded regular files before invocation and retain immutable caller storage
until the worker joins. Actual slice lengths, not metadata or spare capacity,
supply admission. Retrieval and caller buffers are outside verification; owned
copies and their destruction are inside. The frozen original file-reading
worker has its own earlier scope.
The earlier [122-observation campaign](../docs/validation/parliament_ballot_memory_entry/README.md)
passed but its fatal stdout write could block inside charged work. The
[shared-control revision](../docs/validation/parliament_ballot_fatal_control/README.md)
removes that write and passes its own 122 observations, including direct borrowed
oversize refusal and separate full/broken-output controls. This is finite
boundary evidence; complete workspace and physical-cost claims remain open.

Admission reads only trusted metadata and actual borrowed byte lengths:

1. Reject an input length above its copy-in cap before arena allocation or
   decoding. The supervisor caps staging independently, and the borrowed entry
   checks the actual slice length even if file staging was bypassed.
2. Require at least one work unit and an available byte budget no smaller than
   the sum of actual input lengths. Check both counters before mutating either one.
3. Debit both dimensions atomically and return a linear, single-use reservation.
4. Copy at most the reserved bytes into the worker, then execute once. A changed
   length cannot reuse the reservation. Declared inner lengths and roster size
   never lower the debit.
5. Retain the full debit after success, any early or late malformed-input
   rejection, an unused reservation, or worker/resource failure. There is no
   refund path.

The diagnostic's fixed mapping and native thread setup precede worker-local
admission; refusal reports still include that reservation. Zero charged units
or arena allocations do not imply zero supervisor/setup cost.

The standalone unit covers either row and role and any supported roster size;
the typed diagnostic uses the same unit for one complete V1 vote-validity call.
It is an abstract whole-call reservation, not one instruction,
millisecond, gas price or assumed 250 ms certificate. Portable and accelerated
builds use the same debit logic. Work shortage and byte shortage execute no
verification and leave both remaining budgets unchanged.

## Workspace and failure boundary

The proposed 64 MiB scope is **one serialized cold verifier invocation**.
Its owned inputs, decoding, list and transcript buffers, backend scratch,
allocator bookkeeping, alignment, fragmentation and cleanup belong inside
the scope. Native stack, guard pages and control storage are counted
separately. Cipher schedules and scratch that the compiler places on the
stack consume its reservation. Only bounded input bytes cross from the
caller.

The diagnostic worker reserves a 32 MiB reclaiming heap, 1 MiB of allocator
metadata, an 8 MiB native stack, two OS-page guards and 64 KiB of control
storage, plus one native shared fatal-control page. At 16,384 bytes per
native page the reservation is 43,106,304 bytes, leaving 24,002,560 bytes
of the 64 MiB budget. At the supported 65,536-byte page ceiling it is
43,253,760 bytes, leaving 23,855,104 bytes. The worker reports its actual
partition sizes and sum. No arena request falls back to System.
Unsupported native targets or
mapping/stack setup failures refuse the invocation. The supplied stack must be
the actual worker stack; a thread-builder request alone is insufficient.
Verifier-owned heap values are freed before reporting. The one-shot child
retains the published mapping through reporting until process exit, avoiding
an allocator pointer/unmapping race; repeated invocation is refused.

Code and immutable tables, the supervisor's stack, loader/kernel/thread
infrastructure, network/disk retrieval, and unrelated node queues are not
verifier workspace. This definition is neither all-process RSS nor requested
Rust heap alone. Runtime/TLS or direct-system allocations caused by verification
still require an explicit audit or bounded allowance; they cannot be silently
put in the excluded node overhead. Allocation optimization can move work to
the bounded native stack, but does not establish that all valid executions
finish within the available space.

An arena allocation failure uses an explicit worker resource-failure exit.
The child stores its exact debit before charged work; exhaustion publishes a
shared atomic marker and exits without formatting or writing. A separate
supervisor reads the native control page after child death, checks the marker,
debit and exit together, then publishes the result. Normal results must agree
with the shared debit too. Missing/corrupt control or a diagnostic timeout is an
operational error, preserving raw evidence and never inferring a refund.
The parent may block while publishing afterward; whole-command completion is
outside the charged verification-time claim.
It is not caught by unwinding through `GlobalAlloc`. A signal, panic or otherwise
unclassified worker termination is a worker error, not an inferred allocation
failure and not an invalid-proof result. The standalone supervisor preserves
these distinctions. Any later production consumer must treat local resource
unavailability as inability to validate, never a consensus-invalid ballot.

Multiple invocations require separate worker reservations. Node admission must
bound concurrency and add its own queue/cache/shared runtime overhead; multiplying
64 MiB by worker count alone is not a whole-node memory certificate.

## Source accounting and measurement

[The executable inventory](../scripts/check_parliament_ballot_resource_accounting.py)
joins the canonical envelope, network, window and stamp, signed registration,
seal, logical verifier operations and workspace. The standalone proof uses a
different input representation. The [earlier source record](../docs/validation/parliament_ballot_resource_bindings_20261221/README.md)
describes its own snapshot. The live checker derives the current inventory
from the reviewed sources and resolved packages. A direct registration uses
a 160,469-byte framed instruction. The outer transaction still requires
ordinary signature, size and admission checks. The work stamp commits to the
233,418-byte authorization and canonical context. The window is a board
decision. It adds no field to the signerless envelope.

### Verifier work

The [verification schedule](../scripts/parliament_ballot_verifier_schedule.py)
separates five proof codec refusal prefixes and 26 typed worker outcomes.
Each codec prefix covers the checks reached in `decode_as`. The outcome
bounds count scheduled hashes through the relevant stage. Every admitted
vote retains its full debit, including a late proof failure. The maximum
canonical candidate vote schedule allows 26,021 Keccak-f[1600] permutations.
The ledger recomputes the frame lengths for all 998 roster sizes at
maximum policy width, checks every outcome against the complete path
and compares the three fixture-size schedules independently. The backend
sponge widths are fixed for each proof row and role.
Counting every outer schema identity as a cache miss adds 20 SHA-256
inputs of 1,711 bytes total for voting, and 16 inputs of 1,180 bytes for
registration. Separate padding gives 40 and 32 compression blocks respectively.
Runtime hook costs and serializer internals require separate treatment.

The [standalone model](parliament_ballot_b6_standalone_resources.md#arithmetic-hashing-and-bounded-loops)
details the common backend. The candidate vote allows 19,133 AES-256 keys
and 2,750,672 logical blocks if all internal nodes are charged. Excluding
the hidden root gives the tighter site ceilings of 19,132 keys and
2,750,668 blocks. Per-proof counts depend on the skipped ancestors.
The instruction path expands only encryption round keys. The portable
fixsliced path uses a local schedule. Neither requests a provider box.
The historical 960-byte box, dispatch and drop counts do not apply.
At 1,000 seats the alternative scalar and vector bounds are 12,259,988
and 13,909,439 carry-less word products respectively. Each includes its
own reduction schedule. The Apple silicon counter records vector PMULL
separately from [scalar loop sites](../scripts/parliament_ballot_scalar_sites.py).
The scalar reader checks the invariant operand, both 16-MUL halves,
their masks, reduction trees and reversed high word before counting one
product per observed inner iteration. It does not infer a trip count or
verify the array indices. Unreviewed loop forms require a new audit.

Applying G to the gate heads takes 2,824,992 byte XORs at the fixed
table weight. The [CRT lift](../crates/iroha_zkp_vole/src/crt/matrix.rs)
uses subset tables and 64-byte strips and transposes 214,016 eight-by-eight
bit tiles directly into 1,712,128 row bytes. The original columns remain
live alongside the rows and 24,576 bytes of scratch. No extra lifted
column buffer is charged.

### Allocation quantities and sufficient conditions

The [typed request model](../scripts/parliament_ballot_worker_allocations.py)
follows the canonical vote from the two copies through the boxed result.
At 1,000 seats, ten required bodies and a 17-byte bond with two native
limbs, the complete modeled trace has 126 requests. Cumulatively these
request 7,769,565 bytes and occupy 9,276,096 rounded buddy bytes. The
journal's `arena_total_block_bytes` counts the latter, even when a later
request reuses an address. `arena_peak_requested_bytes` and
`arena_peak_block_bytes` count simultaneous live bytes before and after
rounding. `arena_max_block_end` records the greatest occupied end offset,
including gaps. It includes the backend and cannot establish the placement
of the frontend alone.

For a request let `B` be the next power of two covering its size, alignment
and the 64-byte minimum. Start with an empty heap and `H=0`. An aligned
block beyond all earlier ends fits by `H' = ceil(H/B)*B + B` if that end
is within the heap. Eager coalescing and leftmost placement can only improve
on that bound. Giving no credit for releases yields **12,994,048 bytes**
as the maximum prefix bound over all 998 roster lengths at the widest
policy. Narrower policies are dominated at each length. This sufficient
condition assumes full quota and the source sequence and layouts. Matching
an observed trace does not establish the same sequence for every compiled
path, malformed input, omitted owner or exceptional exit.

The [workspace model](../scripts/parliament_ballot_workspace_accounting.py)
also analyzes the normal backend independently. The candidate vote trace
allows 43 allocation attempts, 3,048 buddy tree byte reads, 1,288 writes
and 129 lock acquisitions. Candidate registration allows 40 attempts.
The smallest roster bounds tree depth. One prefix covers a failed request
through refusal. Fatal publication is separate and lock retries remain
unbounded. The isolated candidate vote trace peaks at 3,423,050 requested
bytes and 4,255,360 rounded bytes. Adding 1,314,048 rounded bytes for
named entry owners including hooks gives 5,569,408 rounded bytes.

Across 20 stages outside the backend, the named owners use at most
1,756,080 requested bytes and 1,839,424 rounded bytes. This includes
frame growth with overlapping allocations. Each policy comparison can
materialize a two-limb 16-byte ceiling. Decoding can reserve 512 bytes of
bond digits, reduced to 64 by the decimal width check and at most 16
after policy acceptance. Inline comparison scratch still requires stack
analysis.

The following placement arguments are conditional alternatives. Each
assumes a full quota and no interleaved outside allocations during the
normal backend trace.

- Retain the upper end of each live backend owner, removing it on release.
  At each step take `H` as the larger of those ends and a fixed bound on
  live frontend ends. A 20 MiB frontend bound gives a candidate vote end
  of at most 29,769,728 bytes. An 8 MiB bound gives a comparator vote end
  of at most 27,672,576 bytes. In 64-byte steps the largest sufficient
  frontend bounds are 24,098,816 and 16,644,096 bytes respectively.
  Exceeding one only exhausts that argument.
- If excluded frontend owners end by byte 17,751,552 during the normal
  canonical call, named owners keep backend entry within 20 MiB. Another
  sufficient premise uses the first 80 aligned 256 KiB bins of an
  initially empty heap. Allow 29 named and 51 additional simultaneous
  blocks, including the next request. If each fits one bin with alignment,
  a vacant bin is available before each frontend allocation. Count growth
  overlap, decoder diagnostics and cleanup.
- Three initially vacant aligned 2 MiB regions also suffice for the
  candidate backend. The columns and rows each require a whole region.
  Projecting smaller requests onto vacant regions in address order gives
  an end bound of 1,785,856 bytes within one region. The model charges
  scratch again after a whole region is released. This argument allows
  eleven typed regions and at most two other occupied regions at entry.

The [context owner calculation](../scripts/parliament_ballot_context_owners.py)
refines the ordinary decode stage. Each list has at most 1,000 elements
and they share a cumulative 1,010-element limit. The decoder reserves
each list after checking its count and releases its span plan before
starting the next field. Both lists can overlap the bond magnitude.
Across 511,456 count pairs and zero to 64 native limbs, these allocations
need at most three simultaneous blocks, 160,000 requested bytes and
180,224 buddy bytes. The two byte maxima can occur at different counts.
Including both input copies, three hook owners and two decoder counters
gives 586,224 requested bytes and 704,960 buddy bytes on the assumed
64-bit layout. These bounds include raw data before structural validation.

The [diagnostic inventory](../scripts/parliament_ballot_diagnostic_accounting.py)
counts the six envelope header errors, fixed and numeric Norito errors,
the network hash marker and owned enum and bond diagnostics. A malformed
envelope retains the codec string while formatting the block rejection.
An original owned message drops before the rejection is built. The worker
drops a context error without building a rejection. Moving a classified
local refusal can retain one already charged counter owner and requires
no further heap request. Each failing call stops at one stage.

| Terminal stage | Additional diagnostic buffers | Additional requested bytes | Additional buddy bytes | Total named buddy bytes | Simultaneous named blocks |
|---|---:|---:|---:|---:|---:|
| Context decode | 3 | 350 | 640 | 705,600 | 13 |
| Envelope decode | 3 | 543 | 640 | 1,052,800 | 17 |

Including these errors in the simultaneous count leaves room for 63
other live blocks in the first 80 bins under the same placement assumptions.
This requires the pinned string growth policy and ordinary serial decoding.
Other errors, formatting internals, preparation and unwind remain open.

### Compiled evidence and timing

The [compiled worker ledger](../scripts/parliament_ballot_worker_obligations.py)
requires the current portable and accelerated release images, source and
feature records, raw campaigns, shape journals and instrumented site
counts. It evaluates 13 rows across two terms. Both require executable
identity. The schedule also requires kernel inventory, measured counts,
maxima and exceptional control flow. Canonical envelope site counts cover
votes. A [separate registration counter](../scripts/parliament_ballot_registration_sites.py)
replays seven candidate standalone cases per mode on the release reservation
workers. It distinguishes both compiled verifier entries and checks the
profile-only prefix for malformed record lengths. The standalone records
use test framing. Both campaigns require exact scalar counts on portable
images and zero scalar counts on accelerated images. The separate
[signed registration campaign](../scripts/parliament_ballot_signed_sites.py)
requires five matching public transaction fixtures across the two builds.
The valid and re-signed coefficient cases must consume the typed V1
schedule, including the authority binding. The admission-only calls and
the signer, body and wire refusals must consume zero proof kernels. This
diagnostic cannot establish chain admission, registered membership or
the one-use authorization of a State execution. The control-flow audit
checks direct entries, address references,
thread creation and cleanup. Unresolved entries into a kernel path prevent
closure. Workspace requires system-interface
review, native storage, heap and stack containment, refusal coverage,
ordered request correspondence and the largest ballot. Run the
[preparation driver](../crates/iroha_parliament_ballot/examples/canonical_resource_probe/README.md#compiled-worker-evidence-on-apple-silicon)
on the candidate, then inspect every row.

```sh
python3.12 -B scripts/check_parliament_ballot_resource_accounting.py --workers "$WORKERS" --require-complete
```

Missing evidence or an open term prevents strict success. A source-only
run may succeed while both terms remain open. The earlier [binary
measurements](../docs/validation/parliament_ballot_resource_bindings_20261222/README.md)
and [codec inventory](../docs/validation/parliament_ballot_resource_bindings_20261222/codec-scope.json)
retain their own source and executable identities. Their TLS, thread,
registration, relocation and release conclusions require fresh verification
on changed images.

The current ARM64 reader compares the import declarations with the
bindings and native stubs. It validates each relocation against its
section and each thread-local descriptor against its bootstrap binding
and template offset. The ledger reports the main executable's initialized
and zero-fill bytes per template, with descriptor storage separate.
This static extent excludes other images, thread runtime overhead and
destructors. It cannot be added to the callbacks as an independent
charge because a callback may already include the allocation.

The worker journals allocator transitions in existing control storage and
samples stack depth at those events. Matching layouts, replaying every
buddy transition and checking guard pages do not bound recursion, indirect
calls or native frames. The [Darwin observer](../crates/iroha_parliament_ballot/examples/canonical_resource_probe/workspace/native_requests.rs)
runs only during journal collection on Apple silicon macOS. It checks
both callbacks, then counts malloc, new realloc sizes and mapping bytes
from before worker creation through join without credit for releases.
The compiled ledger includes the stamp sweep alongside primary and
supplemental calls when reporting the maximum occupied prefix, cumulative
rounded requests, sampled stack depth and combined native bytes per call.
Each sweep call needs both native counters, even when the sum is zero.
Exceeding the remaining 64 MiB allowance fails the observation. These
callbacks run **after acquisition**. They cannot enforce the limit before
acquisition or account for unreported TLS and runtime storage. The ledger
keeps that obligation open and `native_storage_enforced` remains false.

The [cold runner](../scripts/check_parliament_ballot_cold.py) uses fresh
processes with no journal, native hooks or injected site counter. It keeps
the first launch. The OS may cache executable and data pages. Any accelerated
`cold_verification_ns` at or above 250,000,000 fails the diagnostic.
Supervised launch through exit and portable timing are reported separately.
The six cases cover canonical vote validity. Registration, worst-case
coverage and baseline qualification need separate evidence.

## What this implementation can establish

Tests must establish atomic debit boundaries, no early-failure refund,
same-length reservation enforcement, bounded copy-in, arena alignment and
non-overlap, reallocation/copy behavior, reclamation/coalescing, exhaustion,
native stack placement, and outcome/charge parity across feature modes. The
standalone campaign uses eight independent ballot fixtures and their controls.
The [canonical campaign](../scripts/check_parliament_ballot_canonical_resources.py)
uses six public fixtures shared by both modes. Each 3-, 500- and
1,000-seat valid vote has 17 controls. Each seat count also has one
separately stamped late-invalid vote. Both largest contexts exercise the
maximum policy. This gives **57 cases per mode**. The separate
[boundary checks](../scripts/parliament_ballot_worker_refusals.py) derive
heap limits from each of the six original journals per mode. Every time
the sum of live rounded blocks reaches a new high, a separate call
reserves one byte less than that sum. This includes each input copy.
Each call must exhaust the arena with the debit intact. At the exact
peak, the original outcome and complete journal must repeat for both
accepted and late-invalid votes. The number of calls depends on the trace.
Each accepted fixture adds eleven more controls. Five calls reframe
a changed network, unknown profile
and individual body, list and policy digest mismatches with valid
checksums. Two more calls encode a proof one
byte short or long with consistent enclosing lengths and checksums.
Both must fail envelope decoding before any stamp or proof check.
The final four calls exercise missing paths and directories separately
for the envelope and context. A retrieval failure must identify the
correct input and stage, with zero debit, no arena use and no journal.
Replay checks the supplied paths, including absence and directory type.
For every charged journal the original nonempty input copies must
remain live until the final drops in reverse order. Freeing an input
and reusing its address for an identical layout fails this check.
The ledger checks the ordered layouts through the trusted-network
refusal, three derived-field mismatches and network, scope and profile
refusals after envelope decoding. These seven controls use the original
fixture's allocation shape. Each derived-field mismatch changes a single
fixed-width field. Body mismatch stops before copying the sealed list,
list mismatch before encoding the policy and policy mismatch before
constructing scope inputs. These prefixes cover only their named controls.
The separate site counter replays all 57 primary cases and the seven
reframed refusals for each of the three valid fixtures, for 78 cases
per mode. It reconstructs each mutation from the accepted bytes. A
list digest mismatch stops before the policy and scope hashes, so its
count excludes those 14 permutations from the maximum context check.
Body mismatch also excludes the entire list hash. Policy mismatch
excludes just the five scope permutations. For calls that
reach the policy hash the site counts use the actual policy frame.
Only calls that reach the stamp also use the actual context width in the
stamp payload. With nine bodies and a two-byte bond the policy hash
absorbs 545 bytes and takes eight permutations. The maximum policy
absorbs 577 bytes and takes nine. The all-input schedule retains that
upper bound.
The separate shape
campaign uses 1,320 derived contexts through stamp refusal. These checks
do not exercise proof execution on every shape. The
[historical 55-case campaigns](../docs/validation/parliament_ballot_canonical_resources/README.md)
used their own workers and inputs.

Every case records its input identity, executable/source identity, result,
debit and enforced mapping sizes. Interrupted or source-drifted campaigns must
retain completed cases while refusing a successful final publication.

Successful finite cases demonstrate implementation and feasibility, not
all-valid-input sufficiency. Separate flags distinguish reservation semantics,
arena/stack containment, complete workspace coverage, physical-cost calibration
and profile qualification. The latter three remain false until supported by
their own evidence.

The historical [native endpoint experiment](../docs/validation/parliament_ballot_native_probe/README.md)
derives a diagnostic worker without modifying the frozen resource worker. It
counts 21 named process-wide allocation/mapping endpoints across setup, charged
verification and teardown, with fresh-process routed/System/thread/TLS/panic
controls before proof observations. A marker collision, missing positive control,
overflow or missing snapshot cannot become a successful zero-call observation.
Terminal resource failure remains an incomplete interval. Requested endpoint
bytes are not unique live bytes, and installed runtime UUIDs do not authenticate
source correspondence. Hidden calls and other coverage gaps remain explicit;
this instrument does not discharge the complete workspace requirement.

The historical [allocation-stream worker](../docs/validation/parliament_ballot_allocation_trace/README.md)
also compares real verifier allocation/free order, layouts and offsets against
the source grammar. Its 132 corpus observations and 14 controls pass, including
charged read errors and invalid recorder/terminal controls. The recorder adds
16 MiB outside the original reservation and serializes after cleanup. Finite
stream membership does not establish complete compiler correspondence, native
coverage, all-input completion or a whole-process 64 MiB bound.

The [ownership audit](../docs/validation/parliament_ballot_ownership/README.md)
and [compiled free predicates](../docs/validation/parliament_ballot_free_predicates/README.md)
support conditional arena-origin reasoning without proving universal pointer
provenance or excluding any of the ten unconditional free sites. The separate
[I/O error guard](../docs/validation/parliament_ballot_io_error_guard/README.md)
checks a non-Custom destructor return path; its charged-read source argument
does not cover all worker errors or bound native read/retry behavior. These
refinements leave the full service's workspace and time requirements open.

## Remaining selection and policy obligations

TODO: complete the runtime/System/TLS coverage audit and establish that every
valid maximum-size input, and every admitted malformed path, either finishes
within the reservation or has a specified non-consensus resource outcome.
Independent unsafe-code review and target execution evidence are required.

TODO: qualify the full service on the named Xeon baseline, including all relevant
malformed paths and cold conditions. Only then derive `B_work`, stamp difficulty
and admitted concurrency from a defensible worst case. The owner's Intel run
remains deferred; this contract does not substitute the development Mac.

With this proposed tariff, at most `B_work` calls can be reserved per block.
Byte packing imposes a separate bound. Actual casting capacity additionally
depends on eligible blocks, opening/closing positions, minimum cadence and
post-synchrony inclusion assumptions. No casting-window formula or committed
policy value is silently chosen here.

The cryptographic proof, primitive/resource premises, independent assessments,
owner acknowledgements, validation of the final integrated schemas and ingress
costs, and named phone qualification remain required. The exact encoding formula
and nominal decoder limits do not close the physical-workspace requirement.
Design section 12.2 authorizes production-schema
and Core integration engineering alongside qualification; binding production
activation remains disabled until all qualification requirements hold.
