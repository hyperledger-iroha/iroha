import Fastpq.Security.SimulatorLaw
import Fastpq.Security.Goldilocks

/-! Appendix C.4. Decode the private entropy stream into the producer's
three pads. The first block is in column-major order. Each subsequent
coefficient consumes four consecutive canonical words in basis order.
All three blocks come from a single stream, including skipped rejections. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn with_shape(
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:

namespace Fastpq.Security.ProverCoins
open Lean.Grind QuerySampler FixedView Sampling HybridAbort SimulatorLaw
attribute [local instance] Semiring.natCast
noncomputable section

abbrev Limb := Fin modulus
abbrev Block (n : Nat) := Fin n → Limb

/-- Serialization of a block of canonical coordinates, low index first. -/
def serialize {n : Nat} (v : Block n) := List.ofFn (fun i => (v i).val)

/-- The defaults make indexing total on arbitrary lists. Both are unreachable
on a successful stream, as shown in `stream_roundtrip`. -/
def parse (n : Nat) (xs : List Nat) : Block n := fun i =>
  ⟨(xs[i.val]?.getD 0) % modulus,Nat.mod_lt _ (by decide)⟩

theorem parse_serialize {n : Nat} (v : Block n) : parse n (serialize v) = v := by
  funext i
  apply Fin.ext
  have valid : i.val < (serialize v).length := by rw [serialize,List.length_ofFn]; exact i.isLt
  unfold serialize at valid ⊢
  simp only [parse,List.getElem?_eq_getElem valid,Option.getD_some,List.getElem_ofFn]
  exact Nat.mod_eq_of_lt (v i).isLt

private theorem canonical {n : Nat} {xs : List Nat} :
    xs ∈ tapes (List.range modulus) n ↔ xs.length = n ∧ ∀ a ∈ xs, a < modulus := by
  induction n generalizing xs with
  | zero => cases xs <;> simp [tapes]
  | succ n ih =>
    rw [tapes]
    constructor
    · intro h
      obtain ⟨x,hx,h⟩ := List.mem_flatMap.mp h
      obtain ⟨ys,hy,rfl⟩ := List.mem_map.mp h
      obtain ⟨len,small⟩ := ih.mp hy
      refine ⟨by rw [List.length_cons,len],?_⟩
      intro a ha
      rcases List.mem_cons.mp ha with rfl|mem
      · exact List.mem_range.mp hx
      · exact small a mem
    · rintro ⟨len,small⟩
      cases xs with
      | nil => contradiction
      | cons x xs =>
        exact List.mem_flatMap.mpr ⟨x,List.mem_range.mpr (small x (.head _)),
          List.mem_map.mpr ⟨xs,ih.mpr ⟨Nat.succ.inj len,fun a h => small a (.tail _ h)⟩,rfl⟩⟩

private theorem serialize_mem {n : Nat} (v : Block n) :
    serialize v ∈ tapes (List.range modulus) n := by
  refine canonical.mpr ⟨List.length_ofFn,?_⟩
  intro a ha
  obtain ⟨i,rfl⟩ := List.mem_ofFn.mp ha
  exact (v i).isLt

private theorem serialize_parse {n : Nat} {xs : List Nat}
    (h : xs ∈ tapes (List.range modulus) n) : serialize (parse n xs) = xs := by
  obtain ⟨len,small⟩ := canonical.mp h
  apply List.ext_getElem (List.length_ofFn.trans len.symm)
  intro i _ hi
  simp only [List.getElem_ofFn,parse,List.getElem?_eq_getElem hi,Option.getD_some]
  exact Nat.mod_eq_of_lt (small _ (List.getElem_mem hi))

private theorem sample_valid {a x : Nat} {xs rest : List Nat}
    (ok : sample a xs = some (x,rest)) : x < modulus := by
  induction a generalizing xs with
  | zero => contradiction
  | succ a ih =>
    cases xs with
    | nil => contradiction
    | cons y ys =>
      rw [sample] at ok
      split at ok
      · cases ok; assumption
      · exact ih ok

theorem stream_valid {n : Nat} {raw xs : List Nat} (ok : stream n raw = some xs) :
    xs ∈ tapes (List.range modulus) n := by
  induction n generalizing raw xs with
  | zero => rw [stream] at ok; cases ok; simp [tapes]
  | succ n ih =>
    rw [stream] at ok
    cases hx : sample 5 raw with
    | none => rw [hx] at ok; contradiction
    | some pair =>
      obtain ⟨x,rest⟩ := pair
      cases ht : stream n rest with
      | none => simp [hx,ht] at ok
      | some ys =>
        simp [hx,ht] at ok
        cases ok
        rw [tapes]
        exact List.mem_flatMap.mpr ⟨x,List.mem_range.mpr (sample_valid hx),
          List.mem_map.mpr ⟨ys,ih ht,rfl⟩⟩

theorem stream_roundtrip {n : Nat} {raw xs : List Nat} (ok : stream n raw = some xs) :
    serialize (parse n xs) = xs := serialize_parse (stream_valid ok)

private theorem onto {X Y : Type} {xs : List X} {ys : List Y} (f : X → Y)
    (unique : xs.Nodup) (inj : ∀ x ∈ xs, ∀ y ∈ xs, f x = f y → x = y)
    (card : xs.length = ys.length) (full : ∀ y, y ∈ ys) (y : Y) : ∃ x ∈ xs, f x = y := by
  apply List.mem_map.mp
  have distinct : (xs.map f).Nodup := by
    apply List.pairwise_map.mpr
    apply List.Pairwise.imp_of_mem _ unique
    intro x a hx ha ne eq
    exact ne (inj x hx a ha eq)
  apply Classical.byContradiction
  intro missing
  have h := countInjection (List.nodup_cons.mpr ⟨missing,distinct⟩) (ys := ys) id
    (fun _ _ _ _ eq => eq) (fun a _ => full a)
  rw [List.length_cons,List.length_map,card] at h
  exact Nat.not_succ_le_self _ h

variable {B K : Type} [Field B] [Field K]

def base (x : Limb) : B := (x.val:B)
def quartic (g : K) (xs : Block 4) : K := Tapes.fp4 g (serialize xs)

variable [IsCharP B modulus] [IsCharP K modulus]

private theorem base_inj {x y : Limb} (h : (base x : B) = base y) : x = y :=
  Fin.ext ((IsCharP.natCast_eq_iff_of_lt modulus x.isLt y.isLt).mp h)

private theorem quartic_inj {g : K} (root : g^4 = 7) {x y : Block 4}
    (h : quartic g x = quartic g y) : x = y := by
  have eq := Tapes.fp4_encoding g root _ (serialize_mem x) _ (serialize_mem y) h
  exact (parse_serialize x).symm.trans ((congrArg (parse 4) eq).trans (parse_serialize y))

omit [Field K] [IsCharP K modulus] in
private theorem base_onto (s : FieldSizes B K) (b : B) : ∃ x, base x = b := by
  obtain ⟨i,h,e⟩ := onto (fun i : Nat => (i:B)) List.nodup_range
    (fun _ hi _ hj eq => (IsCharP.natCast_eq_iff_of_lt modulus
      (List.mem_range.mp hi) (List.mem_range.mp hj)).mp eq)
    (by rw [List.length_range,s.baseCount]) s.allBase b
  exact ⟨⟨i,List.mem_range.mp h⟩,e⟩

omit [Field B] [IsCharP B modulus] in
private theorem quartic_onto (s : FieldSizes B K) {g : K} (root : g^4 = 7) (y : K) :
    ∃ xs, quartic g xs = y := by
  obtain ⟨xs,h,e⟩ := onto (Tapes.fp4 g) (Tapes.tapes_distinct List.nodup_range 4)
    (Tapes.fp4_encoding g root) (by rw [Tapes.tapes_length,List.length_range,s.quartic,s.baseCount]; rfl)
    s.allExtension y
  exact ⟨parse 4 xs,by rw [quartic,serialize_parse h,e]⟩

def traceAt (j : Fin 301) (d : Fin 162) : Fin maskCount :=
  ⟨j.val * 162 + d.val,by unfold maskCount; omega⟩

def quotientAt (i : Fin 78) (r : Fin 4) : Fin maskCount :=
  ⟨301*162 + i.val*4 + r.val,by unfold maskCount; omega⟩

def compositionAt (i : Fin 131072) (r : Fin 4) : Fin maskCount :=
  ⟨301*162 + 78*4 + i.val*4 + r.val,by unfold maskCount; omega⟩

/-- The Rust sampling loop writes the trace, quotient and composition arrays
in sequence. Its trace index is precisely the one used by coefficient replay. -/
def unpack (g : K) (v : Block maskCount) : Coins B K :=
  ⟨fun j d => base (v (traceAt j d)),
   fun i => quartic g (fun r => v (quotientAt i r)),
   fun i => quartic g (fun r => v (compositionAt i r))⟩

/-- A proof-only inverse to the loop. Choice is used only for inverting the
field encodings. Neither sampling nor the simulated answers use this inverse. -/
def pack (s : FieldSizes B K) {g : K} (root : g^4 = 7) (c : Coins B K) :
    Block maskCount := fun i =>
  if ht : i.val < 301*162 then
    Classical.choose (base_onto s (c.trace ⟨i.val / 162,by omega⟩ ⟨i.val % 162,by omega⟩))
  else if hq : i.val < 301*162 + 78*4 then
    Classical.choose (quartic_onto s root
      (c.quotient ⟨(i.val - 301*162) / 4,by omega⟩)) ⟨(i.val - 301*162) % 4,by omega⟩
  else
    Classical.choose (quartic_onto s root
      (c.composition ⟨(i.val - (301*162 + 78*4)) / 4,
        by have h := i.isLt; unfold maskCount at h; omega⟩))
          ⟨(i.val - (301*162 + 78*4)) % 4,by omega⟩

theorem unpack_pack (s : FieldSizes B K) {g : K} (root : g^4 = 7) (c : Coins B K) :
    unpack g (pack s root c) = c := by
  have tr (j : Fin 301) (d : Fin 162) :
      pack s root c (traceAt j d) = Classical.choose (base_onto s (c.trace j d)) := by
    simp only [pack,traceAt,dif_pos (show j.val * 162 + d.val < 301*162 by omega)]
    have h : (⟨(j.val*162+d.val)/162,by omega⟩ : Fin 301) = j := Fin.ext (by dsimp; omega)
    have l : (⟨(j.val*162+d.val)%162,by omega⟩ : Fin 162) = d := Fin.ext (by dsimp; omega)
    exact congrArg (fun z => Classical.choose (base_onto s z))
      ((congrArg (fun k => c.trace k _) h).trans (congrArg (c.trace j) l))
  have qt (i : Fin 78) : (fun r => pack s root c (quotientAt i r)) =
      Classical.choose (quartic_onto s root (c.quotient i)) := by
    funext r
    let x := 301*162 + i.val*4 + r.val
    rw [pack,dif_neg (show ¬(quotientAt i r).val < 301*162 by dsimp [quotientAt]; omega),
      dif_pos (show (quotientAt i r).val < 301*162 + 78*4 by dsimp [quotientAt]; omega)]
    have h : (⟨(x-301*162)/4,by unfold x; omega⟩ : Fin 78) = i :=
      Fin.ext (by dsimp [x]; omega)
    have l : (⟨(x-301*162)%4,by omega⟩ : Fin 4) = r := Fin.ext (by dsimp [x]; omega)
    exact congrFun (congrArg (fun k => Classical.choose (quartic_onto s root (c.quotient k))) h)
      _ |>.trans (congrArg (Classical.choose (quartic_onto s root (c.quotient i))) l)
  have cp (i : Fin 131072) : (fun r => pack s root c (compositionAt i r)) =
      Classical.choose (quartic_onto s root (c.composition i)) := by
    funext r
    let x := 301*162 + 78*4 + i.val*4 + r.val
    rw [pack,dif_neg (show ¬(compositionAt i r).val < 301*162 by dsimp [compositionAt]; omega),
      dif_neg (show ¬(compositionAt i r).val < 301*162 + 78*4 by dsimp [compositionAt]; omega)]
    have h : (⟨(x-(301*162 + 78*4))/4,by unfold x; omega⟩ : Fin 131072) = i :=
      Fin.ext (by dsimp [x]; omega)
    have l : (⟨(x-(301*162 + 78*4))%4,by omega⟩ : Fin 4) = r := Fin.ext (by dsimp [x]; omega)
    exact congrFun (congrArg (fun k => Classical.choose (quartic_onto s root (c.composition k))) h)
      _ |>.trans (congrArg (Classical.choose (quartic_onto s root (c.composition i))) l)
  unfold unpack
  conv => rhs; change Coins.mk c.trace c.quotient c.composition
  congr 1
  · funext j d
    rw [tr]
    exact Classical.choose_spec (base_onto s (c.trace j d))
  · funext i
    rw [qt]
    exact Classical.choose_spec (quartic_onto s root (c.quotient i))
  · funext i
    rw [cp]
    exact Classical.choose_spec (quartic_onto s root (c.composition i))

theorem unpack_injective {g : K} (root : g^4 = 7) {v w : Block maskCount}
    (eq : unpack (B := B) g v = unpack g w) : v = w := by
  funext i
  by_cases ht : i.val < 301*162
  · let j : Fin 301 := ⟨i.val/162,by omega⟩
    let d : Fin 162 := ⟨i.val%162,by omega⟩
    have h : traceAt j d = i := Fin.ext (by dsimp [traceAt,j,d]; omega)
    rw [← h]
    exact base_inj (congrArg (fun a => a.trace j d) eq)
  by_cases hq : i.val < 301*162 + 78*4
  · let j : Fin 78 := ⟨(i.val - 301*162)/4,by omega⟩
    let r : Fin 4 := ⟨(i.val - 301*162)%4,by omega⟩
    have h : quotientAt j r = i := Fin.ext (by dsimp [quotientAt,j,r]; omega)
    rw [← h]
    exact congrFun (quartic_inj root (x := fun a => v (quotientAt j a))
      (y := fun a => w (quotientAt j a)) (congrArg (fun a => a.quotient j) eq)) r
  · have bound := i.isLt
    unfold maskCount at bound
    let j : Fin 131072 := ⟨(i.val - (301*162 + 78*4))/4,by omega⟩
    let r : Fin 4 := ⟨(i.val - (301*162 + 78*4))%4,by omega⟩
    have h : compositionAt j r = i := Fin.ext (by dsimp [compositionAt,j,r]; omega)
    rw [← h]
    exact congrFun (quartic_inj root (x := fun a => v (compositionAt j a))
      (y := fun a => w (compositionAt j a)) (congrArg (fun a => a.composition j) eq)) r

theorem pack_unpack (s : FieldSizes B K) {g : K} (root : g^4 = 7) (v : Block maskCount) :
    pack s root (unpack g v) = v := unpack_injective (B := B) root (unpack_pack s root _)

/-- This enumeration is constructed from the canonical tape alphabet. -/
def population (g : K) : List (Coins B K) :=
  (tapes (List.range modulus) maskCount).map (fun xs => unpack g (parse maskCount xs))

theorem unique {g : K} (root : g^4 = 7) : (population (B := B) g).Nodup := by
  apply List.pairwise_map.mpr
  apply List.Pairwise.imp_of_mem _ (Tapes.tapes_distinct List.nodup_range maskCount)
  intro x y hx hy ne eq
  exact ne ((serialize_parse hx).symm.trans ((congrArg serialize
    (unpack_injective root eq)).trans (serialize_parse hy)))

theorem full (s : FieldSizes B K) {g : K} (root : g^4 = 7) (c : Coins B K) :
    c ∈ population g := by
  refine List.mem_map.mpr ⟨serialize (pack s root c),serialize_mem _,?_⟩
  exact (congrArg (unpack g) (parse_serialize _)).trans (unpack_pack s root c)

omit [IsCharP B modulus] [IsCharP K modulus] in
theorem cardinality (g : K) :
    (population (B := B) g).length = modulus^maskCount := by
  rw [population,List.length_map,Tapes.tapes_length,List.length_range]

omit [IsCharP B modulus] [IsCharP K modulus] in
theorem positive (g : K) : 0 < (population (B := B) g).length := by
  rw [cardinality]
  exact Nat.pow_pos (by decide)

/-- Consume the stream exactly once. A failure anywhere in it discards
the entire attempt, even if earlier coefficients were sampled successfully. -/
def draw (g : K) (raw : List Nat) : Option (Coins B K) :=
  (stream maskCount raw).map (fun xs => unpack g (parse maskCount xs))

/-- The accepted stream is precisely the serialization of its decoded
masks. This also pins each raw success to exactly one canonical block. -/
theorem draw_iff (s : FieldSizes B K) {g : K} (root : g^4 = 7)
    (raw : List Nat) (c : Coins B K) :
    draw g raw = some c ↔ stream maskCount raw = some (serialize (pack s root c)) := by
  constructor
  · intro ok
    unfold draw at ok
    cases h : stream maskCount raw with
    | none => rw [h] at ok; contradiction
    | some xs =>
      rw [h] at ok
      cases ok
      rw [pack_unpack,stream_roundtrip h]
  · intro ok
    rw [draw,ok,Option.map_some,parse_serialize,unpack_pack]

/-- The optional suffix may be arbitrarily long. Unused words contribute
a common factor, independent of the mask and its rejection history. -/
def multiplicity (n : Nat) := words^n * (Tapes.copies modulus rejected 5 1)^maskCount

theorem multiplicity_pos (n : Nat) : 0 < multiplicity n :=
  Nat.mul_pos (Nat.pow_pos (by decide)) (Nat.pow_pos (by decide +kernel))

private theorem count_score {X Y : Type} (xs : List X) (f : X → Option Y) (event : Y → Bool) :
    (xs.filterMap f).countP event =
      tally xs (fun x => ((f x).map (fun y => if event y then 1 else 0)).getD 0) := by
  rw [List.countP_filterMap]
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.countP_cons,tally_cons,ih,Nat.add_comm]
    cases f x <;> simp

