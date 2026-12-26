# Maximum X509 on Apple Silicon

## Profile `bcec5f69`, final image `5d439742`, 2026-12-22 and 23 JST

**All four runs were rejected.** Each proved and replayed the full 9,436,144-byte
X5S1, with 1,040 bytes to spare. Proving exceeded 300 seconds and the largest
undivided operation exceeded 10,000 ppm. Each run met the separate 10,000 ppm
unattributed limit and the 12 GiB RSS ceiling. Darwin reported neither an
enforced soft nor an enforced hard address-space limit. Linux still requires
both limits set to 34,359,738,368 bytes on the qualifying host.

The release tests ran on a shared 20-core Apple M1 Ultra with 128 GiB RAM,
macOS 27.3, Rust 1.99.1 and default SIMD features. All four runs used the
same q136 domains, 49 MAIN registrations, compact CA, three certificates,
64 revoked entries, a 20-byte serial, four disclosures and a fresh 32-byte nonce.
The test module is `privacy_engines::zk_x509::engine::prover_diagnostic`.
`maximum_structural_credential_proof_with_retained_public_receipt` self-verified
each proof, checked it again and rejected wrong genesis, all 32 individual
nonce-byte changes and corruption. A fresh process ran
`retained_public_maximum_candidate_replays_without_prover` over the identical
retained bytes. Every replay succeeded. Each proving test exited 101 on the
resource assertion. The observation manifests validated and reproduced the
rejected verdicts.

| Measurement | Baseline 16 | Trial 16 | Final 4 | Final 16 |
|---|---:|---:|---:|---:|
| Proving with self-check, s | 1330.752712 | 2114.800709 | 1747.572385 | 1477.782614 |
| Additional verification, s | 5.696190 | 9.870165 | 6.921962 | 6.227437 |
| Kernel child lifetime, s | 1346.708301458 | 2132.878562208 | 1760.992508000 | 1492.045948583 |
| Harness wall time, s | 1350.560308208 | 2141.492957125 | 1765.306436708 | 1496.288592167 |
| Verification inside the fresh process, s | 23.194793 | 25.884735 | 30.385081 | 29.371742 |
| Child CPU time, s | 1,412.591734 | 1,397.476196 | 1,189.783953 | 1,220.733821 |
| Kernel peak RSS, bytes | 5,415,321,600 | 5,363,957,760 | 6,649,004,032 | 7,297,171,456 |
| Sampled peak RSS, bytes | 5,415,321,600 | 5,333,843,968 | 6,648,987,648 | 7,297,171,456 |
| Native observations | 11,864 | 18,827 | 15,443 | 13,283 |
| Maximum sample gap, ns | 2,205,984,541 | 824,976,375 | 282,932,250 | 551,136,583 |
| Tree nodes | 264 | 317 | 317 | 317 |
| Nodes above 1% | 28 | 31 | 29 | 31 |
| Unattributed, ppm | 558 | 497 | 324 | 252 |
| Largest exclusive share, ppm | 73,180 | 55,957 | 64,448 | 57,687 |
| Largest operation | `DeepAndFri` | `DeepClaimCheckAndWeight` | `AirSha256CallBus` | `DeepClaimCheckAndWeight` |
| One-minute load before and after the harness | 399.92 → 367.64 | 445.86 → 603.72 | 277.44 → 240.56 | 217.35 → 283.30 |

The requested sample interval was 100 ms. The kernel lifetime uses the child birth and
exit ticks. It excludes the separate replay process. The harness wall interval
includes observation work. For each tree the JSON and Norito records matched
the retained artifacts, each child completed under its recorded parent and the
sum of exclusive wall times equalled the root. The table below shows inclusive
times. Only the named top-level stages are shown.

| Stage, s | Baseline 16 | Trial 16 | Final 4 | Final 16 |
|---|---:|---:|---:|---:|
| Base sampling and commitment | 205.071 | 177.335 | 257.465 | 172.066 |
| Auxiliary sampling and commitment | 223.853 | 216.078 | 234.840 | 167.457 |
| Composition | 442.462 | 978.720 | 753.788 | 632.207 |
| DEEP and FRI | 126.271 | 253.749 | 175.244 | 196.743 |
| Query openings | 226.552 | 302.193 | 204.413 | 215.356 |
| MAIN proof encoding | 6.460 | 59.447 | 2.836 | 5.428 |

Composition alone exceeded the full 300-second limit in every run. In the
final image, the SHA call bus took 228.24 s at four workers and 167.98 s at
sixteen across the five measured composition operations. P-256 arithmetic
took 136.20 and 109.41 s respectively. In the four-worker tree the largest
exclusive cost was the SHA residues and fold. At sixteen workers it was
checking and weighting DEEP claims across 733 batches.

