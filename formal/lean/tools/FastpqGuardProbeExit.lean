import FastpqGuardPair

/-! Words 156–189 of the strict key check. A rejected probe still
returns its stack, with a zero tag and the old payload left in place.
Only an unfinished instruction projection yields outer none. -/
namespace Fastpq.Security.GuardProbeExit
open StrictField (Fp)
open WideStack (Stack get put)
open DecoderRefinement (little writeLE)
open GuardOpening (Reg Ready u denom)
open GuardRootFrame (effect first second)
open GuardParent (copy spill)
open GuardPair (retain)
set_option maxRecDepth 24576
set_option maxHeartbeats 120000

/-- Two LDP/STP pairs followed by LDR X25. Capture the loaded words
when executing the instructions, once for the entire continuation. -/
@[noinline] def stash (s : Stack) (reg : Reg) : Stack × Reg :=
  let x9 := get s 616 8
  let x8 := get s 624 8
  let t := put s 328 (x8 ++ x9)
  let x9 := get t 632 8
  let x8 := get t 640 8
  let t := put t 344 (x9 ++ x8)
  let x25 := little (get t 648 8)
  (t,fun i => if i = 25 then x25 else reg i)

theorem stashed (s : Stack) (reg : Reg) : stash s reg = (spill s,retain reg s) := by
  let a := get s 624 8 ++ get s 616 8
  let b := get s 632 8 ++ get s 640 8
  have pair := (KeyStoreOps.adjacent s 328 a b).1
  have width : 328+a.length = 344 := by
    simp only [a,List.length_append,KeyStoreOps.width]
  rw [width] at pair
  have final : put (put s 328 a) 344 b = spill s := by
    rw [pair]
    simp only [a,b,GuardParent.spill,List.append_assoc]
  have read (p : Nat) (h : 344 ≤ p) : get (put s 328 a) p 8 = get s p 8 :=
    AffineFrame.apart _ _ _ _ _ (.inr (width ▸ h))
  simp only [stash]
  rw [read 632 (by decide),read 640 (by decide),final,GuardParent.spill_outside _ _ _ (by decide)]
  rfl

/-- LDUR Q0/Q1 at X21+56/+72, STP at X21 and the X8 tail.
The pair and the tail are captured before returning the new stack. -/
@[noinline] def move (s : Stack) (reg : Reg) : Stack × Option Reg :=
  let q0 := get s 616 16
  let q1 := get s 632 16
  let t := put s 560 (q0 ++ q1)
  let x8 := get t 648 8
  (put t 592 x8,some reg)

theorem moved (s : Stack) (reg : Reg) : move s reg = (copy s,some reg) := by
  have pair := (KeyStoreOps.adjacent s 560 (get s 616 16) (get s 632 16)).1
  rw [KeyStoreOps.width] at pair
  simp only [move]
  rw [← pair]
  rfl

def finish (reg : Reg) (s : Stack) : Stack × Option Reg :=
  if second s then move s reg else (s,none)

def next (origin slide : Nat) (reg : Reg) (a : Stack) : Option (Stack × Option Reg) :=
  if first a then
    let (t,r) := stash a reg
    (GuardFactor.invoke t (r 21) (r 29)).bind fun b =>
      (GuardRootFrame.execute ⟨origin,slide,r⟩ id b (r 29 - 216)).map (finish r)
  else some (a,none)

def run (origin slide : Nat) (s : Stack) (reg : Reg) : Option (Stack × Option Reg) :=
  (GuardRootFrame.execute ⟨origin,slide,reg⟩ id s (reg 29 - 136)).bind (next origin slide reg)

/-- Forget the stack only when projecting to the continuation at 190. -/
def continuing (m : Stack × Option Reg) := m.2.map fun r => (m.1,r)

theorem finished (reg : Reg) (a c : Stack) :
    continuing (finish (retain reg a) c) = GuardPair.finish reg a c := by
  unfold finish GuardPair.finish
  split
  · rw [moved]; rfl
  · rfl

theorem projection (origin slide : Nat) (s : Stack) (reg : Reg) :
    (run origin slide s reg).bind continuing = GuardPair.arrive origin slide s reg := by
  rw [run,GuardPair.arrive,Option.bind_assoc]
  apply congrArg
  funext a
  rw [next,GuardPair.next,stashed]
  split
  · rw [Option.bind_assoc]
    have fp : retain reg a 29 = reg 29 := rfl
    have base : retain reg a 21 = reg 21 := rfl
    rw [base,fp]
    apply congrArg
    funext b
    rw [GuardPair.probe]
    cases GuardRootFrame.execute ⟨origin,slide,retain reg a⟩ id b (reg 29 - 216) with
    | none => rfl
    | some c => exact finished reg a c
  · rfl

