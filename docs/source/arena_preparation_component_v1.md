# Arena preparation component V1

`arena_prepare_air` is an **unregistered, test-only relation candidate** for
exactly two living permanent slots and two consecutive nonterminal FreeForAll
ticks. Its nested `test-utils` native harness is a source candidate awaiting
compilation and review before heavy execution. No preparation native proof is
qualified. It does not authenticate a Core-selected input history or qualify
Arena execution. The registry, funded-session gate and frozen N1 bridge are
unchanged.

The relation binds exact eight-byte controls and the complete incoming boundary
to a separate caller request. It also binds network bytes, session, full epoch,
start tick, ordered roster identities, map ID and the actual canonical map digest. These are public operands, not
signatures, finality evidence or retained Core authority. Geometry is a compiled
capture of the four current canonical maps (38/40/38/42 walls); callers cannot
supply replacement geometry under a claimed digest.

## Supported transition and explicit limits

Each statement includes five complete supported boundaries: incoming, preparation
output, tick output, second preparation output, and second tick output. Every
future-affecting field in this supported shape is retained: configuration, all 27
player fields, all nine account limbs/counters, objective/global fields and
ordered existing damage history. Full u64 amounts use two u32 limbs to avoid
Goldilocks aliases. Projectiles and entities have explicit zero lengths. Events
and removed-entity presentation lists are excluded, as in the canonical state
encoder. The observer exhaustively destructures the canonical types, so adding a
field requires an explicit capture decision.

| Covered by CPU equations | Rejected or still unresolved |
| --- | --- |
| Exact control decoding, yaw/pitch, timer saturation, stance expiry/whiff, reload interruption/completion, guard/stamina, jump/gravity and landing | Ability/loadout requests; dead, exhausted online, pending-loadout or respawning players |
| Canonical Q15 movement, integer L1 normalization, actual-map bounds and ordered x-then-y collision against every wall | Entities/barricades, projectiles, other modes and unsupported boundary domains |
| No-emission attack preparation, including manual/empty reload and charging | Any emitted ray, melee strike or projectile, even if it would miss |
| Existing history retained or expired at the exact 300-tick boundary, preserving every entry and its order | Newly appended damage history, including a nonlethal hit; attack/contact/damage composition remains required |
| Protected or off-pulse hazard positions and unchanged nonterminal state | An exposed player inside an active hazard pulse; terminal ticks/outcomes |

The public history cap is 32 entries for this component. The supplied incoming
boundary is fixed by the separate caller request but is not proved reachable
from admission/genesis. Player field zero is team, while
permanent slots are array indices bound to the ordered roster. Same-team FFA
remains legal; replacing all five boundaries cannot replace the requested
incoming state. The fixture sentinels deliberately exercise objective and account carry fields even though their reachability is not
part of this slice. No synthetic open scene replaces the actual map.

Horizontal moves are axis-aligned and at most 100 integer millimetres. For that
bounded displacement, a nonzero integer slab distance cannot round across zero
or one under the canonical Q20 division. Closed interval overlap therefore agrees
with the canonical expanded-box `contains || intersect` predicate. This local
argument does not extend to arbitrary rays; 2,400 independently observed actual
wall cases exercise its closed edges, zero displacement and upper z boundary.

## Focused evidence and reproduction

The captured fixture metadata records the exact canonical source hashes, observer
source, capture script, cached sha2 dependency, compiler command and output
hashes. The observer copies source from an explicit Arena checkout and appends
access wrappers; it does not replace any computational body. The expected full
tick outputs come from original `World::step`, independently of the candidate AIR.
The optional Arena checkout is needed only to regenerate observations.

```sh
python3.12 scripts/capture_arena_prepare_reference.py \
  --arena-root /absolute/path/to/sora-arena \
  --output target/qualification/preparation/new-capture \
  --sha2-rlib /absolute/path/to/compatible/libsha2-HASH.rlib
```

The default writes candidates only to the fresh output directory. The explicit
`--update-fixtures` option installs them after successful capture. Original
canonical hashes are checked again before accepting the capture.

```sh
python3.12 scripts/check_arena_prepare_cpu.py \
  --output target/qualification/preparation/new-cpu-run \
  --extern zeroize=/absolute/path/to/compatible/libzeroize-HASH.rlib \
  --extern thiserror=/absolute/path/to/compatible/libthiserror-HASH.rlib \
  --extern sha2=/absolute/path/to/compatible/libsha2-HASH.rlib \
  --extern norito=/absolute/path/to/compatible/libnorito-HASH.rlib
python3.12 -m unittest pytests.scripts.test_arena_prepare_tools -v
```

The current runner also includes the separate [carbine composition](arena_carbine_component_v1.md)
and its geometry/ray dependencies. Norito is needed by the existing ray fixture
parser. The counts below describe the historical preparation-only run.

The harness compiles the actual relation modules against the actual extracted
native Goldilocks base-field implementation. It runs 28 CPU tests: ten preparation
tests and 18 existing arithmetic/aim/attack tests. Preparation coverage includes
131 supported full-boundary cases, 11 canonical unsupported transitions, 465
individual boundary-field mutations, exact controls and identity, ordered history,
wall schedules and 3,364 private-column mutations. Five Python tests check the
capture/provenance guards. This is **standalone source compilation and field
constraint evaluation**, not a whole-crate Cargo test or proof experiment.

