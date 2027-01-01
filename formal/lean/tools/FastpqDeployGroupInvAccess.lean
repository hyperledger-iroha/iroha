import FastpqInvColumns

/-! Stack accesses in the interleaved inversion columns. Track just
the destination of a preceding ADDS or EXTR. Both operations write
a word even if the initial registers and input memory contain arbitrary
integers. The two fold sites also need distinct result registers. -/
namespace Fastpq.Security.DeployGroup.Inversion
open InvColumns (Bank State Op exec)
open InvLinear (Word)
set_option maxRecDepth 26000
set_option maxHeartbeats 850000

def slot (off : Nat) : Prop := off % 8 = 0 ∧ off < 128
  deriving Decidable

def Safe (s : State) : Op → Prop
  | .ldr _ off => slot off
  | .str d off => slot off ∧ Word (s.r d)
  | .fold row mid c =>
      row < 2 ∧ mid ≠ 0 ∧ mid ≠ 1 ∧ c.lo ≠ 0 ∧ c.lo ≠ 1 ∧ c.lo ≠ mid
  | _ => True

def SafeList (dead : Bank) (s : State) : List Op → Prop
  | [] => True
  | op::ops => Safe s op ∧ SafeList dead (exec dead s op) ops

private def produced : Op → Option Nat
  | .adds d _ _ | .extr d _ _ => some d
  | _ => none

private def valid (prev : Option Nat) : Op → Bool
  | .ldr _ off => decide (slot off)
  | .str d off => decide (slot off ∧ prev = some d)
  | .fold row mid c =>
      decide (row < 2 ∧ mid ≠ 0 ∧ mid ≠ 1 ∧ c.lo ≠ 0 ∧ c.lo ≠ 1 ∧ c.lo ≠ mid)
  | _ => true

private def scan (prev : Option Nat) : List Op → Bool
  | [] => true
  | op::ops => valid prev op && scan (produced op) ops

/-- A sufficient syntactic check for stack offsets, store widths and
fold destinations. It requires an immediately preceding producer. -/
def checkAccess (ops : List Op) : Bool := scan none ops

private def Known (s : State) (prev : Option Nat) :=
  ∀ d, prev = some d → Word (s.r d)

private theorem produced_word (dead : Bank) (s : State) (op : Op) :
    Known (exec dead s op) (produced op) := by
  intro d h
  cases op <;> simp [produced] at h
  all_goals
    subst d
    simp only [exec,InvColumns.State.set,InvColumns.put,↓reduceIte,Word,
      InvLinear.adds,InvExtract.extr]
    omega

private theorem valid_safe {s : State} {prev : Option Nat} (known : Known s prev)
    {op : Op} (ok : valid prev op = true) : Safe s op := by
  cases op <;> simp only [Safe,valid,decide_eq_true_eq] at ok ⊢
  all_goals first | assumption | exact True.intro | exact ⟨ok.1,known _ ok.2⟩

private theorem scan_safe (dead : Bank) (s : State) (prev : Option Nat)
    (known : Known s prev) (ops : List Op) (ok : scan prev ops = true) :
    SafeList dead s ops := by
  induction ops generalizing s prev with
  | nil => exact True.intro
  | cons op ops ih =>
    obtain ⟨one,rest⟩ := Bool.and_eq_true_iff.mp ok
    exact ⟨valid_safe known one,ih _ _ (produced_word dead s op) rest⟩

theorem checked_safe (dead : Bank) (s : State) {ops : List Op} (ok : checkAccess ops = true) :
    SafeList dead s ops :=
  scan_safe dead s none (by intro d h; contradiction) ops ok

theorem update_safe (dead : Bank) (s : State) : SafeList dead s InvColumns.updateOps :=
  checked_safe dead s (by decide +kernel)

theorem terminal_safe (dead : Bank) (s : State) : SafeList dead s InvColumns.terminalOps :=
  checked_safe dead s (by decide +kernel)

#print axioms checked_safe
#print axioms update_safe
#print axioms terminal_safe
end Fastpq.Security.DeployGroup.Inversion
