import FastpqDeployFlowLoop

/-! Calls are dispatched by their actual slid destinations. Failed or
unexpected local transfers invalidate the trace. The decompression
paths rejoin only after fetching the appropriate branch. -/
namespace Fastpq.Security.DeployFlow
open DeployDalekMachine (State)
open DeployDalekCalls (Calls noneLeft)
open DeployDalekGraph (Fn entry)
open DeployMapped (Placement)
open DeployFile (Ready)
open WideStack (Stack)
set_option maxRecDepth 22000
set_option maxHeartbeats 900000

def dispatch (m : Stack) (slide : Nat) (f : Fn) (n : Nat) (call other : Calls) : Calls :=
  fun pc => if pc = slide+entry f then chunk m slide call f 0 n else other pc

def leaves (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .blackBox 5 noneLeft (
  dispatch m slide .times 128 noneLeft (
  dispatch m slide .pack 94 noneLeft (
  dispatch m slide .twice 445 noneLeft (
    fun pc => if pc = slide+entry .powLast then squares m slide else noneLeft pc))))

def fields (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .ctEq 214 (leaves m slide) (
  dispatch m slide .pow 421 (leaves m slide) (leaves m slide))

def ratio (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .sqrtRatio 445 (fields m slide) (fields m slide)

def curve (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .step1 165 (ratio m slide) (ratio m slide)

def route (m : Stack) (slide : Nat) (s : State) :=
  let pc := jump m slide (addr slide .decompress 11) s
  if pc = some (addr slide .decompress 76) then chunk m slide (curve m slide) .decompress 76 1 s
  else if pc = some (addr slide .decompress 12) then
    let t := chunk m slide (curve m slide) .decompress 12 63 s
    if jump m slide (addr slide .decompress 75) t = some (addr slide .decompress 77)
      then t else t.check false
  else s.check false

def finish (m : Stack) (slide : Nat) (s : State) :=
  chunk m slide (curve m slide) .decompress 77 6 (route m slide s)

def unpack (m : Stack) (slide : Nat) (s : State) :=
  finish m slide (chunk m slide (curve m slide) .decompress 0 11 s)

def inspect (m : Stack) (slide : Nat) (s : State) :=
  let t := chunk m slide (fields m slide) .smallOrder 0 150 s
  chunk m slide (fields m slide) .smallOrder 150 9 t

variable {m disk : Stack} {slide sp : Nat} {a b c d : Calls}

theorem route_eq (h : Ready disk slide m) (s : State) :
    route m slide s =
      if s.x 8%DeployDalekMachine.half = 0 then chunk m slide (curve m slide) .decompress 76 1 s
      else chunk m slide (curve m slide) .decompress 12 63 s := by
  have apart : addr slide .decompress 12 ≠ addr slide .decompress 76 := by unfold addr; omega
  rw [route,cbz h]
  by_cases e : s.x 8%DeployDalekMachine.half = 0 <;>
    simp only [e,apart,skip h,Option.some.injEq,↓reduceIte]

theorem chain (p : Placement sp slide) (f : Fn) (n : Nat)
    (calls : Maps slide a b) (other : Maps slide c d) :
    Maps slide (dispatch m slide f n a c) (DeployFileCalls.dispatch m slide f n b d) := by
  intro pc
  funext s
  simp only [dispatch,DeployFileCalls.dispatch,Nat.add_right_inj,other pc,calls.chunk_eq p]
  split <;> rfl

theorem leaves_eq (h : Ready disk slide m) (p : Placement sp slide) :
    Maps slide (leaves m slide) (DeployFileCalls.leaves m slide) := by
  apply chain p _ _ (bottom _)
  apply chain p _ _ (bottom _)
  apply chain p _ _ (bottom _)
  apply chain p _ _ (bottom _)
  intro pc
  funext s
  simp only [Nat.add_right_inj,squares_eq h p,DeployFileCalls.squares_eq h.blocks]
  split <;> rfl

theorem fields_eq (h : Ready disk slide m) (p : Placement sp slide) :
    Maps slide (fields m slide) (DeployFileCalls.fields m slide) :=
  chain p .ctEq 214 (leaves_eq h p) (chain p .pow 421 (leaves_eq h p) (leaves_eq h p))

theorem ratio_eq (h : Ready disk slide m) (p : Placement sp slide) :
    Maps slide (ratio m slide) (DeployFileCalls.ratio m slide) :=
  chain p .sqrtRatio 445 (fields_eq h p) (fields_eq h p)

theorem curve_eq (h : Ready disk slide m) (p : Placement sp slide) :
    Maps slide (curve m slide) (DeployFileCalls.curve m slide) :=
  chain p .step1 165 (ratio_eq h p) (ratio_eq h p)

theorem finish_eq (h : Ready disk slide m) (p : Placement sp slide) :
    finish m slide = DeployFileCalls.finish m slide := by
  funext s
  simp only [finish,route_eq h,(curve_eq h p).chunk_eq p,DeployFileCalls.finish]

theorem unpack_eq (h : Ready disk slide m) (p : Placement sp slide) :
    unpack m slide = DeployFileCalls.unpack m slide := by
  funext s
  rw [unpack,finish_eq h p,(curve_eq h p).chunk_eq p,DeployFileCalls.unpack]

theorem inspect_eq (h : Ready disk slide m) (p : Placement sp slide) :
    inspect m slide = DeployFileCalls.inspect m slide := by
  funext s
  simp only [inspect,(fields_eq h p).chunk_eq p,DeployFileCalls.inspect]

theorem driver (h : Ready disk slide m) (p : Placement sp slide) :
    DeployFileDriver.run (unpack m slide) (inspect m slide) = DeployDalekCaller.run := by
  rw [unpack_eq h p,inspect_eq h p]
  exact h.driver

#print axioms route_eq
#print axioms chain
#print axioms leaves_eq
#print axioms fields_eq
#print axioms ratio_eq
#print axioms curve_eq
#print axioms finish_eq
#print axioms unpack_eq
#print axioms inspect_eq
#print axioms driver
end Fastpq.Security.DeployFlow