def secondInput (y : Fp) := GuardFactor.operand (denom y)

def initial (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (r : Option Fp) :=
  effect ⟨origin,slide,reg⟩ s 744 (u y) r

def prepared (origin slide : Nat) (s : Stack) (reg : Reg) (y r : Fp) :=
  GuardFactor.effect (spill (initial origin slide s reg y (some r))) (denom y)

def finalStack (origin slide : Nat) (s : Stack) (reg : Reg) (y r : Fp) (z : Option Fp) :=
  effect ⟨origin,slide,reg⟩ (prepared origin slide s reg y r) 664 (secondInput y) z

def outcome (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) : Option Fp → Option Fp → Stack × Option Reg
  | none,_ => (initial origin slide s reg y none,none)
  | some r,none => (finalStack origin slide s reg y r none,none)
  | some r,some z =>
    (copy (finalStack origin slide s reg y r (some z)),
      some (retain reg (initial origin slide s reg y (some r))))

theorem exact_run (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y) :
    run origin slide s reg =
      some (outcome origin slide s reg y (GuardRoot.run (u y)) (GuardRoot.run (secondInput y))) := by
  have ha : GuardPre.read s 744 = some (u y) := by
    rw [GuardPre.read,h.element,GuardPre.roundtrip]
  rw [run,h.base.2,show 880-136 = 744 by decide,
    GuardRootFrame.executed _ s 744 _ ha id (GuardRootFrame.current _ _ _ (by decide)),
    Option.bind_some,next,GuardRootFrame.first_eq]
  generalize GuardRoot.run (u y) = left
  cases left with
  | none => rfl
  | some r =>
    let a := initial origin slide s reg y (some r)
    have hd : get (spill a) 480 40 = GuardPre.bytes (denom y) := by
      unfold a initial
      rw [GuardParent.spill_outside _ _ _ (by decide),
        GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide),h.denominator]
    have hb := GuardFactor.result (spill a) (denom y)
    simp only [Option.isSome_some,↓reduceIte,stashed]
    change ((GuardFactor.invoke (spill a) (reg 21) (reg 29)).bind fun b =>
        (GuardRootFrame.execute ⟨origin,slide,retain reg a⟩ id b (reg 29-216)).map (finish (retain reg a))) = _
    rw [GuardFactor.returned _ _ _ _ h.base hd,Option.bind_some,GuardPair.after_stash,h.base.2,
      show 880-216 = 664 by decide,GuardRootFrame.executed _ _ _ _ hb id
        (GuardRootFrame.current _ _ _ (by decide)),Option.map_some,finish,GuardRootFrame.second_eq]
    unfold secondInput
    generalize GuardRoot.run (GuardFactor.operand (denom y)) = right
    cases right with
    | none => rfl
    | some z =>
      simp only [Option.isSome_some,↓reduceIte,moved]
      rfl

/-- All write ranges above the strict SP are accounted for. This
includes the words holding e and u as well as the saved pairs. -/
def Outside (i : Nat) :=
  304 ≤ i ∧ (i < 328 ∨ 360 ≤ i) ∧ (i < 560 ∨ 600 ≤ i) ∧
    (i < 608 ∨ 656 ≤ i) ∧ (i < 664 ∨ 744 ≤ i)