The baseline used the pre-edit prover. The trial removed repeated coefficient
validation during one immutable mixed DEEP batch and retained 128-leaf
subtree digests for composition and paired FRI. It added coordinator timing
for DEEP, FRI and openings and measured auxiliary and query commitments under
their actual parents. The q136 scalar control reduced the maximum replay
leaf count from 2,718,720 to 171,008 while charging 3,045,936 additional
digest bytes. Root, transcript, field and multiproof comparisons remained
mandatory.

The trial also admitted read-only Metal output for complete masked batches
at native logs 18 and 19 with device widths four or eight. In alternating
tests of four batches of eight columns and 272 selected rows, width eight
had the lowest median at both worker counts and native sizes. At native
log 19 the four-worker medians were 1.435 s for CPU pruning, 1.148 s at
width four and 0.665 s at width eight. At sixteen workers they were 1.213,
1.248 and 0.655 s. Outputs matched the complete scalar FFT. The final
selector uses this route only when it can dispatch all eight columns
together. Timing includes cleanup. The host was heavily contended, with
substantial swapping. These data cannot isolate a change in end-to-end
speed or establish stable peak memory under controlled load.

### Additional controls

On image `5d439742`, the maximum signed transaction with sixteen ML-DSA-87
signers round-tripped through Norito and the decoded proof verified against
the signed intent. The action charged 9,437,041 bytes. The frame occupied
9,637,027 bytes against a computed bound of 9,637,390. This local test
provides no four-validator or resource qualification. Another control
checked 2,845 native boundary edges across all 49 registrations. The
standalone log19 DER proof matched its pinned 1,527,952 bytes and digest,
verified twice and rejected the mutations. That test failed its 300-second
proving assertion at 987.63 seconds.

The weighted terminal Metal control originally supplied only the staging
budget. Reserving the private owners forced CPU fallback at log19 and
the four-column device assertion failed. A test-only change uses the
existing full-profile assembly budget and checks both backends, the
independent coefficient calculation and the next RNG word after each run.
On image `60ea7fa4` all eleven weighted controls passed. The inverse
policy admitted two batches of two at log19 and a batch of four at
logs 5, 8 and 16. The separate prepared Metal comparison passed on
both images with its required 20 workers. All maximum measurements above
retain their original image identities.

### Input and artifact identities

The review started at `ba47c243eee7ee7fdf25a14c9b691aafe41e4c80`
with concurrent edits. The three builds used the same frozen dependencies,
including six local Copy derives needed by an unrelated Kaigi module in
that snapshot. The 27 final scoped files matched the corresponding files
in `3baa5781cb5a6f7e47026737af0db915261cccc6`. That later commit also
contains unrelated changes. These are private diagnostic builds. The
compiler input digests cover the privacy crate's dependency-file inventory
including embedded inputs. The compiled profile for all three images is
`bcec5f69230c0430337629e4934458536d39ac37022dec2c3eb6d1034c5a23fc`.

| Object | SHA-256 |
|---|---|
| Baseline compiler input manifest | `e9ba7d0e18b8858dfd36bfa1700763ce9567180e1ca700665e2891a1369a8d84` |
| Baseline executable | `66d273f6fcd6e0b6586641a7a67184a651d92fde36219fdce7d30a538e4be2bc` |
| Trial compiler input manifest | `a621cd1bbe85c3f73c65b5bab869dc22315246ba7b249c8af77fd0475d653597` |
| Trial executable | `b25a63f6de9a97529f6c117b2f084e1244e0100648621f0eaed78cf261f65049` |
| Final compiler input manifest | `c3e5d564db5aa012fe19f5c1924147a6b7db6fc244d71a155158abbb2b9b90ab` |
| Final executable | `5d439742fba9df2d631949a162f83903f06542eaf592a276dec24af6cd0e48e6` |
| Test-only follow-up compiler input manifest | `daab14bcaa9e138ef09759517b6a59b275874f37a04010076f732f4cdba0931f` |
| Test-only follow-up executable | `60ea7fa49f61c8a157c5ad7e25a7dd830f2736f034ca491a01e249e06e92f31d` |
| Baseline 16 proof | `22930730c0dc097632ee8d5014c4e8a3ed1dd7000b714e6c6327de25b7840ce1` |
| Baseline 16 observation manifest | `99c4c19be16df57379c2b18c7074a2610e049dc770354291f36f9f12da9d9300` |
| Trial 16 proof | `e50b5e1bb941e5fb612f8f2e1dadb12385d9fba96329e5d9581c92d59daac46f` |
| Trial 16 observation manifest | `27227ad64076d246f47ee69bad2fe5b24321254b0ea359d0b3792ea3a4c449a0` |
| Final 4 proof | `822617e1afdae02f1d69e99895272c4b46c715cba88522a2468fe9e3fc95bd08` |
| Final 4 observation manifest | `53b1e39f71c78d9aaab1b605c6ed48d6f3d8aa541aa86f563af0fbaec00cf4a3` |
| Final 16 proof | `b384019cd431c603cc198e2750d739c4526f767beff2ed7b2f68714fa687094d` |
| Final 16 observation manifest | `bb718f3247dd38c3151d54a688995e5144ffe9079b8f3f4db0b905159f04b37d` |

