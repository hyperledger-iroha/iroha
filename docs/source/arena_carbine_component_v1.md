# Arena carbine composition candidate

`arena_prepare_air::carbine` is an unregistered, test-only CPU relation for two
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
new composition. A new native adapter, complete transcript binding, reviewed
fixed schedule, actual crate compilation and separately authorized adversarial
proof experiment are required before a proof claim. No security/resource cap or
staged ABI bridge changes here. Full World branches and retained Core authority
remain explicit subsequent work.
