import FastpqDeployDigestMemory

/-! Re-fetch after each block in its actual output memory. Recover
both return addresses from the unchanged save areas. -/
namespace Fastpq.Security.DeployFlow.Digest
open GuardSave (CPU set)
open WideStack (Stack)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 1500000
set_option maxRecDepth 30000

def firstReturn (a : CPU) := back a (record a)
def tested (a : CPU) : CPU :=
  let b := firstReturn a
  {b with pc := b.pc+120, reg := set b.reg 8 255}
def secondReturn (a : CPU) := restored (staged (tested a)) (finished a)
def copiedFrom (a : CPU) : CPU :=
  let e := secondReturn a
  {e with pc := e.pc+36, reg := set e.reg 8 0}

variable {s cache : Nat} {disk : Stack} {a : CPU}
  {kp sigp tx dst : UInt64} {k sig : Bytes} {h : Hash}

theorem innerAddress (x : Input disk s cache a kp sigp tx dst k sig h) :
    (firstReturn a).pc = s+bridge ∧ ((tested a).reg 19).toNat = a.sp+944 := by
  have limit : s+0x118d08000 ≤ 2^64 := x.image.layout.fits
  have room := x.fits
  constructor
  · change (load (record a) (a.sp+552)).toNat = _
    rw [(recorded a).saved (by omega) (by omega),x.innerLR]
    exact GuardPowerBytes.repr (by unfold bridge;omega)
  · have saved : (tested a).reg 19 = load (record a) (a.sp+536) := by
      unfold tested firstReturn back frame
      dsimp only
      rw [show a.sp+544-8 = a.sp+536 by omega]
      rfl
    rw [saved,(recorded a).saved (by omega) (by omega),x.outPtr]
    exact GuardPowerBytes.repr (by omega)

theorem outerAddress (x : Input disk s cache a kp sigp tx dst k sig h) :
    (secondReturn a).pc = s+inspect ∧ (copiedFrom a).pc = s+CopyDigest.entry := by
  have limit : s+0x118d08000 ≤ 2^64 := x.image.layout.fits
  have pc : (secondReturn a).pc = s+inspect := by
    change (load (finished a) (a.sp+776)).toNat = _
    rw [(done a).saved (by omega) (by omega),x.outerLR]
    exact GuardPowerBytes.repr (by unfold inspect;omega)
  exact ⟨pc,congrArg (· + 36) pc⟩

theorem restoreMem (x : Input disk s cache a kp sigp tx dst k sig h) :
    let c := staged (tested a)
    WideStack.put c.mem (c.reg 19).toNat [(c.reg 8).toUInt8] = finished a := by
  have ptr := (innerAddress x).2
  dsimp only [staged]
  rw [show set (tested a).reg 8 0 19 = (tested a).reg 19 from rfl,ptr]
  rfl

theorem steps (ok : check disk = true) (x : Input disk s cache a kp sigp tx dst k sig h) :
    block s 13 a = some (firstReturn a) ∧
    block s 3 (firstReturn a) = some (tested a) ∧
    block s 6 (tested a) = some (staged (tested a)) ∧
    block s 5 (staged (tested a)) = some (secondReturn a) ∧
    block s 2 (secondReturn a) = some (copiedFrom a) := by
  obtain ⟨i,p⟩ := innerAddress x
  have y := (recorded a).image x
  have z := (buffered a (tested a) rfl p).image x
  obtain ⟨_,rd2,rd3,_⟩ := (fetched ok y).2
  have rd4 := (fetched ok z).2.2.2.2.1
  have rd5 := (fetched ok ((done a).image x)).2.2.2.2.2
  have thenPC : (tested a).pc = s+0x105b6cf98 := congrArg (· + 120) i
  refine ⟨?_,?_,?_,?_,?_⟩
  · have eq : rawStore a = record a := by
      unfold rawStore
      rw [x.scratch,x.base,x.tag]
      rfl
    unfold firstReturn
    rw [← eq]
    exact initial (by rw [x.pc]; exact (fetched ok x.image).2.1)
  · exact entered (by rw [i];exact rd2) (both x).1
  · exact moved (by rw [thenPC];exact rd3)
  · have pc : (staged (tested a)).pc = s+0x105b6cfe0 := congrArg (· + 72) thenPC
    rw [exited (by rw [pc];exact rd4),restoreMem x]
    rfl
  · exact taken (by rw [(outerAddress x).1];exact rd5) (both x).2.2.1

theorem executed (ok : check disk = true) (x : Input disk s cache a kp sigp tx dst k sig h) :
    run s a = some (copiedFrom a) := by
  obtain ⟨t,u,v,w,y⟩ := steps ok x
  exact DeployWide.bindAt t (DeployWide.bindAt u (DeployWide.bindAt v (DeployWide.bindAt w y)))

#print axioms innerAddress
#print axioms outerAddress
#print axioms restoreMem
#print axioms steps
#print axioms executed
end Fastpq.Security.DeployFlow.Digest
