import Fastpq.Security.EffectSelection

/-! Converting the ledger's integer count of 10⁻²⁸ units to the fixed words of
`FastpqQuantityUnits`. The chosen common scale is an input. The scalar
conversion is partial on arbitrary natural numbers. On canonical ledger
quantities it agrees with the digit copy and carry loop in
`crates/iroha_data_model/src/fastpq/quantity_units.rs`. The magnitude is the
little-endian digit sequence exposed by `BigInt::magnitude_u32_digits`.
TODO: connect the native bigint iterator and mutable buffer to these
digit sequences through the actual compiled library. -/

namespace Fastpq.Security.FundedUnits
open QuantityWords (Digit Units value units)
open EffectSelection (amount)
set_option maxRecDepth 8192
set_option exponentiation.threshold 608
set_option maxHeartbeats 1100000

def factor (s : Fin 29) : Nat := 10 ^ (28 - s.val)

private theorem positive (s : Fin 29) : 0 < factor s :=
  Nat.pow_pos (by decide : (0 : Nat) < 10)

def digits : Nat → Nat → List Digit
  | 0, _ => []
  | k + 1, n => ⟨n % 4294967296, Nat.mod_lt _ (by decide)⟩ :: digits k (n / 4294967296)

theorem width (k n : Nat) : (digits k n).length = k := by
  induction k generalizing n with
  | zero => rfl
  | succ k ih => rw [digits,List.length_cons,ih]

theorem recover {k n : Nat} (fits : n < 4294967296^k) : value (digits k n) = n := by
  induction k generalizing n with
  | zero => simp only [Nat.pow_zero] at fits; simp only [digits,value]; omega
  | succ k ih =>
    rw [Nat.pow_succ] at fits
    rw [digits,value,ih ((Nat.div_lt_iff_lt_mul (by decide)).mpr fits)]
    exact Nat.mod_add_div _ _

theorem bound (ds : List Digit) : value ds < 4294967296^ds.length := by
  induction ds with
  | nil => decide
  | cons d ds ih =>
    rw [List.length_cons,Nat.pow_succ,value]
    have h := d.isLt
    omega

/-- The ledger integer is divisible by the scale factor and the quotient fits 19 words. -/
def fits (s : Fin 29) (n : Nat) := factor s ∣ n ∧ n / factor s < 4294967296^19

instance (s n) : Decidable (fits s n) := by unfold fits; infer_instance

def normalize (s : Fin 29) (n : Nat) : Option Units :=
  if fits s n then some ⟨digits 19 (n / factor s),width ..,s⟩ else none

theorem exact_value {s n u} (h : normalize s n = some u) :
    u.scale = s ∧ EffectSelection.amount u = n := by
  unfold normalize at h
  split at h
  · next ok =>
    cases h
    refine ⟨rfl,?_⟩
    change value (digits 19 (n / factor s)) * factor s = n
    rw [recover ok.2,Nat.div_mul_cancel ok.1]
  · contradiction

theorem success_iff (s n) : (∃ u, normalize s n = some u) ↔ fits s n := by
  unfold normalize
  split
  · next yes => exact ⟨fun _ => yes,fun _ => ⟨_,rfl⟩⟩
  · next no => exact ⟨fun ⟨_,h⟩ => by contradiction,fun h => (no h).elim⟩

theorem unique {u v : Units} (scale : u.scale = v.scale) (same : amount u = amount v) :
    u = v := by
  change units u * factor u.scale = units v * factor v.scale at same
  rw [scale] at same
  have h := Nat.mul_right_cancel (positive _) same
  exact (Units.mk.injEq ..).mpr ⟨QuantityWords.injective _ _ (u.width.trans v.width.symm) h,scale⟩

theorem exact_iff {s n u} : normalize s n = some u ↔ u.scale = s ∧ amount u = n := by
  refine ⟨exact_value,?_⟩
  rintro ⟨rfl,rfl⟩
  have ok : fits u.scale (amount u) := by
    change factor u.scale ∣ units u * factor u.scale ∧
      units u * factor u.scale / factor u.scale < 4294967296^19
    refine ⟨Nat.dvd_mul_left ..,?_⟩
    rw [Nat.mul_div_cancel _ (positive _),← u.width]
    exact bound _
  obtain ⟨v,h⟩ := (success_iff ..).mpr ok
  have equal := unique (exact_value h).1 (exact_value h).2
  rw [h,equal]

