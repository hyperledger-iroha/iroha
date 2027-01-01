import FastpqDeployReturnHandoff

/-! The final products supply X12–X15 directly. Preserve the incoming
X25 in its saved pair before reusing X25 for the output pointer. Both
coordinate stores derive their X22 base from that pointer. -/
namespace Fastpq.Security.DeployReturn
open ScalarMachine (Caller)
open IteratorMapping (Process)
open ReturnSave (Inner)
open WideStack (Stack sp)
open GroupScan (Field unpack)
open GroupWords (Fits)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

/-- X12, X13, X14, X15 in the order consumed by the two STPs. -/
def regs (x : Field) : ReturnPoint.Words :=
  (x.1.1.toUInt64,x.1.2.toUInt64,x.2.1.toUInt64,x.2.2.toUInt64)

theorem regs_eq {x : Field} (hx : Fits x) :
    regs x = ReturnPoint.words (unpack x) := by
  unfold Fits at hx
  simp only [regs,ReturnPoint.words,unpack,Prod.mk.injEq,← UInt64.toNat_inj,
    Nat.toUInt64,UInt64.toNat_ofNat']
  omega

/-- MOV X22,X25 at group index 2126, then ADD X22,X25,#32 at 2229. -/
def x22 (x25 : UInt64) : Nat × Nat := (x25.toNat,(x25+32).toNat)

theorem x22_eq (a : Caller) :
    x22 (AffineFrame.ptr a).out.toUInt64 = (sp a+512,sp a+544) := by
  have h := WideStack.regions a
  unfold WideStack.src at h
  change x22 (sp a+512).toUInt64 = _
  simp only [x22,Prod.mk.injEq,UInt64.toNat_add,Nat.toUInt64,UInt64.toNat_ofNat',
    show (32 : UInt64).toNat = 32 from rfl]
  omega

theorem x22_returned {a : Caller} {s t : Stack} {lr : UInt64} {w : Nat}
    {start enter leave finish : List Nat} {r : ReturnFrame.Completion}
    (ret : ReturnFrame.execute start enter leave finish a s t lr w = some r) :
    x22 r.x25 = (sp a+512,sp a+544) := by
  unfold ReturnFrame.execute at ret
  obtain ⟨_,_,ret⟩ := Option.bind_eq_some_iff.mp ret
  obtain ⟨_,_,ret⟩ := Option.bind_eq_some_iff.mp ret
  obtain ⟨_,_,ret⟩ := Option.bind_eq_some_iff.mp ret
  rw [← Option.some.inj ret]
  exact x22_eq a

def handoffRegs (a : Caller) (m : Process) (i : Inner) (x y : Field) :
    Option (Process × Inner) := do
  let saved ← saveInner a m i
  let dst := x22 (AffineFrame.ptr a).out.toUInt64
  let first ← storeRegs saved dst.1 (regs x)
  let result ← storeRegs first dst.2 (regs y)
  let restored ← loadInner a result
  return (result,restored)

theorem handoffRegs_eq (a : Caller) (m : Process) (i : Inner) {x y : Field}
    (hx : Fits x) (hy : Fits y) :
    handoffRegs a m i x y = handoff a m i (unpack x) (unpack y) := by
  unfold handoffRegs handoff storePairs
  simp only [regs_eq hx,regs_eq hy,x22_eq,bind_assoc]

#print axioms regs_eq
#print axioms x22_eq
#print axioms x22_returned
#print axioms handoffRegs_eq
end Fastpq.Security.DeployReturn
