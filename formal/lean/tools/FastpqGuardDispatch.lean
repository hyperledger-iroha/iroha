import FastpqGuardSequence

/-! Carry the caller's registers through words 190–355. The first FP
load uses coordinates relative to the strict SP. X19 and X20 come from
the decoded instructions, as do the two unmasked carries in X21 and X22.
The two intervening products affect the stack slots they return. -/
namespace Fastpq.Security.GuardDispatch
open GuardInlineOps (State run put packA twiceU plusU packB subtract twiceRoot)
open GuardLive (place)
open GuardHandoff (view coefficient fourfold)
open GuardOpening (Reg e u)
open GuardParent (state)
open StrictField (Fp)
open WideStack (Stack)
set_option maxRecDepth 24576
set_option maxHeartbeats 140000

def before (s : State) :=
  let a := run s packA
  run (put a 29 (a.r 29 - 304)) twiceU

def middle (s : State) (c : Fp) := run (place (before s) 304 c.raw) plusU
def fourth (s : State) (c : Fp) := run (middle s c) packB
def finish (a : State) (p : Fp) := run (run (place a 400 p.raw) subtract) twiceRoot

def terminal (s : State) (c p : Fp) :=
  GuardHandoff.finalState (GuardLive.finish s c p)

private theorem retained (s : State) (i v : Nat) (h : s.r i = v) : put s i v = s := by
  have eq : (fun j => if j = i then v else s.r j) = s.r := by
    funext j
    by_cases k : j = i
    · subst j; simp [h]
    · simp [k]
  exact congrArg (fun r => State.mk r s.mem) eq

theorem before_eq (s : State) (masks : GuardWiring.beforeA s = s) (fp : s.r 29 = 880) :
    before s = GuardLive.twiceState (GuardLive.first s) := by
  have h : (run s packA).r 29 = 880 := fp
  have k : (put (run s packA) 29 576).r 14 = 19 := by rfl
  simp only [before,GuardLive.twiceState,GuardLive.first,masks,h,
    show 880-304 = 576 by decide,retained _ _ _ k]

theorem middle_eq (s : State) (c : Fp) (masks : GuardWiring.beforeA s = s)
    (fp : s.r 29 = 880) : middle s c = GuardLive.middle s c := by
  rw [middle,before_eq _ masks fp]
  rfl

theorem fourth_eq (s : State) (c : Fp) (masks : GuardWiring.beforeA s = s)
    (fp : s.r 29 = 880) : fourth s c = GuardLive.second (GuardLive.middle s c) := by
  have h : (GuardLive.middle s c).r 14 = 19 := by rfl
  rw [fourth,middle_eq s c masks fp,GuardLive.second,retained _ _ _ h]

private theorem balanced (s : State) (h : s.r 20 = GuardCarry.base+1) :
    GuardInline.bias s = s := by
  have eq : GuardInline.bias s = put s 20 (GuardCarry.base+1) := by
    have k : (fun i => if i = 20 then GuardCarry.base+1 else
        if i = 20 then 2^64-37 else s.r i) = (put s 20 (GuardCarry.base+1)).r := by
      funext i
      by_cases hi : i = 20 <;> simp [hi,put]
    exact congrArg (fun r => State.mk r s.mem) k
  exact eq.trans (retained _ _ _ h)

private theorem sub (s : State) (c p : Fp) (bias : s.r 20 = GuardCarry.base+1) :
    let a := place (GuardLive.second (GuardLive.middle s c)) 400 p.raw
    GuardInline.beforeSub a = a := by
  intro a
  have b : a.r 20 = GuardCarry.base+1 := bias
  have k : a.r 19 = 19 := by rfl
  have d : a.r 29 = 576 := by rfl
  rw [GuardInline.beforeSub,balanced a b,retained _ _ _ k,retained _ _ _ d]

theorem finish_eq (s : State) (c p : Fp) (masks : GuardWiring.beforeA s = s)
    (fp : s.r 29 = 880) (bias : s.r 20 = GuardCarry.base+1) :
    finish (fourth s c) p = terminal s c p := by
  have k : (GuardLive.finish s c p).r 19 = 19 := by rfl
  rw [finish,fourth_eq _ _ masks fp,terminal,GuardHandoff.finalState,retained _ _ _ k,
      GuardLive.finish,GuardLive.subState,sub _ _ _ bias]