theorem refused (s n) : normalize s n = none ↔
    n % factor s ≠ 0 ∨ 4294967296^19 ≤ n / factor s := by
  unfold normalize
  split
  · next h =>
    have hd := Nat.dvd_iff_mod_eq_zero.mp h.1
    have lt := h.2
    exact ⟨fun x => by contradiction,fun _ => by omega⟩
  · next h =>
    unfold fits at h
    rw [Nat.dvd_iff_mod_eq_zero] at h
    exact ⟨fun _ => by omega,fun _ => rfl⟩

/-- A product and incoming carry fit the Rust u64 temporary. The high
word is a valid input carry for the next iteration. -/
theorem product_bound (d : Digit) {c : Nat} (h : c < 10) :
    d.val * 10 + c < 18446744073709551616 ∧ (d.val * 10 + c) / 4294967296 < 10 := by
  have := d.isLt
  omega

/-- Write the low word of each product before carrying its upper word. -/
def multiply : List Digit → Nat → List Digit × Nat
  | [], c => ([], c)
  | d :: ds, c =>
    let p := d.val * 10 + c
    let tail := multiply ds (p / 4294967296)
    (⟨p % 4294967296,Nat.mod_lt _ (by decide)⟩ :: tail.1,tail.2)

theorem decimal_pass (ds : List Digit) (c : Nat) (ok : c < 10) :
    (multiply ds c).1.length = ds.length ∧ (multiply ds c).2 < 10 ∧
    value (multiply ds c).1 + 4294967296^ds.length * (multiply ds c).2 =
      value ds * 10 + c := by
  induction ds generalizing c with
  | nil => simp [multiply,value,ok]
  | cons d ds ih =>
    let p := d.val * 10 + c
    obtain ⟨len,carry,eq⟩ := ih (p / 4294967296) (product_bound d ok).2
    refine ⟨congrArg Nat.succ len,carry,?_⟩
    simp only [multiply,value,List.length_cons,Nat.pow_succ]
    rw [Nat.mul_comm (4294967296^ds.length), Nat.mul_assoc 4294967296 (4294967296^ds.length)]
    dsimp only [p] at eq
    omega

def expand : Nat → List Digit → Option (List Digit)
  | 0, ds => some ds
  | k + 1, ds =>
    let step := multiply ds 0
    if step.2 = 0 then expand k step.1 else none

