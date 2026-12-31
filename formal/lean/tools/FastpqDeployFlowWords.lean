import FastpqDeployFileSession

/-! Dispatch at the virtual address of the fetched instruction. Calls
receive the slid destination. The private register bank still stores
links and page pointers in preferred coordinates. Convert only after
computing the address from the physical PC. -/
namespace Fastpq.Security.DeployFlow
open DeployDalekMachine (State page size)
open DeployDalekDecode (Op decode reg)
open DeployDalekGraph (Fn entry code)
open DeployDalekCalls (Calls preserved noneLeft)
open DeployMapped (Placement)
open DeployFile (Ready instructions)
open WideStack (Stack)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

/-- The same handler in virtual and preferred coordinates. -/
def Maps (slide : Nat) (actual model : Calls) : Prop :=
  ∀ pc, actual (slide+pc) = model pc

def invoke (slide : Nat) (call : Calls) (pc w : Nat) (s : State) :=
  let frame := if w >>> 26 == 37 then s.put 30 (pc+4-slide) else s
  let t := call (GuardControl.target pc w) frame
  t.check (preserved frame t)

def applyOp (m : Stack) (slide pc w : Nat) (s : State) (kind : Op) :=
  match kind with
  | .addr => s.put (reg w 0) ((page pc w + size - slide)%size)
  | k => DeployMapped.op slide m pc w s k

def step (m : Stack) (slide : Nat) (call : Calls) (pc w : Nat) (s : State) :=
  match decode w with
  | .bl | .tail => invoke slide call pc w s
  | .ret => s
  | k => applyOp m slide pc w s k

def block (m : Stack) (slide : Nat) (call : Calls) (pc : Nat) (ws : List Nat) (s : State) :=
  ws.zipIdx.foldl (fun t (w,i) => step m slide call (pc+4*i) w t) s

def chunk (m : Stack) (slide : Nat) (call : Calls) (f : Fn) (first count : Nat) (s : State) :=
  let pc := slide+entry f+4*first
  match instructions m slide pc count with
  | none => s.check false
  | some ws => block m slide call pc ws s

variable {m disk : Stack} {slide sp : Nat} {actual model : Calls}

theorem bottom (slide : Nat) : Maps slide noneLeft noneLeft := fun _ => rfl

theorem Maps.call (calls : Maps slide actual model) (pc w : Nat) (safe : 2^28 ≤ pc) :
    invoke slide actual (slide+pc) w = DeployDalekCalls.invoke model pc w := by
  funext s
  rw [invoke,GuardControl.shifted _ _ _ safe,calls _,show slide+pc+4-slide = pc+4 by omega]
  rfl

theorem page_eq (p : Placement sp slide) (pc w : Nat) :
    (page (slide+pc) w + size - slide)%size = page pc w := by
  have a := p.page
  have b := p.fits
  dsimp only [page,size]
  omega

theorem apply_eq (p : Placement sp slide) (pc w : Nat) (s : State) (k : Op) :
    applyOp m slide (slide+pc) w s k = DeployMapped.op slide m pc w s k := by
  cases k <;> try rfl
  simp only [applyOp,page_eq p]
  rfl

theorem Maps.step_eq (calls : Maps slide actual model) (p : Placement sp slide) (pc w : Nat)
    (safe : 2^28 ≤ pc) (s : State) :
    step m slide actual (slide+pc) w s = DeployMapped.next slide m model pc w s := by
  rw [step,DeployMapped.next,calls.call pc w safe]
  cases decode w <;> first | rfl | exact apply_eq p pc w s _

theorem Maps.block_eq (calls : Maps slide actual model) (p : Placement sp slide) (pc : Nat)
    (safe : 2^28 ≤ pc) (ws : List Nat) :
    block m slide actual (slide+pc) ws = DeployMapped.block slide m model pc ws := by
  have eq : (fun (s : State) (z : Nat × Nat) =>
      step m slide actual (slide+pc+4*z.2) z.1 s) =
      (fun (s : State) (z : Nat × Nat) => DeployMapped.next slide m model (pc+4*z.2) z.1 s) := by
    funext s z
    rw [Nat.add_assoc,calls.step_eq p _ _ (by omega)]
  funext s
  simp only [block,DeployMapped.block,eq]

theorem Maps.chunk_eq (calls : Maps slide actual model) (p : Placement sp slide)
    (f : Fn) (first count : Nat) :
    chunk m slide actual f first count = DeployFileCalls.part m slide model f first count := by
  have low : 2^28 ≤ entry f := by cases f <;> decide
  funext s
  simp only [chunk,Nat.add_assoc,DeployFileCalls.part,DeployFile.execute]
  cases instructions m slide (slide+(entry f+4*first)) count with
  | none => rfl
  | some ws =>
    exact congrFun (calls.block_eq (m:=m) p (entry f+4*first) (by omega) ws) s

theorem Maps.code_eq (calls : Maps slide actual model) (h : Ready disk slide m)
    (p : Placement sp slide) (f : Fn) (first n : Nat) (cap : first+n ≤ (code f).length) :
    chunk m slide actual f first n =
      DeployDalekCalls.block model (entry f+4*first) (((code f).drop first).take n) :=
  (calls.chunk_eq p f first n).trans (DeployFileCalls.part_eq h.blocks f first n cap model)

#print axioms bottom
#print axioms Maps.call
#print axioms page_eq
#print axioms apply_eq
#print axioms Maps.step_eq
#print axioms Maps.block_eq
#print axioms Maps.chunk_eq
#print axioms Maps.code_eq
end Fastpq.Security.DeployFlow
