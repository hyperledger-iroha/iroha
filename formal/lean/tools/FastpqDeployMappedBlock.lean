import FastpqDeployMappedReads

/-! Reading constants at slid addresses commutes with an arbitrary
Dalek block at its preferred PC. The call handler is a parameter, so
the result covers each level of the diagnostic call tree. -/
namespace Fastpq.Security.DeployMapped
open DeployDalekMachine (State size sext)
open DeployDalekDecode (Op decode reg)
open DeployDalekCalls (Calls invoke)
open WideStack (Stack)
set_option maxRecDepth 14000

def single (slide : Nat) (m : Stack) (s : State) (w width : Nat) (unscaled : Bool) :=
  let off := if unscaled then sext ((w >>> 12)%512) 9 else (w >>> 10)%4096 * width
  let p := (s.raw (reg w 5)+off)%size
  access slide m s (w.testBit 22) p width (reg w 0)

def double (slide : Nat) (m : Stack) (s : State) (w width : Nat) :=
  let rn := reg w 5
  let mode := (w >>> 23)%4
  let base := s.raw rn
  let endp := (base + sext ((w >>> 15)%128) 7 * width)%size
  let p := if mode = 1 then base else endp
  let t := access slide m s (w.testBit 22) p width (reg w 0)
  let u := access slide m t (w.testBit 22) (p+width) width (reg w 10)
  if mode = 2 then u else u.base rn endp

def op (slide : Nat) (m : Stack) (pc w : Nat) (s : State) (kind : Op) : State :=
  match kind with
  | .loadStore k unscaled => single slide m s w k unscaled
  | .pair k => double slide m s w k
  | _ => DeployDalekMachine.op pc w s kind

def next (slide : Nat) (m : Stack) (call : Calls) (pc w : Nat) (s : State) :=
  match decode w with
  | .bl | .tail => invoke call pc w s
  | .ret => s
  | kind => op slide m pc w s kind

def block (slide : Nat) (m : Stack) (call : Calls) (pc : Nat) (ws : List Nat) (s : State) :=
  ws.zipIdx.foldl (fun t (w,i) => next slide m call (pc+4*i) w t) s

variable {slide : Nat} {m : Stack}

theorem Literals.single_eq (h : Literals slide m) : single slide m = DeployDalekMachine.single := by
  funext s w width unscaled
  rw [single,h.access_eq,DeployDalekMachine.single]

theorem Literals.double_eq (h : Literals slide m) : double slide m = DeployDalekMachine.double := by
  funext s w width
  rw [double,h.access_eq,DeployDalekMachine.double]

theorem Literals.op_eq (h : Literals slide m) : op slide m = DeployDalekMachine.op := by
  funext pc w s kind
  unfold op
  rw [h.single_eq,h.double_eq]
  cases kind <;> rfl

theorem Literals.next_eq (h : Literals slide m) : next slide m = DeployDalekCalls.next := by
  funext call pc w s
  rw [next,h.op_eq,DeployDalekCalls.next]
  cases decode w <;> rfl

theorem Literals.block_eq (h : Literals slide m) : block slide m = DeployDalekCalls.block := by
  funext call pc ws s
  rw [block,h.next_eq,DeployDalekCalls.block]

#print axioms Literals.single_eq
#print axioms Literals.double_eq
#print axioms Literals.op_eq
#print axioms Literals.next_eq
#print axioms Literals.block_eq
end Fastpq.Security.DeployMapped