theorem initial_outside (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (r : Option Fp)
    (i : Nat) (h : Outside i) :
    initial origin slide s reg y r i = s i :=
  GuardRootFrame.other_byte _ _ _ _ _ _ h.1 h.2.2.2.1

theorem final_outside (origin slide : Nat) (s : Stack) (reg : Reg) (y r : Fp) (z : Option Fp)
    (i : Nat) (h : Outside i) :
    finalStack origin slide s reg y r z i = s i := by
  have rest (a : Stack) : GuardFactor.effect a (denom y) i = a i := by
    have sep := h.2.2.2.2
    exact (List.cons.inj (GuardFactor.other a (denom y) i 1 (by omega))).1
  rw [finalStack,GuardRootFrame.other_byte _ _ _ _ _ _ h.1 h.2.2.2.1,
    prepared,rest,GuardParent.spill_at _ _ h.2.1,initial_outside _ _ _ _ _ _ _ h]

theorem preserved (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (left right : Option Fp)
    (i : Nat) (h : Outside i) :
    (outcome origin slide s reg y left right).1 i = s i := by
  cases left with
  | none => exact initial_outside origin slide s reg y none i h
  | some r =>
    cases right with
    | none => exact final_outside origin slide s reg y r none i h
    | some z =>
      exact (GuardParent.copy_at _ i h.2.2.1).trans (final_outside origin slide s reg y r (some z) i h)

/-- X20 and X19 in the arithmetic helper point at the argument and
the option result. The root frame above them saves the strict caller's
FP, link and original X20/X19. -/
structure Saved (c : GuardRootCall.Context) (arg : Nat) (t : Stack) : Prop where
  frame : GuardRootCall.reload t = GuardRootCall.pairs c arg
  helper : ReturnSave.load t 64 = ((c.origin+arg).toUInt64,(c.origin+608).toUInt64)

private theorem saved_effect (c : GuardRootCall.Context) (s : Stack) (arg : Nat)
    (z : Fp) (o : Option Fp) : Saved c arg (effect c s arg z o) :=
  ⟨GuardRootFrame.restored c s arg z o,GuardRootFrame.private_slot c s arg z o⟩

private theorem saved_copy {c : GuardRootCall.Context} {arg : Nat} {s : Stack}
    (h : Saved c arg s) : Saved c arg (copy s) := by
  have frame : GuardRootCall.reload (copy s) = GuardRootCall.reload s := by
    simp (disch := decide) only [GuardRootCall.reload,ReturnSave.load,ChallengeStack.word,
      GuardParent.copy_outside]
  have helper : ReturnSave.load (copy s) 64 = ReturnSave.load s 64 := by
    simp (disch := decide) only [ReturnSave.load,ChallengeStack.word,GuardParent.copy_outside]
  exact ⟨frame.trans h.frame,helper.trans h.helper⟩

private theorem last_pairs (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp)
    (left right : Option Fp) :
    Saved ⟨origin,slide,reg⟩ (if left.isSome then 664 else 744)
      (outcome origin slide s reg y left right).1 := by
  cases left with
  | none => exact saved_effect ⟨origin,slide,reg⟩ s 744 (u y) none
  | some r =>
    have eq := saved_effect ⟨origin,slide,reg⟩
      (prepared origin slide s reg y r) 664 (secondInput y) right
    cases right with
    | none => exact eq
    | some z => exact saved_copy eq

/-- A failure of the first probe retains the link to word 159. Every
other path retains the link to word 183, including a failed second probe. -/
theorem saved (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y)
    (t : Stack) (out : Option Reg) (ok : run origin slide s reg = some (t,out)) :
    Saved ⟨origin,slide,reg⟩ (if (GuardRoot.run (u y)).isSome then 664 else 744) t := by
  have eq := (exact_run origin slide s reg y h).symm.trans ok
  have pairs := last_pairs origin slide s reg y (GuardRoot.run (u y))
    (GuardRoot.run (secondInput y))
  rw [Option.some.inj eq] at pairs
  exact pairs

theorem executed (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y) :
    ∃ t r, run origin slide s reg = some (t,r) ∧ (r.map fun q => (t,q)) = GuardPair.arrive origin slide s reg ∧
      ∀ i, 800 ≤ i → t i = s i := by
  have done := exact_run origin slide s reg y h
  have kept := preserved origin slide s reg y (GuardRoot.run (u y)) (GuardRoot.run (secondInput y))
  generalize outcome origin slide s reg y (GuardRoot.run (u y))
    (GuardRoot.run (secondInput y)) = m at kept done
  obtain ⟨t,r⟩ := m
  refine ⟨t,r,done,?_,?_⟩
  · rw [← projection,done]
    rfl
  · intro i lo
    exact kept i (by unfold Outside;omega)

/-- The zero at word 160 prevents both the spill and the second call.
The option's payload is still the one present at entry. -/
theorem rejected_first (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y)
    (failed : GuardRoot.run (u y) = none) :
    ∃ t, run origin slide s reg = some (t,none) ∧ get t 608 8 = writeLE 8 0 ∧
      get t 616 40 = get s 616 40 ∧ get t 328 32 = get s 328 32 ∧
      get t 664 80 = get s 664 80 := by
  refine ⟨initial origin slide s reg y none,?_,GuardRootFrame.tag _ _ _ _ none,
    GuardRootFrame.not_written ..,?_,?_⟩
  · rw [exact_run origin slide s reg y h,failed];rfl
  · exact GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide)
  · exact GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide)

