import FastpqDeployDalekCallerFrame

/-! Relate the normalized frame to the caller's stack address. The
original key and the mapped literal lie outside the writable interval.
Only initialized bytes are overlaid on the surrounding memory. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}
variable {a : CPU}

def bank (r : Bank) := Array.ofFn (fun i : Fin 32 => (r i.val).toNat)

theorem bankRead (r : Bank) (i : Nat) (hi : i < 32) :
    (bank r)[i]?.getD 0 = (r i).toNat := by
  simp [bank,hi]

def frame (r : Bank) (data : Mem) (q : Array Nat) (c z : Bool) : State :=
  {g := bank r,mem := data,q := q,c := c,z := z}

theorem frameRead {data : Mem} {q : Array Nat} {c z : Bool} (i : Nat) (hi : i < 32) :
    (frame r data q c z).raw i = (r i).toNat := bankRead r i hi

theorem frameWidth (r : Bank) (data : Mem) (q : Array Nat) (c z : Bool) :
    (frame r data q c z).g.size = 32 := by simp [frame,bank]

theorem frameBound (r : Bank) (data : Mem) (q : Array Nat) (c z : Bool) :
    Bounded (frame r data q c z) := by
  intro i hi
  rw [frameRead i hi]
  exact UInt64.toNat_lt _

def snapshot (a : CPU) : Mem :=
  Array.ofFn (fun i : Fin 2560 => some (a.mem (a.sp-top+i.val)))

theorem snapshotSize (a : CPU) : (snapshot a).size = 2560 := by simp [snapshot]

theorem snapshotRead (a : CPU) (i : Nat) (hi : i < 2560) :
    read (snapshot a) i = some (a.mem (a.sp-top+i)) := by
  rw [DeployDalekMachine.read,snapshotSize]
  simp [snapshot,hi]

theorem snapshotRange (a : CPU) (low : top ≤ a.sp) :
    Ready (snapshot a) top 160 ∧ bytes (snapshot a) top 160 = get a.mem a.sp 160 := by
  have range (i : Nat) (hi : i < 160) :
      read (snapshot a) (top+i) = some (a.mem (a.sp+i)) := by
    rw [snapshotRead _ _ (by unfold top;omega),← Nat.add_assoc,Nat.sub_add_cancel low]
  constructor
  · intro i hi
    rw [range i hi];rfl
  · apply List.map_congr_left
    intro i hi
    rw [range i (List.mem_range.mp hi)];rfl

def overlay (a : CPU) (u : State) : Stack := fun i =>
  if a.sp-top ≤ i ∧ i < a.sp+368 then
    (read u.mem (i-(a.sp-top))).getD (a.mem i)
  else a.mem i

theorem outside (a : CPU) (u : State) (ptr n : Nat)
    (sep : ptr+n ≤ a.sp-top ∨ a.sp+368 ≤ ptr) :
    get (overlay a u) ptr n = get a.mem ptr n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  simp only [overlay,show ¬(a.sp-top ≤ ptr+i ∧ ptr+i < a.sp+368) by omega,↓reduceIte]

theorem inside (a : CPU) (u : State) (low : top ≤ a.sp) (ready : Ready u.mem top 160) :
    get (overlay a u) a.sp 160 = bytes u.mem top 160 := by
  apply List.map_congr_left
  intro i hi
  have h := List.mem_range.mp hi
  have r := ready i h
  simp only [overlay,show a.sp-top ≤ a.sp+i ∧ a.sp+i < a.sp+368 by omega,
    show a.sp+i-(a.sp-top) = top+i by omega]
  cases e : read u.mem (top+i) with
  | none => rw [e] at r;cases r
  | some x => rfl

#print axioms frameRead
#print axioms frameBound
#print axioms snapshotRange
#print axioms outside
#print axioms inside
end Fastpq.Security.DeployDalekCaller