## Profile `bcec5f69`, image `36a4b77e` on 2026-12-19 JST

**Both maximum runs were rejected.** The complete q136 proof verified in
each case and left 1,040 bytes of headroom. Proving time and the maximum
undivided phase exceeded their limits. The machine was an M1 Ultra running
macOS 27.3 with Rust 1.99.1 and the default SIMD feature. The synthetic
maximum includes three certificates, 64 CRL entries, a 20-byte maximum
serial, four disclosures, ownership and CA membership. Both domains
kept all 136 queries.

| Observation | 4 workers | 16 workers | Required |
|---|---:|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 | ≤9,437,184 |
| Proving including self-check, s | 1,272.221638 | 1,147.146707 | ≤300 |
| Additional verification in child, s | 3.656413 | 3.921500 | |
| Kernel child lifetime, s | 1,279.827709083 | 1,155.776671833 | measured separately |
| Harness wall interval, s | 1,281.110938291 | 1,156.907526125 | |
| Separate replay timer, s | 15.876943 | 16.813055 | |
| Child CPU including system time, s | 1,239.684969 | 1,341.595278 | |
| Kernel peak RSS, bytes | 8,069,300,224 | 10,132,013,056 | ≤12,884,901,888 |
| Sampled peak RSS, bytes | 8,069,300,224 | 10,131,963,904 | ≤12,884,901,888 |
| Samples at requested 100 ms interval | 11,637 | 10,392 | |
| Largest gap, ms | 194.435833 | 189.587750 | |
| Unattributed share, ppm | 576 | 249 | ≤10,000 |
| Largest undivided share, ppm | 82,568 | 96,207 | ≤10,000 |
| Linux hard and soft `RLIMIT_AS` | unavailable | unavailable | 34,359,738,368 bytes each |
| One-minute load at launch and exit | 183.68 → 117.44 | 117.89 → 113.74 | |

Both children rejected wrong genesis, each of 32 separate nonce-byte
mutations and last-byte corruption before exiting 101 at the time
assertion. The observer remained active through each exit. Kernel lifetime
uses the terminal record's exit minus birth in Mach ticks, scaled by
125/3 ns per tick. The harness interval includes observation overhead.
Rechecking each manifest against the executable, host, source, configuration
and ordinary native observation contract reproduced the rejection. The
native sample state was validated. The long gaps and concurrent work
limit comparisons. These peak measurements do not certify a memory bound.

A separate process invoked the same verifier on each byte-identical
retained candidate. Each exact replay passed once. Replay reconstructs
the deterministic local fixture and passes only the public inputs and proof
to verification. It receives no producer witness and generates no proof.
The results confer no holder release or consensus eligibility.

### Measured prover work

