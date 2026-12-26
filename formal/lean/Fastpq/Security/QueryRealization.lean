import Fastpq.Security.PurifiedQuery

/-! Appendix C.3. Physical realization of the compressed XOR query.
Build the normalized Walsh transform over the entire response register,
then conjugate the addressed cell and the response jointly. The identity
holds for an arbitrary matrix of amplitudes, including entanglement with
the remaining registers. Projecting a record one cell at a time computes
exactly the tensor functional used for the acceptance bound.

The Rust anchors specify the oracle labels, response sizes and recorded
calls. The quantum operations describe the ideal-oracle experiment. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.QueryRealization
open Std Lean.Grind Hybrid Oracle Quantum CompressedRecord Purified
attribute [local instance] Semiring.natCast
noncomputable section

open Workspace
variable {R I : Type} [CommRing R] {o : Alphabet}

theorem scalar (h : R) (root : 2 * h^2 = 1) (n : Nat) :
    ((2^n : Nat) : R) * (h^n)^2 = 1 := by
  induction n with
  | zero =>
    simp only [Semiring.pow_zero,Semiring.natCast_one]
    grind only
  | succ n ih =>
    rw [Nat.pow_succ,Semiring.natCast_mul,Semiring.pow_succ h n]
    rw [show ((2:Nat):R) = 2 by simp only [← Semiring.ofNat_eq_natCast]]
    calc
      _ = (((2^n : Nat):R)*(h^n)^2) * (2*h^2) := by grind only
      _ = 1 := by rw [ih,root,Semiring.one_mul]

/-- Every per-address uniform amplitude is fixed by a single normalization
constant and the width of its response register. -/
def device (h : R) (root : 2*h^2 = 1) (bits : Address → Nat)
    (alphabet : ∀ a, o.values a = List.range (2^(bits a))) : Device R o where
  bits := bits
  range := alphabet
  half := h
  half_sq := root
  uniform a := h^(bits a)
  uniform_sq a := by rw [alphabet,List.length_range]; exact scalar h root _

/-- Conjugating the initially uniform independent table starts every cell
at the empty label. The reverse direction follows from involutivity. -/
def vacant (R : Type) [CommRing R] : Label → R
  | none => 1
  | some _ => 0

def uniform (c : Device R o) (a : Address) : Label → R
  | none => 0
  | some _ => c.uniform a

theorem unpack (c : Device R o) (a : Address) :
    reflect (CompressedCell.basis o a) (c.axis a) (vacant R) = uniform c a := by
  have zero (xs : List Nat) : dot (xs.map some) (c.axis a) (vacant R) = 0 := by
    induction xs with
    | nil => rfl
    | cons y ys ih =>
      simp only [dot,List.map_cons,total,vacant,Semiring.mul_zero,AddCommMonoid.zero_add] at *
      exact ih
  have inner : dot (CompressedCell.basis o a) (c.axis a) (vacant R) = c.half := by
    change c.half * 1 + dot ((o.values a).map some) (c.axis a) (vacant R) = _
    rw [zero,Semiring.mul_one,AddCommMonoid.add_zero]
  funext i
  simp only [reflect,inner]
  have half := c.half_sq
  have hu := congrArg (fun r => r * c.uniform a) half
  cases i <;> simp only [uniform,vacant,Device.axis] <;> grind only

theorem involution {xs : List I} {v : I → R} (unit : mass xs v = 1) (u : I → R) :
    reflect xs v (reflect xs v u) = u := by
  have h : (fun i => v i * reflect xs v u i) =
      fun i => v i * u i + (-(2*dot xs v u)) * (v i)^2 := by
    funext i
    unfold reflect
    grind only
  have inner : dot xs v (reflect xs v u) = -dot xs v u := by
    unfold dot at *
    rw [h,total_add,total_mul]
    unfold mass at unit
    rw [unit]
    grind only
  funext i
  rw [reflect,inner,reflect]
  grind only

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem pack_empty (c : Device R o) (a : Address) :
    reflect (CompressedCell.basis o a) (c.axis a) (uniform c a) = vacant R := by
  rw [← unpack, involution (CompressedCell.unit (c.axisWeights a))]

