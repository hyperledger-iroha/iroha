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
| `capture_five_kind.py` | Runs the compiler in an exported tree, keeps its private run directory and builds and verifies the evidence bundle from it. |
| `test_capture_five_kind.py` | Capture tests with the adapter's synthetic bundles. They do not run the compiler. |

The gate and its tests began in a standalone chat without repository access.
The recovered originals are unchanged in the 2026-11-28 project handoff.

| Original | SHA-256 |
|---|---|
| `release_gate.py` | `d758059cc27373d7ff8f20e7adb2353fbb1ce69435ff767fe885f4b125445c22` |
| `test_release_gate.py` | `e5224f49767ef6a5ba5fac8411e40cb23e3431a6473f6420602079887e66251e` |
| `evidence.example.json` | `d05316557634f5ee91a1d7fb668cd2f5dd06850e9cde7b2bdbbccea21c005c20` (this copy is byte-identical) |

This copy adds these changes:

- **Release eligibility.** A consumer reads three JSON fields:
  - `fixed_point_consistent`: the recorded fixed-point gates agree.
  - `fixed_point_verified`: the gates agree, the bundle is not synthetic and
    the candidate gate passes.
  - `release_eligible`: every gate passes on non-synthetic evidence. This is
    still not an authorisation.

  `release_blockers` lists the gates that stand in the way. Only a literal
  `"synthetic": false` counts as real evidence; a bundle without the flag is
  treated as synthetic. A synthetic bundle cannot exit 0, even when every
  gate passes. The earlier JSON reported `fixed_point_verified: true` for the
  synthetic example.
- **The `candidate` gate.** It binds the evidence to one source revision and
  one final program bundle digest. Every check in `REQUIRED_SOURCES` must be
  recorded. It fails when:
  - the compiler ran from a tree that differs from the revision;
  - a recorded source check failed;
  - the named revision or bundle digest differs from its source record;
  - a closing-run measurement names another bundle.
- **Required inventories.** Omitting an obligation never improves a result:
  - determinism runs must name the input tape tuple they started from, and
    it must be the same for every run;
  - the size gate needs the complete Payment, its envelope and both
    maximum-depth CreditStatus objects;
  - the budget needs a slice for each of the six error terms, once each.

## Run the tests

```sh
cd experiments/kagemusha-release-gate
python3 -B -m unittest -q test_release_gate test_five_kind_evidence test_capture_five_kind
python3 -B release_gate.py evidence.example.json    # exits 2
```

## Capture a compiler run

Run the capture tool from an exported tree of the candidate revision. It
refuses an export that differs from that revision:

```sh
cd <exported tree root>/experiments/kagemusha-release-gate
python3 -B capture_five_kind.py --repo /path/to/iroha --revision <full commit> --check
python3 -B capture_five_kind.py --repo /path/to/iroha --revision <full commit> \
  --output <new private directory outside the export>
```

The revision must be on the local branch that `--branch` names. It defaults to
`optimizations`; pass `--branch <name>` for a candidate on another branch.

`--check` compares the sources and resolves the locked dependency graphs of
`experiments/kagemusha-spartan` and its `device/runtime` offline. It compiles
nothing. A stale lockfile or a crate missing from the local Cargo cache stops
either command before a build.

`--output` keeps every round file, stage record and log, then builds and
verifies `evidence.json` there. It supplies no `--inputs` and no
`--reproduction`, so the gate reports those checks as missing until `build` is
repeated with them. The tool does not run the release gate.

## Build evidence from a compiler run

The five-kind compiler was removed from `optimizations` by `ec2a8a5048` and
restored by `97e7351b1e`. Name the revision the compiler was built from and
give the harness records of that run:

```sh
python3 -I -B five_kind_evidence.py build \
  --repo /path/to/iroha --revision <commit> --branch optimizations \
  --build-tree <exported tree root> \
  --final <run>/final --independent-profile <run>/independent-profile.json \
  --compiler-log <run>/five.log --compiler-log <run>/rederive.log \
  --run-record <compile stage record> --run-record <rederive stage record> \
  --run-result <run result naming the outputs' digests> \
  --originals-receipt <sealed fixture>/receipt.json \
  --input-record <record of the four input groups> \
  --reproduction <commit>=<another pass's log>[,<its rederive log>] \
  --inputs <sourced caps, budget and authority JSON> \
  --output <new evidence.json>
python3 -I -B five_kind_evidence.py verify <evidence.json>
python3 -I -B release_gate.py <evidence.json>
```

