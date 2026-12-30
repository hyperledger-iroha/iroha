# Selected source and the setup experiment

## Built-in mathematical contract

The compiled profile now selects its mathematical ABI in
`iroha_plonk/src/contract.rs` and checks the exact profile, role and original
artifact identities in `keys/keygen/builtin.rs`. The setup source inventory
covers that contract. The former Cargo build script was removed.
`build_support/source_identity.rs` supplies the independent source-census
tests. The setup experiment exercises its own explicit inputs and records the
generated registry as observed data. Contract and source admission on native
targets require their own tests.

The descriptor grammar adds a direct instance-cell expression. Its public
column and row must fall within the declared instance matrix. The retained
setup cases use the prior expression subset. The pinned generator, verifying
key and parameter originals, reference verifier and proof goldens continue to
define the byte-level checks for those cases.

## Selected norm-product and total-role reconciliation (2026-10-24)

The maintained small sampler now uses the current reference's named total
challenge maps, norm-product equations and full-group final unabsorbed G.
The exact32 package and49 dependency roles include the retired-constructor migration. Twenty-six prior
pins differed; their exact historical Git preimages were recovered and compared
before proposing a refresh. The table states each reviewed semantic boundary.
SHA256 values in `source_manifest.json` are consistency observations of those
selected bodies, not compiled-artifact or current-catalog authority.

The 49 dependencies are consistency roles, not a transitive native-source
closure. New delegated `keys/masking`, `pcs/ipa/verification_memo` and
`claim::VerifiedOpening` owners and native x/x3 call sites are not all in this
inventory. Their complete admission, memo and caller behavior needs separate
review and native evidence; no result here is substituted for those checks.

| Input | Reconciliation and limit |
|---|---|
| `formal/kagemusha_setup/CURRENT_SOURCE.md` | Historical-scope notice only; superseded locally by explicit selected-source review below, prior review retained as historical. |
| `formal/kagemusha_setup/README.md` | Historical-scope notice only; propose current local controls with explicit exclusions and retain prior evidence. |
| `crates/iroha_pasta/src/field/mod.rs` | Inlining annotations and macro metadata only; source arithmetic/constants parsed by auxiliary model remain unchanged. |
| `crates/iroha_plonk/build_support/source_identity.rs` | Native-input census now classifies package roots, declared external inputs and literal references; omits unrelated client/prose inputs and handles real deletions conservatively. Reviewed again for the 12 December 2026 body: each source root is read once per inventory and its kind is still checked every time, the generated Swift link must exist, be a link and have its exact spelling, and `regular_file` checks the whole path of every regular file. This Python package does not execute the census or establish compiler closure. |
| `crates/iroha_plonk/src/cs/descriptor.rs` | Norm-product descriptor degree 4..14 and permutation chunk floor((d-2)/2). Proposed lookup toy changes degree 4 to 6, quotient pieces 3 to 5; chunk remains 2. |
| `crates/iroha_plonk/src/cs/descriptor_v2.rs` | Lookup degree requires norm-product 2+2*input_degree+2*table_degree, minimum 6. Same proposed toy migration. |
| `crates/iroha_plonk/src/cs/selector_compression.rs` | Packed overlap checks use exact AND in 64-bit chunks; selector budget min(degree,max(7,maxsimple)) agrees with current reference. Toy uses no compressed selector; no native synthesis claim. |
| `crates/iroha_plonk/src/keys/keygen.rs` | Masked admission flag threaded into checked source reconstruction before fixed/sigma commitments. Toy chosen authority remains outside compiled admission; M is not discharged by these controls. |
| `crates/iroha_plonk/src/keys/keygen/builtin.rs` | Reuse already checked exact VK hash for opaque compiled seals; counters and metadata. This package does not mint compiled authority. |
| `crates/iroha_plonk/src/keys/keygen/rebuild.rs` | Split source profile validation from reconstruction; source fingerprint/shape/commitment binding retained. No native source synthesis executed by Python. |
| `crates/iroha_plonk/src/keys/mod.rs` | Immutable Arc-backed binding/digest and framed equality, counters, masking API exports. Scope excludes installed artifact admission. |
| `crates/iroha_plonk/src/keys/pk.rs` | L0 and Llast coefficients are now closed-form inverse-DFT rows; active polynomial IFFT retained. Same public polynomial semantics; native allocation/performance unclaimed. |
| `crates/iroha_plonk/src/keys/pk/artifact.rs` | Strict masked PK/VK imports expose MaskingError without permissive fallback; toy tables are chosen diagnostic originals, not current M admission. |
| `crates/iroha_plonk/src/keys/vk.rs` | Removes test vendored transcript-representation override; model uses native canonical descriptor/key repr. |
| `crates/iroha_plonk/src/pcs/ipa/bundled.rs` | Equivalent map_or_else for embedded-parameter choice; diagnostic chosen parameters still use explicit private authority. |
| `crates/iroha_plonk/src/pcs/ipa/generator_prefix.rs` | Test borrow Clippy cleanup only; generator sum order unchanged. |
| `crates/iroha_plonk/src/pcs/ipa/mod.rs` | Immutable parameter digest memo, complete-verification memo owner, exact four-lane Horner. Integer-field evaluation and parameter identity unchanged. No cache-timing or hardware refinement claim. |
| `crates/iroha_plonk/src/pcs/ipa/prover.rs` | Xi and u use nonzero role maps; final G full-group. FoldedEvaluation replaces materialized evaluation vector with exact factor*x^i recurrence. Proposed model maps roles and permits G identity; cancellation/physical behavior separate. |
| `crates/iroha_plonk/src/pcs/ipa/verifier.rs` | Nonzero Xi/u, full-group final G and complete-verification memo, with exact terminal generator/equation checks. Current Python reference keeps full decision without native memo execution. |
| `crates/iroha_plonk/src/transcript/pipa_r.rs` | Raw conversion retained; named maps nz,5*nz^2,25*nz^4 introduce no extra squeeze or absorption. Proposal applies maps at exact role cut, retains raw tape, tests raw zero and unchanged roles. |
| `fixtures/native_prover/reference_v1.json` | All 10 parameter entries are unchanged; the fixture format and 46 descriptor/proof captures changed to the native total/norm layout, and obsolete oracle_repr was removed. This package reads only parameters, not captured proofs or provenance as authority. |
| `fixtures/native_prover/reference_verifier/curve.py` | Adds full-group decode_generator; ordinary decode remains finite-only. Proposed G identity and absorbed-point rejection controls cover distinct boundaries. |
| `fixtures/native_prover/reference_verifier/descriptor.py` | Degree and chunk/lookup constraints match native norm geometry; toys updated to degree6/pieces5. |
| `fixtures/native_prover/reference_verifier/parameters.py` | Full generator decision decodes G with identity allowed, still checks exact round-derived group element. |
| `fixtures/native_prover/reference_verifier/transcript.py` | Canonical role maps, finite absorbed point and unabsorbed full-group G; removes retired oracle repr override. Reference files copied unchanged in controls. |
| `fixtures/native_prover/reference_verifier/verify.py` | Norm factors and final product z=1, selected role maps, new selector budget and full-group suffix; simulator delegates exact constraint equations and preserves complete verifier. New total-role and identity controls supplement all retained mutations. |

