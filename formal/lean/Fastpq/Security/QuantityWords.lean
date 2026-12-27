import Fastpq.Effects

/-! The arithmetic inside check_effect_arithmetic, after the common
scale has been chosen. A limb is an unsigned word. Each step does two
overflowing operations and ORs the two flags. An output is compared with
the already normalized destination limbs. A separate decimal range check
can reject an otherwise correct result. -/

-- Rust: crates/iroha_data_model/src/fastpq/quantity_units.rs::pub fn checked_add(
-- Rust: crates/iroha_data_model/src/fastpq/quantity_units.rs::pub fn checked_sub(
-- Rust: crates/iroha_data_model/src/fastpq/quantity_units.rs::pub fn checked_cmp(
-- Rust: crates/iroha_data_model/src/fastpq/quantity_units.rs::pub fn from_quantity(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_effect_arithmetic(

namespace Fastpq.Security.QuantityWords
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

abbrev Digit := Fin 4294967296

def value : List Digit → Nat
  | [] => 0
  | x::xs => x.val + 4294967296 * value xs

def plus (a b : Digit) (carry : Bool) : Digit × Bool :=
  let first := a.val + b.val
  let second := first % 4294967296 + carry.toNat
  (⟨second % 4294967296, Nat.mod_lt _ (by decide)⟩,
   decide (4294967296 ≤ first) || decide (4294967296 ≤ second))

def minus (a b : Digit) (borrow : Bool) : Digit × Bool :=
  let first := (a.val + 4294967296 - b.val) % 4294967296
  let second := (first + 4294967296 - borrow.toNat) % 4294967296
  (⟨second, Nat.mod_lt _ (by decide)⟩,
   decide (a.val < b.val) || decide (first < borrow.toNat))

theorem plus_step (a b : Digit) (c : Bool) :
    a.val + b.val + c.toNat =
      (plus a b c).1.val + 4294967296 * (plus a b c).2.toNat := by
  have ha := a.isLt
  have hb := b.isLt
  cases flag : (plus a b c).2 <;> cases c <;> simp [plus] at flag ⊢ <;> omega

theorem minus_step (a b : Digit) (c : Bool) :
    a.val + 4294967296 * (minus a b c).2.toNat =
      (minus a b c).1.val + b.val + c.toNat := by
  have ha := a.isLt
  have hb := b.isLt
  cases flag : (minus a b c).2 <;> cases c <;>
    simp only [minus, Bool.or_eq_true, Bool.or_eq_false_iff,
      decide_eq_true_eq, decide_eq_false_iff_not, Bool.toNat_true, Bool.toNat_false] at flag ⊢ <;>
    omega

/-- Reject an unequal width or a final carry/borrow. -/
def run (step : Digit → Digit → Bool → Digit × Bool) :
    List Digit → List Digit → Bool → Option (List Digit)
  | [],[],c => if c then none else some []
  | x::xs,y::ys,c =>
    let r := step x y c
    (run step xs ys r.2).map (r.1 :: ·)
  | _,_,_ => none

theorem add_exact {a b out : List Digit} {c : Bool}
    (ok : run plus a b c = some out) :
    value out = value a + value b + c.toNat := by
  induction a generalizing b out c with
  | nil => cases b <;> cases c <;> simp [run] at ok <;> subst out <;> rfl
  | cons x xs ih =>
    cases b with
    | nil => contradiction
    | cons y ys =>
      simp only [run,Option.map_eq_some_iff] at ok
      obtain ⟨zs,h,rfl⟩ := ok
      rw [value,value,value,ih h]
      have := plus_step x y c
      omega

theorem sub_exact {a b out : List Digit} {c : Bool}
    (ok : run minus a b c = some out) :
    value a = value out + value b + c.toNat := by
  induction a generalizing b out c with
  | nil => cases b <;> cases c <;> simp [run] at ok <;> subst out <;> rfl
  | cons x xs ih =>
    cases b with
    | nil => contradiction
    | cons y ys =>
      simp only [run,Option.map_eq_some_iff] at ok
      obtain ⟨zs,h,rfl⟩ := ok
      rw [value,value,value,ih h]
      have := minus_step x y c
      omega

/-- Reverse lexicographic comparison, most significant limb first. -/
def ordered : List Digit → List Digit → Bool
  | [],[] => true
  | x::xs,y::ys => if xs = ys then decide (x ≤ y) else ordered xs ys
  | _,_ => false

theorem injective (a b : List Digit) (width : a.length = b.length)
    (same : value a = value b) : a = b := by
  induction a generalizing b with
  | nil => cases b <;> simp_all
  | cons x xs ih =>
    cases b with
    | nil => contradiction
    | cons y ys =>
      simp only [List.length_cons,Nat.succ.injEq] at width
      simp only [value] at same
      have h := ih ys width (by omega)
      have k : x = y := Fin.ext (by omega)
      rw [k,h]

theorem comparison (a b : List Digit) (width : a.length = b.length) :
    ordered a b = true ↔ value a ≤ value b := by
  induction a generalizing b with
  | nil => cases b <;> simp_all [ordered,value]
  | cons x xs ih =>
    cases b with
    | nil => contradiction
    | cons y ys =>
      simp only [List.length_cons,Nat.succ.injEq] at width
      rw [ordered,value,value]
      split
      · next h => rw [h,decide_eq_true_eq,Fin.le_def]; omega
      · next ne =>
        have h := mt (injective xs ys width) ne
        rw [ih ys width]
        omega

structure Units where
  limbs : List Digit
  width : limbs.length = 19
  scale : Fin 29
  deriving DecidableEq

def units (u : Units) := value u.limbs

def matchesStep (op : Digit → Digit → Bool → Digit × Bool) (x y out : Units) :=
  x.scale = y.scale ∧ x.scale = out.scale ∧ run op x.limbs y.limbs false = some out.limbs

theorem debit {x y z : Units} (h : matchesStep minus x y z) :
    units x = units z + units y := by simpa [units] using sub_exact h.2.2

theorem credit {x y z : Units} (h : matchesStep plus x y z) :
    units z = units x + units y := by simpa [units] using add_exact h.2.2

theorem boundaries :
    run plus [4294967295,0] [1,0] false = some [0,1] ∧
    run minus [0,1] [1,0] false = some [4294967295,0] ∧
    run minus [0,0] [1,0] false = none ∧ run plus [4294967295] [1] false = none := by
  decide

end Fastpq.Security.QuantityWords
