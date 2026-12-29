import FastpqGuardStrict

/-! From the successful second root in is_strict_encoding through the
call at word 359. The parent limb frame and the child's byte stack share
an address space. The child owns the first 304 bytes. The caller's local
slots occupy the following 496 bytes. -/
namespace Fastpq.Security.GuardHandoff
open StrictField (Fp Limbs)
open GuardInlineOps (State load put run)
open WideStack (Stack get)
open GuardLive (first twiceState sumState second middle subState finish rootBefore)
open GuardPre (read wpSlot upSlot eSlot)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24576
set_option maxHeartbeats 800000

/-- A byte view of every aligned limb of the caller, leaving the child's
workspace and the saved-register area at their original contents. -/
def view (s : State) (stack : Stack) : Stack := fun i =>
  if 304 ≤ i ∧ i < 800 then
    let p := i-304
    (writeLE 8 (s.mem (p/8*8)))[p%8]?.getD 0
  else stack i

def packed (x : Limbs) :=
  writeLE 8 x.a ++ writeLE 8 x.b ++ writeLE 8 x.c ++ writeLE 8 x.d ++ writeLE 8 x.e

def zSlot := 304+256

theorem outside (s : State) (stack : Stack) (i : Nat) (h : i < 304 ∨ 800 ≤ i) :
    view s stack i = stack i := by
  unfold view
  split <;> first | omega | rfl

theorem slot (s : State) (stack : Stack) (p : Nat)
    (atSlot : p = 216 ∨ p = 256 ∨ p = 304 ∨ p = 360) :
    get (view s stack) (304+p) 40 = packed (load s p) := by
  rcases atSlot with rfl|rfl|rfl|rfl <;> rfl

theorem input (s : State) (stack : Stack) (p : Nat) (x : Fp)
    (atSlot : p = 216 ∨ p = 256 ∨ p = 304 ∨ p = 360)
    (h : load s p = x.raw) :
    read (view s stack) (304+p) = some x := by
  rw [GuardPre.read,slot s stack p atSlot,h]
  exact GuardPre.roundtrip x

def finalState (t : State) := run (put t 19 19) GuardInlineOps.twiceRoot

private theorem keptFirst (s : State) :
    load (first s) 216 = load s 216 ∧ load (first s) 256 = load s 256 := ⟨rfl,rfl⟩

private theorem keptTwice (s : State) :
    load (twiceState s) 216 = load s 216 ∧ load (twiceState s) 256 = load s 256 := ⟨rfl,rfl⟩

private theorem keptSum (s : State) (c : Fp) :
    load (sumState (GuardLive.place s 304 c.raw)) 216 = load s 216 ∧
    load (sumState (GuardLive.place s 304 c.raw)) 256 = load s 256 := ⟨rfl,rfl⟩

private theorem keptSecond (s : State) :
    load (second s) 216 = load s 216 ∧ load (second s) 256 = load s 256 := ⟨rfl,rfl⟩

theorem earlier (s : State) (c : Fp) :
    load (second (middle s c)) 216 = load s 216 ∧
    load (second (middle s c)) 256 = load s 256 := by
  have a := keptFirst s
  have b := keptTwice (first s)
  have d := keptSum (twiceState (first s)) c
  have f := keptSecond (middle s c)
  exact ⟨f.1.trans (d.1.trans (b.1.trans a.1)),f.2.trans (d.2.trans (b.2.trans a.2))⟩

private theorem keptDiff (s : State) (p : Fp) :
    load (subState (GuardLive.place s 400 p.raw)) 216 = load s 216 := by rfl

private theorem keptRoot (s : State) :
    load (finalState s) 216 = load s 216 ∧ load (finalState s) 360 = load s 360 := ⟨rfl,rfl⟩

theorem retained (s : State) (c p : Fp) :
    load (finalState (finish s c p)) 216 = load s 216 ∧
    load (finalState (finish s c p)) 360 = load (finish s c p) 360 := by
  have a := keptRoot (finish s c p)
  exact ⟨a.1.trans ((keptDiff (second (middle s c)) p).trans (earlier s c).1),a.2⟩

/-- Only these 120 bytes cross the call as field inputs. Slice writes
may overlap other temporary values in the caller. -/
def call (s : State) (stack : Stack) :=
  (GuardPre.invoke (view s stack)).map Prod.snd

theorem called (s : State) (stack : Stack) (x y e : Fp)
    (a : load s 360 = x.raw) (b : load s 304 = y.raw) (c : load s 216 = e.raw) :
    call s stack = some (GuardField.finalTest x y e) := by
  refine GuardPre.fromBytes (view s stack) x y e ?_ ?_ ?_
  · rw [GuardPre.upSlot,slot s stack 360 (by decide),a]
    rfl
  · rw [GuardPre.wpSlot,slot s stack 304 (by decide),b]
    rfl
  · rw [GuardPre.eSlot,slot s stack 216 (by decide),c]
    rfl

def difference (u c p : Fp) :=
  GuardCarry.sub (GuardCarry.add (GuardCarry.double u) c) p

