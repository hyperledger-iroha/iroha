import FastpqGuardRootCall
import FastpqGuardPre

/-! Evaluate the root's decoded flow on the strict caller's byte stack.
The read-only view of the argument can be the entry bytes or the current
stack. The frame theorem proves they give the same execution at both
call sites. Product and square both save X20 and X19 immediately
below the 224-byte frame.
TODO: refine the private workspace inside the power call. -/
namespace Fastpq.Security.GuardRootFrame
open StrictField (Fp)
open GuardRootCall (Context save saved_outside pairs)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open GuardPre (read write bytes)
open GuardRootPlan (Flow Op thenDo)
open GuardRootOps (input)
open GuardText (correctionEntry strictEntry)
set_option maxRecDepth 24576
set_option maxHeartbeats 2000000

/-- Product and square push the root helper's live input and output
pointers. These two words persist below the root SP on return. -/
def spill (origin arg : Nat) (s : Stack) : Stack :=
  ReturnSave.store s 64 ((origin+arg).toUInt64,(origin+608).toUInt64)

theorem spill_other (origin arg : Nat) (s : Stack) (p n : Nat)
    (sep : p+n ≤ 64 ∨ 80 ≤ p) : get (spill origin arg s) p n = get s p n :=
  ReturnSave.elsewhere _ _ _ _ _ sep

/-- Every access to the borrowed input is through this function.
The mutable local slots are always read from the current stack. -/
abbrev View := Stack → Stack

def source (b : View) (arg : Nat) (s : Stack) (p : Nat) :=
  if p = input then read (b s) arg
  else if p = correctionEntry then some GuardConstants.correction
  else read s p

/-- Words 6–9 and 17–20 load Q0 and Q1, store the pair, then load
and store X8. At 91–95 the two vector stores are separate. -/
def transfer (v : Stack) (s : Stack) (dst src : Nat) :=
  let q0 := get v src 16
  let q1 := get v (src+16) 16
  let t := put (put s dst q0) (dst+16) q1
  put t (dst+32) (get v (src+32) 8)

