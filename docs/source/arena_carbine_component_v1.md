# Arena carbine composition candidate

`arena_prepare_air::carbine` is an unregistered, test-only relation for two
living class-zero Arc-carbine players and two consecutive nonterminal FFA ticks.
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

Arc-carbine contact follows mark, directional parry/guard, then actual health
loss. A Samurai parry saturates its ability-cooldown refund; a carbine parry
never adds melee stagger. Positive actual damage appends the exact current tick,
attacker, victim and amount in contact order. Zero damage appends nothing.
Preparation expires history only after age 300, and the component rejects a
history exceeding 32 records. The second tick consumes all changed health,
stamina, ammunition, protection, timers and history. Account/global carries and
remaining player fields cannot disappear through the combat projection.

Deaths, respawn, terminal states, non-carbine loadouts, melee requests, stances
and ripostes, abilities, entities/wards, projectiles, active exposed hazards and
other game modes are outside this relation. Unsupported branches reject;
rejection is not evidence that their gameplay has been proved. The online
incoming balances are caller supplied and are not authenticated funding.

## Reproduction

The new capture reuses the existing append-only observer and preserves previous
fixture bytes. It copies the twelve original canonical source files, appends
only a preparation access wrapper, and records outputs of original
`World::step`. Expected complete boundaries are independent of the candidate
arithmetic. The capture rejects a mismatch with compiled canonical map bytes.

```sh
python3 scripts/capture_arena_carbine_reference.py \
  --arena-root /absolute/path/to/sora-arena \
  --output target/qualification/carbine/fresh-capture \
  --sha2-rlib /absolute/path/to/compatible/libsha2-HASH.rlib
```

Only `--update-fixtures` installs the two new carbine fixture files. The corpus
contains 48 supported observations and four actual unsupported outcomes:
lethality, stance, melee and history overflow. It includes all four actual maps,
wall-blocked and clear shots, simultaneous fire, same-team FFA, protection order,
movement before shooting, guard thresholds, mark expiry and second-tick firing.

The extended preparation CPU runner compiles actual relation modules with the
actual extracted Goldilocks field and cached dependencies; it runs preparation,
carbine, attack, aim, geometry and staged-ray tests. It does not build Cargo or
invoke a native prover. Norito is required by the existing ray fixture parser.
The same runner now imports the actual carbine native adapter's fixed schedule,
packed arithmetic, carry equations and public transcript. It checks all 48
canonical cases, four refusals, carry/schedule/padding mutations and transcript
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
new composition. The separate `test-utils` native adapter is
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
encoded proof. CPU measurements across all 48 cases are at most 3,337 active
rows, 900 profile columns, 2,519 profile constraints and 100 profile fixed
columns. The managed-note shell adds eight base columns, 151 constraints and 43
fixed columns. These source-level dimensions do not qualify the actual encoded
wire bound, compilation of the native wrapper or native proofs.

After independent source review, the default native unit test
`actual_adapter_caps_transcript_and_fixed_columns` checks the actual backend wire
bound for every canonical layout. The separately invoked ignored experiment
`actual_native_carbine_proof_and_adversarial_cohort` requires a real positive
native proof and independent verification, 45 in-domain public-statement
rejections, corruption/truncation rejections and eight actual prover
`Constraint` results. Unsupported-domain builder refusals count separately.
These native checks have not been run for this source candidate. No
security/resource cap, game bridge, registry or settlement changes here. Full
World branches and retained Core authority remain subsequent work.
