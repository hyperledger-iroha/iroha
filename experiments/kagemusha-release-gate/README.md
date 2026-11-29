# KAGEMUSHA five-kind release evidence gate

These tools judge whether a completed five-kind monetary compiler run of
`experiments/kagemusha-spartan` supports a release. The gate reads one JSON
evidence bundle and reports each requirement as PASS, FAIL or INCOMPLETE. It
never authorises production. That requires the authority's signed manifest
over the exact tape tuple the evidence covers.

The directory sits beside the experiment, not inside it. The experiment's
package directory is captured as a native bridge source input. Files under
`scripts/` are part of the trusted release surface.

## Files

| File | Role |
|---|---|
| `release_gate.py` | The evidence gate. |
| `test_release_gate.py` | Gate tests, including the command-line consumer contract. |
| `evidence.example.json` | Synthetic example written by `test_release_gate.py --write-example`. Its exit status is 2. |
| `five_kind_evidence.py` | Adapter from one real compiler run to an evidence bundle, with an independent `verify` command. |
| `test_five_kind_evidence.py` | Adapter tests on self-made Norito bundles in a throwaway git repository. |

The gate and its tests began in a standalone chat without repository access.
The recovered originals are unchanged in the 2026-11-28 project handoff.

| Original | SHA-256 |
|---|---|
| `release_gate.py` | `d758059cc27373d7ff8f20e7adb2353fbb1ce69435ff767fe885f4b125445c22` |
| `test_release_gate.py` | `e5224f49767ef6a5ba5fac8411e40cb23e3431a6473f6420602079887e66251e` |
| `evidence.example.json` | `d05316557634f5ee91a1d7fb668cd2f5dd06850e9cde7b2bdbbccea21c005c20` (this copy is byte-identical) |

This copy adds two changes:

- **Release eligibility.** A consumer reads three JSON fields:
  - `fixed_point_consistent`: the recorded fixed-point gates agree.
  - `fixed_point_verified`: the gates agree, the bundle is not synthetic and
    the candidate gate passes.
  - `release_eligible`: every gate passes on non-synthetic evidence. This is
    still not an authorisation.

  `release_blockers` lists the gates that stand in the way. Only an absent
  `synthetic` flag or a literal `false` counts as real evidence. A synthetic
  bundle cannot exit 0, even when every gate passes. The earlier JSON reported
  `fixed_point_verified: true` for the synthetic example.
- **The `candidate` gate.** It binds the evidence to one source revision and
  one final program bundle digest. Every check in `REQUIRED_SOURCES` must be
  recorded. It fails when:
  - the compiler ran from a tree that differs from the revision;
  - a recorded source check failed;
  - the named revision or bundle digest differs from its source record;
  - a closing-run measurement names another bundle.

## Run the tests

```sh
cd experiments/kagemusha-release-gate
python3 -B -m unittest -q test_release_gate test_five_kind_evidence
python3 -B release_gate.py evidence.example.json    # exits 2
```

## Build evidence from a compiler run

The five-kind compiler was removed from `optimizations` by `ec2a8a5048`.
That commit restored the experiment's 2026-11-17 tree. Name the historical
revision that built the run. Give the exported tree the run used, so every
tracked file can be compared:

```sh
python3 -I -B five_kind_evidence.py build \
  --repo /path/to/iroha --revision <commit> --branch optimizations \
  --build-tree <exported tree root> \
  --final <run>/final --independent-profile <run>/independent-profile.json \
  --compiler-log <run>/five.log --compiler-log <run>/rederive.log \
  --originals-receipt <sealed fixture>/receipt.json \
  --reproduction <commit>=<another pass's build.log> \
  --inputs <sourced caps, budget and authority JSON> \
  --output <new evidence.json>
python3 -I -B five_kind_evidence.py verify <evidence.json>
python3 -I -B release_gate.py <evidence.json>
```

`build` exits 1 when a recorded check failed. `verify` rebuilds the bundle
from its recorded arguments and compares every field, so it repeats each
check instead of trusting recorded outcomes. Both exit 2 on unusable
arguments.

### What the adapter checks

- **Round files.** Each `final.round-N.unqualified.norito` and the final
  `program-bundle.norito` must be a regular file holding the compiler's
  canonical `ProgramBundleV2`:
  - the header schema and checksum are checked;
  - the header flags must be `V1_LAYOUT_FLAGS`, which is 0;
  - the payload is consumed exactly;
  - re-encoding the decoded value gives the same bytes.
- **Tape identity.** Each tape is identified by the SHA-256 of its exact
  program bytes.
- **Stop rule.** The compiler returns at the first equality of consecutive
  tuples. The last round must equal the one before it, and no earlier
  consecutive pair may be equal. The compile log must prove exactly the
  rounds written.
- **Final bundle.** It must equal the last round byte for byte, and must not
  be the same file.
- **Profiles.** The independently reloaded profile must equal the public
  profile byte for byte. The rederive log's ten census digests must equal its
  pins.
- **Logs.** Log lines are quoted as attestations; they are not checked
  artifacts. Each test counts as passed only when its own log reports the
  pass and no failure. Logged genuine round bundles are compared with the
  round files by BLAKE3 and size. `blake3_hex` is a pure-Python
  implementation, tested against the official vectors.
- **Reproductions.** A `--reproduction REV=LOG` is another pass whose outputs
  are gone. Its revision must contain the compiler. Its log must show:
  - both tests passing;
  - the candidate bundle's BLAKE3 and size;
  - the candidate pins;
  - its own fresh final Payment.

  The producing run's own log is refused: a reproduction may share no
  Payment from round 2 onward, or from the closing chain. Round 1 starts from
  the retained originals, so an equal round-1 Payment is recorded as
  evidence that the pass used the same originals.
- **Originals.** A sealed fixture receipt is re-hashed file by file inside
  its directory. The test-scheme manifest signature is not checked here.
- **Revision.** The candidate revision must be on the named branch.
- **Build tree.** Every tracked file of the revision is compared for content,
  file type and executable bit. Exports may omit the top-level `docs/`.
  Anything else fails the candidate:
  - any other absent file;
  - any untracked addition, except the experiment's known `target/` and
    `output/` directories and `__pycache__/`.

  Cargo configuration found above the tree is recorded, not compared.
- **Inputs.** Every stated cap, owner input and quantified budget term in
  `--inputs` must cite a file or a git blob. Each citation is checked;
  without a recorded digest it only counts as attested.
- **Not run.** A check with no input is recorded as `not_run`, and the gate
  reports it as missing.

### Limits

- **The gate reads a document.**
  - A hand-written JSON bundle can claim any outcome. Before trusting a PASS,
    run `five_kind_evidence.py verify` on the bundle.
  - `verify` compares the whole document with a rebuild. A bundle that carries
    evidence the adapter cannot produce therefore never verifies.
  - Neither tool authorises a release.
- **The pins are tied to the bundle bytes only through a reproduction log.**
  The pins are structural digests computed in Rust, so this tool cannot
  recompute them. A reproduction log that prints both the bundle's BLAKE3 and
  the census provides the link.
- **The originals are not tied to the run.** The receipt check proves only
  that the listed files are intact. The runner records no digests of its
  inputs; an equal round-1 Payment in a reproduction is the only link, and
  it is an attestation.

The adapter leaves out what the compiler does not persist and lists it under
`adapter.not_persisted`. That covers:

- round and closing-chain proof ledgers;
- a third identical round;
- determinism runs;
- per-proof verifier decisions;
- substitution controls;
- analytic Payment bounds.

The gate then reports these as missing.