/-- Dot product of n-bit words over GF(2). We allow any natural number
as an index and ignore its higher bits. -/
def parity : Nat → Nat → Nat → Bool
  | 0, _, _ => false
  | n+1, k, x => parity n k x ^^ (k.testBit n && x.testBit n)

theorem symmetric (n k x : Nat) : parity n k x = parity n x k := by
  induction n with
  | zero => rfl
  | succ n ih => rw [parity,parity,ih,Bool.and_comm]

theorem linear (n k x y : Nat) :
    parity n k (x ^^^ y) = (parity n k x ^^ parity n k y) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [parity,Nat.testBit_xor,ih,Bool.and_xor_distrib_left]
    cases parity n k x <;> cases parity n k y <;> cases k.testBit n <;>
      cases x.testBit n <;> cases y.testBit n <;> rfl

theorem at_bit (n k i : Nat) :
    parity n k (2^i) = if i < n then k.testBit i else false := by
  induction n with
  | zero => simp [parity]
  | succ n ih =>
    rw [parity,ih,Nat.testBit_two_pow]
    by_cases h : i = n
    · subst i
      simp
    · by_cases lt : i < n
      · simp [h,lt,show i < n + 1 by omega]
      · simp [h,lt,show ¬i < n + 1 by omega]

/-- Cancellation by translation with a differing bit, or the full
length when the response characters coincide. -/
theorem character_sum {n k : Nat} (lt : k < 2^n) :
    XorQuery.walsh n (parity n k) (fun _ => (1:R)) = if k = 0 then (↑(2^n : Nat)) else 0 := by
  by_cases hk : k = 0
  · subst k
    have zero (x : Nat) : parity n 0 x = false := by
      clear lt
      induction n with
      | zero => rfl
      | succ n ih => simp [parity,ih]
    simp only [XorQuery.walsh,zero,Bool.false_eq_true,if_false,constant,List.length_range,
      Semiring.mul_one,if_true]
  · obtain ⟨i,hi⟩ := Nat.exists_testBit_of_ne_zero hk
    have bit : i < n := by
      apply Nat.lt_of_not_ge
      intro h
      have := Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le lt (Nat.pow_le_pow_right (by decide) h))
      rw [hi] at this
      contradiction
    have pair := XorQuery.xor_sign (Nat.pow_lt_pow_of_lt (by decide : 1 < 2) bit)
      _ (linear n k) (fun _ => (1:R))
    rw [at_bit,if_pos bit,hi,if_pos rfl] at pair
    rw [if_neg hk]
    grind

def coeff (h : R) (n k x : Nat) : R := if parity n k x then -(h^n) else h^n
def hadamard (h : R) (n : Nat) (v : Nat → R) (k : Nat) : R :=
  dot (List.range (2^n)) (coeff h n k) v

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem coefficient (h : R) (n : Nat) (v : Nat → R) (k : Nat) :
    hadamard h n v k = h^n * XorQuery.walsh n (parity n k) v := by
  rw [hadamard,dot,XorQuery.walsh,← total_mul]
  congr 1
  funext i
  unfold coeff
  split <;> grind only

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem xor_sign (h : R) {n y : Nat} (hy : y < 2^n) (v : Nat → R) (k : Nat) :
    hadamard h n (fun i => v (i ^^^ y)) k =
      if parity n k y then -hadamard h n v k else hadamard h n v k := by
  rw [coefficient,XorQuery.xor_sign hy _ (linear n k),coefficient]
  split <;> grind only

theorem orthogonal (h : R) (root : 2*h^2=1) {n k j : Nat} (hk : k < 2^n) (hj : j < 2^n) :
    dot (List.range (2^n)) (coeff h n k) (coeff h n j) = if k = j then 1 else 0 := by
  have prod : (fun x => coeff h n k x * coeff h n j x) =
      fun x => (h^n)^2 * (if parity n (k ^^^ j) x then -(1:R) else 1) := by
    funext x
    rw [symmetric n (k ^^^ j),linear,symmetric n x k,symmetric n x j]
    unfold coeff
    cases parity n k x <;> cases parity n j x <;> simp <;> grind only
  rw [dot,prod,total_mul]
  have sum := character_sum (R := R) (Nat.xor_lt_two_pow hk hj)
  unfold XorQuery.walsh at sum
  rw [sum]
  by_cases eq : k = j
  · subst j
    rw [Nat.xor_self,if_pos rfl,if_pos rfl]
    have := scalar h root n
    grind only
  · have ne : k ^^^ j ≠ 0 := by
      intro bad
      have aux := congrArg (· ^^^ j) bad
      dsimp only at aux
      rw [Nat.xor_assoc,Nat.xor_self,Nat.xor_zero,Nat.zero_xor] at aux
      exact eq aux
    rw [if_neg ne,if_neg eq,Semiring.mul_zero]

