import FastpqGuardDecision

/-! The strict point test with separate partial execution callbacks for
the root and final preimage call sites. The outer option denotes local
execution. The inner option is the completed root routine's return tag. -/
namespace Fastpq.Security.GuardPowerMember
open StrictField (Fp)
open NoritoProof (Bytes)
open GuardCarry (add sub double)
open GuardField (once)
open GuardConstants (unit zero curve slope difference coefficient correction negative)
local notation "mul" => GuardProduct.run
set_option maxRecDepth 16384
set_option maxHeartbeats 150000

abbrev Power := Fp → Option Fp

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::fn sqrt(z: Fp)
def rootResult (z power : Fp) : Option Fp :=
  let candidate := mul power z
  let square := once candidate
  if GuardCompare.run square z then some candidate
  else if GuardCompare.run square (GuardCarry.neg z) then some (mul candidate correction)
  else none

def probe (root : Power) (z : Fp) : Option (Option Fp) :=
  (root z).map (rootResult z)

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::fn in_prime_preimage(
def finalInput (up wp e : Fp) : Fp :=
  let v := add up (once (double e))
  let line := sub (mul up wp) (mul (mul slope e) v)
  mul (once (mul line v)) v

def finalTest (strict : Power) (up wp e : Fp) : Option Bool :=
  let f := finalInput up wp e
  (strict f).map fun power => GuardCompare.run (mul (once power) f) unit

def liftX (u e productRoot : Fp) : Fp :=
  let twice := double e
  let sum := add (double u) (mul coefficient (once e))
  sub sum (mul (double twice) productRoot)

/-- Retain the delayed second product. No call to the second probe is
made after a local failure or a completed negative first result. -/
def continueAt (strict : Power) (u e : Fp) (first : Option (Option Fp))
    (second : Unit → Option (Option Fp)) : Option Bool :=
  match first with
  | none => none
  | some none => some false
  | some (some ru) =>
    match second () with
    | none => none
    | some none => some false
    | some (some rp) => finalTest strict (liftX u e rp) (double ru) e

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::pub(crate) fn is_strict_encoding(
def member (root strict : Power) (y : Fp) : Option Bool :=
  let y2 := once y
  let delta := sub unit y2
  let denom := add unit (mul curve y2)
  if GuardCompare.run delta zero then some false else
  if GuardCompare.run y zero then some false else
  let e := sub unit y
  let u := mul difference delta
  continueAt strict u e (probe root u) (fun _ => probe root (mul negative denom))

def run (root strict : Power) (key : Bytes) : Option Bool :=
  if width : key.length = 32 then
    if GuardCanonical.run key then member root strict (GuardRead.run key width)
    else some false
  else some false

theorem probe_failure (root : Power) (z : Fp) :
    probe root z = none ↔ root z = none := by simp [probe]

theorem final_failure (strict : Power) (up wp e : Fp) :
    finalTest strict up wp e = none ↔ strict (finalInput up wp e) = none := by
  simp [finalTest]

theorem early (strict : Power) (u e : Fp) (later : Unit → Option (Option Fp)) :
    continueAt strict u e none later = none ∧
    continueAt strict u e (some none) later = some false := ⟨rfl,rfl⟩

theorem second (strict : Power) (u e ru : Fp) (later : Unit → Option (Option Fp)) :
    continueAt strict u e (some (some ru)) later = none ↔
    later () = none ∨ ∃ rp, later () = some (some rp) ∧
      strict (finalInput (liftX u e rp) (double ru) e) = none := by
  cases h : later () with
  | none => simp [continueAt,h]
  | some r => cases r <;> simp [continueAt,h,final_failure]

variable {root strict : Power}

theorem probe_correct (hr : ∀ x, root x = some (GuardPower.run x)) (z : Fp) :
    probe root z = some (GuardField.probe z) := by rw [probe,hr]; rfl

theorem final_correct (hs : ∀ x, strict x = some (GuardPower.run x)) (up wp e : Fp) :
    finalTest strict up wp e = some (GuardField.finalTest up wp e) := by
  simp only [finalTest,hs,Option.map_some]
  rfl

theorem continue_correct (hs : ∀ x, strict x = some (GuardPower.run x))
    (u e : Fp) (a b : Option Fp) :
    continueAt strict u e (some a) (fun _ => some b) =
      some (GuardField.continueAt u e a (fun _ => b)) := by
  cases a with
  | none => rfl
  | some ra =>
    cases b with
    | none => rfl
    | some rb => exact final_correct hs (liftX u e rb) (double ra) e

theorem member_correct (hr : ∀ x, root x = some (GuardPower.run x))
    (hs : ∀ x, strict x = some (GuardPower.run x)) (y : Fp) :
    member root strict y = some (GuardField.member y) := by
  simp only [member,GuardField.member,probe_correct hr,continue_correct hs]
  split
  · rfl
  · split <;> rfl

private theorem gate (a b : Bool) :
    (if a then some b else some false) = some (a && b) := by
  cases a <;> cases b <;> rfl

theorem correct (hr : ∀ x, root x = some (GuardPower.run x))
    (hs : ∀ x, strict x = some (GuardPower.run x)) (key : Bytes) :
    run root strict key = some (GuardDecision.strict key) := by
  by_cases h : key.length = 32
  · simp only [run,GuardDecision.strict,h,↓reduceDIte,member_correct hr hs]
    exact gate _ _
  · simp only [run,GuardDecision.strict,h,↓reduceDIte]

/-- Only the calls actually reached need an execution witness. The second
root is demanded after a successful first root, and the final power after
both roots. These conditions use the specification's branch results. -/
def HasResult (f : Power) (x : Fp) := f x = some (GuardPower.run x)

def Roots (root strict : Power) (u v e : Fp) : Prop :=
  HasResult root u ∧
  ∀ ru, GuardField.probe u = some ru →
    HasResult root v ∧
    ∀ rp, GuardField.probe v = some rp →
      HasResult strict (finalInput (liftX u e rp) (double ru) e)

def Needs (root strict : Power) (y : Fp) : Prop :=
  let y2 := once y
  let delta := sub unit y2
  let denom := add unit (mul curve y2)
  GuardCompare.run delta zero ≠ true →
  GuardCompare.run y zero ≠ true →
  Roots root strict (mul difference delta) (mul negative denom) (sub unit y)

def Required (root strict : Power) (key : Bytes) : Prop :=
  ∀ width : key.length = 32, GuardCanonical.run key = true →
    Needs root strict (GuardRead.run key width)

theorem at_probe {z : Fp} (p : HasResult root z) :
    probe root z = some (GuardField.probe z) := by
  unfold HasResult at p
  rw [probe,p]
  rfl

theorem at_final {up wp e : Fp} (p : HasResult strict (finalInput up wp e)) :
    finalTest strict up wp e = some (GuardField.finalTest up wp e) := by
  unfold HasResult at p
  simp only [finalTest,p,Option.map_some]
  rfl

private theorem join {u e : Fp} {a b : Option Fp} {first second : Option (Option Fp)}
    (one : first = some a)
    (next : ∀ ru, a = some ru → second = some b ∧ ∀ rp, b = some rp →
      HasResult strict (finalInput (liftX u e rp) (double ru) e)) :
    continueAt strict u e first (fun _ => second) =
      some (GuardField.continueAt u e a (fun _ => b)) := by
  rw [one]
  cases a with
  | none => rfl
  | some ru =>
    obtain ⟨two,power⟩ := next ru rfl
    rw [two]
    cases b with
    | none => rfl
    | some rp => exact at_final (power rp rfl)

theorem reached {u v e : Fp} (h : Roots root strict u v e) :
    continueAt strict u e (probe root u) (fun _ => probe root v) =
      some (GuardField.continueAt u e (GuardField.probe u) (fun _ => GuardField.probe v)) := by
  apply join (at_probe h.1)
  intro ru good
  have p := h.2 ru good
  exact ⟨at_probe p.1,p.2⟩

theorem needed {y : Fp} (h : Needs root strict y) :
    member root strict y = some (GuardField.member y) := by
  simp only [member,GuardField.member]
  split
  · rfl
  · rename_i nonzero
    split
    · rfl
    · rename_i nonzeroY
      exact reached (h nonzero nonzeroY)

theorem requested {key : Bytes} (h : Required root strict key) :
    run root strict key = some (GuardDecision.strict key) := by
  by_cases width : key.length = 32
  · simp only [run,GuardDecision.strict,width,↓reduceDIte]
    cases c : GuardCanonical.run key with
    | false => simp only [Bool.false_and,Bool.false_eq_true,↓reduceIte]
    | true =>
      simp only [Bool.true_and,↓reduceIte]
      exact needed (h width c)
  · simp only [run,GuardDecision.strict,width,↓reduceDIte]

#print axioms at_probe
#print axioms at_final
#print axioms reached
#print axioms needed
#print axioms requested
#print axioms probe_failure
#print axioms final_failure
#print axioms early
#print axioms second
#print axioms probe_correct
#print axioms final_correct
#print axioms continue_correct
#print axioms member_correct
#print axioms correct

end Fastpq.Security.GuardPowerMember