The fourteen ordinary k6 proofs keep the prior relations, seeds, setup bytes,
request/replay controls and full verifier mutations. Degree6/five quotient
pieces replace degree4/three pieces because the selected norm lookup requires
it. This adds64 proof bytes and two scalar samples. Six further adapted proofs
(two existing zero-grouping, two mapped-role zeros and two identity-G) are
explicitly non-RP57 controls. Mapped challenges are not claimed uniform: raw
zero increases the x=5 and x3=25 fibers to three and five, respectively. The
separate setup inverse-pair result is unaffected. All old receipts and diagnostic goldens remain
historical evidence; they are not reclassified as current passes.

These controls do not establish the C12 operation-wide masking/rank condition,
coherent recursive re-key, compiled source closure, native witness-valid cuts,
wallet-history composition or physical refinement. The conditional theorem in
the canonical soundness memo remains subject to its stated assumptions. Native
Load's accepted BLS-before-Advance trust split is unaffected.

## Native dependency API migration consistency review (2026-10-24)

Eleven selected native bodies changed during the ff0.14/group0.14,
rand_core0.10 and BLAKE2/digest API migration. Exact prior bodies and one
reviewed current snapshot were compared; only their consistency pins are
updated here. The local small-model equations, parameter originals and proof
goldens do not change. This inventory remains49 selected roles, not a
transitive native-source or external-dependency closure.