/-- Orthonormal columns for the full binary response space. -/
theorem transform (h : R) (root : 2*h^2=1) (n : Nat) :
    Columns (List.range (2^n)) (List.range (2^n)) (coeff h n) := by
  have sym (i k : Nat) : coeff h n i k = coeff h n k i := by
    unfold coeff
    rw [symmetric]
  refine ⟨List.nodup_range,?_,?_⟩
  · intro i hi
    have e := orthogonal h root (List.mem_range.mp hi) (List.mem_range.mp hi)
    rw [if_pos rfl] at e
    exact (sum_equal _ (fun j _ => by rw [sym j i])).trans e
  · intro i hi k hk ne
    have e := orthogonal h root (List.mem_range.mp hi) (List.mem_range.mp hk)
    rw [if_neg (Ne.symm ne)] at e
    exact (sum_equal _ (fun j _ => by rw [sym j i,sym j k])).trans e

theorem transform_norm (h : R) (root : 2*h^2=1) (n : Nat) (w : Nat → R) :
    mass (List.range (2^n)) (hadamard h n w) = mass (List.range (2^n)) w :=
  (transform h root n).norm w

theorem transform_inverse (h : R) (root : 2*h^2=1) {n : Nat} (w : Nat → R) {i : Nat}
    (hi : i < 2^n) : hadamard h n (hadamard h n w) i = w i := by
  have e := (transform h root n).leftInverse w i (List.mem_range.mpr hi)
  have sym : transpose (coeff h n) = coeff h n := by
    funext x y
    unfold transpose coeff
    rw [symmetric]
  rw [sym] at e
  exact e

/-- A pure joint cell and response state at fixed other coordinates. The
unitary on the response is applied before the cell reflection. -/
def encode (c : Device R o) (a : Address) (v : Label → Nat → R) (k : Nat) : Label → R :=
  reflect (CompressedCell.basis o a) (c.axis a)
    (fun i => hadamard c.half (c.bits a) (v i) k)

def decode (c : Device R o) (a : Address) (u : Nat → Label → R) (i : Label) : Nat → R :=
  hadamard c.half (c.bits a) (fun k =>
    reflect (CompressedCell.basis o a) (c.axis a) (u k) i)

theorem joint_norm (c : Device R o) (a : Address) (v : Label → Nat → R) :
    total (List.range (2^c.bits a)) (fun k => mass (CompressedCell.basis o a) (encode c a v k)) =
      total (CompressedCell.basis o a) (fun i => mass (List.range (2^c.bits a)) (v i)) := by
  simp only [encode,isometry (CompressedCell.unit (c.axisWeights a))]
  simp only [mass]
  rw [swap]
  exact sum_equal _ (fun i _ => transform_norm c.half c.half_sq _ (v i))

theorem inverse (c : Device R o) (a : Address) (v : Label → Nat → R)
    (i : Label) {x : Nat} (hx : x < 2^c.bits a) :
    decode c a (encode c a v) i x = v i x := by
  simp only [decode,encode,involution (CompressedCell.unit (c.axisWeights a))]
  exact transform_inverse c.half c.half_sq _ hx

/-- At a workspace label, the oracle sees only its address and the
response character selected by the binary basis index. -/
def control (c : Device R o) (address : Nat → Address) (character : Nat → Nat) : Control where
  address := address
  phase w := parity (c.bits (address w)) (character w)
  xor _ := linear _ _

def conjugated (c : Device R o) (a : Address) (k : Nat) (v : Label → R) : Label → R :=
  let j := reflect (CompressedCell.basis o a) (c.axis a)
  j (fun i => if i.any (parity (c.bits a) k) then -j v i else j v i)

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem slice (c : Device R o) (address : Nat → Address) (character : Nat → Nat)
    (b : Slice R o (control c address character)) :
    b.after c = b.vector (conjugated c b.addr (character b.work) b.amp) := rfl

