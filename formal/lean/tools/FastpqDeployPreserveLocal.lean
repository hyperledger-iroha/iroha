import FastpqDeployAdmissionEntry

/-! Conservative destination projection for a single local arm64 step.
The instruction may put arbitrary values at every listed destination.
The BL step accounts for writing LR. Callee instructions, including
nested saves and reloads, have their own steps. -/
namespace Fastpq.Security.DeployPreserve
open GuardSave (Bank)
open DeployReloc (body update)
set_option maxRecDepth 42000
set_option maxHeartbeats 4800000

/-- For integer data processing, conservatively include Rd even when
a flag comparison discards its result. Treat every pair as potentially
updating the base and both destinations, including stores. Indexed
loads also include the base. Include LR for every direct branch. -/
def destinations (w : Nat) : Option (List Nat) :=
  let top := w / 2^21
  let op := w / 2^25 % 16
  let d := w%32
  let base := w/32%32
  let second := w/1024%32
  if op == 5 || op == 13 || op == 8 || op == 9 then some [d]
  else if top == 0x546 || top == 0x548 || top == 0x54a || top == 0x54d ||
      top == 0x568 || top == 0x56a then some [d,second,base]
  else if top == 0x7c3 || top == 0x7c8 || top == 0x7ca || top == 0x1ca ||
      top == 0x1ec || top == 0x1ee then some [d,base]
  else if w/2^26 == 5 || w/2^26 == 37 then some [30]
  else if w/2^24 == 0x54 || w/2^24 == 0xb4 || w/2^24 == 0xb5 ||
      w == 0xd65f03c0 then some []
  else if top == 0x271 || top == 0x378 then some [d]
  else none

def protectedPair (w : Nat) :=
  (destinations w).any (fun dst => !(dst.contains 27 || dst.contains 28))

theorem body_ok : body.all protectedPair = true := by decide +kernel
theorem update_ok : update.all protectedPair = true := by decide +kernel

def retire (w : Nat) (before writes : Bank) : Option Bank :=
  (destinations w).map fun ds => fun i => if ds.contains i then writes i else before i

theorem saved_pair {w : Nat} {r t : Bank} (writes : Bank)
    (ok : protectedPair w = true) (step : retire w r writes = some t) :
    t 27 = r 27 ∧ t 28 = r 28 := by
  unfold retire at step
  unfold protectedPair at ok
  cases h : destinations w with
  | none => rw [h] at step; cases step
  | some ds =>
    rw [h] at step ok
    simp only [Option.map_some,Option.some.injEq] at step
    subst t
    change (!(ds.contains 27 || ds.contains 28)) = true at ok
    simp only [Bool.not_eq_true',Bool.or_eq_false_iff] at ok
    simp only [ok.1,ok.2,Bool.false_eq_true,↓reduceIte,and_self]

inductive Local : Bank → Bank → Prop
  | one {r t w} (writes : Bank) (site : w ∈ body ∨ w ∈ update)
      (step : retire w r writes = some t) : Local r t
  | refl (r : Bank) : Local r r
  | trans {r t u : Bank} (left : Local r t) (right : Local t u) : Local r u

theorem local_pair {r t : Bank} (trace : Local r t) : t 27 = r 27 ∧ t 28 = r 28 := by
  induction trace with
  | one writes site step =>
    refine saved_pair writes ?_ step
    rcases site with i|i
    · exact List.all_eq_true.mp body_ok _ i
    · exact List.all_eq_true.mp update_ok _ i
  | refl => exact ⟨rfl,rfl⟩
  | trans _ _ a b => exact ⟨b.1.trans a.1,b.2.trans a.2⟩

theorem reached {disk s t proc} (loaded : DeployAdmission.Loaded disk s t proc)
    {ws : List Nat} (read : ContextLink.words proc t.pc 5822 = some ws)
    {w : Nat} (inside : w ∈ ws) {r t' : Bank} (writes : Bank)
    (step : retire w r writes = some t') : Local r t' := by
  have eq := Option.some.inj (read.symm.trans
    (loaded.fetched.trans (loaded.shifted.trans DeployRelink.linked)))
  exact Local.one writes (Or.inl (eq ▸ inside)) step

#print axioms body_ok
#print axioms update_ok
#print axioms saved_pair
#print axioms local_pair
#print axioms reached
end Fastpq.Security.DeployPreserve
