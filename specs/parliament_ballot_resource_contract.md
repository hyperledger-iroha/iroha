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

The six [wire-size tests](../crates/iroha_data_model/src/governance/anonymous_ballot/context_wire_size_tests.rs)
cover the formula, prefix transitions, body subsets, bond widths, maximal
context roundtrip and fixed envelope size. Nine [context decoder controls](../crates/iroha_data_model/src/governance/anonymous_ballot/context_decode_tests.rs)
cover valid-header malicious counts, combined limits, early refusal and nested
carrier budgets. Nine [envelope controls](../crates/iroha_data_model/src/governance/anonymous_ballot/envelope_decode_tests.rs)
cover exact proof charges, malformed fields, late failure and nested binary/JSON
refusal provenance. The [current receipt](../docs/validation/parliament_ballot_canonical_resources/envelope-refusal-receipt.json)
records 107 model tests, 79 protocol tests (two fixture helpers ignored) and
25 example tests. Fresh portable and accelerated workers each pass 55 campaign
cases with identical inputs, full reports and debits. All 114 scoped inputs were
unchanged around each successful build/test. This is ordinary live-checkout
validation, not a complete frozen compiler-input inventory. The initial failed
test assertions and earlier campaigns retain their own scope.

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
Its owned input, decoding/list/transcript buffers, backend/relation scratch,
AES provider boxes, allocator bookkeeping/alignment/fragmentation and cleanup
belong inside the scope. Native stack, guard pages and control/result storage
are separately reserved and counted. Caller spare capacity does not cross the
boundary: only bounded input bytes are copied.

The diagnostic worker reserves a 32 MiB reclaiming heap, 1 MiB of allocator
metadata, an 8 MiB native stack, two OS-page guards and 64 KiB of control
storage, plus one native shared fatal-control page. On the observed Mac these
reservations total 43,106,304 bytes (41.109375 MiB). Their exact mapping sizes
and sum are emitted by the worker. No arena
allocation falls back to the system allocator. Unsupported native targets or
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
different input representation. The [source record](../docs/validation/parliament_ballot_resource_bindings_20261221/README.md)
identifies the assumptions for each calculation. A direct registration uses
a 160,469-byte framed instruction. The outer transaction still requires
ordinary signature, size and admission checks. The work stamp commits to the
233,418-byte authorization and canonical context. The window is a board
decision. It adds no field to the signerless envelope.

The [verification schedule](../scripts/parliament_ballot_verifier_schedule.py)
charges five codec refusals through the last reachable operation and
separates 26 typed worker outcomes. An admitted vote keeps its whole
debit, even on a late proof rejection. A maximum candidate vote still has
2,750,672 AES input blocks. Of 356,584 calls, 337,451 encrypt eight blocks
directly in the output and 19,133 use scratch for a short tail. The latter
copy at most 778,822 output bytes. The lift transposes 214,016 eight-by-eight
bit tiles. Counter order and transcript inputs stay unchanged.

The schedule counts each key expansion once per provider construction.
For the candidate vote the 19,133 hardware constructors include 248,729
inverse column mixes. ARM generates 994,916 new words. x86 issues
248,729 key generation assists in either AES or VAES mode. The portable
64-bit provider builds one 960-byte schedule per constructor and reuses
it for all slices under that key. These are cumulative source operations.
They do not multiply the peak number of simultaneous schedules.
The [compiled constructor audit](../scripts/parliament_ballot_worker_expansion.py)
checks the ordinary 32-byte paths against the four retained ARM64 images.
It separates expansion loops and helpers from length dispatch, allocation
arguments, the schedule copy, provider pointer publication and return.
Each successful constructor requests one 960-byte box and copies 960 bytes
to it. That request is already in the backend allocation schedule. Count
native zeroing and copying by bytes only. The [dispatch audit](../scripts/parliament_ballot_worker_dispatch.py)
checks the ordinary movement of the provider pair from the constructor
through each of the five direct fill calls to the two encryption call
sites in each rebuilt image. This assumes the selected constructor
path, correct relocation, ABI preservation and no unmodeled entry.
The [drop audit](../scripts/parliament_ballot_worker_drop.py) checks the
exception tables for all five calls. The cleanup paths converge on three
calls to the provider drop wrapper. A fourth call handles an ordinary
leaf drop. For an intact provider pair with nonzero size, either ordinary
return or cleanup after the indirect drop reaches one deallocation of the
same 960-byte box. The wrapper executes 18 instructions on the ordinary
path. On unwind it executes ten through the drop call and eight from the
cleanup entry through the call to resume unwinding. These counts exclude
the bodies reached by the calls.

With one consuming drop per constructed box, 19,133 candidate constructions
allow at most 344,394 ordinary wrapper instructions. Inlined drops do not
enter the wrapper. The 18,367,680 cumulative bytes released refer to the
boxes already charged above. The check assumes register restoration and
ordinary completion of scratch cleanup and deallocation. It leaves actual
runtime selection, inlined release paths, the unwinder and allocator bodies
open. A separate capture needs fresh stack and component reports and
`--recompute`. The reference measurement keeps its own timing verdict.