/-- The complete compressed operation, with no input distribution assumed.
At the extra empty state the physical register is unchanged. -/
theorem physical_xor (c : Device R o) (a : Address) (v : Label → Nat → R)
    (i : Label) (hi : i ∈ CompressedCell.basis o a) {x : Nat} (hx : x < 2^c.bits a) :
    decode c a (fun k => conjugated c a k (encode c a v k)) i x =
      v i (x ^^^ i.getD 0) := by
  have eq : (fun k => if i.any (parity (c.bits a) k) then
        -hadamard c.half (c.bits a) (v i) k else hadamard c.half (c.bits a) (v i) k) =
      hadamard c.half (c.bits a) (fun j => v i (j ^^^ i.getD 0)) := by
    funext k
    cases i with
    | none => simp
    | some y =>
      have hy : y < 2^c.bits a := by
        simpa [CompressedCell.basis,c.range] using hi
      exact (xor_sign c.half hy (v (some y)) k).symm
  simp only [decode,conjugated,encode,involution (CompressedCell.unit (c.axisWeights a))]
  rw [eq]
  exact transform_inverse c.half c.half_sq _ hx

/-- Read the physical frequency bits of any XOR character from its values
on the one-bit generators. -/
def frequency (χ : Nat → Bool) : Nat → Nat
  | 0 => 0
  | n+1 => if χ (2^n) then 2^n + frequency χ n else frequency χ n

theorem frequency_lt (χ : Nat → Bool) (n : Nat) : frequency χ n < 2^n := by
  induction n with
  | zero => simp [frequency]
  | succ n ih => rw [frequency,Nat.pow_succ]; split <;> omega

theorem frequency_bit (χ : Nat → Bool) (n i : Nat) (h : i < n) :
    (frequency χ n).testBit i = χ (2^i) := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [frequency]
    by_cases ht : i = n
    · subst i
      have low := Nat.testBit_lt_two_pow (frequency_lt χ n)
      cases χ (2^n) <;> simp [Nat.testBit_two_pow_add_eq,low]
    · have hi : i < n := by omega
      split
      · rw [Nat.testBit_two_pow_add_gt hi,ih hi]
      · exact ih hi

private theorem agree (f g : Nat → Bool)
    (hf : ∀ x y, f (x ^^^ y) = (f x ^^ f y))
    (hg : ∀ x y, g (x ^^^ y) = (g x ^^ g y))
    (n : Nat) (bits : ∀ i < n, f (2^i) = g (2^i)) (y : Nat) (hy : y < 2^n) :
    f y = g y := by
  induction n generalizing y with
  | zero =>
    have : y = 0 := by rw [Nat.pow_zero] at hy; omega
    subst y
    have a := hf 0 0
    have b := hg 0 0
    simp only [Nat.xor_self,Bool.xor_self] at a b
    exact a.trans b.symm
  | succ n ih =>
    have low := ih (fun i hi => bits i (by omega))
    by_cases h : y < 2^n
    · exact low _ h
    have reduced : y ^^^ 2^n < 2^n := by
      apply Nat.lt_pow_two_of_testBit
      intro i hi
      rw [Nat.testBit_xor]
      by_cases eq : i = n
      · subst i
        rw [Nat.testBit_of_two_pow_le_and_two_pow_add_one_gt (Nat.le_of_not_gt h) hy,
          Nat.testBit_two_pow_self]
        rfl
      · have pow : 2^(n+1) ≤ 2^i := Nat.pow_le_pow_right (by decide) (by omega)
        rw [Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le hy pow),
          Nat.testBit_two_pow_of_ne (Ne.symm eq)]
        rfl
    have e := low _ reduced
    rw [hf,hg,bits n (Nat.lt_succ_self _)] at e
    cases g (2^n) <;> simp_all

theorem realize_character (χ : Nat → Bool) (law : ∀ x y, χ (x ^^^ y) = (χ x ^^ χ y))
    (n y : Nat) (hy : y < 2^n) :
    χ y = parity n (frequency χ n) y := by
  apply agree _ _ law (linear _ _) n _ y hy
  intro i hi
  rw [at_bit,if_pos hi,frequency_bit χ n i hi]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