/-- The second failure clears the tag at 608 without replacing the
first root at 616 or storing anything at the second root's destination.
The first four limbs remain in spill order at 328. -/
theorem rejected_second (origin slide : Nat) (s : Stack) (reg : Reg) (y r : Fp) (h : Ready s reg y)
    (passed : GuardRoot.run (u y) = some r) (failed : GuardRoot.run (secondInput y) = none) :
    ∃ t, run origin slide s reg = some (t,none) ∧ get t 608 8 = writeLE 8 0 ∧
      get t 616 40 = GuardPre.bytes r ∧ get t 560 40 = get s 560 40 ∧
      get t 328 32 = writeLE 8 r.raw.b ++ writeLE 8 r.raw.a ++
        writeLE 8 r.raw.c ++ writeLE 8 r.raw.d := by
  refine ⟨finalStack origin slide s reg y r none,?_,GuardRootFrame.tag _ _ _ _ none,?_,?_,?_⟩
  · rw [exact_run origin slide s reg y h,passed,failed];rfl
  · rw [finalStack,GuardRootFrame.not_written,prepared,
      GuardFactor.other _ _ _ _ (by decide),GuardParent.spill_outside _ _ _ (by decide),
      initial,GuardRootFrame.payload]
  · rw [finalStack,GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide),
      prepared,GuardFactor.other _ _ _ _ (by decide),GuardParent.spill_outside _ _ _ (by decide),
      initial,GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide)]
  · rw [finalStack,GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide),
      prepared,GuardFactor.other _ _ _ _ (by decide)]
    exact GuardParent.spill_eq _ _ (GuardRootFrame.payload ..)

theorem accepted (origin slide : Nat) (s : Stack) (reg : Reg) (y r z : Fp) (h : Ready s reg y)
    (left : GuardRoot.run (u y) = some r) (right : GuardRoot.run (secondInput y) = some z) :
    ∃ t q, run origin slide s reg = some (t,some q) ∧ GuardPair.Live t q y r z ∧
      get t 608 8 = writeLE 8 1 ∧ get t 616 40 = GuardPre.bytes z ∧
      get t 560 40 = GuardPre.bytes z ∧ q 25 = r.raw.e := by
  refine ⟨copy (finalStack origin slide s reg y r (some z)),
    retain reg (initial origin slide s reg y (some r)),?_,
    (GuardPair.surviving origin slide s reg y r z h).1,?_,?_,?_,?_⟩
  · rw [exact_run origin slide s reg y h,left,right];rfl
  · rw [GuardParent.copy_outside _ _ _ (by decide)]
    exact GuardRootFrame.tag _ _ _ _ (some z)
  · rw [GuardParent.copy_outside _ _ _ (by decide)]
    exact GuardRootFrame.payload ..
  · exact GuardParent.copy_eq _ _ (GuardRootFrame.payload ..)
  · exact GuardParent.saved_eq _ _ (GuardRootFrame.payload ..)

structure Checked : Prop where
  sites : GuardParent.Linked
  spill : ∀ s reg, stash s reg = (GuardParent.spill s,retain reg s)
  copy : ∀ s reg, move s reg = (GuardParent.copy s,some reg)
  projection : ∀ origin slide s reg,
    (run origin slide s reg).bind continuing = GuardPair.arrive origin slide s reg
  savedPairs : ∀ origin slide s reg y, Ready s reg y →
    ∀ t out, run origin slide s reg = some (t,out) →
      Saved ⟨origin,slide,reg⟩ (if (GuardRoot.run (u y)).isSome then 664 else 744) t
  exit : ∀ origin slide s reg y, Ready s reg y →
    ∃ t r, run origin slide s reg = some (t,r) ∧ (r.map fun q => (t,q)) = GuardPair.arrive origin slide s reg ∧
      ∀ i, 800 ≤ i → t i = s i
  rejectedFirst : ∀ origin slide s reg y, Ready s reg y → GuardRoot.run (u y) = none →
    ∃ t, run origin slide s reg = some (t,none) ∧ get t 608 8 = writeLE 8 0 ∧
      get t 616 40 = get s 616 40 ∧ get t 328 32 = get s 328 32 ∧
      get t 664 80 = get s 664 80
  rejectedSecond : ∀ origin slide s reg y r, Ready s reg y → GuardRoot.run (u y) = some r →
    GuardRoot.run (secondInput y) = none →
    ∃ t, run origin slide s reg = some (t,none) ∧ get t 608 8 = writeLE 8 0 ∧
      get t 616 40 = GuardPre.bytes r ∧ get t 560 40 = get s 560 40 ∧
      get t 328 32 = writeLE 8 r.raw.b ++ writeLE 8 r.raw.a ++
        writeLE 8 r.raw.c ++ writeLE 8 r.raw.d
  passed : ∀ origin slide s reg y r z, Ready s reg y → GuardRoot.run (u y) = some r →
    GuardRoot.run (secondInput y) = some z →
    ∃ t q, run origin slide s reg = some (t,some q) ∧ GuardPair.Live t q y r z ∧
      get t 608 8 = writeLE 8 1 ∧ get t 616 40 = GuardPre.bytes z ∧
      get t 560 40 = GuardPre.bytes z ∧ q 25 = r.raw.e

theorem checked : Checked :=
  ⟨GuardParent.linked,stashed,moved,projection,saved,executed,rejected_first,rejected_second,accepted⟩

end Fastpq.Security.GuardProbeExit