Charging every outer schema request as a cache miss gives 1,180 bytes
across 16 SHA-256 inputs for registration and 1,711 bytes across 20
inputs for voting. Padding each input separately gives 32 and 40
compression blocks respectively. The root names are literals. A memo
lookup uses fixed thread-local storage already included in the native
image inventory. Nested serializer costs remain separate.

The backend makes at most 19,237 allocation attempts. The bounds for the
buddy tree are 1,460,392 byte reads and 614,936 byte writes. The smallest
seat count bounds the tree depth and the largest bounds product storage.
Charging the full trace covers each prefix through first refusal. Fatal
publication is separate. The acquisition count places no bound on lock retries.

For each live buddy block retain an upper bound on its end. Let H be the
maximum of those ends and a fixed bound on all live frontend allocations.
A request rounded to B bytes has a free aligned block by offset
`ceil(H/B)*B` if that block fits. Eager coalescing and leftmost placement
bound its end by `ceil(H/B)*B+B`. Releasing an owner removes its bound.
A provider loop can reuse one allocation when each iteration restores the
free-block topology and live owners. Peak and allocation counters remain
cumulative. The [workspace model](../scripts/parliament_ballot_workspace_accounting.py)
checks these conditions for the normal backend. The candidate vote needs
at most 31,768,576 bytes of heap address space under the 20 MiB retained
prefix premise, including alignment and holes. The end recurrence is monotone
in the retained prefix. Searching in 64-byte increments gives a largest
sufficient prefix of 22,001,664 bytes for the candidate and 12,449,792 bytes
for the comparator. One additional block exhausts this proof in either case.
The roster regression checks all 998 vote sizes. Only the product vector
changes size. Its ten rounded block sizes yield the same sufficient prefix
for each row. The 65,536-byte block first appears at 820 seats and raises
the maximum end bound by 65,536 bytes at the stated retained prefixes.

The model also charges named owners at 20 stages before and after proof
verification. Each of the two frozen policy checks can materialize the bond
ceiling as two 64-bit limbs in a 16-byte vector. The limit drops before the
next stage. The signed decoder can materialize 512 bytes of native digits.
The decimal width check reduces that limit to 64 bytes before the first
policy check. At that comparison the two vectors need at most 80 requested
bytes, rounded to 128 bytes. Once the policy accepts a positive integral
bond, at most 16 bytes remain. Both comparisons have scale zero and use
two ten-limb inputs and two eleven-limb products inline. These widths
do not establish native stack depth.
The model enumerates frame growth at all 998 roster sizes, allowing
the old and new buffers to overlap. Under the stated layout and allocation
assumptions, these owners use at most 1,756,080 requested bytes and
1,839,424 rounded bytes outside the backend on the canonical path.
During verification the named owners, three hook allocations and backend
use at most 5,544,832 rounded bytes together. The following are separate
sufficient conditions under full quota and no interleaved allocations
from outside the backend during its trace.

- If excluded frontend blocks end by byte 17,751,552 throughout a normal
  canonical call, the accounted owners keep backend entry within 20 MiB.
- For the wider prevalidation inputs, divide the initially empty heap into
  256 KiB bins. Allow 29 named and 51 additional live blocks including a
  new request. Each must fit one bin including alignment. At least one of
  the first 80 bins is vacant before each frontend allocation. Leftmost
  placement keeps the owners within 20 MiB. Reallocations, diagnostics
  and cleanup must satisfy the same premise.
- For the backend alone, three free aligned 2 MiB regions anywhere in the
  arena suffice. Within each interval between whole-region releases, project
  onto the initially vacant regions in address order. Remove any region
  used by a whole request. Removing a vacant region preserves alignment
  and only lowers projected addresses. The end recurrence on all smaller
  requests bounds their projected ends by 1,687,552 bytes. At most one
  projected region can therefore hold small blocks in that interval.
  Reserve one such region and two for columns and lifted columns. Releasing
  columns supplies a region for the row buffer before another small request.
  Releasing lifted columns then supplies another region for scratch. Neither
  step depends on recovering the first scratch region. Eleven typed owners
  occupy at most eleven regions. Other owners, including hooks, may occupy
  at most two additional regions under this sufficient condition.
- The same bin argument can reserve the final three regions by keeping
  frontend owners within the first 26 MiB. This allows 104 bins. Replaying
  profile lifetimes gives four simultaneous scratch owners. Frame growth
  retains the list concatenation, the previous frame and its replacement
  together. Under those lifetimes the maximum simultaneous named count is
  17, allowing 87 other live blocks of at most one bin each, including
  overlap during growth and errors. Byte totals still charge all scratch
  allocations in each stage together.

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