/-- Every control allowed by the circuit, restricted to its actual finite
cell, is a physical Hadamard frequency. Off-alphabet values are irrelevant. -/
theorem realize_slice (c : Device R o) {g : Control} (b : Slice R o g) :
    ∃ k < 2^(c.bits b.addr), b.after c = b.vector (conjugated c b.addr k b.amp) := by
  let k := frequency (g.phase b.work) (c.bits b.addr)
  refine ⟨k,frequency_lt _ _,?_⟩
  let vec := b.reflectCell c b.amp
  let signed := fun i : Label => if i.any (parity (c.bits b.addr) k) then -vec i else vec i
  have eq (i) (hi : i ∈ b.labels) : b.phaseInput c i = signed i := by
    cases i with
    | none => rfl
    | some y =>
      have hy : y < 2^c.bits b.addr := by
        simpa [Slice.labels,CompressedCell.basis,c.range] using hi
      simp only [Slice.phaseInput,signed,vec,Option.any,
        realize_character _ (g.xor b.work) _ y hy,k]
  have dp : dot b.labels (c.axis b.addr) (b.phaseInput c) = dot b.labels (c.axis b.addr) signed :=
    sum_equal b.labels (fun i hi => by rw [eq i hi])
  change b.vector (b.reflectCell c (b.phaseInput c)) = b.vector (b.reflectCell c signed)
  apply List.map_congr_left
  intro i hi
  simp only [Slice.reflectCell,reflect,eq i hi,dp]

/-- Undo the per-cell change of basis and read the required answer.
For an empty record this just reads the input amplitude. -/
def project : List (Factor R o) → (Index → R) → R
  | [], v => v []
  | f::fs, v => reflect (labels f) f.axis
      (fun i => project fs (fun is => v (i::is))) (answer f)

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem tensor_projection (fs : List (Factor R o)) (v : Index → R) :
    project fs v = dot (product fs) (tensor fs) v := by
  induction fs generalizing v with
  | nil =>
    simp only [project,product,dot,total,tensor,Semiring.one_mul,AddCommMonoid.add_zero]
  | cons f fs ih =>
    rw [project,← CompressedRecord.readout,product,dot,dot,flat_total]
    congr 1
    funext i
    rw [ih,map_total,dot,← total_mul]
    congr 1
    funext is
    rw [tensor,Semiring.mul_assoc]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem record_readout (fs : List (Factor R o)) (v : Index → R) (test : Index → Bool) :
    (CompressedRecord.record fs v test).accept = (project fs v)^2 := by
  rw [tensor_projection]
  rfl

/-- Apply all inverse changes of basis to the selected cells, retaining
the amplitudes at every answer tuple including empty labels. -/
def unpackRecord : List (Factor R o) → (Index → R) → Index → R
  | [], v, [] => v []
  | f::fs, v, i::is =>
    reflect (labels f) f.axis (fun j => unpackRecord fs (fun js => v (j::js)) is) i
  | _, _, _ => 0

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem read_selected (fs : List (Factor R o)) (v : Index → R) :
    unpackRecord fs v (selected fs) = project fs v := by
  induction fs generalizing v with
  | nil => rfl
  | cons f fs ih =>
    change unpackRecord (f::fs) v (answer f :: selected fs) = _
    rw [unpackRecord,project]
    simp only [ih]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem product_mass (f : Factor R o) (fs : List (Factor R o)) (v : Index → R) :
    mass (product (f::fs)) v =
      total (labels f) (fun i => mass (product fs) (fun is => v (i::is))) := by
  simp only [mass,product,flat_total,map_total]

