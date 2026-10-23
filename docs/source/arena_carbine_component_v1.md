# Arena carbine and Katana fallback composition candidate

`arena_prepare_air::carbine` is an unregistered, test-only relation for two
living class-zero Arc-carbine players and two consecutive nonterminal FFA ticks,
including their canonical `MELEE` Katana fallback while weapon 1 remains equipped.
It connects exact caller controls and complete incoming state to preparation,
ordered attack gathering, canonical-map ray stops, nonlethal damage and complete
outgoing state. This is source work, not a native proof, registry entry, retained
Core input authority, full match, settlement or release qualification.

The shared preparation prefix retains every supported World field and all nine
account limbs/counters per player. Each completed tick is the next tick's exact
incoming boundary. Both attacks are gathered before either contact resolves;
spawn protection still changes during gathering in permanent-slot order. Ray
snapshots are derived from those player fields and every immutable canonical
map wall. The caller supplies no replacement geometry or wall subset. The
existing staged ray equations constrain Q20 intersection fractions and order.

Contact follows mark, directional parry/guard, then actual health loss. `MELEE`
takes priority over `FIRE`, interrupts reload before its completion, consumes 25
stamina and no ammunition, and sets a 36-tick cooldown. Emitted weapon 0 selects
the 2,300 mm Katana ray with the canonical 180 mm horizontal body expansion and
60 damage (75 while marked); weapon 1 retains the carbine geometry and 22/27
damage. A Samurai parry saturates its ability-cooldown refund, and a parried
Katana adds 30 to the attacker's cooldown with u16 saturation. A carbine parry
does not add that stagger. Both attacks were gathered before these contacts;
stagger cannot cancel a pending strike. Positive actual damage appends the
exact current tick,
attacker, victim and amount in contact order. Zero damage appends nothing.
Preparation expires history only after age 300, and the component rejects a
history exceeding 32 records. The second tick consumes all changed health,
stamina, ammunition, protection, timers and history. Account/global carries and
remaining player fields cannot disappear through the combat projection.

An absent or refused attack has emission 0 and weapon 255. It retains the
original, constrained virtual non-melee 45,000 mm ray, whose contact effect is
disabled. This virtual computation is not a canonical `Shot` event. Only the
constrained emitted weapon selects Katana geometry; a MELEE request refused by
cooldown, guard or stamina cannot select weapon 0. Other emission/weapon pairs
fail the gather equations. In-range forged pairs receive deterministic virtual
geometry so negative tests reach the arithmetic/native-verifier path instead
of being counted as builder refusals. Capture metadata, relation and verifier schedule share this
convention.

Deaths, respawn, terminal states, non-carbine equipped loadouts, stances
and ripostes, abilities, entities/wards, projectiles, active exposed hazards and
other game modes are outside this relation. Unsupported branches reject;
rejection is not evidence that their gameplay has been proved. The online
incoming balances are caller supplied and are not authenticated funding.

## Reproduction

The original carbine capture and its fixture bytes remain unchanged. Its 48
supported observations remain in the suite; its formerly refused melee
observation is explicitly reclassified as `former-refusal-melee` by the current
test loader. The other three original refusals remain outside the relation.

The new melee capture copies all twelve canonical source files, checks them
against the recorded Arena commit, appends access wrappers and records original
`World::step` outputs. Original computational bodies remain byte identical.
For each supported case it also invokes the original gather and damage methods
on a clone to observe gathering and each ordered contact. The latter splits the
already-gathered pending batch by attacker; this is equivalent only in the
admitted nonlethal, no-stance/riposte, no-entity domain. The full untouched
`World::step` result independently checks the combined outcome. No expected
boundary or contact arithmetic is copied into the observer.

```sh
python3 scripts/capture_arena_melee_reference.py \
  --arena-root /absolute/path/to/sora-arena \
  --output target/qualification/melee/fresh-capture \
  --sha2-rlib /absolute/path/to/compatible/libsha2-HASH.rlib
```

Only `--update-fixtures` installs the three new melee files. The added corpus
contains 72 supported observations, 144 independent intermediate records, and
two actual unsupported outcomes (lethality and stance). It covers all four
maps, mixed/simultaneous carbine and melee, protection order, opaque walls,
movement, exact reach/body-expansion edges, mark expiry, guard thresholds,
parry refunds/stagger, empty ammunition, reload interruption, button priority,
stamina and cooldown refusal, and second-tick continuation. Together the two
corpora contain 121 supported observations and five refusals. Canonical source
hashes and immutable map bytes must match across both captures.

The extended preparation CPU runner compiles actual relation modules with the
actual extracted Goldilocks field and cached dependencies; it runs preparation,
carbine, attack, aim, geometry and staged-ray tests. It does not build Cargo or
invoke a native prover. Norito is required by the existing ray fixture parser.
The same runner now imports the actual carbine native adapter's fixed schedule,
packed arithmetic, carry equations and public transcript. It checks all 121
canonical cases, five refusals, carry/schedule/padding mutations and transcript
mutations. This compiles the shared schedule, not the native backend wrapper.