theorem expanded {k : Nat} {ds : List Digit} (h : value ds * 10^k < 4294967296^ds.length) :
    ∃ out, expand k ds = some out ∧ out.length = ds.length ∧ value out = value ds * 10^k := by
  induction k generalizing ds with
  | zero => exact ⟨ds,rfl,rfl,(Nat.mul_one _).symm⟩
  | succ k ih =>
    rw [Nat.pow_succ,Nat.mul_comm (10^k), ← Nat.mul_assoc] at h ⊢
    obtain ⟨len,_,eq⟩ := decimal_pass ds 0 (by decide)
    have below := Nat.lt_of_le_of_lt
      (Nat.le_mul_of_pos_right (value ds * 10) (Nat.pow_pos (by decide : 0 < 10))) h
    have zero : (multiply ds 0).2 = 0 := by
      apply Classical.byContradiction
      intro hz
      have := Nat.le_mul_of_pos_right (4294967296^ds.length) (Nat.pos_of_ne_zero hz)
      omega
    rw [zero,Nat.mul_zero,Nat.add_zero,Nat.add_zero] at eq
    obtain ⟨out,run,width',value'⟩ :=
      ih (ds := (multiply ds 0).1) (by rw [eq,len]; exact h)
    refine ⟨out,?_,width'.trans len,?_⟩
    · simp [expand,zero,run]
    · rw [value',eq]

private theorem joined (ds zs : List Digit) :
    value (ds ++ zs) = value ds + 4294967296^ds.length * value zs := by
  induction ds with
  | nil => simp [value]
  | cons d ds ih =>
    rw [List.cons_append,List.length_cons,value,value,ih,Nat.mul_add,Nat.pow_succ,
      Nat.mul_comm (4294967296^ds.length) 4294967296,Nat.mul_assoc 4294967296 (4294967296^ds.length)]
    omega

/-- A magnitude iterator has no redundant high word, and emits nothing for zero. -/
inductive Magnitude : List Digit → Prop
  | zero : Magnitude []
  | pos (low : List Digit) (d : Digit) (positive : 0 < d.val) : Magnitude (low ++ [d])

theorem copied_width {ds : List Digit} (mag : Magnitude ds) (bound511 : value ds < 2^511) :
    ds.length ≤ 16 := by
  cases mag with
  | zero => decide
  | pos low d pos =>
    rw [List.length_append,List.length_singleton]
    rw [joined,value,value,Nat.mul_zero,Nat.add_zero] at bound511
    by_cases h : low.length < 16
    · omega
    · have lo := Nat.pow_le_pow_right (by decide : 0 < 4294967296) (Nat.le_of_not_lt h)
      have step := Nat.le_mul_of_pos_right (4294967296^low.length) pos
      have wide : 2^511 < 4294967296^16 := by decide
      omega

def pad (ds : List Digit) := ds ++ List.replicate (19 - ds.length) (0 : Digit)

private theorem unchanged (ds : List Digit) : value (pad ds) = value ds := by
  have zero (n : Nat) : value (List.replicate n 0) = 0 := by
    induction n with
    | zero => rfl
    | succ n ih => rw [List.replicate_succ,value,ih]; rfl
  rw [pad,joined,zero,Nat.mul_zero,Nat.add_zero]

/-- `scale` is statically within the maximum. The other two guards are the
lower-scale rejection and failure of `get_mut(index)` while copying. -/
def fromQuantity (ds : List Digit) (source scale : Fin 29) : Option Units := do
  guard (source.val ≤ scale.val ∧ ds.length ≤ 19)
  let out ← expand (scale.val - source.val) (pad ds)
  if h : out.length = 19 then some ⟨out,h,scale⟩ else none

theorem sufficient {ds : List Digit} {source scale : Fin 29} (mag : Magnitude ds)
    (small : value ds < 2^511) (le : source.val ≤ scale.val) :
    ∃ u, fromQuantity ds source scale = some u ∧
      normalize scale (value ds * factor source) = some u := by
  have space := copied_width mag small
  have slots : (pad ds).length = 19 := by
    rw [pad,List.length_append,List.length_replicate]
    omega
  let k := scale.val - source.val
  have fits : value (pad ds) * 10^k < 4294967296^(pad ds).length := by
    have digits_le := Nat.pow_le_pow_right (by decide : 0 < 10) (show k ≤ 28 by unfold k; omega)
    rw [unchanged,slots]
    exact Nat.lt_trans (Nat.mul_lt_mul_of_lt_of_le small digits_le (by decide)) (by decide)
  obtain ⟨out,run,len,eq⟩ := expanded fits
  have wide := len.trans slots
  refine ⟨⟨out,wide,scale⟩,?_,exact_iff.mpr ⟨rfl,?_⟩⟩
  · have short : ds.length ≤ 19 := by omega
    simp [fromQuantity,guard,le,short,show expand (scale.val - source.val) (pad ds) = some out from run,wide]
  · change value out * factor scale = value ds * factor source
    rw [eq,unchanged,factor,factor,Nat.mul_assoc,← Nat.pow_add]
    congr 2
    unfold k
    omega

/-- Exact correspondence at every scale for a canonical nonnegative ledger
quantity, including the branch rejecting a scale below its fractional precision. -/
theorem correspondence {ds : List Digit} {source : Fin 29} (scale : Fin 29)
    (mag : Magnitude ds) (small : value ds < 2^511)
    (canonical : source.val = 0 ∨ ¬10 ∣ value ds) :
    fromQuantity ds source scale = normalize scale (value ds * factor source) := by
  by_cases le : source.val ≤ scale.val
  · obtain ⟨_,l,r⟩ := sufficient mag small le
    exact l.trans r.symm
  · have tooFine : ¬factor scale ∣ value ds * factor source := by
      intro div
      have p : 10 * factor source ∣ factor scale := by
        unfold factor
        rw [Nat.mul_comm,← Nat.pow_succ]
        exact Nat.pow_dvd_pow _ (by omega)
      have bad := Nat.dvd_of_mul_dvd_mul_right (positive _) (Nat.dvd_trans p div)
      exact canonical.elim (fun _ => by omega) (fun h => h bad)
    simp [fromQuantity,guard,le,normalize,fits,tooFine]

theorem accepted {ds : List Digit} {source scale : Fin 29}
    (mag : Magnitude ds) (small : value ds < 2^511) :
    (∃ u, fromQuantity ds source scale = some u) ↔ source.val ≤ scale.val := by
  constructor
  · rintro ⟨u,ok⟩
    by_cases le : source.val ≤ scale.val
    · exact le
    · have failed : fromQuantity ds source scale = none := by simp [fromQuantity,guard,le]
      rw [failed] at ok
      contradiction
  · intro le
    obtain ⟨u,run,_⟩ := sufficient mag small le
    exact ⟨u,run⟩

end Fastpq.Security.FundedUnits
