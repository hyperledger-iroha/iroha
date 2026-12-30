import FastpqDeployDalekAbstract

/-! Two normalized diagnostic entry frames. Allocate a distinct name
for every incoming register, including X30. Only the stack and argument
addresses are specialized. No name is reserved for an initial byte or
condition code. The byte mask marks just the required incoming slice. -/
namespace Fastpq.Security.DeployDalekAbi
open DeployDalekAbstract (A mask patch)
open DeployDalekCalls (top)
open DeployDalekMachine (size)
open DeployWords (decompressEntry decompress smallOrderEntry smallOrder)
set_option maxRecDepth 55000
set_option maxHeartbeats 5500000

def names := (List.range 32).foldl (fun r i => patch r i 1 (size+i)) 0

theorem named (i : Nat) (h : i < 32) : DeployDalekAbstract.slot names i = size+i := by
  have eq : (List.range 32).all (fun j => DeployDalekAbstract.slot names j == size+j) = true := by decide +kernel
  exact beq_iff_eq.mp (List.all_eq_true.mp eq i (List.mem_range.mpr h))

def incoming (p n : Nat) : A := {regs := names,bits := mask p n,clock := size+32}
def frame (p n : Nat) := ((incoming p n).set 31 top).set 0 p
def keyFrame := (frame (top+336) 32).set 8 (top+168)
def pointFrame := frame top 160

def start := DeployDalekAbstract.block DeployDalekAbstract.curve
  decompressEntry (decompress.take 11) keyFrame

def compareXY := DeployDalekAbstract.block DeployDalekAbstract.fields
  smallOrderEntry (smallOrder.take 150) pointFrame

def outcome (ok : Bool) (a : A) :=
  DeployDalekAbstract.preserved keyFrame a &&
  DeployDalekAbstract.tag a == (if ok then 2 else 1) &&
  (!ok || DeployDalekAbstract.ready a (top+176) 160)

def compared (a : A) := a.sp == 1440 &&
  ((DeployDalekAbstract.conclude a).map (DeployDalekAbstract.preserved pointFrame)).getD false

def valid : Bool :=
  (start.map fun a => [false,true].all fun b =>
    ((DeployDalekAbstract.finish a b).map (outcome b)).getD false).getD false &&
  (compareXY.map compared).getD false

theorem universal : valid = true := by decide +kernel

#print axioms named
#print axioms universal
end Fastpq.Security.DeployDalekAbi
