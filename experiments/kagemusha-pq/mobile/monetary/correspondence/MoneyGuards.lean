import Selector
import Spend

/-!
The five laboratory operation guards and the private authorization bit
split. Additional authenticated checks on parents, scope, tags and the
event tree are separate. An authenticated Load follows a zero Bootstrap.
-/
namespace Monetary

def debit : Act → Bool
  | .send | .redeem => true
  | _ => false

def code : Act → Nat
  | .bootstrap => 0
  | .load => 1
  | .send => 2
  | .receive => 3
  | .redeem => 4

/-- Model the sum of exact field equality indicators. -/
def flags (v : Nat) : Nat :=
  (if v = 0 then 1 else 0) + (if v = 1 then 1 else 0) +
  (if v = 2 then 1 else 0) + (if v = 3 then 1 else 0) + (if v = 4 then 1 else 0)

theorem allowed (v : Nat) : flags v % P = 1 ↔ ∃ a, code a = v := by
  constructor
  · intro h
    by_cases hb : v = 0
    · exact ⟨.bootstrap,hb.symm⟩
    by_cases hl : v = 1
    · exact ⟨.load,hl.symm⟩
    by_cases hs : v = 2
    · exact ⟨.send,hs.symm⟩
    by_cases hr : v = 3
    · exact ⟨.receive,hr.symm⟩
    by_cases he : v = 4
    · exact ⟨.redeem,he.symm⟩
    simp [flags,hb,hl,hs,hr,he] at h
  · rintro ⟨a,rfl⟩
    cases a <;> decide

theorem unique (a b : Act) (h : code a = code b) : a = b := by
  cases a <;> cases b <;> simp [code] at *

theorem selector (a : Act) :
    (debit a).toNat = (if code a = 2 then 1 else 0) + (if code a = 4 then 1 else 0) := by
  cases a <;> decide

theorem limbSum (w x y z : Nat) (hw : w < R) (hx : x < R) (hy : y < R) (hz : z < R) :
    (w + x + y + z) % P = 0 ↔ w + R * (x + R * (y + R * z)) = 0 := by
  unfold R P at *
  omega

def guards (a : Act) (old amount fee post grant : Word) : Prop :=
  (amount = nil ↔ a = .bootstrap) ∧
  ((a = .bootstrap ∨ a = .load) → old = nil) ∧
  ((a = .bootstrap ∨ a = .load ∨ a = .redeem) → fee = nil) ∧
  (a = .load → amount = grant) ∧
  (a = .redeem → post = nil)

/-- This uses raw fee in the field rows for both send and receive.
    Only a sender pays it. -/
def kernel (a : Act) (old amount fee post grant : Word) :=
  guards a old amount fee post grant ∧
    Trace 4 (debit a) 2 2 old.val amount.val fee.val post.val

theorem positive (x : Word) : x ≠ nil ↔ 0 < x.val := by
  simp only [Ne,Fin.ext_iff,nil]
  omega

/-- Exact correspondence with the guarded arithmetic, including the
    explicit zero check for Load inferred from its own Boot predecessor. -/
theorem kernelIff (a : Act) (old amount fee post grant : Word) :
    kernel a old amount fee post grant ↔
      localStep a old amount fee post grant ∧ (a = .load → old = nil) := by
  rw [kernel,selected]
  cases a <;> simp [guards,localStep,iff_sum,debit,positive] <;>
    unfold nil at * <;> grind

theorem zeroParent (old amount fee post grant x y z w : Word)
    (boot : localStep .bootstrap x y z old w) :
    kernel .load old amount fee post grant ↔ localStep .load old amount fee post grant := by
  rw [kernelIff]
  exact ⟨And.left, fun h => ⟨h,fun _ => bootZero _ _ _ _ _ boot⟩⟩

theorem paired (payer payee amount fee debitHead creditHead gp gr : Word)
    (s : kernel .send payer amount fee debitHead gp)
    (r : kernel .receive payee amount fee creditHead gr) :
    payer.val + payee.val = debitHead.val + creditHead.val + fee.val ∧
    debitHead.val < payer.val ∧ payee.val < creditHead.val ∧ amount.val + fee.val < 2^128 :=
  twoParentConservation _ _ _ _ _ _ _ _ ((kernelIff _ _ _ _ _ _).mp s).1
    ((kernelIff _ _ _ _ _ _).mp r).1

/-- The hash word split into 64 bits is canonical iff its high
    32-bit limb cannot equal all ones with a nonzero low limb. -/
theorem canonical (lo hi : Nat) (hl : lo < R) (hh : hi < R) :
    (hi = R-1 → lo = 0) ↔ lo + R*hi < P := by
  unfold R P at *
  omega

theorem uniqueSplit (lo hi x y : Nat)
    (hl : lo < R) (hh : hi < R) (hx : x < R) (hy : y < R)
    (gl : hi = R-1 → lo = 0) (gx : y = R-1 → x = 0)
    (eq : (lo + R*hi) % P = (x + R*y) % P) : lo = x ∧ hi = y := by
  rw [Nat.mod_eq_of_lt ((canonical _ _ hl hh).mp gl),
    Nat.mod_eq_of_lt ((canonical _ _ hx hy).mp gx)] at eq
  unfold R at *
  omega

#print axioms allowed
#print axioms unique
#print axioms selector
#print axioms limbSum
#print axioms kernelIff
#print axioms zeroParent
#print axioms paired
#print axioms canonical
#print axioms uniqueSplit
end Monetary
