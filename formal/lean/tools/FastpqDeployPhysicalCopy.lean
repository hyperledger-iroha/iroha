import FastpqDeployPhysicalCopyImage

/-! Fetch validator words 35 through 49 from the same loaded image that
holds the physical stack. Decode register operands and displacements on
each fetch. The running memory may change after each STP. -/
namespace Fastpq.Security.DeployPhysicalCopy
open DeployDalekCopy (Move Book secure rows record schedule)
open DeployDalekDecode (reg)
open DeployFile (Ready fetch)
open DeployMapped (Placement)
open DeployWords (validate)
open DeployDiagnosticBody (pc)
open WideStack (Stack get put)
set_option maxHeartbeats 300000
set_option maxRecDepth 16000

/-- Only decode LDUR Q from the point at X8+8 and STP Q to the point
at SP. Both kinds use nonnegative, in-range signed displacements. -/
def decode (w : Nat) : Option Move :=
  match DeployDalekDecode.decode w with
  | .loadStore 16 true =>
    let off := (w >>> 12)%512
    if w.testBit 22 && reg w 5 == 8 && 8 ≤ off && off+16 ≤ 168 then
      some (.fetch (reg w 0) (off-8))
    else none
  | .pair 16 =>
    let off := (w >>> 15)%128 * 16
    if !w.testBit 22 && reg w 5 == 31 && (w >>> 23)%4 == 2 && off+32 ≤ 160 then
      some (.pair (reg w 0) (reg w 10) off)
    else none
  | _ => none

def execute (slide base : Nat) : List Nat → Stack → Array Nat → Option (Stack × Array Nat)
  | [],m,q => some (m,q)
  | i::is,m,q =>
    ((fetch m slide (pc slide i)).bind decode).bind fun op =>
      let u := perform base m q op
      execute slide base is u.1 u.2

def indices := (List.range 15).map (35+·)

def run (slide base : Nat) (m : Stack) (q : Array Nat) : Option (Stack × Array Nat) :=
  if base+336 ≤ 2^64 ∧ q.size = 32 then execute slide base indices m q else none

def instruction (i : Nat) := validate[i]?.bind decode

theorem decoded : indices.map instruction = rows.map (fun r => some r.move) := by rfl

variable {disk m t : Stack} {sp slide : Nat} {q : Array Nat} {b : Book}

theorem Trace.read (h : Ready disk slide m) (p : Placement sp slide)
    (a : Trace m (sp+816) t q b) {i : Nat} {op : Move} (eq : instruction i = some op) :
    (fetch t slide (pc slide i)).bind decode = some op := by
  have intact : DeployFlowStage.Stable m sp t := fun j hj => a.image.other j (by omega)
  unfold instruction at eq
  by_cases hi : i < validate.length
  · rw [DeployFlowStage.instruction h p intact i hi]
    rw [List.getElem?_eq_getElem hi] at eq
    exact eq
  · rw [List.getElem?_eq_none (by omega)] at eq
    cases eq

theorem Trace.execute (h : Ready disk slide m) (p : Placement sp slide)
    (a : Trace m (sp+816) t q b) (is : List Nat) (rs : List DeployDalekCopy.Row)
    (code : is.map instruction = rs.map (fun r => some r.move)) (ok : secure b rs = true) :
    ∃ u out, DeployPhysicalCopy.execute slide (sp+816) is t q = some (u,out) ∧
      Trace m (sp+816) u out (rs.foldl record b) := by
  induction is generalizing t q b rs with
  | nil =>
    cases rs with
    | nil => exact ⟨t,q,rfl,a⟩
    | cons => cases code
  | cons i is ih =>
    cases rs with
    | nil => cases code
    | cons r rs =>
      simp only [List.map_cons,List.cons.injEq] at code
      simp only [secure,Bool.and_eq_true] at ok
      rw [DeployPhysicalCopy.execute,a.read h p code.1,Option.bind_some]
      exact ih (a.step _ ok.1) rs code.2 ok.2

theorem executed (h : Ready disk slide m) (p : Placement sp slide)
    (q : Array Nat) (width : q.size = 32) :
    ∃ out, run slide (sp+816) m q = some (put m (sp+816) (get m (sp+816+176) 160),out) ∧
      out.size = 32 := by
  obtain ⟨u,out,e,t⟩ :=
    (Trace.start m (sp+816) q width).execute h p indices rows decoded schedule.2.1
  have endp : sp+816+336 ≤ 2^64 := by have := p.high;omega
  refine ⟨out,?_,t.width⟩
  have final := t.image.finish (by
    intro i hi
    rw [schedule.2.2]
    simp only [List.mem_cons,List.not_mem_nil,or_false]
    simp only [exists_or,or_and_right,exists_eq_left]
    omega)
  simp only [run,endp,width,and_self,↓reduceIte,e,final]

#print axioms decoded
#print axioms Trace.read
#print axioms Trace.execute
#print axioms executed
end Fastpq.Security.DeployPhysicalCopy
