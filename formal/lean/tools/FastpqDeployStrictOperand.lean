import FastpqDeployRootPrefix
import FastpqDeployStrictTail

/-! Determine the strict check's last operand from an arbitrary key.
Each square-root probe reads its candidate and square from the actual
post-call stack at root word 25. The remaining point arithmetic uses the
field model. A failed execution is distinct from a completed rejection. -/
namespace Fastpq.Security.DeployStrictOperand
open StrictField (Fp)
open WideStack (Stack)
open GuardSave (Bank)
open GuardCarry (sub add double)
open GuardConstants (zero unit correction difference negative curve)
open GuardPowerMember (finalInput liftX)
open NoritoProof (Bytes)
open DeployWords (productEntry)
local notation "mul" => GuardProduct.run
set_option maxRecDepth 16384
set_option maxHeartbeats 220000

structure Input (x : Fp) where
  mem : Stack
  sp : Nat
  reg : Bank
  low : 512 ≤ sp
  room : sp+224 < 2^64
  above : sp+224 ≤ (reg 1).toNat
  fits : (reg 1).toNat+40 ≤ 2^64
  operand : GuardPre.read mem (reg 1).toNat = some x

abbrev Roots := (x : Fp) → Input x

def place (s : Stack) (sp : Nat) (r : Bank) (low : 512 ≤ sp) (room : sp+264 ≤ 2^64) :
    Roots := fun x =>
  let b := GuardSave.set r 1 (sp+224).toUInt64
  have p : (b 1).toNat = sp+224 := GuardPowerBytes.repr (by omega)
  ⟨GuardPre.write s (sp+224) x,sp,b,low,by omega,Nat.le_of_eq p.symm,by rw [p];omega,
    by rw [p];exact GuardPre.stored ..⟩

def decideRoot (x c y : Fp) : Option Fp :=
  if GuardCompare.run y x then some c
  else if GuardCompare.run y (GuardCarry.neg x) then some (mul c correction)
  else none

def probe (slide : Nat) (f : Roots) (x : Fp) : Option (Option Fp) :=
  let a := f x
  (DeployRootPrefix.run a.mem a.sp slide a.reg).bind fun t =>
    (GuardPre.read t.mem a.sp).bind fun c =>
      (GuardPre.read t.mem (a.sp+40)).map (decideRoot x c)

theorem result (slide : Nat) (f : Roots) (valid : slide+productEntry+520 < 2^64) (x : Fp) :
    probe slide f x = some (GuardField.probe x) := by
  let a := f x
  obtain ⟨t,exec,_,_,_,_,_,c,y,_⟩ := DeployRootPrefix.executed a.mem a.sp slide a.reg x
    a.low a.room valid a.above a.fits a.operand
  rw [probe,exec,Option.bind_some,c,Option.bind_some,y,Option.map_some]
  rfl

def select (u e : Fp) (a b : Option Fp) :=
  match a, b with
  | some ru, some rp => some (finalInput (liftX u e rp) (double ru) e)
  | _,_ => none

def via (u e : Fp) (first : Option (Option Fp)) (later : Unit → Option (Option Fp)) :=
  first.bind fun a => match a with
    | none => some none
    | some ru => (later ()).map (select u e (some ru))

def roots (slide : Nat) (f : Roots) (u v e : Fp) : Option (Option Fp) :=
  via u e (probe slide f u) (fun _ => probe slide f v)

def field (slide : Nat) (f : Roots) (y : Fp) : Option (Option Fp) :=
  let y2 := GuardField.once y
  let delta := sub unit y2
  if GuardCompare.run delta zero then some none else
  if GuardCompare.run y zero then some none else
  roots slide f (mul difference delta) (mul negative (add unit (mul curve y2))) (sub unit y)

def prepare (slide : Nat) (f : Roots) (key : Bytes) : Option (Option Fp) :=
  if width : key.length = 32 then
    if GuardCanonical.run key then field slide f (GuardRead.run key width)
    else some none
  else some none

def test (x : Fp) := GuardCompare.run (DeployStrictTail.value x) unit

theorem final (up wp e : Fp) :
    test (finalInput up wp e) = GuardField.finalTest up wp e := by
  unfold test DeployStrictTail.value GuardPowerMember.finalInput GuardField.finalTest
  rfl

theorem selected (u e a : Fp) (b : Option Fp) :
    (select u e (some a) b).any test =
      GuardField.continueAt u e (some a) (fun _ => b) := by
  cases b with
  | none => rfl
  | some rp =>
    rw [select,Option.any_some,final]
    rfl

theorem via_eq (u e : Fp) (a b : Option Fp) :
    (via u e (some a) (fun _ => some b)).map (Option.any test) =
      some (GuardField.continueAt u e a (fun _ => b)) := by
  cases a with
  | none => rfl
  | some x =>
    simp only [via,Option.bind_some,Option.map_some]
    exact congrArg some (selected u e x b)

theorem tested (slide : Nat) (f : Roots) (valid : slide+productEntry+520 < 2^64) (u v e : Fp) :
    (roots slide f u v e).map (Option.any test) =
      some (GuardField.continueAt u e (GuardField.probe u) (fun _ => GuardField.probe v)) := by
  simp only [roots,result slide f valid,via_eq]

theorem member (slide : Nat) (f : Roots) (valid : slide+productEntry+520 < 2^64) (y : Fp) :
    (field slide f y).map (Option.any test) = some (GuardField.member y) := by
  unfold field GuardField.member
  dsimp only
  split
  · rfl
  · split
    · rfl
    · exact tested slide f valid _ _ _

theorem exact_key (slide : Nat) (f : Roots) (valid : slide+productEntry+520 < 2^64) (key : Bytes) :
    (prepare slide f key).map (Option.any test) = some (GuardDecision.strict key) := by
  unfold prepare GuardDecision.strict
  split
  · cases GuardCanonical.run key <;> simp only [Bool.false_eq_true,↓reduceIte,
      Bool.false_and,Bool.true_and,member slide f valid]
    rfl
  · rfl

theorem found (test : Fp → Bool) (a : Option (Option Fp)) (b : Bool)
    (h : a.map (Option.any test) = some b) :
    b = true ↔ ∃ x, a = some (some x) ∧ test x = true := by
  rw [← Option.some.injEq,← h]
  cases a with
  | none => simp
  | some o => cases o <;> simp

theorem accepted (slide : Nat) (f : Roots) (valid : slide+productEntry+520 < 2^64) (key : Bytes) :
    (∃ p, SignatureInput.decodePoint key = some p) ↔
      ∃ x, prepare slide f key = some (some x) ∧ test x = true := by
  rw [← GuardDecision.point]
  exact found test _ _ (exact_key slide f valid key)

#print axioms via_eq
#print axioms found
#print axioms result
#print axioms tested
#print axioms member
#print axioms exact_key
#print axioms accepted
end Fastpq.Security.DeployStrictOperand