theorem count_tally {X : Type} (xs : List X) (event : X → Bool) :
    xs.countP event = tally xs (fun x => if event x then 1 else 0) := by
  induction xs with
  | nil => rfl
  | cons x xs ih => rw [List.countP_cons,tally_cons,ih,Nat.add_comm]

omit [IsCharP B modulus] [IsCharP K modulus] in
theorem pushforward (g : K) (n : Nat) (event : Coins B K → Bool) :
    ((rawTapes (5*maskCount+n)).filterMap (draw g)).countP event =
      multiplicity n * (population g).countP event := by
  rw [count_score,count_tally,population,tally_map,multiplicity]
  simp only [draw,Option.map_map,Function.comp_def]
  exact stream_count maskCount n _

open scoped Classical in
/-- Every mask triple has exactly this many raw preimages. In particular
successful triples are uniformly distributed, without any assumption
on an enumeration of typed masks or equal masses of their fibers. -/
theorem preimages
    (s : FieldSizes B K) {g : K} (root : g^4 = 7) (n : Nat) (c : Coins B K) :
    ((rawTapes (5*maskCount+n)).filterMap (draw g)).count c = multiplicity n := by
  rw [List.count_eq_countP,pushforward,← List.count_eq_countP,
    (unique root).count,if_pos (full s root c),Nat.mul_one]