| Selected owner | Reviewed change and model boundary |
|---|---|
| `crates/iroha_pasta/src/curve/hash_to_curve.rs` | Documentation version reference only (pasta_curves0.5.2 to0.6.1). Complete function bodies and constants are byte-identical. SWU/isogeny/XMD source map unchanged; no new claim of external crate byte parity. |
| `crates/iroha_pasta/src/field/mod.rs` | Field now implements try_random(&mut TryRng)->Result. On eight successful try_next_u64 calls, the same ordered limbs feed unchanged from_u512. An error propagates immediately after the consumed prefix; this is a new observable failure branch. The Python model does not call native field randomness and uses its own explicitly bounded entropy/refusal law. Successful fixed-word arithmetic is preserved; native entropy provider, error, hedge, retry and stream parity remain separate obligations. |
| `crates/iroha_pasta/src/params.rs` | Imports CurveAffine for affine methods and qualifies first_identity with group::prime::PrimeCurveAffine. The deriving, index order, first-identity refusal, IFFT, point encoding and parameter-byte bodies do not change. group0.14 PrimeCurveAffine is a blanket marker over CurveAffine when Curve:PrimeCurve. Local sealed PastaAffine retains that bound. Captured local CurveAffine method bodies equal the previous PrimeCurveAffine bodies; marker movement is not a weakened subgroup check. |
| `crates/iroha_plonk/src/cs/descriptor.rs` | BLAKE2 import moves digest::core_api to digest::block_api. Descriptor wire fields, domain/degree/chunk checks, personalization, scalar reduction and streaming call bodies are identical. Captured digest0.11 Buffer aliases its BlockBuffer; blake2.11 Blake2bVarCore implements the imported block traits with the sequential parameter block, lazy buffering and final count. This resolves method ownership; it is not a native hash KAT or complete dependency compatibility certification. |
| `crates/iroha_plonk/src/cs/selector_compression.rs` | Only cfg(test) RNG/seed imports change to rand_core Rng/SeedableRng. Production overlap/grouping/budget equations and selector serialization are unchanged. |
| `crates/iroha_plonk/src/keys/pk.rs` | Only cfg(test) SeedableRng import changes. Public polynomial tables, masks, key equations and proof-domain construction are unchanged. |
| `crates/iroha_plonk/src/pcs/ipa/commit.rs` | Production affine-method import becomes CurveAffine; tests move seed trait and two explicit high/low u64 calls to rand_core Rng. Local affine method ownership was checked as for params. Production commitment/MSM terms, order, blind addition and cancellation decisions are unchanged; versioned RNG streams/native execution are unqualified. |
| `crates/iroha_plonk/src/pcs/ipa/generator_prefix.rs` | Only affine-method import changes to CurveAffine. Ordered monomial-prefix sum and to_curve/to_affine call bodies are unchanged; the captured local to_curve implementation is identical to its prior prime-affine body. |
| `crates/iroha_plonk/src/pcs/ipa/prover.rs` | Affine import and three generic RNG bounds become CurveAffine and Rng+CryptoRng; test seed trait changes. Proof bodies and random-call locations remain identical. ff0.14 Field::random delegates to try_random only for Rng:TryRng<Error=Infallible>. Captured proof APIs retain an infallible RNG bound. This justifies fixed-successful-word algebra/order, not native provider/hedge behavior, seeded stream equality, timing or allocation. |
| `crates/iroha_plonk/src/pcs/ipa/public_column_cache/blocks.rs` | Only affine-method import changes to CurveAffine. Cache framing, public ordered partial MSMs, final W addition and cancellation/publication rules are unchanged; point method ownership checked locally. |
| `crates/iroha_plonk/src/pcs/ipa/verifier.rs` | Only cfg(test) affine and seed-trait imports change. Production final generator decision, scalar/group equations, total challenge roles and complete verifier behavior are byte-identical at this body boundary. |

The method-owner check follows the captured group0.14 definitions:
`PrimeCurveAffine` is a marker over `CurveAffine`, blanket-implemented when
its curve implements `PrimeCurve`; the sealed Pasta affine bound retains that
marker. Its identity, generator and affine-to-projective bodies moved to
`CurveAffine` unchanged. The local curve random-point routine separately gains
fallible field/sign draws, so no blanket native-runtime equivalence is inferred.
For BLAKE2, the unchanged descriptor wrapper still selects the same sequential
personalized core and lazy buffer; the imported block traits belong to the
captured blake2/digest dependency implementations. Native KATs and dependency
integration must validate the rebuilt candidate separately.

The new field failure branch is material: `try_random` stops on the first
failed limb draw, consumes that prefix and returns the source error. Only its
successful eight-word reduction is identical. The retained IPA entry points
use `Rng + CryptoRng`; ff0.14 derives infallible `Field::random` from
`TryRng<Error=Infallible>`. The Python setup and proof model instead uses its own
explicit entropy source and finite terminal refusals. It neither implements
nor qualifies native entropy adapters, hedging, retry behavior or cross-version
ChaCha streams. Do not refresh proof goldens or claim native random-tape parity
from this source review.