`build` exits 1 when a recorded check failed. `verify` rebuilds the bundle
from its recorded arguments and compares every field, so it repeats each
check instead of trusting recorded outcomes. Both exit 2 on unusable
arguments.

The stock runner, `fixtures/compile_five_kind.py`, deletes its work
directory when it succeeds, including every round file and the independent
profile. Only a harness that keeps them, and writes a stage record for each
test invocation, can supply this evidence. `capture_five_kind.py` is that
harness.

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
- **Stop rule.** After the first equality of consecutive written tuples, the
  compiler proves one confirming round with fresh entropy and the previous
  round's proof history. It returns only when that round equals the two
  before it, and fails if the tuple changes. So the last three rounds must be
  equal, and no earlier consecutive pair may be equal. A run that stopped at
  the first equal pair fails this check. Round 1 is compared with the seed
  tuple, which is not written, so that comparison never counts towards the
  three. The compile invocation must prove exactly the rounds written.
- **Final bundle.** It must equal the last round byte for byte, and must not
  be the same file.
- **Profiles.** The independently reloaded profile must be a separate file
  equal to the public profile byte for byte. The rederive invocation's ten
  census digests must equal its pins.
- **Logs.** Log lines are quoted as attestations; they are not checked
  artifacts. A fact belongs to one test invocation, from libtest's
  `running 1 test` to its `test result:` line:
  - each test, by its full libtest name, must have exactly one invocation
    across the logs;
  - the invocation must name only that test, report one pass and no
    failure, and print each fact once;
  - facts must follow the compiler's order: per round the receiver
    decisions, the fresh Send, then the genuine bundle; rounds 1, 2, 3, ...;
    nothing about a round after the closing Payment;
  - an invocation that never reports its result did not pass;
  - closing-run and size facts come only from the passing compile
    invocation, and the census only from the rederive invocation.

  The compiler prints a genuine bundle for every round, the last included.
  Each is compared with its round file by BLAKE3 and size, and a missing
  one fails the check. `blake3_hex` is a pure-Python implementation, tested
  against the official vectors.
- **Producing run.** The harness's stage records of the compile and rederive
  invocations:
  - each sits beside its invocation's log (`<stage>.json` and
    `<stage>.log`), has a valid tree id and image digest (`imageSha256` or
    `image.sha256`; if both are given they must agree), names its output and
    shows a pass;
  - a `sourceCommit`, when given, must be the revision;
  - when the rederive record lists its `env`, it must have read this run's
    last round and final bundle;
  - both share one compiler image and source tree, which must be the
    revision's own tree; otherwise the candidate fails, and the differing
    paths are listed when the repository holds the tree;
  - the run result (`--run-result`) must name the same tree and the digest
    of every round file (by base name or exact path), the final bundle and
    the independent profile, so the outputs and the reload belong to this
    run. A `commit`, when given, must be the revision.

  The tree id is the harness's statement, so a match is an attestation.
  Without a run result the producing run is reported as not run.
- **Build tree.** Every tracked file of the revision is compared with the
  exported tree for content, file type and executable bit. Exports may omit
  the top-level `docs/`. Anything else fails the candidate:
  - any other absent file;
  - any untracked addition, except the experiment's known `target/` and
    `output/` directories and `__pycache__/`.

  A file the revision's own `.gitignore` excludes is not exempt. For
  example, the device runtime's `Cargo.lock` pins the wallet stage's
  `--locked` build, so it must be tracked in the candidate. Cargo
  configuration found above the tree is recorded, not compared. This
  comparison shows what the directory holds; only the stage records tie a
  tree to the run.
- **Originals.** A sealed fixture receipt must list the three software
  fixture groups (`software-device` with the issuer's three files, `wallet`
  and `originals`). `originals` must hold what `export_compiler_originals.py`
  writes and nothing else: four capsule/completion pairs and at least two
  distinct IPM1 originals.
  - Each group lives beside the receipt, or where its `directories` map
    names it. A group beside the receipt must not lead outside it, and group
    names must be plain names.
  - Each listed file is re-hashed, and every file present in a group must be
    listed, so no input escapes hashing. Symlinks are refused, the group
    directory itself included.
  - A `sourceTree` or `sourceCommit` in any supplied receipt must be the
    producing run's tree and the revision.

  The test-scheme manifest signature is not checked here.