```sh
python3 scripts/check_arena_prepare_cpu.py \
  --output target/qualification/carbine/fresh-cpu \
  --extern zeroize=/absolute/path/to/compatible/libzeroize-HASH.rlib \
  --extern thiserror=/absolute/path/to/compatible/libthiserror-HASH.rlib \
  --extern sha2=/absolute/path/to/compatible/libsha2-HASH.rlib \
  --extern norito=/absolute/path/to/compatible/libnorito-HASH.rlib
python3 -m unittest pytests.scripts.test_arena_prepare_tools \
  pytests.scripts.test_arena_carbine_tools -v
```

Historical preparation proof evidence remains bound to signed `c99ee46e`, and
historical supplied-boundary combat proofs to `47db411`. Neither qualifies this
new composition. The previous signed `01d4e46` carbine native cohort finished
its positive proof and all 55 negative checks, but failed overall resource
qualification after a disk-reserve breach. Its retained artifacts and failed
result remain unchanged; neither its functional pass nor the earlier proofs
qualifies this changed source. The separate `test-utils` native adapter is
`arena_carbine_stark_research.rs`, with magic `ACR1` and carbine-specific digest,
transcript and proof domains. The existing no-emission preparation adapter is
unchanged. The new source digest includes the carbine relation and fixtures,
shared schedule, staged-ray and geometry implementations and native backend.

## Native candidate schedule and limits

`arena_carbine_stark_schedule.rs` compiles the local equations followed by four
complete ray microcycles, in tick and attacker-slot order. The ray programs are
interned only when their complete arithmetic and all 29 input/output carry
bindings match. Local programs are interned separately. Ray FIRST, TRANSITION
and FINAL flags occupy dedicated fixed columns, independent of local fixed
operands. Every ray starts from the canonical carry, every transition links the
next carry, and each final carry equals that ray's public hit claim. Local and
padding rows have zero carry; padding also has zero packed scratch.

The verifier reconstructs all fixed operands and one-hot program selectors from
the public request and claims. It never generates a witness or calls the host
game kernel. For mutually exclusive programs, non-range equations share ordinal
constraint lanes: on each trace row, exactly one selected equation occupies
each lane. Inactive programs have zero fixed gates and cannot cancel it.
Boolean and radix-four range equations remain global and ungated. Thus the
quartic digit polynomial is not multiplied by another selector. Existing packed
residue methods retain their original semantics. Tests compare folded with
unfurled constraints on valid, single-field and correlated field mutations.

The exact length-framed public transcript binds the full request, both sets of
identity/controls, all five complete boundaries, preparation claims, both ticks'
gathering, four ray claims, ordered contact states and actual damage. Account
and identity limbs are retained as bytes without base-field reduction. This is
internal transcript framing, not a new external wire codec.

The fixed trace remains 8,192 rows, with maximum degree four, 136 queries,
eightfold LDE and unchanged limits of 4,096 columns, 4,096 constraints and 4 MiB
encoded proof. The previous source's dimensions do not qualify this changed
source. The
standalone CPU gate measures every current layout and enforces the same trace,
column, constraint and degree limits. The actual encoded wire bound remains a
separate native-crate gate. The current standalone run passes 61 tests, including
121 supported canonical layouts, five refusals, 144 independent intermediate
records and 4,588 folded/unfurled mutation comparisons across carbine and Katana
programs. Maxima are 3,333 active rows, 899 profile columns, 2,516 profile
constraints and 100 profile fixed columns. The managed-note shell adds eight
base columns, 151 constraints and 43 fixed columns. Thirteen Python provenance
and tamper checks pass. The initial in-range emission-pair builder-refusal
regression is retained as a failed CPU receipt; it was corrected so forged
in-range pairs fail arithmetic without weakening the native-negative gate.

After independent source review, the default native unit test
`actual_adapter_caps_transcript_and_fixed_columns` checks the actual backend wire
bound for every canonical layout. The separately invoked ignored experiment
`actual_native_carbine_proof_and_adversarial_cohort` requires a real positive
native proof and independent verification, 45 in-domain public-statement
rejections, corruption/truncation rejections and eight actual prover
`Constraint` results. Unsupported-domain builder refusals count separately.
The new separately ignored
`actual_native_katana_fallback_proof_and_adversarial_cohort` applies the same
positive, separate-verification and negative cohort to `melee-map0-both`, in a
separate artifact directory. Neither ignored experiment has run for this
source candidate. No security/resource cap, game bridge, registry or settlement changes here. Full
World branches and retained Core authority remain subsequent work.