The domain fields, norm degree/chunk constraints, selector equations,
transcript/challenge roles, final full-group generator rule, all reference
verifier modules, ten reference parameter entries and four embedded parameter
originals are unchanged in this snapshot. Prime/modulus/SWU constants parsed
by the model are unchanged. A separate source review updates the standalone
`formal/kagemusha_pasta/check.py` consistency manifest: its old field body was
recovered exactly at `6df11a47f7bc51ace2384696196b8507faf192c2`. Its intervening
changes are inlining metadata plus the fallible RNG boundary described above;
the hash-to-curve delta is a version-label comment. All sixteen certificate
control methods and arithmetic sources are unchanged. The setup manifest pins
that refreshed nested manifest, and the setup runner still uses the same
prime/auxiliary helpers directly. Fresh standalone certificate/control and
complete setup runs with unchanged final inputs are required after application.
No execution result is inferred from this review; native catalog, mask admission,
compiler closure, runtime behavior and C12 remain separate gates.

## Historical compact-source review

The review below records the prior compact-source migration. Its statements
that proofs or source bodies were unchanged are relative to that migration;
the selected norm/role changes and new diagnostic expectations are above.

The source refresh reviewed eight previously pinned bodies against their exact
Git preimages. It changes the package's source-consistency boundary, not the
authority of its private parameter experiment. Embedded parameters remain pinned
inputs. Generated registry bytes are recorded only as unqualified DATA in each
control run's before/after receipt, outside the maintained source manifest.
Pinning those bytes would feed their embedded source identity back into itself
through the manifest. These Python controls do not
authenticate a deployed registry, re-run its producer, or qualify a native build.

| Native owner | Old body commit | Reviewed change and remaining premise |
|---|---|---|
| `keys/keygen.rs` | `bdcc2668b8ff2128a6bb8a7a656cc6d0980ced83` | Dense original tables are replaced by witnessless source reconstruction. Both full and metadata import check source shape, quotient-domain validity, copy digest, every selector, source fingerprint and every fixed/sigma commitment before returning authority. Metadata admission omits proving-only buffers. |
| `keys/keygen/rebuild.rs` | `bdcc2668b8ff2128a6bb8a7a656cc6d0980ced83` | Admitted-source and closed compiled-member constructors mint separate opaque seals. Reconstruction still re-synthesizes the exact supplied circuit and checks its descriptor, selectors and source fingerprint before constructing buffers. A compiled-member seal is an additional authority, not a mathematical consequence of the fingerprint. |
| `keys/mod.rs` | `bdcc2668b8ff2128a6bb8a7a656cc6d0980ced83` | Exports the closed compiled-profile API. V2 binding retains the exact frame already canonically decoded and validated, mirroring V1, and hashes that checked frame without a second validate/encode pass. Generated identities, build closure, exact originals and installation require separate qualification. |
| `keys/pk/artifact.rs` | `cafedcdd35dd4d1b8727e33c1899341b3d2fac41` | Sole production original is `PIPACPK1`, containing descriptor digest, exact VK, copy digest and source fingerprint. Canonical extent precedes decoding. A source-fingerprint read returns DATA, never source authority. There is no production dense-format fallback. |
| `keys/source_fingerprint.rs` | `42fa760a41d7f17343dba0ded68e9c54ad338344` | Packed/expanded selectors hash the same low-bit-first rows. Ordinary and fused column hashing feed identical scalar bytes in fixed-then-sigma order. The additional column hashes bind the same borrowed native scalars; they cannot accept an expected VK point. |
| `keys/vk.rs` | `3dedf6f781ed8a65adb585534a1551729fd0c160` | Immutable encoded VK and commitments are shared; selectors borrow canonical bitmaps. The new packed reader preserves exact extent/padding, selector ordering and compression planning. Packed overlap is the OR of bitwise ANDs of equally sized canonical rows, equal to expanded row overlap. |
| `pcs/ipa/commit.rs` | `f963aa270de13d1a7491ca0b963660c5e0fd6ea8` | Only test observation of partial MSM calls changed; production commitment arithmetic is identical. |
| `pcs/ipa/mod.rs` | `6df11a47f7bc51ace2384696196b8507faf192c2` | Parameter owners now retain bounded public-column and generator-prefix memos and dispatch exact embedded representations. Parameter identity excludes memo state; trusted decoding and the coefficient recurrence are unchanged. |