private theorem afterSum (a : State) (p : Fp) :
    let t := GuardHandoff.finalState (GuardLive.subState (place (GuardLive.second a) 400 p.raw))
    t.r 19 = 19 ∧ t.r 20 = GuardCarry.base+1 ∧ t.r 21 = a.r 21 ∧
    t.r 22 = a.r 22 ∧ t.r 27 = a.r 27 ∧ t.r 28 = a.r 28 ∧ t.r 29 = 576 := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

private theorem carry (a : State) (c : Fp) :
    (GuardLive.sumState (place (GuardLive.twiceState a) 304 c.raw)).r 22 = a.r 22 := by
  rfl

/-- The values saved by the next callee. X22 is still the result of
word 203. X21 retains the carry at word 262. X19 comes from word 278. -/
theorem outgoing (s : State) (c p : Fp) :
    let t := terminal s c p
    let a := GuardLive.middle s c
    t.r 19 = 19 ∧ t.r 20 = GuardCarry.base+1 ∧ t.r 21 = a.r 21 ∧
    t.r 22 = (GuardLive.first s).r 22 ∧ t.r 27 = a.r 27 ∧ t.r 28 = a.r 28 ∧
    t.r 29 = 576 := by
  have k : (GuardLive.middle s c).r 22 = (GuardLive.first s).r 22 := carry (GuardLive.first s) c
  simp only [terminal,GuardLive.finish,← k]
  exact afterSum (GuardLive.middle s c) p

def evaluate (t : Stack) (reg : Reg) : Option State := do
  let s := state t reg
  let x ← GuardPre.read (view s t) GuardPre.eSlot
  let a := fourth s (coefficient x)
  let k ← GuardPre.read (view a t) GuardPre.wpSlot
  let z ← GuardPre.read (view a t) GuardHandoff.zSlot
  return finish a (GuardProduct.run k z)

def endState (t : Stack) (reg : Reg) (y z : Fp) :=
  terminal (state t reg) (coefficient (e y)) (GuardProduct.run (fourfold (e y)) z)

private theorem reads {α : Type} (a : Option Fp) (b c : Fp → Option Fp)
    (next : Fp → Fp → Fp → Option α) (x k z : Fp)
    (h : a = some x) (i : b x = some k) (j : c x = some z) :
    (do let e ← a; let four ← b e; let root ← c e; next e four root) = next x k z := by
  simp only [h,i,j,Option.bind_eq_bind,Option.bind_some]

theorem evaluated (t : Stack) (reg : Reg) (y r z : Fp) (h : GuardPair.Live t reg y r z) :
    evaluate t reg = some (endState t reg y z) := by
  let s := state t reg
  let x := e y
  let c := coefficient x
  have a := GuardHandoff.input s t 216 x (by decide) h.offset
  have b := GuardHandoff.prepared s t (u y) x r c z h.input h.element h.firstRoot h.secondRoot
  have q := fourth_eq s c h.masks h.frame
  have first := b.1
  have second := b.2
  rw [← q] at first second
  have done := reads (GuardPre.read (view s t) GuardPre.eSlot)
    (fun e => GuardPre.read (view (fourth s (coefficient e)) t) GuardPre.wpSlot)
    (fun e => GuardPre.read (view (fourth s (coefficient e)) t) GuardHandoff.zSlot)
    (fun e k z => some (finish (fourth s (coefficient e)) (GuardProduct.run k z)))
    x (fourfold x) z a first second
  exact done.trans (congrArg some (finish_eq s c (GuardProduct.run (fourfold x) z)
    h.masks h.frame h.bias))

theorem invoked (t stack : Stack) (reg : Reg) (y r z : Fp) (h : GuardPair.Live t reg y r z) :
    GuardPreReturn.run (state t reg) stack =
      GuardPre.invoke (view (endState t reg y z) stack) := by
  let s := state t reg
  let x := e y
  have a := GuardHandoff.input s stack 216 x (by decide) h.offset
  have b := GuardHandoff.prepared s stack (u y) x r (coefficient x) z
    h.input h.element h.firstRoot h.secondRoot
  exact reads (GuardPre.read (view s stack) GuardPre.eSlot)
    (fun e => GuardPre.read (GuardHandoff.frame s stack e) GuardPre.wpSlot)
    (fun e => GuardPre.read (GuardHandoff.frame s stack e) GuardHandoff.zSlot)
    (fun e k z => GuardPre.invoke (GuardPreReturn.target s stack e k z))
    x (fourfold x) z a b.1 b.2

end Fastpq.Security.GuardDispatch
