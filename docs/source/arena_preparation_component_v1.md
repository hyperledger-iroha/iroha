# Arena preparation component V1

`arena_prepare_air` is an **unregistered, test-only CPU relation candidate** for
exactly two living permanent slots and two consecutive nonterminal FreeForAll
ticks. It does not generate or verify a native proof, authenticate a Core-selected
input history, or qualify Arena execution. The registry, funded-session gate and
frozen N1 bridge are unchanged.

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
  --extern sha2=/absolute/path/to/compatible/libsha2-HASH.rlib
python3.12 -m unittest pytests.scripts.test_arena_prepare_tools -v
```

The harness compiles the actual relation modules against the actual extracted
native Goldilocks base-field implementation. It runs 28 CPU tests: ten preparation
tests and 18 existing arithmetic/aim/attack tests. Preparation coverage includes
131 supported full-boundary cases, 11 canonical unsupported transitions, 465
individual boundary-field mutations, exact controls and identity, ordered history,
wall schedules and 3,364 private-column mutations. Five Python tests check the
capture/provenance guards. This is **standalone source compilation and field
constraint evaluation**, not a whole-crate Cargo test or proof experiment.

Maximum observed sizes are 1,128 rows per statement and 571 columns / 619
constraints for one row. These are CPU row statistics, not a composed native
layout, proof size, proof duration or release performance result. No verification
cap was raised. Retained earlier failed local attempts include an observer setup
with invalid initial bond parameters and a test expectation of 22 damage where
the retained mark correctly made canonical damage 27; final captures preserve
the canonical behavior.

## Remaining qualification

Before a proof claim, compile the whole crate and review a verifier-fixed native
schedule with complete public transcript binding; prove/verify the actual
transition and run adversarial prover negatives. Then compose emitted attacks,
ordered hits/damage and all history appends with the complete boundary instead
of a projection. Ability/entity/projectile, death/respawn, objectives, outcomes
and economy branches remain outside this component.

Full execution also needs the canonical retained Core commitment/reveal and
checkpoint/removal history, admission/manifest/roster authority, an authenticated
initial state and all subsequent transitions. Full-match payload limits and the
12-player/36,000-tick, four-validator and reference-M1 resource gates remain open.
Passing these CPU tests enables none of them.