- **Input record.** The harness's record of the runner's four input groups:
  - the three fixture groups must be subtrees of the one receipt whose
    digest the record names, with the same file counts;
  - the ArchiveSent seed pair is re-hashed, and must be the output of a
    passing `compile_completed_archive_programs_group_four` stage on the
    producing run's tree;
  - the record must name the candidate bundle, the producing tree and the
    receipt's digest.
- **Reproductions.** A `--reproduction REV=LOG[,LOG]` is another pass. Its
  logs are the attestation; its outputs are not compared. Its revision must
  be on the branch and contain the compiler.
  - Each log is bound by the stage record `<log>.json` beside it, by a
    `result.json` in its directory, or both. Every record present is
    checked: a stage record must name a test its log runs, the revision as
    `sourceCommit`, its tree, and a pass. A `result.json` must name the
    revision as `source`, exit 0 and, when it names a program, the
    candidate. A record that is not a regular file fails.
  - Both the compile and the rederive invocation must be covered: by the
    stage record of that test, or by a `result.json` that names the log's
    digest (`logSha256`) and that test in `stages`.
  - When they sit in two logs, their stage records must show one run: the
    same compiler image, and a rederive that read this compile's last round
    and final bundle.

  The logs must hold one passing compile invocation and one passing
  rederive invocation, showing:
  - exactly the same rounds, every retained round by BLAKE3 and size, and
    the candidate as its last round;
  - the candidate pins;
  - its own distinct fresh Payment for every round after the first and for
    the closing chain.

  A pass sharing any of those Payments, its compile log or a log file (hard
  links included) with the producing run or another credited pass is not
  independent. A deterministic rederive log may legitimately be
  byte-identical across passes. Round 1 starts from the
  retained originals, so an equal round-1 Payment is recorded as evidence
  that the pass used the same originals.
- **Revision.** The candidate revision must be on the named local branch; a
  tag or commit expression is refused.
- **Inputs.** Every stated cap, owner input, budget parameter, slice
  allocation and quantified budget term in `--inputs` must cite a file or a
  git blob at a full commit. Each citation is read:
  - a recorded `sha256` must match;
  - a `quote` must appear at the locator's lines;
  - the citation counts as verified only when the quote also writes every
    numeric value it supports (`12,000` for a 12000-byte cap, `2^{-32}` for
    a target of -32);
  - otherwise it only shows where the value was read, and counts as an
    attestation.

  Owner flags must be `true`, `false` or `null`.
- **Not run.** A check with no input is recorded as `not_run`, and the gate
  reports it as missing.

### Limits

- **The seed tuple is not recorded.** A written history A, B, B, B passes
  even if the seed was A, which would have stopped the compiler at round 2.
- **Repeat runs are not separate builds.** A reproduction may use the
  producing run's compiler image.
- **The gate reads a document.**
  - A hand-written JSON bundle can claim any outcome. Before trusting a PASS,
    run `five_kind_evidence.py verify` on the bundle.
  - `verify` compares the whole document with a rebuild, JSON types
    included, so a bundle carrying evidence the adapter cannot produce never
    verifies. The bundle records the SHA-256 of both tools, so evidence
    built by another version reports a mismatch.
  - Each recorded branch head must exist and still be on its branch. The
    revision's ancestry and the compiler's presence are recomputed at that
    head, so later commits neither break honest evidence nor rescue a
    forged head.
  - Neither tool authorises a release.
- **Harness records are statements.** The stage records, the input record
  and the logs are written by the harness. The adapter checks that they
  agree with each other and with the files, not that the harness told the
  truth.
- **The pins are tied to the bundle bytes only through logs.** The pins are
  structural digests computed in Rust, so this tool cannot recompute them. A
  reproduction log printing both the candidate as its last round and
  the census provides the link.

The adapter leaves out what the compiler does not persist and lists it under
`adapter.not_persisted`. That covers:

- round and closing-chain proof ledgers;
- the seed tuple round 1 is compared with;
- determinism runs;
- per-proof verifier decisions;
- substitution controls;
- analytic Payment bounds.

The gate then reports these as missing.