theorem supplied (s : State) (stack : Stack) (u e r c p : Fp)
    (a : GuardWiring.inputA s = e.raw) (b : load s 440 = u.raw)
    (d : rootBefore s = r.raw) (h : load s 216 = e.raw) :
    call (finalState (finish s c p)) stack =
      some (GuardField.finalTest (difference u c p) (GuardCarry.double r) e) := by
  have slots := GuardLive.joined s e u r c p a b d
  have keep := retained s c p
  exact called (finalState (finish s c p)) stack (difference u c p) (GuardCarry.double r) e (keep.2.trans slots.2.1) slots.2.2 (keep.1.trans h)

def coefficient (e : Fp) := GuardProduct.run GuardConstants.coefficient (GuardField.once e)

def combine (a : Option Fp) (b c : Fp → Option Fp)
    (next : Fp → Fp → Fp → Option Bool) : Option Bool := do
  let e ← a
  let four ← b e
  let z ← c e
  next e four z

theorem combine_some (a : Option Fp) (b c : Fp → Option Fp)
    (next : Fp → Fp → Fp → Option Bool) (e four z : Fp)
    (h : a = some e) (i : b e = some four) (k : c e = some z) :
    combine a b c next = next e four z := by
  simp only [combine,h,i,k,Option.bind_eq_bind,Option.bind_some]

def frame (s : State) (stack : Stack) (e : Fp) :=
  view (second (middle s (coefficient e))) stack

def last (s : State) (stack : Stack) (e four z : Fp) :=
  call (finalState (finish s (coefficient e) (GuardProduct.run four z))) stack

/-- Word 239 squares the copy of e. Word 244 replaces it with the
coefficient product. Word 293 reads the packed double and the second
root from their live slots. No product results are parameters. -/
def replay (s : State) (stack : Stack) : Option Bool :=
  combine (GuardPre.read (view s stack) eSlot)
    (fun e => GuardPre.read (frame s stack e) wpSlot)
    (fun e => GuardPre.read (frame s stack e) zSlot)
    (last s stack)

def fourfold (e : Fp) := GuardCarry.double (GuardCarry.double e)

theorem prepared (s : State) (stack : Stack) (u e r c z : Fp)
    (a : GuardWiring.inputA s = e.raw) (b : load s 440 = u.raw)
    (d : rootBefore s = r.raw) (k : load s 256 = z.raw) :
    let t := second (middle s c)
    GuardPre.read (view t stack) wpSlot = some (fourfold e) ∧
    GuardPre.read (view t stack) zSlot = some z := by
  have slots := GuardLive.joined s e u r c z a b d
  exact ⟨input _ _ 304 (fourfold e) (by decide) slots.1,
    input _ _ 256 z (by decide) ((earlier s c).2.trans k)⟩

theorem completed (s : State) (stack : Stack) (u e r z : Fp)
    (a : GuardWiring.inputA s = e.raw) (b : load s 440 = u.raw)
    (d : rootBefore s = r.raw) (h : load s 216 = e.raw) (k : load s 256 = z.raw) :
    replay s stack = some (GuardField.continueAt u e (some r) (fun _ => some z)) := by
  have he : GuardPre.read (view s stack) eSlot = some e := input s stack 216 e (by decide) h
  have w := prepared s stack u e r (coefficient e) z a b d k
  have eq := combine_some (GuardPre.read (view s stack) eSlot)
    (fun e => GuardPre.read (frame s stack e) wpSlot)
    (fun e => GuardPre.read (frame s stack e) zSlot)
    (last s stack) e (fourfold e) z he w.1 w.2
  have done := supplied s stack u e r (coefficient e) (GuardProduct.run (fourfold e) z) a b d h
  unfold GuardField.continueAt
  unfold difference coefficient fourfold at done
  exact eq.trans done

theorem agrees (s : State) (stack : Stack) (u e r z : Fp)
    (a : GuardWiring.inputA s = e.raw) (b : load s 440 = u.raw)
    (d : rootBefore s = r.raw) (h : load s 216 = e.raw) (k : load s 256 = z.raw) :
    replay s stack = some (GuardStrict.after GuardStrict.actual u e (some r) (fun _ => some z)) := by
  rw [GuardStrict.implementation,GuardStrict.after_eq]
  exact completed s stack u e r z a b d h k

structure Checked : Prop where
  preserved : ∀ s stack i, i < 304 ∨ 800 ≤ i → view s stack i = stack i
  bytes : ∀ s stack p, p = 216 ∨ p = 256 ∨ p = 304 ∨ p = 360 →
    get (view s stack) (304+p) 40 = packed (load s p)
  result : ∀ (s : State) (stack : Stack) (u e r z : Fp),
    GuardWiring.inputA s = e.raw → load s 440 = u.raw → rootBefore s = r.raw →
    load s 216 = e.raw → load s 256 = z.raw →
    replay s stack = some (GuardStrict.after GuardStrict.actual u e (some r) (fun _ => some z))

theorem checked : Checked := ⟨outside,slot,agrees⟩

end Fastpq.Security.GuardHandoff