The actual excluded allocations still require evidence. The
[worker measurements](../docs/validation/parliament_ballot_resource_bindings_20261222/README.md)
separate executable TLS from loader, destructor registration and runtime
storage. On the two retained canonical images the
[registration audit](../scripts/parliament_ballot_worker_registration.py)
checks the four calls that register the same Norito observer destructor.
On a fresh thread with an empty list, ordinary success and no interference
or reentry, the list requests at most 64 bytes from System. The guard may
also call the native TLS registration routine once. With no competing,
recursive or already running initialization, neither wait path runs.
The 64 bytes exclude native TLS, loader and allocator overhead. They give
no bound on those components or on alternate exits.
The [exception audit](../scripts/parliament_ballot_worker_exceptions.py)
adds the landing pads of reached functions and checks direct branch
destinations against the four ARM64 images. The analysis leaves indirect
calls, unwind state, stack depth and native costs open. None of the
subtotals proves whole-call completion.

On the rebuilt canonical images the [free argument audit](../scripts/parliament_ballot_worker_release.py)
checks 14 guarded native release sites, including both cleanup sites
introduced by seeding landing pads. The unsigned difference test
avoids forming a potentially overflowing end address. It excludes
arena arguments under the recorded publication, layout and control-flow
assumptions. The [integrated replay](../scripts/parliament_ballot_worker_replay.py)
checks the offset of the relocated observer, the destructor callback
and the runtime call destinations. On these two canonical images the
[thread object checks](../scripts/parliament_ballot_worker_thread.py)
give one 56-byte System request per constructor reaching the allocation.
The two System drops each free the object at most once per slow
drop entry. Actual call counts, pointer provenance, thread names,
semaphore storage and allocator overhead still need evidence.
The [relocation comparison](../scripts/parliament_ballot_worker_relocation.py)
replays those original checks and recomputes routing on a separate
capture. For each canonical mode it checks 310 instruction words across
nine windows. It accepts precisely the reviewed moves of 11 calls,
two branches and one callback address calculation. Each must still
resolve to the same named destination, including the unwind resume
stub. All other words must match. These conditional TLS and thread
costs apply only to images whose comparison succeeds.
The [codec inventory](../docs/validation/parliament_ballot_resource_bindings_20261222/codec-scope.json)
tracks subsequent source changes separately from the measured images.

The worker records the greatest routed buddy-block end over the charged
interval. That includes backend allocations. A larger observed end alone
cannot identify frontend use, and finite observations cannot establish the
premise for all typed inputs or native runtime paths.

The [cold runner](../scripts/check_parliament_ballot_cold.py) preserves first
launches and reports both verification and supervised elapsed times. A fresh
process uses no retained verifier state. The host OS may cache executable
and data pages. The diagnostic applies the requested strict sub-250 ms
threshold to every accelerated verification. The baseline and production
qualification conditions in the design remain unchanged.

## What this implementation can establish

Tests must establish atomic debit boundaries, no early-failure refund,
same-length reservation enforcement, bounded copy-in, arena alignment and
non-overlap, reallocation/copy behavior, reclamation/coalescing, exhaustion,
native stack placement, and outcome/charge parity across feature modes. The
standalone campaign uses eight independent ballot fixtures and their controls.
The separate [canonical campaign](../docs/validation/parliament_ballot_canonical_resources/README.md)
retains 55 cases per mode over genuine 3-, 500- and 1,000-seat votes, a separately
stamped late-invalid vote, malformed inputs, insufficient budgets and exhaustion.
Its earlier frozen captures precede the typed decoder limits described above;
the separately retained context-boundary and envelope-refusal runs each repeat
all 55 cases per mode on their changed workers, with full report and input parity
checked from raw evidence.
Every case records its input identity, executable/source identity, result,
debit and enforced mapping sizes. Interrupted or source-drifted campaigns must
retain completed cases while refusing a successful final publication.

Successful finite cases demonstrate implementation and feasibility, not
all-valid-input sufficiency. Separate flags distinguish reservation semantics,
arena/stack containment, complete workspace coverage, physical-cost calibration
and profile qualification. The latter three remain false until supported by
their own evidence.

The separate [native endpoint experiment](../docs/validation/parliament_ballot_native_probe/README.md)
derives a diagnostic worker without modifying the frozen resource worker. It
counts 21 named process-wide allocation/mapping endpoints across setup, charged
verification and teardown, with fresh-process routed/System/thread/TLS/panic
controls before proof observations. A marker collision, missing positive control,
overflow or missing snapshot cannot become a successful zero-call observation.
Terminal resource failure remains an incomplete interval. Requested endpoint
bytes are not unique live bytes, and installed runtime UUIDs do not authenticate
source correspondence. Hidden calls and other coverage gaps remain explicit;
this instrument does not discharge the complete workspace requirement.

The separately derived [allocation-stream worker](../docs/validation/parliament_ballot_allocation_trace/README.md)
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
