import FastpqDeployDalekPackFrame
import FastpqDeployDalekPackRegisters

/-! Universal execution of the deployed 94-word Dalek serializer.
Only the input loads require initialized bytes. The result specifies
the entire memory after the block, including bytes outside X8..X8+31. -/
namespace Fastpq.Security.DeployDalekPack
open DeployDalekMachine (State Mem size load store write)
open DeployDalekCalls (preserved)
open StrictField (Limbs B Loose value)
open DecoderRefinement (writeLE)
set_option maxRecDepth 10000
set_option maxHeartbeats 350000

def issue (p : Nat) (m : Mem) (v : Nat × Nat) :=
  store m ((p+v.2)%size) 1 v.1

theorem recorded (xs : List Row) (s : View) (h : xs.all (fun r => safeDest r.act)) :
    (xs.foldl action s).m = (records xs s).foldl (issue (s.r 8)) s.m := by
  induction xs generalizing s with
  | nil => rfl
  | cons r xs ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    have same8 : (action s r).r 8 = s.r 8 := same _ _ h.1 8 (by decide)
    rw [List.foldl_cons,ih _ h.2,same8,records]
    cases heq : r.act <;> simp only [action,heq,tick,View.set,View.get,List.foldl_cons,issue]

theorem emitted (s : View) :
    (emitOps.foldl action s).m = send s.m (s.r 8) (values (operand s)) := by
  rw [recorded _ _ dests.2,outputs]
  rfl

structure Input (s : State) (x : Limbs) : Prop where
  ok : s.ok = true
  regs : s.g.size = 32
  align : s.sp%16 = 0
  srcEnd : s.x 0+40 ≤ size
  dstEnd : s.x 8+32 ≤ size
  fits : s.x 8+32 ≤ s.mem.size
  a : load s.mem (s.x 0) 8 = (x.a,true)
  b : load s.mem (s.x 0+8) 8 = (x.b,true)
  c : load s.mem (s.x 0+16) 8 = (x.c,true)
  d : load s.mem (s.x 0+24) 8 = (x.d,true)
  e : load s.mem (s.x 0+32) 8 = (x.e,true)
  loose : Loose x

theorem fetched (s : State) (x : Limbs) (h : Input s x) :
    src (project s) = x ∧ (reduceOps.foldl action (project s)).ok = true := by
  have room : s.raw 0+40 ≤ size := h.srcEnd
  have a := h.a
  have b := h.b
  have c := h.c
  have d := h.d
  have e := h.e
  simp only [State.x,show (0:Nat) ≠ 31 by decide,↓reduceIte] at a b c d e
  have small := h.loose
  unfold Loose StrictField.Bound B at small
  simp only [src,readOk,project,h.ok,Nat.add_zero,
    Nat.mod_eq_of_lt (by omega : s.raw 0 < size),
    Nat.mod_eq_of_lt (by omega : s.raw 0+16 < size),
    Nat.mod_eq_of_lt (by omega : s.raw 0+24 < size),
    show s.raw 0+24+8 = s.raw 0+32 by omega,a,b,c,d,e,
    Nat.mod_eq_of_lt (by unfold size;omega : x.a < size),
    Nat.mod_eq_of_lt (by unfold size;omega : x.b < size),
    Nat.mod_eq_of_lt (by unfold size;omega : x.c < size),
    Nat.mod_eq_of_lt (by unfold size;omega : x.d < size),
    Nat.mod_eq_of_lt (by unfold size;omega : x.e < size)]
  constructor <;> trivial

theorem saved (s : View) (x : Limbs) (eq : src s = x) (loose : Loose x)
    (ok : (reduceOps.foldl action s).ok = true)
    (safe : s.r 8+32 ≤ size) (fits : s.r 8+32 ≤ s.m.size) :
    let t := emitOps.foldl action (reduceOps.foldl action s)
    t.ok = true ∧ t.m = write s.m (s.r 8) (writeLE 32 (value x)) := by
  have kept8 := kept reduceOps s dests.1 8 (by decide)
  constructor
  · exact emitSafe _ _ dests.2 (by rfl) ok
      (by rw [kept8,readMem];exact fits) (by rw [kept8];exact safe)
  · rw [emitted,readMem,kept8,reducedView,eq,
        send_eq _ _ _ (by exact safe),bytes loose]

theorem projected (s t : State) (x : Limbs) (h : Input s x)
    (eq : project t = emitOps.foldl action (reduceOps.foldl action (project s))) :
    t.ok = true ∧ t.mem = write s.mem (s.x 8) (writeLE 32 (value x)) := by
  have data := fetched s x h
  have done := saved (project s) x data.1 h.loose data.2 h.dstEnd h.fits
  rw [← eq] at done
  exact done

theorem executed (s : State) (x : Limbs) (h : Input s x) :
    (run s).ok = true ∧ preserved s (run s) = true ∧ (run s).g.size = 32 ∧
    (run s).mem = write s.mem (s.x 8) (writeLE 32 (value x)) := by
  have trace := view s h.regs
  have done := projected s (run s) x h trace.2
  exact ⟨done.1,restored s h.regs h.align,trace.1,done.2⟩

#print axioms fetched
#print axioms saved
#print axioms executed
end Fastpq.Security.DeployDalekPack