The inventory includes the new delegated implementation owners: packed selector
views and descriptor planning, public-column/block and generator-prefix memos,
embedded parameter loading and its four originals, compact admission, the closed
registry's admission and build-time source-identity owners. Missing roles or changed
bodies refuse before the formal subjects are imported. This is the complete
delegated scope of this review, not the entire transitive native binary or its
external dependencies. Ordinary native field/group arithmetic remains a premise.

Public-column memo entries are computed over exact native scalar slices and the
immutable parameter owner. A whole-column miss sums unblinded contiguous partial
MSMs in row order, then adds `W` exactly once. Empty/all-zero blocks contribute
identity; cancellation cannot publish a partial full-column result. Equality to
the unmemoized commitment additionally assumes collision resistance of the
framed column/block digests. The generator-prefix memo performs the original
ordered monomial-generator sum exactly and requires no digest equality argument.

The unusable historical A1 constructor and Eq16 resource switch are removed.
Exact descriptor bytes remain rejection DATA; shared file custody and existing
setup/request owners retain the substantive controls. The unusable Pallas Omega
constructor branch and its resource override are also removed: its exact retained
degree9/chunk7 descriptor fails the current chunk3 rule. Rebinding is restricted
to the exercised k<=6 relations and copies every reference module verbatim.
None of the fourteen ordinary k6
proofs is a current compact-catalogue or native-wallet proof.

## Public-source sufficiency lemma for compact originals

Fix a decoded descriptor `D`, one parameter family, the exact native finalized
fixed/sigma tables `F,S`, selector activations and copy digest. Native source
synthesis and the descriptor's structural validity are premises. The current
original transports only

`PIPACPK1 || digest(D) || LE32(len(VK)) || VK || copy_digest || source_digest`.

The source digest hashes the length-prefixed canonical descriptor, copy digest,
fixed/sigma column counts, domain size, length-prefixed packed selector rows and
all canonical fixed-then-sigma scalars. Full or metadata strict import recreates
that stream from native synthesis and checks each commitment
`C_j = sum_i table[j][i] * G_lagrange[i] + W`.

Conditional on those **same** public tables, changing their transport from dense
bytes to native reconstruction changes no polynomial supplied to the known-log
simulator. Lagrange interpolation is uniquely determined by the ordered domain
values. Consequently every fixed/sigma rotated query, public-only opening value,
proof byte and transcript/arithmetic outcome is unchanged for identical
descriptor, key, parameters, instances and coins. The returned original-digest
metadata changes with the transport, and the request owner deliberately keys
retry identity by the exact original bytes. This lemma does not identify those
different request records or permit replacing an already retained original.
This is a deterministic sufficiency lemma; it
needs no new entropy or transcript assumption. It does not derive public tables
from commitments, a fingerprint, or knowledge of the generator logs.

`compact_source.py` instantiates the algebraic part of this lemma only for k≤6.
It requires explicit canonical public rows, reproduces the exact current source
hash frame, checks compact framing and every independent reference commitment,
and returns the existing `PublicSetup` polynomial view. It has no implicit source
lookup, dense fallback or production admission API. Seven controls cover six
small cases across both curves, identical off-domain/on-domain query values,
independent fingerprint framing, selector packing, canonical-source mutations,
rehashed foreign VKs and rejection of a self-consistent changed fingerprint whose
rows disagree with the VK. The existing fourteen proof cases remain unchanged.

## Remaining current construction gap

The input to the lemma must come from the **current selected relation**. An outer
rebind of a historical key preserves its old embedded recursive keys and curve
points; current compact metadata cannot reconstruct the new relation's tables.
In a chosen setup experiment, re-keying an inner verifier changes the constants
that must be passed into its consuming circuit before source synthesis. No table
hash or opaque source seal supplies that synthesis or proves recursive coherence.

The next constructive lemma is a dependency-ordered re-keying step: given an
already coherent chosen parameter family and strictly checked child descriptors,
keys and source tables, synthesize one parent with those exact child constants,
derive its own source tables and commitments, and show its hard-verifier witness
accepts the child's unchanged complete proof and binds its exact deferred
generator obligation. Native full acceptance must separately decide that obligation.
Applying that step to the actual acyclic catalogue must precede any current k16
privacy experiment. No historical table adapter or compiled registry grant can
replace it. The fixed-RP57 joint transcript law, failure/operational bounds,
erased-endpoint comparison for different histories and all-operation continuation
remain separate C12 premises after that construction.