theorem transferred (v s : Stack) (dst src : Nat) :
    transfer v s dst src = put s dst (get v src 40) := by
  rw [transfer,(KeyStoreOps.halves ..).1]
  have e : get v src 32 ++ get v (src+32) 8 = get v src 40 := by
    unfold WideStack.get
    rw [show 40 = 32+8 by decide,List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  have u := (KeyStoreOps.adjacent s dst (get v src 32) (get v (src+32) 8)).1
  rw [KeyStoreOps.width,e] at u
  exact u

/-- Capture the vectors and scalar in the returned option so looking up
a byte of the new stack does not repeat its predecessor's full copy.
Only the first copy has a borrowed source. -/
def moved (b : View) (arg : Nat) (s : Stack) (d p : Nat) : Option Stack :=
  let ext := p = input
  let v := if ext then b s else s
  let a := if ext then arg else p
  let q0 := get v a 16
  let q1 := get v (a+16) 16
  let t := put (put s d q0) (d+16) q1
  let x8 := get (if ext then v else t) (a+32) 8
  some (put t (d+32) x8)

theorem move_eq (b : View) (arg : Nat) (s : Stack) (d p : Nat) :
    moved b arg s d p =
      if p = input then some (transfer (b s) s d arg) else some (GuardPre.copy s d p) := by
  by_cases h : p = input <;> simp [moved,h,transfer,GuardPre.copy]

def applyOp (origin : Nat) (b : View) (arg : Nat) (s : Stack) : Op → Option Stack
  | .copy d p => moved b arg s d p
  | .power d p => do return write s d (GuardPower.run (← source b arg s p))
  | .product d p q => do
    return write (spill origin arg s) d (GuardProduct.run (← source b arg s p) (← source b arg s q))
  | .square d p n => do
    let y := GuardSquare.run (← source b arg s p) n
    return write (write (spill origin arg s) p y) d y
  | .pack d p => do return put s d (GuardPack.run (← source b arg s p))
  | .negate d p => do return write s d (GuardRoot.negate (← source b arg s p))

def publish (s : Stack) (tag : Nat) := put s 608 (writeLE 8 tag)

def eval (origin : Nat) (b : View) (arg : Nat) (s : Stack) : Flow → Option Stack
  | .step op rest => (applyOp origin b arg s op).bind fun t => eval origin b arg t rest
  | .test p q yes no => if GuardPre.compareAt s p q then eval origin b arg s yes else eval origin b arg s no
  | .publish tag => some (publish s tag)

def execute (ctx : Context) (b : View) (s : Stack) (arg : Nat) :=
  (GuardRootPlan.decode GuardText.root).bind (eval ctx.origin b arg (save ctx s arg))

def invoke (ctx : Context) (s : Stack) (arg : Nat) := execute ctx (fun _ => s) s arg

theorem same_execute (c d : Context) (s : Stack) (arg : Nat)
    (same : GuardRootCall.pairs c arg = GuardRootCall.pairs d arg) (origin : c.origin = d.origin) :
    execute c id s arg = execute d id s arg := by
  have eq : save c s arg = save d s arg :=
    congrArg (fun r : ReturnSave.Row × ReturnSave.Row =>
      ReturnSave.store (ReturnSave.store s 272 r.2) 288 r.1) same
  rw [execute,execute,eq,origin]

def candidate (z : Fp) := GuardProduct.run (GuardPower.run z) z

def square (z : Fp) := GuardSquare.run (candidate z) 1

def direct (z : Fp) := GuardCompare.run (square z) z

def correct (z : Fp) := GuardCompare.run (square z) (GuardRoot.negate z)

def adjusted (z : Fp) := GuardProduct.run (candidate z) GuardConstants.correction

/-- Stack at the first branch, including the destructive square and both
packed representations. The caller input has been copied at entry. -/
def primary (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :=
  let t := put (save ctx s arg) 160 (get s arg 40)
  let t := write t 120 (GuardPower.run z)
  let t := write (spill ctx.origin arg t) 80 (candidate z)
  let t := write t 160 (candidate z)
  let t := write (write (spill ctx.origin arg t) 160 (square z)) 120 (square z)
  put (put t 240 (GuardPack.run (square z))) 160 (GuardPack.run z)

/-- Stack at the second branch. The candidate at 80 is still live. -/
def secondary (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :=
  let t := write (primary ctx s arg z) 160 (GuardRoot.negate z)
  put (put t 208 (GuardPack.run (square z))) 240 (GuardPack.run (GuardRoot.negate z))

def scratch (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :=
  if direct z then primary ctx s arg z else secondary ctx s arg z

def effect (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) : Stack :=
  let t := scratch ctx s arg z
  match o with
  | none => publish t 0
  | some x => publish (write t 616 x) 1

theorem decision (z : Fp) :
    GuardRoot.run z = if direct z then some (candidate z)
      else if correct z then some (adjusted z) else none := by
  rw [GuardRoot.run,GuardRoot.decoded,Option.bind_some]
  rfl

theorem compare_buffers (s : Stack) (p q : Nat) (x y : Fp)
    (sep : p+32 ≤ q ∨ q+32 ≤ p) :
    GuardPre.compareAt (put (put s p (GuardPack.run x)) q (GuardPack.run y)) p q =
      GuardCompare.run x y := by
  rw [GuardPre.compareAt,AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered y).1];exact sep),
    AffineFrame.read _ _ _ _ (GuardPack.recovered x).1,
    AffineFrame.read _ _ _ _ (GuardPack.recovered y).1]
  rfl

theorem primary_test (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    GuardPre.compareAt (primary ctx s arg z) 240 160 = direct z :=
  compare_buffers _ _ _ _ _ (by decide)

theorem secondary_test (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    GuardPre.compareAt (secondary ctx s arg z) 208 240 = correct z :=
  compare_buffers _ _ _ _ _ (by decide)

/-- Frame conditions on the address ranges occupied by scratch outputs. -/
def Keeps (s t : Stack) : Prop :=
  ∀ p n, p+n ≤ 64 ∨ 272 ≤ p → get t p n = get s p n

theorem Keeps.writeBelow {s t : Stack} (h : Keeps s t) {q : Nat} {bs : Bytes}
    (lo : 80 ≤ q) (hi : q+bs.length ≤ 272) : Keeps s (put t q bs) := by
  intro p n sep
  rw [AffineFrame.apart _ _ _ _ _ (by omega),h _ _ sep]

theorem Keeps.field {s t : Stack} (h : Keeps s t) {q : Nat} {x : Fp}
    (lo : 80 ≤ q) (hi : q+40 ≤ 272) : Keeps s (write t q x) :=
  h.writeBelow lo (by rw [GuardPre.width];exact hi)

theorem Keeps.packed {s t : Stack} (h : Keeps s t) {q : Nat} {x : Fp}
    (lo : 80 ≤ q) (hi : q+32 ≤ 272) : Keeps s (put t q (GuardPack.run x)) :=
  h.writeBelow lo (by rw [(GuardPack.recovered x).1];exact hi)

theorem Keeps.spilled {s t : Stack} (h : Keeps s t) (origin arg : Nat) :
    Keeps s (spill origin arg t) := by
  intro p n sep
  rw [spill_other _ _ _ _ _ (by omega),h _ _ sep]

theorem keeps_initial (s : Stack) : Keeps s s := fun _ _ _ => rfl

theorem keeps_primary (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    Keeps (save ctx s arg) (primary ctx s arg z) := by
  unfold primary
  apply Keeps.packed _ (by decide) (by decide)
  apply Keeps.packed _ (by decide) (by decide)
  iterate 2 apply Keeps.field _ (by decide) (by decide)
  apply Keeps.spilled
  iterate 2 apply Keeps.field _ (by decide) (by decide)
  apply Keeps.spilled
  apply Keeps.field _ (by decide) (by decide)
  exact (keeps_initial _).writeBelow (by decide) (by rw [KeyStoreOps.width];decide)

theorem keeps_secondary (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    Keeps (save ctx s arg) (secondary ctx s arg z) := by
  unfold secondary
  apply Keeps.packed _ (by decide) (by decide)
  apply Keeps.packed _ (by decide) (by decide)
  exact (keeps_primary ctx s arg z).field (by decide) (by decide)

theorem keeps_scratch (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    Keeps (save ctx s arg) (scratch ctx s arg z) := by
  unfold scratch
  split
  · exact keeps_primary ctx s arg z
  · exact keeps_secondary ctx s arg z

def Borrowed (ctx : Context) (b : View) (s : Stack) (arg : Nat) :=
  ∀ t, Keeps (save ctx s arg) t → get (b t) arg 40 = get s arg 40

theorem frozen (ctx : Context) (s : Stack) (arg : Nat) : Borrowed ctx (fun _ => s) s arg := fun _ _ => rfl

theorem current (ctx : Context) (s : Stack) (arg : Nat) (lo : 304 ≤ arg) : Borrowed ctx id s arg := by
  intro t h
  rw [id,h _ _ (.inr (by omega)),saved_outside _ _ _ _ _ (.inr lo)]

theorem Borrowed.read_at {ctx : Context} {b : View} {s : Stack} {arg : Nat} (v : Borrowed ctx b s arg)
    {t : Stack} (h : Keeps (save ctx s arg) t) {z : Fp} (r : read s arg = some z) :
    read (b t) arg = some z := by rw [GuardPre.read,v t h]; exact r

end Fastpq.Security.GuardRootFrame