/-- The norm includes the whole product, even answer tuples inconsistent
with the classical transcript. -/
theorem record_norm (fs : List (Factor R o)) (v : Index → R) :
    mass (product fs) (unpackRecord fs v) = mass (product fs) v := by
  induction fs generalizing v with
  | nil => rfl
  | cons f fs ih =>
    rw [product_mass,product_mass]
    simp only [mass,unpackRecord]
    rw [swap,swap (labels f) (product fs) (fun i is => (v (i::is))^2)]
    have change (is : Index) :
        mass (labels f) (reflect (labels f) f.axis
          (fun j => unpackRecord fs (fun js => v (j::js)) is)) =
        mass (labels f) (fun j => unpackRecord fs (fun js => v (j::js)) is) :=
      isometry (CompressedCell.unit f.weights) _
    unfold mass at change
    simp only [change]
    rw [swap,swap (product fs) (labels f) (fun is i => (v (i::is))^2)]
    exact sum_equal _ fun i _ => ih _

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem supported (fs : List (Factor R o)) (v : Index → R)
    (only : ∀ i ∈ product fs, i ≠ selected fs → v i = 0) :
    mass (product fs) v = (v (selected fs))^2 := by
  induction fs generalizing v with
  | nil => simp only [product,mass,total,selected,List.map_nil,AddCommMonoid.add_zero]
  | cons f fs ih =>
    have mem (j : Label) (hj : j ∈ labels f) (js : Index) (hjs : js ∈ product fs) :
        j :: js ∈ product (f::fs) :=
      List.mem_flatMap.mpr ⟨_,hj,List.mem_map.mpr ⟨_,hjs,rfl⟩⟩
    rw [product_mass,single (nodup f) _ (member f)]
    · apply ih (fun is => v (answer f :: is))
      intro i hi ne
      exact only _ (mem _ (member f) i hi) (by simp [selected] at *; exact ne)
    · intro j hj ne
      have zero := sum_equal (R := R) (product fs)
        (u := fun is => (v (j::is))^2) (v := fun _ => 0) (by
          intro is hs
          dsimp only
          rw [only _ (mem j hj is hs) (by simp [selected,ne])]
          grind only)
      rw [mass,zero,constant,Semiring.mul_zero]

/-- Whenever the physical table agrees with the retained classical record,
its projected acceptance weight equals the branch's entire input weight. -/
theorem record_weight (fs : List (Factor R o)) (v : Index → R) (test : Index → Bool)
    (consistent : ∀ i ∈ product fs, i ≠ selected fs → unpackRecord fs v i = 0) :
    (CompressedRecord.record fs v test).accept = mass (product fs) v := by
  rw [record_readout,← record_norm fs v,supported fs _ consistent,read_selected]

/-- In the ordinary table basis, copy every cell into an initially zero
response register and retain one classical reply. The preimage response
label under XOR must be zero. Absent labels are orthogonal to this physical
space, which contains only genuine oracle answers. -/
def copy : List (Factor R o) → (Index → R) → Index → R
  | [], v, [] => v []
  | f::fs, v, some y::ys =>
    if y ^^^ f.answer = 0 then copy fs (fun js => v (some y::js)) ys else 0
  | _, _, _ => 0

/-- Compress the actual record amplitudes in the reverse order from the
readout. This is defined before any test of the recorded answers. -/
def packRecord : List (Factor R o) → (Index → R) → Index → R
  | [], v, [] => v []
  | f::fs, v, i::is =>
    packRecord fs (fun js => reflect (labels f) f.axis (fun j => v (j::js)) i) is
  | _, _, _ => 0

theorem unpack_pack (fs : List (Factor R o)) (v : Index → R) :
    ∀ is ∈ product fs, unpackRecord fs (packRecord fs v) is = v is := by
  induction fs generalizing v with
  | nil =>
    intro is hi
    have : is = [] := by simpa [product] using hi
    subst is
    rfl
  | cons f fs ih =>
    intro is hi
    obtain ⟨x,_,hx⟩ := List.mem_flatMap.mp hi
    obtain ⟨xs,hxs,rfl⟩ := List.mem_map.mp hx
    rw [unpackRecord]
    have h : (fun j => unpackRecord fs (fun js => packRecord (f::fs) v (j::js)) xs) =
        reflect (labels f) f.axis (fun j => v (j::xs)) := by
      funext j
      exact ih (fun js => reflect (labels f) f.axis (fun k => v (k::js)) j) xs hxs
    rw [h,labels,involution (CompressedCell.unit f.weights)]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem copied (fs : List (Factor R o)) (v : Index → R) (is : Index) :
    copy fs v is = if is = selected fs then v is else 0 := by
  induction fs generalizing v is with
  | nil => cases is <;> simp [copy,selected]
  | cons f fs ih =>
    cases is with
    | nil => simp [copy,selected]
    | cons i ys =>
      cases i with
      | none => simp [copy,selected,answer]
      | some y =>
        by_cases eq : y = f.answer
        · subst y
          simp [copy,Nat.xor_self,ih,selected,answer]
        · have nz : y ^^^ f.answer ≠ 0 := by
            intro bad
            apply eq
            calc
              y = y ^^^ f.answer ^^^ f.answer := by rw [Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]
              _ = f.answer := by rw [bad,Nat.zero_xor]
          simp [copy,nz,selected,answer,eq]