Maximum observed sizes are 1,128 rows per statement and 571 columns / 619
constraints for one row at signed source `357c722`. These are CPU row statistics, not a composed native
layout, proof size, proof duration or release performance result. No verification
cap was raised. Retained earlier failed local attempts include an observer setup
with invalid initial bond parameters and a test expectation of 22 damage where
the retained mark correctly made canonical damage 27; final captures preserve
the canonical behavior.

The same signed `357c722` also compiled in the actual privacy crate with Rust
1.93.1, `test-utils`, the established privacy test optimization override and one
build job. Exactly ten preparation tests ran and passed, with 3,042 unrelated
tests filtered out. The raw collector reported failure because its single-line
test regex missed two diagnostic-emitting test blocks. That error is retained;
an independent terminal checker authenticated the ten complete blocks, all three
zero process exits, source, binary and log hashes. This evidence applies to that
source, before the native harness and uniform wall-program changes below.

## Native preparation source candidate

`arena_prepare_stark_research` is nested below the test-only relation and also
requires `test-utils`. It has no exported API or registry entry. The initial
experiment selects only the captured `map0-class0-motion` case: two players,
two ticks, actual current map geometry, nontrivial timer/account/global carries,
movement and landing, no-emission gathering, and ordered history expiry.

The native verifier reconstructs `relation(request, statement)` without witness
evaluation. Exactly equal arithmetic programs, including every operation,
constant, bound and equation, share a packed scratch bank. Immutable wall
extrema become verifier-reconstructed fixed operands so walls share a single
program; they still come only from the compiled canonical map. Public claims
cannot choose the wall set or selectors. All row operands and the one-hot
schedule are verifier-fixed, with zero scratch padding to 8,192 rows.

The transcript length-frames the complete separate request and statement:
identity, all 32 control bytes, requested incoming state, all five boundaries,
ordered history and every intermediate claim. Full epoch and monetary values
retain their original limbs/bytes; they are never reduced modulo Goldilocks.
The computational source manifest is also bound. This establishes caller-bound
context only; an alternative valid caller context can have its own proof.
Neither context is promoted to retained Core authority.

The candidate keeps the existing native profile: degree four, 136 queries,
eightfold LDE, terminal size 1,024, terminal degree 143, four composition chunks,
and the four-MiB proof cap. Local 4,096 column and constraint ceilings reject an
oversized component instead of changing verifier gates. The new layout and
wire bound are **unmeasured until the actual compiled adapter checks run**.

Five non-ignored Rust tests cover canonical boundary/schedule correspondence,
layout caps, complete transcript mutations, private trace/order/padding
equations, and explicit builder refusals. One ignored expensive experiment is
written to retain:

- One actual proof and a separate verifier invocation rebuilding its adapter.
- 27 independent public-context mutations reaching the native verifier,
  including two alternative locally valid contexts, plus corrupt and truncated
  proof rejection.
- Eight actual prover `Constraint` results: changed decode, scalar, movement
  and wall scratch cells; reordered decode/scalar rows; nonzero padding; and
  freshly generated traces for false preparation/final position boundaries.

Unsupported-domain refusal, native verifier rejection and native prover
`Constraint` are different evidence classes. The experiment requires the
specified class, records each result individually, retains an unexpected proof
if a malicious witness succeeds, and only writes its final passed receipt after
the complete cohort. Fresh process-specific output goes under
`target/qualification/preparation/native-proofs-PID`; source manifests, raw
public inputs, proof bytes, layout and durations are retained. An outer durable
runner must additionally bind signed source, toolchain, binary, process status
and logs, as with the previous component experiments.

No new Rust compilation or native experiment has run for this source candidate.
After review, the existing Cargo build recipe can compile it, and selecting
`execution_proofs::arena_prepare_air::` runs the ten relation tests plus five
native adapter CPU checks while leaving the experiment ignored. Explicitly
selecting `actual_native_movement_proof_and_adversarial_cohort` with `--ignored
--exact --test-threads=1` is a separate expensive step requiring the fully
qualified test name. The previously qualified 132,021,808-byte test binary has
been copied by SHA256 before any future build can overwrite its warm-target
path. Existing qualification receipts remain immutable.

## Remaining qualification

Before a preparation proof claim, compile and check the new native candidate,
review its verifier-fixed schedule and complete public transcript binding, then
prove/verify the actual transition and run adversarial prover negatives. Then compose emitted attacks,
ordered hits/damage and all history appends with the complete boundary instead
of a projection. Ability/entity/projectile, death/respawn, objectives, outcomes
and economy branches remain outside this component.

Full execution also needs the canonical retained Core commitment/reveal and
checkpoint/removal history, admission/manifest/roster authority, an authenticated
initial state and all subsequent transitions. Full-match payload limits and the
12-player/36,000-tick, four-validator and reference-M1 resource gates remain open.
Passing these CPU tests enables none of them.