The prover shares public shift powers across a bounded batch, folds
ordered products in blocks of 1,024 and reduces groups of 64 Merkle
nodes in place where intermediate nodes are unneeded. The SHA evaluator
uses one fold of the 64 raw cells for both inactive gates, shares RFC
event values across four lanes and uses widened base-field bit packing.
The [field identities](../../specs/zk_x509_joint_private_relation.md#sha-first-move-lemma)
also hold off the Boolean trace. The test observer
now separates the 12 AIR families under each of five composition stages.
Both phase trees contain 264 nodes. All 49 trace-cache calls and all
123 stripes in each of base, auxiliary, fixed and residue work completed.
The 541 child counts reconcile to the parents. Exclusive durations sum
to each root. Indented intervals are included in their parents.

| Inclusive seconds | 4 workers | 16 workers |
|---|---:|---:|
| Composition | 556.941114 | 532.455856 |
| ↳ Residues and fold | 192.919268 | 57.680734 |
| ↳ ↳ SHA-256 call bus | 105.047129 | 29.713769 |
| ↳ ↳ P-256 arithmetic | 33.410892 | 10.497356 |
| ↳ Base replay | 71.468388 | 103.261474 |
| ↳ Auxiliary replay | 72.056156 | 96.874682 |
| ↳ Fixed replay | 49.466370 | 65.589184 |
| ↳ Trace cache | 36.160219 | 43.807311 |
| Query openings | 128.548603 | 184.844271 |
| Auxiliary sampling and commitment | 172.954800 | 141.530189 |
| DEEP and FRI | 75.359385 | 143.408427 |
| Base sampling and commitment | 197.834848 | 78.109421 |

The largest exclusive intervals were the SHA-256 residue work at four
workers and DEEP and FRI at sixteen (110.363810 s exclusive). Even
subtracting the entire composition interval leaves more than 600 s in
each measurement. The MAIN transform counts were 5,798 CPU and 5,864
Metal columns with zero failed calls per run. The required-device
repeated-stripe control checks both actual assembly admissions at log 19.
The larger assembly submits 4, 4 and 3 columns. The smaller one submits
8 and 3. Retaining the first eight coefficient columns reduces inverse
columns from 33 to 9 over four stripes and preserves every output byte.

In the preceding image `e7033f33`, before factoring the SHA gates and
events, the SHA residue stage took 149.846194 and 74.596314 s at four and
sixteen workers. Those proofs took 1,365.835318 and 1,477.883361 s.
Both verified and failed the time and phase-detail requirements. Other
stages also varied with host load. These observations cannot isolate a
whole-proof speedup.

### Component comparisons

The release tests alternated the order of the two methods. In eight
paired trials of 64 log-19 folds with the full 1,816-cell mask tail,
serial and shared powers gave equal output. Including table construction,
the median times were 0.182550 and 0.090296 s at four workers and
0.253211 and 0.133950 s at sixteen. In four paired trials at four workers
the streamed and batched products had equal checksums for all seven
widths. For width 594 the medians were 0.026285 and 0.017649 s.

Six required-device Metal comparisons passed. The SHA tests compared
every ordered raw, capacity, local and full residue with the scalar
equations in both fields. All 32 selected tests with default features
disabled passed. The hash control still selected `aarch64_sha3` and
compared its output with portable SHA3. A scalar-only maximum and the
other target platforms remain unmeasured on this image.

### Identity and custody

The locked release test build used dirty `optimizations` at
`199258c2b81e151378ea06aa9ea99c6f0bd3d9c9`. The 4,359 local Rust and
manifest inputs and 699 compiler-listed privacy inputs matched before
and after the build. All 295 selected inputs matched through both replays.
These are local observations. Release custody and Linux qualification
remain open.

| SHA-256 | Digest |
|---|---|
| Compiled profile | `bcec5f69230c0430337629e4934458536d39ac37022dec2c3eb6d1034c5a23fc` |
| Library test executable | `36a4b77ea28edd2ab94499284abefbbb988813fe699b6c7bfa35ad2b2b646bdf` |
| Privacy input manifest | `75bef950bee841502c8410c86c350ad2e8050f7718679f2362328689d8021d28` |
| Four-worker proof | `ee99909d7f04e4c308b1a114ee5906594825d427821426dec194dde1edbfbfe5` |
| Four-worker observation manifest | `45a22ad36723b9f215d414f0b8080d265f564092d97968296b739c396dcb8bc9` |
| Sixteen-worker proof | `7a0f5818c8e1c9402252bf3fa83f820cc3f353e09bab5989835cbdcbab9b1170` |
| Sixteen-worker observation manifest | `d8c36bc9edb8d72f543e08fcb1d71ea047ce3e4499df14e4a710c0aacd3f03b5` |

## Earlier image `6be08d6b` for profile `bcec5f69` on 2026-12-19 JST

**Rejected at four, sixteen and twenty workers.** All three full q136
proofs verified. All missed the proving deadline and undivided-phase limit.
The locked release library test used the default SIMD feature, Rust 1.99.1 and an
M1 Ultra on macOS 27.3. Each fresh attempt covered three certificates,
64 CRL entries, a 20-byte maximum serial, four disclosures, CA membership
and ownership. All 49 MAIN registrations and the compact CA proof retained
136 queries per domain.

| Observation | 4 workers | 16 workers | 20 workers | Required |
|---|---:|---:|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 | 9,436,144 | ≤9,437,184 |
| Proving seconds including self-check | 776.307359 | 626.117723 | 1,010.841139 | ≤300 |
| Additional verifier call in child, seconds | 3.420087 | 3.722516 | 3.574571 | |
| Whole child seconds | 783.798829917 | 634.094703875 | 1,018.967438166 | measured separately |
| Kernel peak RSS, bytes | 9,974,956,032 | 10,177,314,816 | 10,084,581,376 | ≤12,884,901,888 |
| Sampled peak RSS, bytes | 9,974,956,032 | 10,177,314,816 | 10,084,581,376 | ≤12,884,901,888 |
| Samples at requested 100 ms interval | 7,169 | 5,754 | 9,218 | |
| Longest sampling gap, ms | 150.707416 | 159.237000 | 162.620209 | |
| Separate verifier-only replay, seconds | 18.239472 | 40.467500 | 15.972662 | |
| Unattributed share, ppm | 320 | 420 | 244 | ≤10,000 |
| Largest undivided share, ppm | 212,212 | 91,087 | 126,811 | ≤10,000 |
| Linux hard and soft `RLIMIT_AS` | unavailable | unavailable | unavailable | 34,359,738,368 bytes each |

The producer self-check and additional verifier call passed in each
child. Wrong genesis, 32 separate nonce-byte substitutions and last-byte
corruption rejected before exit 101 at the time assertion. The observer
retained the entire child. Each intrinsic phase record reported success.
The stricter harness rejected all three records for the undivided shares above.
In each case a second process using the same verifier implementation
replayed the byte-identical retained candidate without receiving the
producer witness or regenerating the proof. Each ran one test successfully. Replay confers no holder
release or consensus authority.

### Prover costs

The RFC prover constructs each of 524,288 public rows once for all
148 destination columns. P-256 arithmetic and value execution append
their auxiliary constraints to one pre-sized residue vector per row.
Bit packing uses a widened Goldilocks sum. The SHA parity polynomial and
the final partial mixture block avoid repeated products and clearing,
respectively. None of these changes reduces the registered work or proof
geometry. The 280-column independent RFC scalar reference includes the
first active row of each signature group. Both the ordinary and maximum
materials matched. On maximum material the three interleaved rounds
compared 35 batches, with all cells equal. The key-output control also
requires one signature node per certificate and one for the CRL.

| Phase or observation | 4 workers | 16 workers | 20 workers |
|---|---:|---:|---:|
| Base sampling and commitment | 91.539049 | 69.116328 | 56.450121 |
| Auxiliary sampling and commitment | 88.599869 | 83.144493 | 84.485423 |
| Composition | 406.194844 | 240.417497 | 422.474569 |
| ↳ Residues and fold | 164.743627 | 57.032046 | 63.246019 |
| ↳ Base replay | 49.803980 | 36.869289 | 79.367522 |
| ↳ Auxiliary replay | 43.661238 | 36.167944 | 74.713564 |
| ↳ Fixed replay | 33.882286 | 24.617811 | 48.101056 |
| DEEP and FRI | 61.996119 | 64.257990 | 155.789465 |
| Query openings | 71.518797 | 115.705218 | 234.335203 |
| Nodes over one percent exclusive time | 22 | 22 | 20 |
| Largest exclusive phase | `CompositionResiduesAndFold` | `CompositionResiduesAndFold` | `DeepAndFri` |
| Largest exclusive time, s | 164.743627 | 57.032046 | 128.185807 |
| Metal command execution, s | 24.884822 | 24.830590 | 25.324727 |
| Child CPU including system time, s | 1,257.367327 | 1,465.996412 | 1,464.366638 |
| One-minute host load at launch and exit | 64.08 → 33.12 | 51.08 → 48.35 | 31.95 → 65.00 |

Phase times are in seconds and include descendants. Indented rows are part of composition.
Summing exclusive intervals over 204 nodes recovers each root. Removing
the entire composition interval from the fastest run would still leave
385.70 s at these costs.

All three attempts used 5,798 CPU and 5,864 Metal MAIN transform columns
with no failed calls. The 5,353 timed Metal commands per run can overlap
other work. Their durations cannot be added to wall time. Other builds
and tests ran on this host. These measurements cannot isolate a speedup
from changing the source or the worker count.

### Component controls

The two RFC equality controls ran with all 280 columns. The full fixed
matrix comparison covered 148 × 524,288 coefficients. All 49 MAIN
registration boundaries had zero residues. Five required Metal comparisons
and the SHA3 checks against portable frames passed. Disabling the default
features still selected `aarch64_sha3` for the hash test. This does not
supply a scalar-only maximum.

Eight interleaved 65,536-row arithmetic trials kept all 455 residues live.
At four workers the median was 0.113583 s for the reference and 0.079834 s
for the revised evaluator. At sixteen workers it was 0.065054 s and
0.060046 s respectively. The fixed RFC interpolation took 2.003909 s.
The scalar reference took 20.845544 s including the coefficient comparisons.
The different work and changing host load preclude a full-proof speedup
claim from these measurements.

The separate log-19 DER control reproduced its 1,527,952-byte fixture
and passed both verifier calls and mutation checks before failing at
463.956977 s proving. This component has its own time assertion.

### Identity and scope

The checkout was dirty on `optimizations` at
`199258c2b81e151378ea06aa9ea99c6f0bd3d9c9`. Local SHA-256 manifests
matched before and after the final locked Cargo invocation for 4,360
workspace Rust and manifest inputs and 699 compiler-listed privacy inputs.
The 293 selected proof inputs and executable were checked again through
replay. Independent framing of all 36 compiled fields reproduced the
profile. Only fields 9 and 14 changed from `e8688e55`, binding the RFC
checks and the corrected CA descriptor.

| Object | SHA-256 |
|---|---|
| Compiled profile | `bcec5f69230c0430337629e4934458536d39ac37022dec2c3eb6d1034c5a23fc` |
| Privacy input manifest | `0b02359937621888edd79f54b4d283a3b216682d0306fd6efb2cd3c78a52641b` |
| Release test image | `6be08d6b3859edd7afad4848601b9a515d966e639b4042e983c9f8eae5e7fba8` |
| Four-worker X5S1 | `ba3fdfbcfbf76e0ffda5f068bbd366584fe5bb53bbd66329ee2684bf68132e92` |
| Four-worker Norito phase tree | `f417a4d17b90757a0dc351f7caa8871557058fe5ca87631c2fc7599cc7fb2269` |
| Four-worker harness report | `045749c3f0ff07b6b5454ebf046f1793ff8213e72ec64e14dc4033991e6043df` |
| Sixteen-worker X5S1 | `2fe4eec494805391deafdcdf0fa3306fc1c94fdabff2fc748d9b15a781214a46` |
| Sixteen-worker Norito phase tree | `68aa5c9b48e221c786a4ad4b31c059f668c887805a80d3def562d56a87d725cd` |
| Sixteen-worker harness report | `2c153b58597182d4605ab9684fb0d2e16ca276989e9b9842a7ea3ce97f880b52` |
| Twenty-worker X5S1 | `0982f456a563db708567ed55ee6abcef640d9b87580cfa07257015f69defd39f` |
| Twenty-worker Norito phase tree | `c67c0745bf45522fe26b7cb70898bb9f4b9ea2416a41bbcc403eb1c0337dc8ba` |
| Twenty-worker harness report | `264bf840dca16b3c64f054a3435279f8878dce3c8f0f38833ba39bb0e4075f02` |

The preceding release test binary
`e9730a1a00ae3730ac3f330e7b7cd408407e8fc2a9ad04974285203e88ec9166`
took 1,651.777363, 1,473.552711 and 1,214.446457 s at four, sixteen and
twenty workers respectively. Only `rfc5280_key_output_tests.rs` changed
between the two 4,360-input manifests. The test now counts the signature
nodes in its own lookup census. Its correction has no effect on the prover.
The timing differences illustrate the variability of this shared host.

A preceding sixteen-worker run on December 18 with the same profile,
before two test updates, also failed. It took 1,851.405491 s proving and
1,889.863766167 s for the child, with peak RSS 5,643,943,936 bytes. The
earlier image SHA-256 was `24ad73d813ae549f8d69652d490e6c02313bdab4bea7bb2690ea7055afb4fb99`.

The canonical resource environment in `profile/readiness_certificates.rs`
names Linux aarch64 on a c7g.4xlarge, four workers and Rust 1.93.1.
The checkout selects Rust 1.99.1. A Darwin test binary cannot authenticate
that environment. Neither a matching resource certificate nor successful
four-validator delivery follows from these runs. The [joint security
argument](../../specs/zk_x509_joint_private_relation.md) has separate
unresolved hypotheses.

## Historical profiles

The 2026-12-13 and 2026-12-14 JST maximum runs for the fixed-width wallet profile
`e8688e55ba38b8d2f5f42f53eafc5db0add165fe8d3594d1100a26c2550db225`
verified and **failed** the proving deadline and the phase-detail limit.
The host was a busy M1 Ultra on macOS 27.2.1 with
Rust 1.99.1, CPU and Metal. Darwin supplied no Linux
hard/soft 32 GiB `RLIMIT_AS` evidence. See the [Intel record](maximum_x509_intel.md)
for a different source and profile.

### Full child and independent replay for `e8688e55`

The maximum fixture uses 49 MAIN registrations and compact CA, three
certificates, a 64-entry CRL, a 20-byte maximum serial, four disclosures,
membership and ownership. Both domains use 136 queries. The prover's own
check, a new verifier call over the complete proof, wrong genesis, all
32 separate nonce-byte changes, last-byte corruption and transform-family
coverage ran before the final 300-second assertion. A separate verifier-only
process used the same implementation and retained public bytes. It did
not regenerate the proof. This is distinct from independent security review.

| Measure for `e8688e55` | 4 workers, Dec 14 | 16 workers, Dec 13 | Requirement |
|---|---:|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 | ≤9,437,184 |
| Prover seconds including self-check | 2,432.562968 | 2,258.689570 | ≤300 |
| Independent verifier call, seconds | 21.843727 | 16.824387 | |
| Entire diagnostic child, seconds | 2,485.837382875 | 2,306.810729125 | measured separately |
| Kernel child peak RSS, bytes | 4,650,401,792 | 4,442,996,736 | ≤12,884,901,888 |
| Sampled child peak RSS, bytes | 4,641,521,664 | 4,442,996,736 | ≤12,884,901,888 |
| Additional verifier-only process, replay seconds | 76.807962 | 92.132028 | |
| Unattributed share, ppm | 310 | 900 | ≤10,000 |
| Largest undivided share, ppm | 234,087 | 112,782 | ≤10,000 |

Both children exited 101 after producing receipts. The harness rejected
each record despite the phase tree's empty intrinsic findings. The largest
undivided phase was `CompositionResiduesAndFold` with 123 intervals.
At four workers its exclusive time was 569.431046581 s. Composition took
1,205.637207 s including 130.336957 s of base replay and 131.626186 s of
auxiliary replay. DEEP and FRI took 278.626965 s and query openings took
271.888540 s. The one-minute load average rose from 75.67 to 109.49.
Four workers match the release worker count alone. This diagnostic does
not authenticate the release pool, stack sizing or execution environment.

At sixteen workers its exclusive time was 254.740404629 s. The phase tree records
1,143.570577 s for composition, including 163.448615 s of base replay and
167.484785 s of auxiliary replay. DEEP and FRI took 268.820507 s and
query openings 239.135399 s. Removing the entire composition interval
would still leave over 1,100 s at these observed costs. MAIN transformed
5,798 CPU and 5,864 Metal columns. The one-minute load average rose from
45.85 to 77.98.

For both runs the retained Norito and JSON phase records separately match
the observer's copies byte for byte. Summing exclusive intervals over all
204 nodes recovers each root. The longest gap limits what sampling can
establish. The kernel high-water mark covers the entire child.

| Observation | 4 workers | 16 workers |
|---|---:|---:|
| Samples at requested 100 ms interval | 22,576 | 21,209 |
| Maximum gap, seconds | 7.428904209 | 0.278119750 |
| Phase root, seconds | 2,432.570958375 | 2,258.708329209 |
| Child wall outside root, seconds | 53.266424500 | 48.102399916 |
| Non-root regions over one percent | 19 | 24 |
| Ranked intervals | `wallet/dec14/four/costs.txt` | `wallet/restart/costs.txt` |

The rebuilt four-worker image also accepted the sixteen-worker proof
in a separate process in 69.891380 s. It used the digest-checked retained
candidate, with no proof regeneration. See `wallet/dec14/updated-replay.log`.

### Earlier `694620f9` diagnostics at sixteen workers

| Measure | Retained | Refreshed |
|---|---:|---:|
| X5S1 bytes | 9,436,144 | 9,436,144 |
| Prover seconds including self-check | 2,740.691666 | 2,290.758262 |
| Independent verifier call, seconds | 21.903684 | 24.873257 |
| Entire child, seconds | 2,788.430350625 | 2,351.215960833 |
| Kernel and sampled peak RSS, bytes | 5,377,703,936 | 5,443,895,296 |
| Verifier-only process, replay seconds | 101.734864 | 90.773373 |
| Unattributed share, ppm | 289 | 751 |
| Largest undivided share, ppm | 133,823 | 120,868 |

On the two earlier images the largest exclusive times were 366.771564252
and 276.883749412 s.
The refreshed run spent 1,059.222023 s in composition, including 159.666409
and 170.225651 s of base and auxiliary replay. DEEP and FRI took 313.159915 s
and query openings 239.046127 s. The observed MAIN transforms used 5,798
CPU and 5,864 Metal columns. Nested measurements and GPU command intervals
overlap. The one-minute load averages went from 58.11 to 100.24 and from
56.17 to 83.94 respectively. These measurements cannot isolate a speedup.

The paired row path prepares one public SHA3 prefix per initialization
and reads adjacent row elements together. Quotient stripe folding overwrites
the initial lanes directly, clears the uncovered tail and accumulates every
masked wrap in order. The latter is a replay transform step, separate from
the measured `CompositionResiduesAndFold` interval.

### Historical component checks

Both `e8688e55` images and the earlier refreshed image matched the scalar row root, frontier and selected
openings for 4,194,304 synthetic rows, eight columns and one or four
workers. All matched portable SHA3-384 with `aarch64_sha3` selected. Five
explicit Metal tests checked masked replay, quotient tails, fused sampling,
selected evaluation and joined four/eight-column output against CPU results.
See `wallet/dec14/four/{components,backend,metal}.log` and the corresponding
`wallet/restart/` and `resumed/` logs. The tests compare the accelerated components with their scalar
references. A full scalar-only run of the current maximum remains outstanding.

The native log19 fold matched the simple serial reference at one, four
and sixteen workers. In several runs the reference was faster. A separate
local experiment compared the production fold bodies from `f6df6c2b` and
the refreshed source with identical field operations, a 1,816-term suffix
and dirty destinations. Each width and worker count used a warm-up and
12 alternating-order pairs of 16 column folds per variant. All 144 measured
outputs agreed with the serial recurrence. For eight-column batches the
ratios of summed process CPU ticks (refreshed/prior) were 0.919, 0.965
and 0.959 respectively. Wall ratios were 0.755, 1.037 and 0.962. For one
column at sixteen workers the wall ratio rose to 1.209. See
`resumed/fold/{extract.py,driver.rs,paired.csv,analyze.py}`. The isolated
comparison and contended full runs cannot establish a reliable end-to-end
gain or justify changing the worker policy.

### Historical source and custody

Both `e8688e55` images were built on dirty `optimizations` at
`9fa2550164f5ebb9fdb798fee15072695fdb9183`. An independent reconstruction
of all 36 captured fields matched the compiled profile. Only Projection
field 33 changed from `694620f9`. The engine pin changed during the first build
and the executable contains the new rejection test. Two test-only expected
digests in `stark/registration_phase_tests.rs` changed separately after
compilation began. The sixteen-worker executable has the earlier test expectations.
A restart interrupted the first attempt. The same SHA-256-checked image
ran under `wallet/restart/` with a concurrent merge of
`36d91d32ddfac997c2f0278a4a9523f510146154`. The 293-path restart manifest
includes the updated test file. All listed hashes matched at launch and
finish. The four-worker build used the updated test file throughout. Both
deterministic proof digests reproduced and the optimized `zk_x509` suite
ran 1,525 passing tests with 134 ignored. The same 293 paths matched before
and after the build and the four-worker run. This comparison does not cover
every transitive build input.

The retained image came from dirty `optimizations` at initial HEAD
`f6df6c2b37342556792c3dc94f69244473c4f7e2` plus local changes.
The 293-path input list covers Cargo files and selected privacy sources.
Six files with test changes differed at reuse. It is a scoped identity,
without a clean checkout or whole-build source custody. Interrupted attempts
provide no measurement. The owner-local evidence paths are
relative to the run collection and contain no private witness.

The refreshed build began at `e2a7d29855d903576b90796e25938ff857df27cb`
with local edits. The checkout moved to `f23bfb06415c313bd4596f8534d894cc2a209740`
during compilation. After a host restart the same binary ran to completion
under `resumed/`. Compared with the prebuild list, the lockfile and
`relation/signed_transport_tests.rs` differed at restart. Only the lockfile
changed within that scoped list during the completed run. The 17 Rust
files edited for this work matched throughout. Other dependencies and the
checkout changed concurrently. Neither run qualifies a clean candidate.

| Artifact | SHA-256 |
|---|---|
| `wallet/dec14/four/privacy-release` | `135d78d3927cdaffe8cf1c2b8b1627d859e7f081e2ea2d9cf7ab7cbd5870da44` |
| Public proof under `wallet/dec14/four/public/` | `abcce08b7bde93e9aaae44d306d08892e300f5baac76b836d47bbccfa260b6d3` |
| `wallet/dec14/four/harness/run-20261213t163531z-41129-c97eddd5/report.json` | `43128dc671ae874a91250a70ae2481e381938494a6991d762b8efc4ae3101deb` |
| `wallet/pin-inputs.sha256` after the pin change | `a8ca98653284999c8e5be652d92144de7a420fd97cbbeeee23d539f8a0b41176` |
| `wallet/restart/inputs.sha256` | `e26f6342ef7219d85d239a5c911aa6d63ee796a0c77a9faf539f20402c355f71` |
| `wallet/restart/privacy-release` | `4fb07f879b2a5df3a22fc47d48ade9ebff256283e2c75ad4988df82e6c27d047` |
| Public proof under `wallet/restart/public/` | `2336d9cca845a7b6f8c50a3768381cdc02d8139b963d325f2c353ecba294bee0` |
| `wallet/restart/harness/run-20261213t112128z-5124-79813ee8/report.json` | `52ac082c8ea8ad024900dbb6f475b5a23a0bbbdd5c5c289401d5688c6e6f1bf7` |
| `inputs-candidate.sha256` | `0aa92b6b23f98eee04b0afe40c39182d22c8bce041d7b314814f0b2874ad4d08` |
| `retained-run/privacy-release` | `7ea038cfdd4268a063c256ff6270cf820892575fbf82076a54663a6ff4a6a432` |
| Public proof under `retained-run/public/` | `23f5944f2e6cdbed7c9cd229df019402ed7400a38eb2ece15bfe31c9c34994be` |
| `retained-run/harness/run-20261213t011943z-5674-9aafbabc/report.json` | `ad4e7c4fb98210567ded60060cde9fd6cc1c089319f0e4c9a39fdc599ec94280` |
| `current/inputs.sha256` before the refreshed build | `517108bb9b4b43073022bcdbdac927134c6943a38e4f07e8d3a1bedba7d3e600` |
| `resumed/inputs.sha256` at restart | `009ef654a6b36362b3059087d502fac1dda9b1318bb5ff29e462087bac1d0f50` |
| `resumed/privacy-release` | `a2f149e2b76b6110d75185454c477ee49349895dead469bb3dc77b754dd02d84` |
| Public proof under `resumed/public/` | `48c3218e1ff1b7351b7a1037ee0a4a6f9e7e6c5f745f1e14014f8baa6d3f5e8c` |
| `resumed/harness/run-20261213t070215z-4298-b60afbf3/report.json` | `cd3b5274ed1966400b9d543ebcbf2c00767a36d29c9721fc1c49d41c06839b9d` |

To reproduce, build the locked release libtest for `iroha_core_privacy`.
Use an existing absolute `IROHA_X509_PUBLIC_OUTPUT_ROOT` outside the checkout
and harness, with a separate output directory for the observer. The local
`maximum.zsh` records the invocation and checks that both exact ignored tests
exist. Under `privacy_engines::zk_x509::engine::prover_diagnostic` run
`maximum_structural_credential_proof_with_retained_public_receipt` through
`scripts/zk_resource_harness.py run` with a 100 ms interval, 12 GiB RSS and
10,000 ppm phase-detail limits. Independently run
`retained_public_maximum_candidate_replays_without_prover` with
`IROHA_X509_PUBLIC_CANDIDATE` naming the digest-checked unverified file.
Each invocation selects exactly one test and one libtest thread. The
external observation window lets the child finish after a missed deadline.
It does not change the assertion, holder release policy or consensus gate.