/-- A classical log obtained by those XOR copies needs no support or
normalization hypothesis. The table amplitudes can be arbitrary. -/
theorem copied_weight (fs : List (Factor R o)) (v : Index → R) (test : Index → Bool) :
    let input := packRecord fs (copy fs v)
    (CompressedRecord.record fs input test).accept = mass (product fs) input ∧
      mass (product fs) input = (v (selected fs))^2 := by
  intro input
  have consistent (i : Index) (hi : i ∈ product fs) (ne : i ≠ selected fs) :
      unpackRecord fs input i = 0 := by
    unfold input
    rw [unpack_pack fs _ i hi,copied,if_neg ne]
  refine ⟨record_weight fs input test consistent,?_⟩
  rw [← record_norm fs input,supported fs _ consistent]
  unfold input
  rw [unpack_pack fs _ _ (selected_mem fs),copied,if_pos rfl]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem reflect_scale (xs : List I) (axis u : I → R) (s : R) (i : I) :
    reflect xs axis (fun j => u j * s) i = reflect xs axis u i * s := by
  have inner : dot xs axis (fun j => u j * s) = dot xs axis u * s := by
    rw [dot,dot,← scaleRight]
    congr 1
    funext j
    rw [Semiring.mul_assoc]
  rw [reflect,inner,reflect]
  grind only

/-- Tensor of independent cell amplitudes at the given addresses. -/
def independent (u : Address → Label → R) : List (Factor R o) → Index → R
  | [], [] => 1
  | f::fs, i::is => u f.address i * independent u fs is
  | _, _ => 0

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem pack_product (fs : List (Factor R o)) (u v : Address → Label → R)
    (maps : ∀ f ∈ fs, reflect (labels f) f.axis (u f.address) = v f.address) (is : Index) :
    packRecord fs (independent u fs) is = independent v fs is := by
  induction fs generalizing u is with
  | nil => cases is <;> rfl
  | cons f fs ih =>
    cases is with
    | nil => rfl
    | cons i is =>
      rw [packRecord,independent]
      have scaled : (fun js => reflect (labels f) f.axis
          (fun j => independent u (f::fs) (j::js)) i) =
          (fun js => v f.address i * independent u fs js) := by
        funext js
        simp only [independent,reflect_scale,maps f (.head _)]
      rw [scaled]
      have linear (rest : List (Factor R o)) (x : Index → R) (s : R) (idx : Index) :
          packRecord rest (fun js => s * x js) idx = s * packRecord rest x idx := by
        induction rest generalizing x idx with
        | nil => cases idx <;> simp only [packRecord,Semiring.mul_zero]
        | cons h tail step =>
          cases idx with
          | nil => simp only [packRecord,Semiring.mul_zero]
          | cons a as =>
            rw [packRecord,packRecord]
            have lin : (fun js => reflect (labels h) h.axis (fun j => s * x (j::js)) a) =
                fun js => s * reflect (labels h) h.axis (fun j => x (j::js)) a := by
              funext js
              simp only [CommSemiring.mul_comm s,reflect_scale]
            rw [lin,step]
      rw [linear,ih u (fun g hg => maps g (.tail _ hg))]

/-- Starting with independent uniform answers at any finite family of
distinct addresses gives exactly the all-empty basis vector. -/
theorem uniform_table (c : Device R o) (fs : List (Factor R o))
    (axis : ∀ f ∈ fs, f.axis = c.axis f.address) (is : Index) :
    packRecord fs (independent (uniform c) fs) is =
       if is = fs.map (fun _ => none) then 1 else 0 := by
  rw [pack_product fs (uniform c) (fun _ => vacant R)
    (fun f hf => by rw [axis f hf,labels,pack_empty])]
  clear axis
  induction fs generalizing is with
  | nil => cases is <;> simp [independent]
  | cons f fs ih =>
    cases is with
    | nil => simp [independent]
    | cons i is =>
      cases i <;> simp [independent,vacant,ih,Semiring.zero_mul,Semiring.one_mul]

end
end Fastpq.Security.QueryRealization
