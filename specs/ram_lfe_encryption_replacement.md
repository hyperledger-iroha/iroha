# RAM-LFE encryption replacement plan

Date: 2026-09-29; RNS-BGV section added 2026-10-05. Status: source-coupled
design work, no qualified replacement. Both BFV production backends remain
unavailable. [Taira](ram_lfe_execution_proof.md#registered-programs-on-taira)
allows signed BFV tests on public synthetic data. An exact modular RNS-BGV starting candidate is implemented in
[`iroha_fhe::bgv`](../crates/iroha_fhe/README.md#rns-bgv) and costed
[below](#rns-bgv-starting-candidate). Local RAM-LFE arithmetic consumes it.
No production profile is qualified. This plan refines
the encryption prerequisite of [ZK03](zk_first_release_goals.md) and the
[execution relation](ram_lfe_execution_proof.md); it does not enable a profile,
change admission limits or establish a security level.

## What the existing arithmetic establishes

The exact profile is known insecure. The rounded diagnostic path instead uses
small centered errors and scaled plaintexts, but has no independent security
qualification. The following are implementation facts, not evidence that either
profile protects encrypted inputs or hidden functions.

| Source owner | Current contract and replacement consequence |
| --- | --- |
| [`BfvParameters::validate`](../crates/iroha_crypto/src/fhe_bfv.rs) | One `u64` ciphertext modulus, divisible by plaintext modulus, with `n*q*q*t <= i128::MAX`. The same owner constrains rounded arithmetic. A larger genuine RNS modulus needs a new internal representation; relaxing this overflow guard is not an implementation. |
| `ram_lfe_bfv_parameters_v1` | Ring degree 64, `t = 257`, `q = 257*2^48`, decomposition base `2^12`. Registration recognizes this exact diagnostic shape; it supplies no security qualification. |
| `keygen_bounded_noise_with_relinearization_from_seed` and `encrypt_bounded_noise_from_seed` | Diagnostic ternary secrets/masks, centered errors bounded by one, public-key relation `b = -a*s-e`, plaintext scale `q/t`, and matching noisy relinearization material. These private constructors are available through explicit test fixtures only. |
| `multiply_ciphertexts_bounded_noise` and `multiply_ciphertexts_bounded_noise_rns_exact` | Centered raw products, deterministic coefficient scale-and-round, then relinearization. RNS bridges accelerate exact reconstruction around the scalar modulus; their reconstruction-prime product is not the ciphertext modulus `Q`. |
| [`iroha_fhe`](../crates/iroha_fhe/README.md) | Owns the reusable exact arithmetic these owners call through private adapters: modular scalars, radix-2 transforms, CRT reconstruction, basis extension, digit decomposition, automorphisms and explicit rounding (ties away from zero). For these BFV owners it defines no scheme, parameter set or security profile. The genuine RNS profile is the separate `iroha_fhe::bgv` module with its own arbitrary-chain kernels; it was built beside the BFV adapters, not by renaming them, and it does not call the `u128` reconstruction they use. [`specs/fhe_ownership_inventory.json`](fhe_ownership_inventory.json) records each owner and is checked against the source. |
| `BfvIdentifierCiphertext::slots` | 64 separate scalar ciphertexts, including the input-length slot. This is not 64 SIMD positions inside one ciphertext. |
| [`eq_zero_indicator`, `pow_ciphertext`, `select_eq_zero`](../crates/iroha_crypto/src/ram_lfe.rs) | `1-c^256` over the field of 257 elements, evaluated with eight squarings, a final multiply by encrypted one, then a multiply by the branch difference. A planner must charge the entire expansion. |

The current rounded bound already prevents dispatching that last operation to
the rounded evaluator. With `N=64`, `t=257`, `q=257*2^48`, base `B=4096`, five
decomposition digits and coefficient error bound one, the public functions give

```text
fresh E = 2*N + 1 = 129
capacity = floor((q/t - 1)/2) = 140,737,488,355,327
mul(Ea,Eb) = N*(t-1)*(Ea+Eb) + ceil(N*Ea*Eb*t/q)
             + N*N + N + 1 + N*5*(B-1)
```

| Consecutive squaring | Output bound | Within current capacity |
| --- | ---: | --- |
| 1 | 5,541,634 | yes |
| 2 | 181,589,577,480 | yes |
| 3 | 5,950,334,773,774,910 | no |

These values reproduce `bfv_fresh_bounded_noise_ciphertext_bound`,
`bfv_multiply_bounded_noise_output_bound`,
`bfv_key_switch_extra_residual_multiple_bound` and
`rounded_plaintext_decoding_capacity`. They show rejection by the current
conservative bound, not a measured decryption failure or a security experiment.
The source hashes, excerpts and integer-only reproduction are retained under
`dist/zk-remediation/2026-09-29/ram-lfe-encryption-replacement/`.

## Architectural decision before implementation

The [delivery plan](zk_delivery_plan.md) fixes exact modular RNS-BGV as the
concrete starting candidate: the scheme of
[Brakerski, Gentry and Vaikuntanathan](https://eprint.iacr.org/2011/277) with the
plaintext in the low bits, `c0 + c1*s = m + t*e (mod Q)`. It is neither BFV
scaling nor the exact-lift construction above. A starting candidate is not a
selected cryptographic profile. Approximate arithmetic does not supply the exact equality
and identifier mapping required by this interpreter. A genuine noise-reducing
bootstrap would require a separate algorithm, parameter and proof qualification;
adding an encryption of zero does not supply it.

Resolve packing and plaintext semantics before choosing parameters. Ordinary
fully split prime-field BFV batching requires `t = 1 mod 2N`, as documented in
[Microsoft SEAL's encoder example](https://github.com/microsoft/SEAL/blob/main/native/examples/2_encoders.cpp).
For the existing `t=257`, this cannot hold for power-of-two `N>128`. Retaining
257 therefore needs a different reviewed representation or costly separate
ciphertexts; choosing a larger batching prime changes arithmetic and equality
semantics and must be an explicit first-release language/profile decision.
Packing coefficient positions is not interchangeable with independent scalar
slots under polynomial multiplication. Unused output positions must not expose
intermediate plaintext or hidden-function information.

The [F257 scalar-packing candidate](ram_lfe_plaintext_packing.md) supplies a
specific alternative: constants in extension-field CRT slots, encoded in a fixed
sparse subalgebra. It preserves scalar F257 operations without requiring fully
split degree-one slots. Its input-admission, masking, rotation, noise and complete
proof costs remain unqualified; no modulus/profile is selected by this algebra.

For scale only, an **unselected** representation with `N=4096`, two 64-bit RNS
limbs, two ciphertext components and 64 separate ciphertexts consumes
`64*2*4096*2*8 = 8,388,608` bytes before framing. This is not a parameter proposal
or security estimate; it demonstrates why the current scalar envelope cannot
simply be widened under the existing 1 MiB total-envelope default. The complete
input, output, keys, proof and private witness costs need a new measured budget.

## Milestones and acceptance evidence

1. **Fix the threat model and plaintext contract.** The roles, their collusion
   assumptions, the output and oracle leakage bound, the committed lifetime
   query limit and who may request an opening, the exact plaintext semantics,
   the three classes and the canonical policy, receipt and opening are
   specified and implemented in the
   [canonical V1 contract](ram_lfe_execution_proof.md#canonical-v1-contract).
   Still open: who may choose malformed keys or ciphertexts and how they are
   rejected, enforcement of the query limit in State, visible errors, timing
   and padded lengths, and a concrete circuit-private or sanitizing
   construction with its assumptions. Input confidentiality does not imply hidden-circuit privacy.
   [Hwang, Min and Song](https://eprint.iacr.org/2025/203) is relevant research,
   not an adopted implementation or qualification. An execution proof alone
   cannot authorize a claimed plaintext, and neither can a signature: the
   opening needs its own decryption and PRF proofs.

2. **Create a genuine RNS parameter and residue owner.** *Implemented for the
   starting candidate in `iroha_fhe::bgv` and `iroha_fhe::rns_chain`; see
   [below](#rns-bgv-starting-candidate). The level schedule of a tape and the
   review of the parameters remain open.* Introduce one immutable validated internal profile with pinned
   `Q = product(q_i)`, ring dimension, plaintext encoding, secret/error
   distributions, decomposition and any special-prime basis, level schedule and
   NTT roots. Define residue ordering, canonical ranges, basis extension,
   relinearization, modulus switching and every rounding tie exactly. Residues
   remain in the specified RNS domain; the old scalar reconstruction chain does
   not become `Q` by renaming it. Reject unsupported shapes and overflow before
   allocation. No caller-selected primes and no weakened old `i128` checks.

3. **Select and independently review complete parameters.** Pin the actual
   distribution, estimator version and assumptions, classical/quantum cost
   model, key-switch material, decryption-failure target and lifetime/query
   budget. Security, correctness and operation capacity must be evaluated jointly,
   following the [HE implementation guidelines](https://eprint.iacr.org/2024/463).
   Do not invent a bit-security claim from ring degree or use a library's default
   as a qualification certificate. Review malicious-input and circuit-privacy
   requirements separately from IND-CPA encryption. The chosen representation
   must also meet the existing envelope/proof resource contract; otherwise record
   the unsatisfied requirement without raising limits to declare success.

4. **Compile a bounded typed operation/noise plan.** Expand every instruction
   into its actual arithmetic, including `SelectEqZero`'s full exponentiation,
   constant and branch multiplications, operand levels and relinearization.
   Track initialized reads, live ciphertexts, output count, modulus level,
   conservative noise/failure bounds and checked memory/work costs. Supporting
   add/subtract/plain operations alone is not programmed-backend completion.
   If the final semantics change, regenerate the equality expansion and prove it
   correct for all admitted plaintexts. A count named "depth 16" is not a noise
   proof. Reject unplannable programs before key generation or private allocation;
   give a typed error naming the offending operation and exhausted budget.

5. **Implement the smallest internal arithmetic slice.** *Implemented for the
   starting candidate, unused by production admission; cross-library parity
   with a third-party BGV library has not been run.* First build the genuine
   RNS owner, canonical bounded codec and deterministic reference arithmetic,
   then encryption/decryption, addition, plaintext multiplication, ciphertext
   multiplication and relinearization for one reviewed candidate profile.
   Keep it unused by production admission. Use independently generated vectors
   and cross-library plaintext/arithmetic parity with the same parameters and
   explicit fixture randomness. Require byte parity only where the reference
   specifies the same coins, rounding and canonical representation; equivalent
   randomized ciphertexts need not have identical library serialization. Test
   zero/boundary residues, rounding ties, wrong levels/keys, malformed lengths,
   arithmetic overflow and canonical re-encoding. Seeded helpers stay in test
   fixtures; the public facade owns secure randomness.

6. **Qualify ownership and deterministic acceleration.** Keep private keys,
   randomness, CRT/NTT intermediates, rounding scratch, temporary ciphertexts and
   execution witnesses in clearing owners with bounded allocation. Verify live
   cell erasure on success, error and unwind, including partially decoded values
   and ownership transfers. Do not promise to erase caller-owned copies. Pin
   the scalar reference semantics, then test NEON/SIMD/Metal/CUDA implementations
   against it where supported. Backend selection must not affect canonical
   outputs or consensus results; no floating-point or scheduling-dependent
   reductions. Accelerator absence must retain the same deterministic behavior.

7. **Bind the complete execution relation.** After the arithmetic/privacy design
   is reviewed, constrain every limb range, integer lift, carry, quotient,
   remainder, rounding decision, modulus level and relinearization transition,
   as well as the program, initialized state, registers, memory and outputs.
   A field equation alone cannot prove an integer equation modulo `Q`. Bind any
   adopted randomized evaluation/sanitization step and its coins to the specified
   relation. Adopt the [semantic commitment proposal](ram_lfe_semantic_commitments.md)
   only after its independent review, updating packing and cost estimates for the
   actual RNS profile. The verifier derives instances and evaluation-key material
   from authoritative typed policy; no prover-selected replacement sidecar.
   Keep the stable logical `Cfunction` independent of encryption-key rotation,
   while `Cpolicy` and the receipt bind every math/key/profile identity. An opaque
   identifier derives from the authenticated opened function output and context,
   never from a ciphertext hash or an unverified opening.

8. **Measure and integrate one final profile.** Synthesize the maximum complete
   relation and measure rows/cells/lookups, native proof bytes, prover time/peak
   memory and verifier latency. Recheck configured `max_k` before parameter work
   and total proof/envelope/key/instance sizes before decoding or allocation.
   Current defaults remain `k <= 16`, proof `<= 192 KiB`, total Norito envelope
   `<= 1 MiB` and a 20 ms soft verification budget. The old degree-64 estimate of
   2,305 Poseidon permutations/149,825 round rows is not an estimate for the new
   encryption profile. Require real proofs, arbitrary-field witness mutations,
   modular aliases, malformed frames, policy/key swaps, rekey stability and wrong
   opening-authority/output tests. Test registration, restoration,
   stateless/identifier receipt consumers and a four-validator network. The
   genuine relation replaces the refusal in the change that delivers it, with
   no activation or qualification step in between. Retire old profiles, keys,
   roots and frames with no aliases or fallback; ABI remains V1.

## Developer boundary and first implementation gate

The eventual facade accepts a typed program and inputs, compiles a resource plan
and chooses a qualified fixed profile. Developers do not choose noise,
transcripts, rings or seeds. Key generation, encryption, evaluation, authenticated
opening and proof verification return distinct typed results; a higher-level
resolve operation may compose them without hiding their different authorities.
An unavailable or over-budget program fails before private/network work.

The immediate determinate slice is the [complete eleven-operation lowering
and resource contract](ram_lfe_plaintext_packing.md#complete-scalar-tape-lowering-contract-candidate):
a test-only structural planner may track the real tape, ranks, buffers and
unresolved primitive obligations without choosing a security profile. It must
return an unqualified plan while physical levels, noise, input admission,
sanitization, key ownership or proof costs remain unknown. The next arithmetic
slice is milestone 2's genuine RNS profile/residue owner and scalar reference,
after milestones 1 and 3 supply reviewed encoding/parameter inputs. Small arithmetic fixtures may validate code earlier
but cannot select a production profile. Full `SelectEqZero` capacity, hidden
function privacy and the complete proof relation remain hard gates. Do not switch
the current interpreter to rounded dispatch, promote diagnostic refresh as a
bootstrap, or increase limits as a substitute for any gate.

## RNS-BGV starting candidate

Task C.3 of the delivery plan implemented the candidate in
[`crates/iroha_fhe/src/bgv`](../crates/iroha_fhe/src/bgv/mod.rs). What follows
are implementation facts and measurements. None of it is a security
qualification. Generic RAM-LFE arithmetic and the
[Taira public-input evaluation](ram_lfe_execution_proof.md#taira-affine-evaluation)
use this owner. Production encrypted execution in RAM-LFE, Torii and SoraCloud
remains disabled.

**Construction.** `R = Z[X]/(X^N + 1)`. Main primes `q_0..q_L` and special
primes `p_0..p_(K-1)` are the first primes of their bit length congruent to one
modulo `2*N*t`; each is pinned with a primitive `2N`-th root. A ciphertext at
level `l` lives modulo `Q_l = q_0*...*q_l`.

The canonical profile records base prime `p` and master precision `E`, with
master plaintext modulus `t = p^E < 2^31`. Plaintexts, ciphertexts, public
shapes, encodings and prepared routing maps also bind effective precision
`k` in `1..=E` to that same master identity. Their plaintext modulus is
`T_k = p^k`; binary operations reject different precisions. Keys and all
encryption/key-switch errors retain the master scale `t`. Ordinary operations
preserve `k`; no generic divide or precision-raising operation is exposed.
Existing F257 parameter candidates are explicitly `p=257, E=1`; E2/E3
arithmetic fixtures do not select auxiliary bootstrap parameters.

Scalar slot count derives from the base prime: `2S` divides `p-1`, with
`S <= N`. The canonical root is lifted compatibly to each `p^k`; at F257
all precisions still have at most 128 slots. Centered CRT conversion uses
one master-modulus target and then exact constant-time reduction to `T_k`.
The ciphertext frame binds `k` in byte 35; zero or out-of-range precision
is rejected. Profile identity includes both `p` and `E`, and no retired
prime-only profile/frame decoder is retained.

- Basis conversion is exact: mixed-radix (Garner) digits and a digit-wise
  comparison with `(Q-1)/2` give the centered representative, so there is no
  `u128` reconstruction, no approximate conversion and no floating point.
- A modulus switch and the division by `P` in key switching use
  `c' = (c - t*w)/D` with `w` the centered representative of `c*t^-1` modulo
  the odd `D`. The division is exact, no tie exists, and because `D = 1 mod t`
  the plaintext is unchanged and no correction factor is carried.
- Key switching is hybrid RNS with digits of two consecutive main primes.
  Relinearization keys encrypt `P*s^2` and Galois keys `P*s(X^k)` digit by
  digit; publishing them relies on a circular-security assumption that a
  parameter review has to state.
- The secret and the encryption mask are uniform ternary. Errors are centered
  binomial with `eta = 21` (support `[-21, 21]`, variance 10.5).
- Every key generation and encryption draws 64 bytes from the operating system
  and fails when that fails. The seed is expanded by BLAKE3 `derive_key` with
  the profile identity and a purpose tag. Entry points that take a seed or
  coins exist only behind the `bgv-test-fixtures` feature.
- Keys, coins, plaintexts and decryption scratch are held in owners that
  clear on drop. The seed of an operation, the BLAKE3 state that absorbs it,
  the stream state and the buffered stream bytes regenerate everything the
  operation samples; they live in one heap block that is overwritten whole
  before it is released. An allocator probe observes every such block and
  every polynomial-sized buffer after success, an error return and an unwind.
  The stack frames of the hash function and values in registers are outside
  what the probe can see.
- Every public object has a canonical encoding and a decoder that rejects
  another profile, any other length and a non-canonical residue: parameter
  sets, ciphertexts, public keys, switching keys and evaluation keys. The
  switching-key frame contains the 32-byte profile identity, a one-byte
  kind (2 for relinearization, 3 for Galois) and the little-endian u32
  element (zero for relinearization). Each digit records `b_j` then `a_j`
  in evaluation form over main then special primes. With primitive limb root
  `psi`, entry `k` is evaluation at `psi^(2*bitrev(k)+1)`, reversing exactly
  `log2(N)` bits. For a prime `q`, its
  limb occupies `ceil(N * bit_length(q) / 8)` bytes, low bit first, with
  zero high padding. The evaluation-key bundle starts with relinearization
  and orders its Galois frames by increasing element. The
  secret key has a custody frame (two bits per coefficient) that is produced
  in, and accepted from, a clearing buffer. A decoded key or ciphertext is
  well formed as an encoding only; nothing here authenticates a frame, and the
  Norito wire types and bounded admission belong to the consumers.
- The level, the component count and the noise bound of every result come
  from one owner, `iroha_fhe::bgv::plan`, which works on public shapes alone.
  A sequence of operations can therefore be planned without a key or a
  ciphertext, and is admitted on ciphertexts exactly when its plan is.

**Noise and failure bound.** Each ciphertext carries an exact public upper bound
`V` of `||c0 + c1*s||_inf`, computed from `N`, master `t`, effective `T_k`,
the error bound and the operation history only (worst case, `||s||_1 <= N`):

| Operation | Bound |
| --- | --- |
| fresh encryption | `(T_k-1)/2 + t*21*(2N+1)` |
| addition | `V_a + V_b` |
| plaintext multiplication by `p` | `V * W`, `W >= ||p||_1` public |
| ciphertext multiplication | `N*V_a*V_b + E_ks` |
| automorphism | `V + E_ks` |
| key switch `E_ks` | `floor((t*N*21*sum_j floor(Q_j/2) + t*(P-1)/2*(1+N)) / P)` |
| modulus switch dropping `q` | `floor((V + t*(q-1)/2*(1+N)) / q)` |

An operation whose bound would exceed `(Q_l-1)/2` is refused. An unwrapped
phase `m + T_k*e` within that capacity is recovered exactly by centered CRT.
Exceeding capacity loses this guarantee and can change the plaintext. Because
every sampled error has magnitude at most 21 with certainty, the derived
failure probability of an admitted sequence over honestly sampled keys and
ciphertexts is zero; the bound makes no statement about inputs that were not
produced by these samplers. The bound is pessimistic by many bits (a fresh
ciphertext of the toy vectors has exact noise 5,098 under a bound of 178,229),
and that cost is part of every number below. Tests attain the fresh bound
exactly with worst-case coins, attain the modulus-switch bound within one unit,
and compare the bound with the exact noise over random operation sequences.

**Candidates.** `BgvCandidate` pins three parameter sets over `t = 257`:

<!-- fhe-bgv-candidates:begin (generated by scripts/fhe_bgv_cost_model.py --tables) -->
| Candidate | Class shape | log2 Q*P | Ciphertext frame | Evaluation keys | Multiplication work units | Core-SVP classical / quantum | BDGL16-style classical |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` | affine.v1 | 412.0 | 1.2 MiB | 39.4 MiB | 12,828,672 | 102.8 / 93.3 bits | 137.2 bits |
| `bgv.f257.n16.q22x50.p2x60` | bounded.v1 | 1196.0 | 17.2 MiB | 1,677.5 MiB | 338,231,296 | 161.8 / 146.8 bits | 198.2 bits |
| `bgv.f257.n16.q32x50.p2x60` | refresh.v1 | 1686.0 | 25.0 MiB | 3,440.0 MiB | 616,431,616 | 99.0 / 89.8 bits | 135.4 bits |
<!-- fhe-bgv-candidates:end -->

- Sizes and work units are computed from the profile geometry. One work unit
  is one multiplication of two word residues; the measured scalar path spends
  about 2 to 4 ns per unit on the host of the summary.
- The core-SVP columns are this repository's own sanity calculation (primal
  uSVP on `Q*P`, 2016 estimate). It reproduces the 128-bit rows of the 2018
  Homomorphic Encryption Standard within one bit in the BDGL16-style column.
  It is kept beside the Lattice Estimator numbers below and agrees with the
  estimator's primal uSVP result within one bit for every profile.

**Lattice Estimator result (an estimate, not a qualification).**
[`scripts/fhe_bgv_lattice_estimator.sage`](../scripts/fhe_bgv_lattice_estimator.sage)
was run with SageMath 10.9 and the estimator at the commit the script pins.
Its raw output is tracked in
[`fhe_bgv_lattice_estimator_output.txt`](fhe_bgv_lattice_estimator_output.txt)
with the versions, host, dates and exact commands, and
`security_estimate.lattice_estimator` of the summary restates it;
`make check-fhe-bgv-cost` holds the summary to the record and the record to
the code of the script. Each instance identity binds its modulus family and
sample count; its exact ciphertext and plaintext moduli, dimension and
distributions must match the named profile. A `QP:oo` record cannot substitute
`Q` or a finite sample count. Retries are separate invocations with identical
instance descriptions; each invocation reports an attack only once. A finished
cost is a nonnegative finite number or the explicit `oo` marker. What is estimated:

- plain LWE of dimension `n = N` with the exact modulus of the profile, a
  uniform ternary secret and the centered binomial error with `eta = 21`. A
  sample is `b = -a*s + t*e` with `t` invertible, so the error of the
  estimate is `e`, not `t*e`. The script derives the moduli by the first-prime
  rule and refuses to run unless they are the primes
  [`profile.rs`](../crates/iroha_fhe/src/bgv/profile.rs) pins;
- three instances per profile: the public key (modulus `Q`, `m = n` samples),
  one switching-key polynomial (modulus `Q*P`, `m = n`) and modulus `Q*P`
  with unlimited samples. A key set publishes `n * digits * (1 + Galois keys)`
  samples modulo `Q*P` under one secret (`published_samples` in the summary),
  and a sample modulo `Q*P` reduces to one modulo `Q`, so the unlimited-sample
  instance is the conservative one for the secret key. A fresh ciphertext is
  `2n` samples modulo the smaller `Q` under its own ternary mask and has no
  instance of its own;
- the attacks of the estimator's `LWE.estimate`, one process each with a time
  and a memory limit: primal uSVP, primal BDD, the two primal hybrid attacks,
  dual and dual hybrid under BDGL16 (classical), ADPS16 (classical core-SVP)
  and ADPS16 in quantum mode, and Arora-GB and coded BKW. A self-check in the
  record shows these calls equal `LWE.estimate` on Kyber512.

The cheapest attack that returned a cost, over the three instances:

<!-- fhe-bgv-lattice-estimator:begin (generated by scripts/fhe_bgv_cost_model.py --tables) -->
| Profile | Role | BDGL16 classical | ADPS16 classical | ADPS16 quantum | Joint 128-bit classical and quantum screen | Sanity: core-SVP classical / BDGL16-style | Attacks with a result |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` | candidate for affine.v1 | 136.9 (bdd, Q*P, m = n) | 102.5 (dual_hybrid, Q*P, m = n) | 93.0 (dual_hybrid, Q*P, m = n) | rejected | 102.8 / 137.2 | 46 of 60 |
| `bgv.f257.n16.q22x50.p2x60` | candidate for bounded.v1 | 197.9 (bdd, Q*P, m = n) | 161.5 (dual_hybrid, Q*P, m = n) | 146.8 (bdd, Q*P, m = n) | inconclusive | 161.8 / 198.2 | 42 of 60 |
| `bgv.f257.n16.q32x50.p2x60` | candidate for refresh.v1 | 135.3 (bdd, Q*P, m = n) | 99.0 (bdd, Q*P, m = n) | 89.8 (bdd, Q*P, m = n) | rejected | 99.0 / 135.4 | 42 of 60 |
| `bgv.derive.n16.t786433.q25x60.p3x60.d2` | measured batching comparator; not a candidate | 138.3 (bdd, Q*P, m = n) | 101.9 (dual, Q*P, m = n) | 92.5 (dual, Q*P, m = n) | rejected | 101.9 / 138.3 | 36 of 60 |
| `bgv.derive.n14.t257.q13x50.p2x60.d2` | measured timing configuration; not a candidate | 73.2 (bdd, Q*P, m = ∞) | 38.8 (dual, Q*P, m = n) | 35.2 (dual, Q*P, m = n) | rejected | 38.8 / 73.2 | 36 of 60 |
<!-- fhe-bgv-lattice-estimator:end -->

Every attack on the largest modulus `Q*P`, as `m = n` / unlimited samples
(bits; a word instead of a number says why the record has no cost):

<!-- fhe-bgv-lattice-estimator-attacks:begin (generated by scripts/fhe_bgv_cost_model.py --tables) -->
| Profile | Cost model | primal uSVP | primal BDD | primal hybrid | primal hybrid with meet in the middle | dual | dual hybrid | Cheapest on Q, m = n |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` | BDGL16 | 137.1 / 137.1 | 136.9 / 136.9 | 136.9 / 136.9 | 169.3 / 169.3 | 137.2 / 137.2 | 136.9 / 136.9 | 199.4 (dual_hybrid) |
| `bgv.f257.n14.q6x50.p2x60` | ADPS16 | 102.8 / 102.8 | 102.8 / 102.8 | 102.8 / 102.8 | 151.0 / stopped | 102.8 / 102.8 | 102.5 / 102.5 | 165.3 (dual_hybrid) |
| `bgv.f257.n14.q6x50.p2x60` | ADPS16-quantum | 93.3 / 93.3 | 93.3 / 93.3 | 93.3 / 93.3 | stopped | 93.3 / 93.3 | 93.0 / 93.0 | 150.0 (dual_hybrid) |
| `bgv.f257.n16.q22x50.p2x60` | BDGL16 | 198.1 / 198.1 | 197.9 / 197.9 | 197.9 / 197.9 | stopped | 198.2 / 198.2 | 197.9 / 197.9 | 222.7 (dual_hybrid) |
| `bgv.f257.n16.q22x50.p2x60` | ADPS16 | 161.8 / 161.8 | 161.8 / 161.8 | 161.8 / 161.8 | stopped | 161.8 / 161.8 | 161.5 / 161.5 | 186.3 (dual_hybrid) |
| `bgv.f257.n16.q22x50.p2x60` | ADPS16-quantum | 146.8 / 146.8 | 146.8 / 146.8 | 146.8 / 146.8 | stopped | 146.8 / 146.8 | 146.8 / 146.8 | 169.3 (bdd) |
| `bgv.f257.n16.q32x50.p2x60` | BDGL16 | 135.3 / 135.3 | 135.3 / 154.8 | 135.4 / 150.4 | stopped / not started | 135.4 / 135.4 | 135.4 / 135.4 | 146.4 (bdd) |
| `bgv.f257.n16.q32x50.p2x60` | ADPS16 | 99.0 / 99.0 | 99.0 / 138.4 | 99.0 / 138.4 | not started | 99.0 / 99.0 | 99.0 / 99.0 | 110.1 (bdd) |
| `bgv.f257.n16.q32x50.p2x60` | ADPS16-quantum | 89.8 / 89.8 | 89.8 / 125.6 | 89.8 / 125.6 | not started | 89.8 / 89.8 | 89.8 / 89.8 | 99.9 (bdd) |
| `bgv.derive.n16.t786433.q25x60.p3x60.d2` | BDGL16 | 138.3 / 138.3 | 138.3 / 138.3 | not attempted | not attempted | 138.3 / 138.3 | 138.3 / 138.3 | 156.7 (bdd) |
| `bgv.derive.n16.t786433.q25x60.p3x60.d2` | ADPS16 | 101.9 / 101.9 | 101.9 / 101.9 | not attempted | not attempted | 101.9 / 101.9 | 101.9 / 101.9 | 120.3 (bdd) |
| `bgv.derive.n16.t786433.q25x60.p3x60.d2` | ADPS16-quantum | 92.5 / 92.5 | 92.5 / 92.5 | not attempted | not attempted | 92.5 / 92.5 | 92.5 / 92.5 | 109.2 (bdd) |
| `bgv.derive.n14.t257.q13x50.p2x60.d2` | BDGL16 | 73.2 / 73.2 | 73.2 / 73.2 | not attempted | not attempted | 73.2 / 73.2 | 73.2 / 73.2 | 86.4 (bdd) |
| `bgv.derive.n14.t257.q13x50.p2x60.d2` | ADPS16 | 38.8 / 38.8 | 38.8 / 38.8 | not attempted | not attempted | 38.8 / 38.8 | 38.8 / 38.8 | 52.3 (bdd) |
| `bgv.derive.n14.t257.q13x50.p2x60.d2` | ADPS16-quantum | 35.2 / 35.2 | 35.3 / 35.3 | not attempted | not attempted | 35.2 / 35.2 | 35.2 / 35.2 | 47.4 (bdd) |
<!-- fhe-bgv-lattice-estimator-attacks:end -->

- **Production parameter selection.** Require at least 128 classical bits
  under BDGL16 and ADPS16 and 128 quantum bits under ADPS16-quantum for every
  profile used by RAM-LFE or SoraCloud. Each of `Q:n`, `QP:n` and `QP:oo`
  requires six lattice attacks under all three models plus Arora-GB and
  coded BKW, for 60 results in total. The screen takes the cheapest recorded
  cost before display rounding. The pinned Sage script rounds costs to four
  decimal places, so a record exactly at the floor requires higher precision.
  Any cost below the floor rejects the profile even when other results are
  missing. Otherwise, any missing result makes the screen inconclusive.
  Only complete results at or above the floor meet this numerical condition.
  Production additionally requires independent review of the exact construction.
  Switching down during evaluation leaves the original key exposure unchanged.
- **Current profiles.** The pinned affine q6 has ADPS16 estimates of 102.5
  classical and 93.0 quantum bits. Refresh q32 has 99.0 and 89.8 bits.
  Both fail the screen. Bounded q22 has 161.5 and 146.8 bits on completed
  attacks, with 18 required results missing.
- **Research basis.** The published HE guidelines use MATZOV as their
  classical reference and discuss uncertainty across cost models. The
  three-model floor above is Iroha's screening decision for its retained
  campaign. Cross-check the exact candidate with MATZOV during parameter
  review. The estimator covers LWE attacks under explicit assumptions.
  Construction-specific KDM security, application noise, proofs and circuit
  privacy require separate evidence. [Published HE guidelines, §§4.2–4.4](https://cic.iacr.org/p/1/4/26/pdf).
  [Lattice Estimator reduction models](https://lattice-estimator.readthedocs.io/en/latest/_modules/estimator/reduction.html).
- **Which attacks have a cost.** Primal uSVP, primal BDD, dual and dual
  hybrid returned a cost for every profile, instance and cost model. The
  primal hybrid attack was run on the three candidates at `Q*P` and returned
  a cost in all eighteen runs: it guesses no coordinate and costs what primal
  BDD costs, except for the refresh candidate under BDGL16, where it guesses
  18 coordinates with `m = n` (135.4 bits) and 71 with unlimited samples
  (150.4 bits) and stays above primal uSVP. The meet-in-the-middle hybrid
  returned a cost in three runs, all for the affine candidate (169.3 bits
  under BDGL16, 151.0 under ADPS16 with `m = n`), far above primal BDD; of
  its fifteen other runs on the candidates ten were stopped when the job
  ended and five never started. Arora-GB reports an infinite cost for the
  affine candidate with `m = n` and exceeded the 16 GiB memory limit in its
  five other runs; coded BKW reached the 60-minute limit for all three
  candidates. Hybrid attacks, Arora-GB and BKW were not attempted on the
  modulus `Q` or on the measured configurations.
- **Attacks without a cost.** A cell that holds a word has no cost in the
  record, and the summary gives the reason attack by attack. An attack
  without a cost is not evidence that the attack is expensive: the verdicts
  are over the attacks that returned a cost. The limits are wall-clock limits
  on a host that other builds kept far above its core count (the record has
  the load at the start of each invocation), so a run on an idle host may
  finish more.
- **Comparison with the sanity calculation.** The estimator's primal uSVP
  block sizes are those of the sanity calculation (352, 554 and 339) and the
  costs agree within 0.1 bit, so there is no large discrepancy. The dual
  hybrid attack, which the sanity calculation does not cost, is up to 0.3
  bits cheaper than primal uSVP. For the refresh candidate with unlimited
  samples the estimator's BDD and primal hybrid figures are higher than with
  `m = n` (it selects a larger final SVP dimension); the minimum over attacks
  is the same for both sample counts.
- **Measured configurations.** The last two rows are not candidates. The
  timing configuration (13 main primes at `N = 2^14`) is far below any
  target and exists to time affine instructions only.

**Parameter review.** The measured profiles keep their original identities.
The following additional estimates vary the chain length or ring degree.

<!-- fhe-bgv-lattice-estimator-proposals:begin (generated by scripts/fhe_bgv_cost_model.py --tables) -->
| Shape (not pinned) | Differs from | BDGL16 classical | ADPS16 classical | ADPS16 quantum | Joint 128-bit classical and quantum screen | Attacks with a result |
| --- | --- | ---: | ---: | ---: | --- | ---: |
| `bgv.derive.n14.t257.q4x50.p2x60` | `bgv.f257.n14.q6x50.p2x60`: 4 main primes | 185.1 (dual_hybrid, Q*P, m = n) | 151.0 (dual_hybrid, Q*P, m = n) | 137.0 (dual_hybrid, Q*P, m = n) | inconclusive | 28 of 60 |
| `bgv.derive.n14.t257.q5x50.p2x60` | `bgv.f257.n14.q6x50.p2x60`: 5 main primes | 157.3 (dual_hybrid, Q*P, m = n) | 123.0 (dual_hybrid, Q*P, m = n) | 111.8 (dual_hybrid, Q*P, m = n) | rejected | 24 of 60 |
| `bgv.derive.n15.t257.q6x50.p2x60` | `bgv.f257.n14.q6x50.p2x60`: N = 2^15 | 302.0 (dual_hybrid, Q*P, m = n) | 266.9 (dual_hybrid, Q*P, m = n) | 242.5 (dual_hybrid, Q*P, m = n) | inconclusive | 24 of 60 |
| `bgv.derive.n16.t257.q26x50.p2x60` | `bgv.f257.n16.q32x50.p2x60`: 26 main primes | 166.9 (bdd, Q*P, m = n) | 130.5 (dual_hybrid, Q*P, m = n) | 118.5 (dual_hybrid, Q*P, m = n) | rejected | 24 of 60 |
| `bgv.derive.n16.t257.q27x50.p2x60` | `bgv.f257.n16.q32x50.p2x60`: 27 main primes | 160.7 (bdd, Q*P, m = n) | 124.4 (bdd, Q*P, m = n) | 112.9 (bdd, Q*P, m = n) | rejected | 24 of 60 |
| `bgv.derive.n17.t257.q32x50.p2x60` | `bgv.f257.n16.q32x50.p2x60`: N = 2^17 | 297.0 (dual_hybrid, Q*P, m = n) | 259.9 (dual, Q*P, m = n) | 235.8 (dual, Q*P, m = n) | inconclusive | 14 of 60 |
<!-- fhe-bgv-lattice-estimator-proposals:end -->

- **Affine.** Review the six-prime chain at `N = 2^15`. It has 24 of 60
  results. The four-prime chain at `N = 2^14` reaches 137.0 quantum bits on
  completed attacks but has 32 missing results and cannot hold the five
  primes needed for `affine.state_and_registers` with the projected flood.
  The five-prime chain falls to 111.8 quantum bits.
- **Bounded.** Retain `N = 2^16` with 22 main primes for parameter review.
  Complete its attack coverage before selection.
- **Refresh.** Review the 32-prime chain at `N = 2^17`. It has 14 of 60
  results. The 26-prime chain at `N = 2^16` reaches 130.5 classical bits
  under ADPS16 but falls to 118.5 quantum bits and is rejected.
- Both larger rings lack all `Q:n` results. Their own noise, resource
  and application bounds must be measured. The pinned profiles' costs
  cannot be transferred to different rings. All three review profiles
  remain inconclusive.

**What the estimate does not cover.** The profiles remain **unqualified**
pending review. The numbers above are the output of one tool under its
heuristics, for plain LWE. They do not cover:

- the ring structure: the estimator treats ring-LWE as LWE of the same
  dimension;
- the circular-security (key-dependent message) assumption for same-key
  material: relinearization/Galois relations encrypt `s^2` and `s(X^k)`, and the
  local bootstrap adds `Enc_pk(s)`. The latter's phase relation contains
  `e_pk*u + e0 + e1*s`, not a new independent CBD21 error sample. Ordinary
  unlimited-sample LWE estimates do not supply a reduction for this combined
  correlated view. The current local owner exports no bootstrap-key frame;
  an evaluator controlling its process can still see that material. An external
  deployment needs an explicit applicable circular/KDM assumption or proof;
- keys or ciphertexts that were not sampled honestly: nothing proves a
  published key well formed;
- side channels of the implementation;
- the class fit: no candidate holds the maximum shape of its class when a
  tape is lowered instruction by instruction (below), and an estimate does
  not repair that. Meeting a bit target and holding a class are separate
  conditions, and no candidate has both established.

**Does each class fit?** The costing harness of the crate's tests
([`tests/support/machine.rs`](../crates/iroha_fhe/tests/support/machine.rs))
lowers each of the eleven tape instructions onto the scheme, once over public
shapes and once over ciphertexts; the two runs agree on every level and noise
bound, and the encrypted run computes the tape. Its level policy is lazy: a
value is switched down only to align two operands or, before a product, while
that leaves more capacity above the product. The table plans tapes of the
maximum V1 shape (256 instructions, 64 outputs, rank 16) on each candidate
and gives the fewest main primes of the candidate's size that would hold
each. The last column adds one projected noise flood to the output (below).

<!-- fhe-bgv-class-fit:begin (generated by scripts/fhe_bgv_cost_model.py --tables) -->
| Candidate (main primes) | Family | Planned result | Main primes needed | With flooding (2^20 releases, 2^-80) |
| --- | --- | --- | ---: | ---: |
| `bgv.f257.n14.q6x50.p2x60` (6) | `affine.loads` | fits: output at level 5 with 75 of 294 bits | 2 | 4 |
| `bgv.f257.n14.q6x50.p2x60` (6) | `affine.scale_chain` | refused at instruction 36 (MulPlain) | 38 | 41 |
| `bgv.f257.n14.q6x50.p2x60` (6) | `affine.scale_then_outputs` | refused at instruction 36 (MulPlain) | 29 | 32 |
| `bgv.f257.n14.q6x50.p2x60` (6) | `affine.state_and_registers` | fits: output at level 5 with 84 of 294 bits | 2 | 5 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `affine.loads` | fits: output at level 21 with 77 of 1078 bits | 2 | 4 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `affine.scale_chain` | refused at instruction 147 (MulPlain) | 38 | 41 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `affine.scale_then_outputs` | refused at instruction 147 (MulPlain) | 29 | 32 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `affine.state_and_registers` | fits: output at level 21 with 86 of 1078 bits | 2 | 5 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `bounded.alternating_rank_chain` | fits: output at level 5 with 103 of 294 bits | 19 | 21 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `bounded.rank_chain_outputs` | fits: output at level 5 with 96 of 294 bits | 18 | 21 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `bounded.scaled_rank_chain` | refused at instruction 147 (MulPlain) | 52 | 55 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `bounded.select_then_products` | fits: output at level 6 with 96 of 343 bits | 17 | 20 |
| `bgv.f257.n16.q22x50.p2x60` (22) | `bounded.selects` | fits: output at level 15 with 152 of 784 bits | 10 | 12 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `affine.loads` | fits: output at level 31 with 77 of 1568 bits | 2 | 4 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `affine.scale_chain` | refused at instruction 217 (MulPlain) | 38 | 41 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `affine.scale_then_outputs` | fits: output at level 31 with 1420 of 1568 bits | 29 | 32 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `affine.state_and_registers` | fits: output at level 31 with 86 of 1568 bits | 2 | 5 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `bounded.alternating_rank_chain` | fits: output at level 15 with 103 of 784 bits | 19 | 21 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `bounded.rank_chain_outputs` | fits: output at level 15 with 96 of 784 bits | 18 | 21 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `bounded.scaled_rank_chain` | refused at instruction 217 (MulPlain) | 52 | 55 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `bounded.select_then_products` | fits: output at level 16 with 96 of 833 bits | 17 | 20 |
| `bgv.f257.n16.q32x50.p2x60` (32) | `bounded.selects` | fits: output at level 25 with 152 of 1274 bits | 10 | 12 |
<!-- fhe-bgv-class-fit:end -->

- **No candidate holds the maximum shape of its class when the tape is lowered
  instruction by instruction.** A multiplication by a hidden constant
  multiplies the bound by `(t-1)/2 = 128`, seven bits, and does not raise the
  logical rank, so the class limits do not bound it. The families
  `affine.scale_chain` and `bounded.scaled_rank_chain` need more primes than
  any candidate has, at a ring degree where that many primes cannot be secure.
- What the candidates do hold: every family without a long run of constant
  multiplications. The bounded candidate holds 255 independent selects, a
  rank-16 chain with 64 outputs, and a select followed by six products.
  `sequential_constant_multiplications_that_fit` in the summary gives the
  longest run beside 64 outputs after a chain of rank 0, 10 and 16.
- A lowering that folds each run of plaintext operations into one constant
  (the evaluator knows the constants) removes that growth. The recorded cost
  summary models the `affine.v1` map as one row product and one seven-key trace
  per output, projecting three primes. The canonical contract
  now requires this
  [normalizing lowering](ram_lfe_execution_proof.md#normalizing-lowering) for
  every class, under one fixed public schedule for each class profile padded
  to the class maximum. `iroha_crypto::ram_lfe::bgv_affine` now evaluates the
  affine oracle on real RNS-BGV ciphertexts through the shared packed
  BSGS/Horner routing owner. Its fixed 64-by-64 input map and all 64
  request-specific memory offsets occupy 12,416 bytes of private coefficients.
  Each offset uses all 32 initialized lanes. The tested plan uses 22 Galois
  applications and 126 plaintext products. The default fresh-input path switches
  to the lowest level that admits the complete public arithmetic schedule. An
  explicit source-level plan checks the corresponding already-switched shape.
  It has no sanitizer or production admission. The historical
  three-prime figure stays a projection. The N16384/q6 and proposed N16384/q4
  encrypted tests each run two 256-instruction tapes at the top level and at
  the automatically selected level. They compare all 128 slots with independent
  scalar expectations and check the physical noise by exact centered CRT. This fixture does not
  establish a complete resource bound, sanitization noise or the full `NL-L3`
  obligation. Folding does not qualify a candidate.
- Affine and nonlinear BGV plans take explicit `PlaintextPrecision` and
  require 128 slots at effective modulus 257 under the same master profile.
  Fresh inputs, affine offsets, request-memory embeddings and trivial zeros use that
  admitted precision; encryption and key-switch errors retain master scale
  `p^E`. E1 and higher masters use the same code path. This precision boundary
  does not itself install a bounded refresh schedule or qualify an input.
- `RamLfeBgvPackedInputV1::encrypt` constructs a move-only input from an
  admitted `RamLfeReferenceInputV1`: it zero-extends the 64 reference slots
  to 128, runs canonical `SlotEncoding` at effective F257 precision, and
  validates and encrypts that scalar plaintext under the borrowed
  `LocalBootstrapKey`, then performs actual canonical
  modulus switching to the explicit public source level. Public profile, context,
  geometry and the complete fresh-to-source noise plan precede private slot
  reads; the staging allocation clears after encoding and on failure. The
  returned owner carries the exact resulting shape, without relabeling a bound.
  The nonlinear evaluator requires the exact public source level admitted by
  its plan; its bounded witness retains a top-level source while its Refresh
  witness uses an actual level-zero source. No raw or general local
  ciphertext can be cast into this owner. This establishes actual local packed
  construction, not imported input/key authentication, circuit privacy or an
  execution proof. The sole nonlinear evaluator carries the closed
  `LocalScalarCiphertext` through every switch, route, product, sum and refresh,
  then consumes that capability into a general local result. Evaluated outputs
  never regain byte-input provenance. The retired raw-ciphertext/evaluation-key
  entry point has no adapter.
- `iroha_crypto::ram_lfe::bgv_nonlinear_compiler` is the sole original-class-bound
  coefficient compiler for `bounded.v1` and `refresh.v1`; the bounded-only compiler
  name and factory are retired without aliases. One clearing copy preserves all
  canonical operands, mixed gate ordinals and ordered output snapshots. Exact
  public stage/class/geometry/support checks precede private row preparation.
  Bounded retains its sixteen-layer layout. Refresh lowering retains 319 mixed
  positions in three state banks plus one base bank. Four input banks route to
  three operands for one target-bank `A*B+C`; the other state/base owners move
  unchanged and the target's prefix passes through C. Initial, Square and Final
  maps execute one, seven and one times. Closed zero-future and embedded-one
  invariants remove the redundant Unit step uniformly, giving 2,871 physical
  steps without changing canonical rank ten, gate membership or descriptor hash.
  The 957 unique maps plus projection retain 981,056 coefficient bytes and
  5,098,896 layout bytes on a 64-bit target. Saved lanes, aliases, dead gates and
  early outputs retain their original canonical forms. Gate `g` stores three
  operand rows of width `97 + g`, covering the base and all predecessor gates.
  Each class reserves its full triangular operand buffer, including dead gates
  and private zeros. The Refresh compiler payload is 543,870 bytes and its
  clearing row is 2,052 bytes. Handles, layout construction,
  allocator overhead and ciphertext resources remain separate. Scalar tests
  cover every boundary and unchanged bank; arbitrary encrypted state cannot
  enter the closed runtime. Preparation supplies no committed lowering proof.
- `iroha_crypto::ram_lfe::bgv_nonlinear` compiles and executes a complete
  generic 16-layer bounded schedule through the same shared routing owner.
  Each layer routes 21 state/base banks into 60 A/B/C operands and performs all
  20 relinearized products and additions, including zero and carry rows.
  One fixed public row-support layout retains 9,461,696 private coefficient
  bytes across the sixteen maps and projection. Its shared public metadata
  is 372,704 bytes on this 64-bit host; preparation uses one separately
  budgeted 10,756-byte clearing row. Supported private zeros remain stored.
  Only publicly absent diagonals and Horner branches are skipped; each
  output/state bank carries its exact public noise transfer. The complete
  fixture uses 1,100,920 plaintext products and all 320 ciphertext products.
  These payload scopes exclude public plan shapes and variable Natural
  capacities, compiler state, allocator overhead, keys and backend scratch. A
  public plan derives every noise transfer, level move and scoped residue
  bound before private matrix preparation. The closed packed input has zero
  upper slots, and the compiler projection emits zero upper output slots; the
  nonlinear evaluator omits both redundant mask products and charges its actual
  unmasked transfers. Arbitrary local ciphertexts cannot enter that initializer. An
  explicit 256-instruction, rank 16 N128/q26 fixture checks independent
  reference output and centered-CRT physical-noise checks for all 16 layers.
  This small ring is an arithmetic fixture, not a selected security profile.
  The original N65536/q22 profile still refuses the complete fixed schedule
  in the public rejection fixture. That refusal does not rule out other
  algorithms or tighter justified bounds. Full resources,
  committed execution, client/key proofs and sanitization remain unfinished.
  The same loop accepts an explicit public physical-refresh choice. It lowers
  and refreshes all 21 banks initially and after each of the 16 layers:
  exactly 357 physical bootstraps, including dummy banks. Every layer still
  executes all 20 products and the final projection preserves ordered outputs.
  Plans are reused only for equal complete source shapes, with a finite public
  maximum of 357 distinct plans; exhaustion refuses without widening bounds.
  The N128/F257/E3 q20x60 arithmetic witness uses 21 distinct plans, routing
  at level 4, products at level 1, and refresh sources at level 0. It returns
  effective F257 at level 0 with derived bound `1094861248`, arithmetic units
  `16638609472` and scalar-word operations `2059780864`. Every RAM-LFE physical
  bootstrap explicitly selects `ScalarSlots`. Here `d=1`, so the genuine trace
  and recomposition identity products remain, and derived work and supplied
  preparation payload are unchanged. Current typed bounds include selection
  metadata. All three complete bounded encrypted fixtures passed in the captured
  wave29 campaign below; this selects no profile.
  Canonical `BootstrapPlan::new` owns immutable shared preparation;
  `admit_source` checks the new exact source, strict carry and all selected-stage
  and per-call budgets before sharing that same core. It neither substitutes
  another split/schedule nor mints ciphertext origin authority. Split typed
  metadata charges each actual core once and every exact descriptor separately;
  retained shared-stage payload is also counted once by actual core identity.
  The nonlinear planner now uses one actual shared core; the bounded witness
  derives 26,776,480 retained preparation payload bytes and 27,180,642 bytes
  including compiler/row preparation, with typed metadata charged separately.
  Aggregate preparation admits retained class maps/layouts and all admitted
  shared bootstrap preparation and every descriptor, plus sequential
  public/private preparation scratch.
  Complementary typed metadata includes the enclosing owners, public vectors,
  shape-bound capacities and preparation overlap. Actual container/plan
  capacities are checked before private preparation. `from_normal_form`
  constructs the private compiler only after public admission, prepares the
  maps, and drops the compiler; no parallel prepared-program factory remains.
  Complete canonical arithmetic and scalar-word ceilings count every physical
  call. Existing stage ceilings still apply. These categories exclude allocator
  overhead, RSS, caller-owned normal form/profile/keys, runtime plaintext/backend storage
  scopes and proof work; they do not establish whole-application qualification.
- The same nonlinear runtime executes `refresh.v1` with all 319 mixed ordinals,
  nine physical steps each, three state banks and one base bank. Square maps are
  public plan data; Initial/Final and projection coefficients belong to the
  class-bound program. Three honest zero banks start at the routing level; only
  the base initially and each later target update are physically refreshed.
  One shared kernel handles stored-bank, product-bank and scatter geometry for
  both nonlinear classes. A private shared identity and stage/target tags bind
  the program to its exact plan before input/memory/private-row reads; ordered
  bank tags reject reordering. These local checks supply no external proof.
  The fixed schedule has 2,872 routes, 2,871 products and 2,872 bootstrap calls,
  independent of private logical refreshes. The level-4/level-1 diagnostic uses
  28,714 individual modulus switches. The unselected N128/F257/E3 source-zero
  witness retains 640 exact descriptors under one core and derives final bound
  `1094861248`, arithmetic units `73234637760` and scalar-word operations
  `5767183744`. Its supplied preparation payload is 23,022,032 retained and
  23,567,954 peak bytes. Public aggregate payload/typed-metadata admission
  precedes private preparation; per-stage caps and exact mixed sources remain
  mandatory. These derived counts do not qualify production cost, full-size
  encrypted execution, security, proofs, circuit privacy or native/SDK delivery.
  A separate unselected N256/q23 diagnostic has a complete public recurrence
  with two exact source descriptors and final level-zero bound `2181235200`.
  Both N128 and N256 first-gate fixtures run conditions 256 and zero with unequal
  branches 17 and 99: each case has 10 bootstraps and 36 independent all-bank
  phase checks, including every N256 off-stride coefficient. Carried ciphertexts
  are also compared unchanged. An ignored complete N256 cross-bank tape uses
  canonical evaluation, checks all banks at gates 127/128/255/256/318 and checks
  final projection through the same full-degree CRT oracle. Both first-gate
  drivers passed for both conditions in the captured wave29 campaign.
  Canonical rank ten and class admission are unchanged.

  Captured wave29 execution passes all three complete N128 Refresh tapes,
  the complete N256 cross-bank tape, all three bounded fixtures and both
  first-gate conditions. The current N65536/q23 public planner also passes
  all 640 exact source descriptors and exact/one-under resource checks.
  The [execution specification](ram_lfe_execution_proof.md#fixed-public-schedule)
  records the immutable JSON/log evidence, the separate passing post-cleanup
  focused tests/strict lint and their source boundaries. Public planning
  generates no key or ciphertext. A separate honest N65536 bootstrap/repeat
  diagnostic now passes all-coefficient message/phase checks with sampled
  independent convolution, under the execution specification's explicit scope.
  No selected security, production custody or complete application is qualified.

- `iroha_fhe::bgv::relative_trace` now decomposes a full-ring plaintext
  into its `d=N/S` scalar-subalgebra coordinate banks and recomposes them.
  A fixed parity tree uses `d` plaintext products and `d-1` Galois
  applications; both N16384/q6 encrypted roundtrip cases pass independent
  coefficient and physical-noise checks. Each bank contains evaluations of
  its coordinate polynomial, not all of that polynomial's coefficients.
  The level stays unchanged and noise grows. This is linear groundwork for
  the complete local bootstrap below; production parameters and its proof remain unfinished.
- `CoefficientSlotDecomposition` combines trace normalization with its shared
  inverse Vandermonde map. A private unit-scaled entry into the sole parity core
  produces `d*g_r`; weights `N^-1*zeta^(-(2j+1)k)` recover each coefficient since
  `d*S/N=1`. The public normalized relative-trace API keeps its exact semantics.
  A closed raw owner moves only into this complete map; multiplier/bound pairs
  are derived internally and no phase bound is reset or divided. The initial
  unit product retains the existing trace counts and conservative payload peak;
  the existing routing planner recomputes each admitted split and bound.
  It consumes the full-ring ciphertext and retains
  all coefficients in `d=N/S` banks: bank `r`, slot `j` holds `a[r+d*j]`.
  The forward map and existing recomposition invert this transform. Both
  directions reuse canonical packed routing at the effective `p^k` and
  check the complete key union before private arithmetic. The non-Clone
  `CoefficientSlotBanks` owner originates from the actual transform or its
  concrete consumed upper-digit successor. The latter preserves coordinate
  order while changing values and effective precision. No imported frame,
  vector or claimed shape constructs this owner. This origin authenticates
  no input and proves no imported noise claim.
  Separate payload ceilings include every retained bank, prepared matrix,
  layout and row; backend scratch, public shape metadata, keys and allocator
  overhead remain outside them. The level is unchanged and noise grows.
- `iroha_fhe::prime_power` prepares bounded public lifting polynomials and
  a complete precision-tagged upper-digit instruction tableau for exact
  odd-prime powers below `2^63`. Newton/interpolation and balanced integer
  oracles cover F257 exponents 1 through 7; an exhaustive 66,049-residue
  F257-squared scalar diagnostic passes. The scalar executor is test-only.
  Ordinary BGV arithmetic carries explicit effective precision under one
  master key profile. `EncryptedUpperDigitsPlan` now lowers the immutable
  tableau to canonical encrypted arithmetic on actual coefficient-slot banks.
  Public constant products use the canonical `mul_public_scalar` operation:
  the effective-precision centered coefficient and norm are derived together,
  and the shared accelerated scalar kernel visits every residue without an
  NTT or plaintext allocation, including for zero and one. Residues and noise
  match the ordinary constant-polynomial product. Its declared cost is
  `components * N * (level + 1)`; the existing reduction, validation, copy and
  clearing exclusions remain. No private coefficient norm is exposed.
  Only matched subtraction edges authorize private exact division: phase
  divisibility gives the centered quotient and bound `floor(V/p)` at `k-1`.
  Public DAG counting and exact shape replay preadmit every node and the
  retained bank set, including tensor and switch overlaps. Native p5 E2/E3
  cases cover every residue and independently reconstruct every physical
  phase and exact quotient. These unselected fixtures establish no production
  parameter or full-resource claim. The complete local constructor below supplies
  actual matching encrypted-secret material; external proofs remain unfinished.
- `LocalBootstrapKey` now generates a matching public/evaluation key set and
  actual encryption of its secret, returning secret custody separately. Runtime
  refresh receives no secret key. Its non-Clone sources borrow the immutable
  owner and arise through canonical encryption, trivial construction, sums,
  plaintext products, switching, multiplication, squaring, routing or refresh;
  foreign-key sources and raw re-imports cannot enter. Trivial construction
  hides no plaintext. General local origin does not establish scalar-subalgebra
  membership or external input/key authentication. Separately,
  `LocalScalarCiphertext` is seeded only by checking actual scalar plaintexts
  and is preserved by typed closure operations. It proves membership modulo
  effective `t`, not sparsity of encrypted residues or the homomorphic input at
  master `T`. No raw/general-local promotion exists; consuming demotion loses
  the capability. A validation-only public preflight checks the exact source
  shape and complete requested key union
  before a consumer reads request memory or private matrices.
  For master `T=p^E`, source `t=p^r`, scale `a=p^(E-r)` and honest centered phase
  bound `V`, the complete plan requires `2*a*V+(N+1)*Q<a*Q`. Centered conversions
  `w_i=[a*c_i]_Q` and the encrypted-secret product form the full dense `w0+w1*s`.
  `BootstrapPlan::new` requires an explicit `Ring` or `ScalarSlots` message space.
  `Ring` decomposes all `d=N/S` coefficient banks; `ScalarSlots` requires the
  closed scalar owner and extracts only bank zero by the same core's fixed
  even-only trace. Both run the complete upper-digit DAG for every selected bank
  and the corresponding inverse reconstruction. Generic local refresh rejects
  `ScalarSlots` before private access. Degree, dense-secret norm and strict carry
  stay unchanged, as do the genuine initial and recomposition identity products.
  The underlying dense scaled homomorphic-decryption construction follows
  Geelen and Vercauteren,
  [*Bootstrapping for BGV and BFV Revisited*, §3.2 Eq. (8), §3.3 Eq. (10)](https://doi.org/10.1007/s00145-023-09454-6).
  The native and full-size planner values below are historical `Ring`
  observations preceding scalar selection, not fresh scalar validation.
  Native p5/E3/N16/q5 tests check repeated honest square/refresh, independent
  full-ring CRT phases and origin/budget/clearing failures. The public API test
  covers zero/X/dense sources at levels 4/2/1 and three square/refresh cycles;
  each cycle returns precision 1, level 1 and bound `4710378958336` with strict
  improvement over the squared input. A fresh source need not improve. The q4
  public plan completes at level 0 and refuses a ciphertext square. Refresh now
  consumes the sole parity cursor in fixed DFS order. Each typed leaf retains
  its natural residue ordinal through inverse-N mapping, the complete upper
  DAG, forward mapping and monomial accumulation. Only pending siblings,
  current stage owners and one output accumulator are retained; complete-bank
  APIs collect the same core. Geometric bank count remains `d=N/S`; selected
  cardinality is `d` for `Ring` and one for `ScalarSlots`. Closed selection and
  ordinal tags flow through every stage, and recomposition requires that exact
  cardinality. Omitted banks remove only their actual branches/maps/DAG work;
  no phase is reset and no claimed scalar origin is accepted.
  `stream_owned_residue_bytes` counts the combined post-input frontier, map,
  DAG/tensor/switch and output lifetimes; `stream_metadata_bytes` separately
  admits new traversal/frame/bank/accumulator headers and conservative bound
  capacities. Prepared map/program payloads and input plaintext ownership remain
  separate. Kernel scratch retains its own upper-digit ceiling; keys/profile,
  other backend/plaintext scopes, allocator overhead and RSS remain distinct.
  Aggregate `canonical_arithmetic_units` and `scalar_word_operations` add
  the unchanged homomorphic input and each selected trace/map/upper/inverse
  operation with checked arithmetic. Every selected bank is counted once.
  Refusal precedes private execution;
  already bounded public preparation occurs first. Slot encoding, copying,
  clearing and proof work remain outside these canonical counters. These
  fields do not establish original application resource limits or cumulative
  resource-session charging across repeated calls.
  `LocalBootstrapKey::route` delegates fixed input/output arrays to the sole
  canonical packed map, returning original checked inputs and computed outputs
  by moving owners with unchanged input allocations. Exact heterogeneous shapes
  and local key origin are preserved; a carried base needs no clone or extra
  arithmetic output. Its scoped residue ceiling includes inputs, outputs and routing
  scratch. Native two-input/three-output tests check all coefficients through
  subsequent square/refresh and origin/budget/key/shape/error/unwind refusals.
  Native unselected N256/F257/E3/q22x50/p2x60 tests exercise both banks through
  nine complete bootstraps and six squares of zero, edge and dense messages;
  39 independent BigInt CRT/convolution checks cover every coefficient and
  actual phase bound. The fixed 18-wave output at level 3 lowers to level 1,
  squares and lowers to level 0 with bound `2183540320`, admitting another
  refresh. The current planner charges `98657024` canonical arithmetic units and
  `7559680` explicit scalar-word operations, with a `1622016`-byte scoped
  streaming residue peak. This does not qualify production parameters,
  security, the complete application budget or full-size encrypted execution.
  A historical `Ring` N65536/F257/E3 public planner fixture admitted the
  18-wave pipeline with unselected q24x60/p2x60. The level-4 output can be
  squared; every subsequent modulus drop and level-zero carry admission matches
  an independent integer replay. Fresh and refreshed level-zero bounds are
  `556231950720`; square-then-switch yields `4854894088388`, below the strict
  maximum `2234440864497664`. Its combined streaming residue ceiling is
  `654311424` bytes (624 MiB), with single-bank upper peak `368050176` bytes;
  the former all-512-bank initial residue set alone required 12 GiB. Every
  bank's complete arithmetic remains charged. This public plan creates no
  ciphertexts or evaluation keys: full-size encrypted execution, security,
  actual memory and complete application resources remain separate obligations. The canonical ciphertext byte frame now packs each
  residue at its public prime width, component/limb-major and LSB-first, with
  zero high padding per limb. Its fixed header and full-master noise bound remain
  explicit; exact length, padding, range and claimed-noise checks reject other
  byte representations. The evaluator stores native-word residues in memory.
  At this fixture's level zero the actual two-component frame is `983260` bytes,
  including 36 header bytes and 184 bound bytes, leaving `65316` bytes below the
  separate unchanged 1 MiB encrypted-input cap. This wire-size fact grants no
  authentication or local source provenance and does not qualify the proof
  envelope, complete runtime memory/work or full-size encrypted execution.
  A separate historical `Ring` q23x60/p2x60 public-planner fixture retains its
  recorded generic matrix bounds. It uses the upper-digit levels
  `[20,19,18,17,16,15,14,13,13,11,10,9,8,7,6,5,4,4]`, then switches the complete
  level-4 output to level 2 before squaring and lowers the square to level 0.
  The resulting source bound `5588487865142` satisfies strict carry and the same
  refresh schedule repeats from that actual shape. The current planner charges
  `10462012506112` canonical arithmetic units and `539348762624` explicit
  scalar-word operations. Including the output drops, square and source drops
  gives `10462045470720` canonical units under the same declared exclusions.
  The fixture checks independent prime, phase, carry and work vectors with
  exact/one-under component budgets. It generates no keys or ciphertexts and
  claims neither minimal parameters nor security or full-size encrypted execution.
  Those full-`Ring` values are not costs for the current RAM-LFE scalar pipeline.
  Selected full-size work/resource accounting and encrypted execution need their
  own current evidence; no replacement numeric cost is inferred from bank count.
  TODO(C.8, R.9, R.11): qualify F257 production parameters, the complete application
  schedule/resources, external source/key proofs and circuit privacy.
- `refresh.v1` has no qualified application bootstrap. The local algorithm above
  does not select or activate its parameters. Its 32-prime candidate is planned as
  one segment between two refreshes. A rank-16 segment leaves fewer primes
  than a chain of the depth the design memo cites for thin bootstrapping
  would need (`refresh_room_projection`); that depth is a cited figure, not a
  derivation, and the comparison is a projection.

**Sanitization headroom (projection).** The [local affine sanitizer](ram_lfe_execution_proof.md#local-affine-sanitization)
uses five main primes, 40 zero samples and a 192-bit flood before switching
to two primes. It has no public transformation proof or production
qualification. The separate cost summary projects noise
flooding on the packed output: with `E = ceil(V/t)`, a uniform flood of
half-width `F = H*N*E*2^kappa` hides a shift of `2E` per release at distance
`2^-kappa` over `H` releases, and the flooded, re-randomized output has the
bound `V + t*F + V_fresh`. For `H = 2^20` that is 116 more bits at
`kappa = 80` and 76 at `kappa = 40` when `N = 2^16`, two to three 50-bit
primes. `H` and `kappa` are illustrative, nobody has selected them, flooding
alone does not hide the second ciphertext component, and none of this
establishes privacy; qualification and public verification remain task R.11.

**Proof work (projection).** The [experimental affine stream](ram_lfe_execution_proof.md#affine-key-registration)
uses projected key and ciphertext equations. The cost summary projects the size
of two relations under a stated layout with 16-bit limbs: the client's input
well-formedness relation (compared for both encodings in the
[packing specification](ram_lfe_plaintext_packing.md#rns-bgv-instantiation-and-measured-comparison))
and a relation that constrains every residue multiplication of an evaluation,
whose count is the model work units. For the bounded candidate that is about
`2^32` to `2^33` multiplications for a rank-16 tape and `2^39` for 255
selects. The tasks that own the relations decide what is actually constrained.

**Resource-contract inputs.** The values of the six inputs that
[`zk_resource_contract.json`](zk_resource_contract.json) leaves open for this
task are in `resource_contract_inputs` of
[`fhe_bgv_cost_summary.json`](fhe_bgv_cost_summary.json), one set per candidate.
`ram_lfe.plain_operation_work_units` is the cost of `LoadInput`, the costliest
`affine.v1` instruction under the lowering (one mask multiplication and seven
key switches), not of a plaintext multiplication. With that value the
contract's affine and bounded budget formulas cover every planned family that
fits; the summary records each comparison. The ciphertext of the bounded
candidate alone is more than 17 times the 1 MiB encrypted-input cap and its evaluation-key frame
occupies about 1.64 GiB; nothing here raises a limit, and the budgets that have to
hold them are still to be derived by the tasks that own them.

**Drift checks.** `make check-fhe-bgv-cost` runs
`python3 scripts/fhe_bgv_cost_model.py`, its unit tests and the reference
vector check. The script recomputes every projection of the summary with its
own model, compares the constants it restates with
`iroha_crypto::ram_lfe::class` and the harness, and compares the tables this
repository embeds with the summary. It also renders the candidates' geometry,
sizes and work units, the instruction costs, every family plan, the longest
chains and the contract inputs into
[`bgv_cost_model_v1.txt`](../crates/iroha_fhe/tests/vectors/bgv_cost_model_v1.txt),
which `cargo test -p iroha_fhe --test bgv_cost_model_vectors` recomputes with
the Rust cost model, noise rules and harness. The Rust test also checks the
128-bit floor, the measured and review identities and their individual joint
screens against this generated view. A change of a rule, a formula, a
frame, a candidate or a class limit fails one of the two. The proof-work
projections, the affine-map proposal and the core-SVP sanity numbers are
computed by the script alone.

TODO: review the screened proposals against current MATZOV estimates and finish
the missing attack and construction-specific analyses. Derive and measure the physical noise and work of the normalizing lowering
under one fixed public schedule for each class profile padded to the class
maximum (C.3 with R.3, R.7 and R.9);
complete circuit privacy, key provenance and qualification of the
[affine client proof](ram_lfe_execution_proof.md#private-affine-input) (R.11)
and [single-key opening](ram_lfe_execution_proof.md#experimental-affine-identifier-derivation)
(R.8). Finish the threshold protocol (C.4) and a genuine refresh (C.8).
Bind the execution relation (milestone 7) and measure the final
profile (milestone 8). The genuine relation replaces
the production refusal in the change that delivers it, as milestone 8 states.
The current arithmetic, unused Poseidon candidates and this plan do not
complete ZK03 or establish a secure encrypted product.
