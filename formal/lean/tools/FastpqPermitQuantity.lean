import FastpqEffectQuantity
import FastpqCaptureLedger

/-! On the arm64 build, a nonnegative Quantity carries a canonical decimal
with a sign, a slice of little-endian u64 digits and a scale. Compare the
slices returned by BigDigits::deref, including heap storage of zero or one
digit. The proof uses mathematical words and leaves raw vector loads to
the memory model. The extension of decimal normalization to all naturals
is useful for the unbounded ledger model. Only mantissas below 2^511 can
be stored by Rust. -/
-- Rust: crates/iroha_primitives/src/numeric.rs::pub struct Quantity(Numeric);
-- Rust: crates/iroha_primitives/src/bigint.rs::pub struct BigInt {
-- Rust: vendor/num-bigint-0.5.1/src/bigint.rs::impl PartialEq for BigInt {
-- Rust: vendor/num-bigint-0.5.1/src/biguint.rs::impl PartialEq for BigUint {
-- Rust: vendor/num-bigint-0.5.1/src/big_digit.rs::pub(crate) enum BigDigits {
namespace Fastpq.Security.PermitQuantity
open FundedTape (Quantity)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

/-- Strip factors of ten only to the left of the requested decimal point. -/
def trim : Nat → Nat → Nat × Nat
  | 0, m => (m,0)
  | s+1, m => if m % 10 = 0 then trim s (m/10) else (m,s+1)

theorem decimal (s m : Nat) (limit : s ≤ 28) :
    (trim s m).2 ≤ s ∧ ((trim s m).2 = 0 ∨ (trim s m).1 % 10 ≠ 0) ∧
    (trim s m).1 * 10^(28-(trim s m).2) = m * 10^(28-s) := by
  induction s generalizing m with
  | zero => exact ⟨Nat.le_refl _,Or.inl rfl,rfl⟩
  | succ s ih =>
    rw [trim]
    split
    · rename_i div
      obtain ⟨le,can,eq⟩ := ih (m/10) (by omega)
      refine ⟨Nat.le.step le,can,?_⟩
      rw [eq,show 28-s = (28-(s+1))+1 by omega,Nat.pow_succ',← Nat.mul_assoc,
        show m / 10 * 10 = m by omega]
    · next ne => exact ⟨Nat.le_refl _,Or.inr ne,rfl⟩

def split (m : Nat) : Quantity :=
  ⟨(trim 28 m).1,⟨(trim 28 m).2,Nat.lt_succ_of_le (decimal 28 m (by decide)).1⟩⟩

theorem raw (n : Nat) : (split n).raw = n := by
  simpa only [split,Quantity.raw,FundedUnits.factor,Nat.sub_self,Nat.pow_zero,Nat.mul_one] using (decimal 28 n (by decide)).2.2

theorem stripped (s k m : Nat) (ok : s = 0 ∨ m % 10 ≠ 0) :
    trim (s+k) (m*10^k) = (m,s) := by
  induction k with
  | zero =>
    rw [Nat.pow_zero,Nat.mul_one,Nat.add_zero]
    cases s with
    | zero => rfl
    | succ s => simp only [trim,ok.resolve_left (by omega),↓reduceIte]
  | succ k ih =>
    rw [Nat.add_succ,trim,Nat.pow_succ,← Nat.mul_assoc,Nat.mul_mod_left]
    simp only [↓reduceIte,Nat.mul_div_cancel _ (show 0 < 10 by decide)]
    exact ih

theorem canonical {q : Quantity} (ok : FundedBinding.canonical q = true) : split q.raw = q := by
  have eq := stripped q.scale.val (28-q.scale.val) q.magnitude (of_decide_eq_true ok)
  rw [Nat.add_sub_of_le (Nat.le_of_lt_succ q.scale.isLt)] at eq
  unfold split
  have first : (trim 28 q.raw).1 = q.magnitude := congrArg Prod.fst eq
  have second : (trim 28 q.raw).2 = q.scale.val := congrArg Prod.snd eq
  exact (congrArg (fun v => Quantity.mk v _) first).trans (congrArg (Quantity.mk _) (Fin.ext second))

abbrev Limb := Fin 18446744073709551616

def unpack (m : Nat) : List Limb :=
  if m = 0 then [] else
    ⟨m % 18446744073709551616,Nat.mod_lt _ (by decide)⟩ :: unpack (m/18446744073709551616)
termination_by m
decreasing_by omega

def value : List Limb → Nat
  | [] => 0
  | d :: ds => d.val + 18446744073709551616 * value ds

theorem unpacked (m : Nat) : value (unpack m) = m := by
  induction m using Nat.strongRecOn with
  | ind m ih =>
    rw [unpack]
    split
    · next zero => exact zero.symm
    · rw [value,ih _ (by omega),Nat.mod_add_div]

def normal : List Limb → Prop
  | [] => True
  | [d] => d.val ≠ 0
  | _ :: a :: ds => normal (a::ds)

theorem nonzero (d : Limb) (ds : List Limb) (ok : normal (d::ds)) : 0 < value (d::ds) := by
  induction ds generalizing d with
  | nil => simp only [value];change d.val ≠ 0 at ok;omega
  | cons a ds ih =>
    rw [value]
    have := ih a ok
    omega

theorem packed (ds : List Limb) (ok : normal ds) : unpack (value ds) = ds := by
  induction ds with
  | nil => rw [value,unpack];rfl
  | cons d ds ih =>
    rw [unpack]
    simp only [Nat.ne_of_gt (nonzero d ds ok),↓reduceIte]
    have smaller : normal ds := by cases ds <;> first | exact ok | trivial
    have high : value (d::ds) / 18446744073709551616 = value ds := by rw [value];omega
    rw [high,ih smaller]
    exact congrArg (· :: ds) (Fin.ext (by dsimp;rw [value];omega))

inductive Digits where
  | inline (word : Option Limb)
  | heap (words : List Limb)

def slice : Digits → List Limb
  | .inline none => []
  | .inline (some d) => [d]
  | .heap ds => ds

def pack : List Limb → Digits
  | [] => .inline none
  | [d] => .inline (some d)
  | d :: e :: ds => .heap (d::e::ds)

theorem deref (ds : List Limb) : slice (pack ds) = ds := by
  rcases ds with _|⟨_,_|⟨_,_⟩⟩ <;> rfl

structure Stored where
  positive : Bool
  data : Digits
  scale : Fin 29

def store (q : Quantity) : Stored :=
  ⟨decide (q.magnitude ≠ 0),pack (unpack q.magnitude),q.scale⟩

def repr (n : Nat) : Stored := store (split n)

def numeric (x : Stored) : Quantity := ⟨value (slice x.data),x.scale⟩

structure Valid (x : Stored) : Prop where
  magnitude : normal (slice x.data)
  sign : x.positive = decide ((numeric x).magnitude ≠ 0)
  size : EffectQuantity.Valid (numeric x)

def eq (x y : Stored) : Bool :=
  (x.positive == y.positive) &&
    (!x.positive || decide (slice x.data = slice y.data)) && (x.scale == y.scale)

theorem digits_eq {x y : Stored} {u v : Quantity}
    (hx : x.positive = decide (u.magnitude ≠ 0)) (hy : y.positive = decide (v.magnitude ≠ 0))
    (dx : slice x.data = unpack u.magnitude) (dy : slice y.data = unpack v.magnitude)
    (sx : x.scale = u.scale) (sy : y.scale = v.scale) :
    eq x y = decide (u = v) := by
  have inj : unpack u.magnitude = unpack v.magnitude ↔ u.magnitude = v.magnitude :=
    ⟨fun e => by simpa only [unpacked] using congrArg value e,fun e => congrArg unpack e⟩
  have fields : u = v ↔ u.magnitude = v.magnitude ∧ u.scale = v.scale := by
    cases u;cases v;exact Quantity.mk.injEq _ _ _ _ |>.to_iff
  apply Bool.eq_iff_iff.mpr
  simp only [eq,hx,hy,dx,dy,sx,sy,Bool.and_eq_true,Bool.or_eq_true,beq_iff_eq,
    decide_eq_true_eq,Bool.not_eq_true',decide_eq_false_iff_not,inj,fields]
  by_cases e : u.magnitude = v.magnitude
  · simp [e]
  · by_cases h : u.magnitude = 0
    · have k : v.magnitude ≠ 0 := by omega
      simp [h,k,Ne.symm k]
    · simp [e,h]

theorem equals (n m : Nat) : eq (repr n) (repr m) = decide (n = m) := by
  rw [digits_eq (u := split n) (v := split m) rfl rfl (deref _) (deref _) rfl rfl]
  exact decide_eq_decide.mpr ⟨fun h => by simpa only [raw] using congrArg Quantity.raw h,
    fun h => congrArg split h⟩

theorem compare {x y : Stored} (a : Valid x) (b : Valid y) :
    eq x y = decide ((numeric x).raw = (numeric y).raw) := by
  rw [digits_eq a.sign b.sign (packed _ a.magnitude).symm (packed _ b.magnitude).symm rfl rfl]
  exact decide_eq_decide.mpr ⟨fun h => congrArg Quantity.raw h,
    fun h => by rw [← canonical a.size.2,h,canonical b.size.2]⟩

end Fastpq.Security.PermitQuantity