omit [IsCharP B modulus] [IsCharP K modulus] in
theorem successful (g : K) (n : Nat) :
    ((rawTapes (5*maskCount+n)).filterMap (draw (B := B) g)).length =
      multiplicity n * modulus^maskCount := by
  have all := pushforward g n (fun _ : Coins B K => true)
  rw [List.countP_true,cardinality] at all
  exact all

omit [IsCharP B modulus] [IsCharP K modulus] in
theorem successful_pos (g : K) (n : Nat) :
    0 < ((rawTapes (5*maskCount+n)).filterMap (draw (B := B) g)).length := by
  rw [successful]
  exact Nat.mul_pos (multiplicity_pos n) (Nat.pow_pos (by decide))

private theorem ratio_cancel (a x y : Nat) (ok : 0 < a) :
    ((a*x : Nat) : Rat) / ((a*y : Nat) : Rat) = (x:Rat) / (y:Rat) := by
  rw [Rat.natCast_mul,Rat.natCast_mul,Rat.div_def,Rat.div_def,Rat.inv_mul_rev]
  have h := Rat.mul_inv_cancel _ (Rat.ne_of_gt (Rat.natCast_pos.mpr ok))
  grind only

omit [IsCharP B modulus] [IsCharP K modulus] in
/-- Exact probability of any mask event conditional on successful sampling.
The denominator on the right is the number of canonical limb blocks. -/
theorem conditional (g : K) (n : Nat) (event : Coins B K → Bool) :
    let xs := (rawTapes (5*maskCount+n)).filterMap (draw g)
    (xs.countP event:Rat) / (xs.length:Rat) =
      ((population g).countP event:Rat) / ((modulus^maskCount:Nat):Rat) := by
  intro xs
  unfold xs
  rw [pushforward,successful]
  exact ratio_cancel _ _ _ (multiplicity_pos n)

open scoped Classical in
/-- A successful private stream assigns mass p⁻⁵⁷³³⁶² to every triple. -/
theorem uniform (s : FieldSizes B K) {g : K} (root : g^4 = 7) (n : Nat) (c : Coins B K) :
    let xs := (rawTapes (5*maskCount+n)).filterMap (draw g)
    (xs.count c:Rat) / (xs.length:Rat) = 1 / ((modulus^maskCount:Nat):Rat) := by
  intro xs
  unfold xs
  rw [List.count_eq_countP,conditional,← List.count_eq_countP,(unique root).count,
    if_pos (full s root c)]
  rfl

end
end Fastpq.Security.ProverCoins
