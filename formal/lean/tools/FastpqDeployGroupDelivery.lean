import FastpqDeployReturnRegister
import FastpqDeployGroupRun
import FastpqDeployGroupSpace

/-! The result of the last product is the process after both stores and
all four nested reloads. Recover the signature prefix and image from
that process. The simultaneous product calculation is used only in
the proof of agreement with the ordered execution. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open PlatformProcess (bytes)
open DeployService (Resident)
open DeployPadReturn (Space Access patch_live)
open DeployReturn (saveInner loadInner handoff handoffRegs loadXY)
open ReturnSave (Inner)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1000000

structure Output where
  mem : Process
  products : Products
  restored : Inner

def Output.point (q : Output) : SignatureInput.Point := q.products.point

structure Delivered (a : Caller) (s cache : Nat) (b : Stack) (m : Process)
    (lr : UInt64) (q : Output) : Prop where
  live : ∃ d, Resident a s cache b q.mem d
  acc : Access a q.mem
  head : get (bytes q.mem) (a.reg 1).toNat 32 = get (bytes m) (a.reg 1).toNat 32
  restored : q.restored = ReturnSave.inner a lr
  xy : loadXY a q.mem = some (GroupScan.unpack q.products.x,GroupScan.unpack q.products.y)

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}

private theorem savedLive (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) {i : Inner} {u : Process}
    (done : saveInner a m i = some u) : ∃ d', Resident a s cache b u d' := by
  have := room.depth
  obtain ⟨t₁,w₁,h₁,p₁,_⟩ := DeployWide.storedPair room acc live (sp a-16)
    i.x19_20.1 i.x19_20.2 (by omega) (by omega)
  obtain ⟨t₂,w₂,h₂,p₂,_⟩ := DeployWide.storedPair room p₁ h₁ (sp a-32)
    i.x21_22.1 i.x21_22.2 (by omega) (by omega)
  obtain ⟨t₃,w₃,h₃,p₃,_⟩ := DeployWide.storedPair room p₂ h₂ (sp a-48)
    i.x23_24.1 i.x23_24.2 (by omega) (by omega)
  obtain ⟨t₄,w₄,h₄,_⟩ := DeployWide.storedPair room p₃ h₃ (sp a-64)
    i.x25_lr.1 i.x25_lr.2 (by omega) (by omega)
  simp only [saveInner,guard,show 64 ≤ sp a by omega,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some,w₁,w₂,w₃,w₄,Option.some.injEq] at done
  subst u
  exact ⟨_,h₄⟩

theorem handoffLive (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) {i j : Inner} {u : Process} {x y : Nat}
    (hx : x < 2^256) (hy : y < 2^256)
    (done : handoff a m i x y = some (u,j)) : ∃ d', Resident a s cache b u d' := by
  unfold handoff at done
  obtain ⟨t,save,done⟩ := Option.bind_eq_some_iff.mp done
  obtain ⟨_,h⟩ := savedLive room acc live save
  rw [DeployReturn.storePairs_eq a t hx hy] at done
  obtain ⟨v,write,done⟩ := Option.bind_eq_some_iff.mp done
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp done
  have vu : v = u := congrArg Prod.fst (Option.some.inj done)
  subst u
  unfold DeployReturn.storeXY at write
  obtain ⟨_,_,write⟩ := Option.bind_eq_some_iff.mp write
  obtain ⟨_,_,write⟩ := Option.bind_eq_some_iff.mp write
  rw [← Option.some.inj write]
  have first := patch_live room h (sp a+512) (writeLE 32 x) (by omega)
    (by rw [CompactFields.width]; omega)
  exact ⟨_,patch_live room first (sp a+544) (writeLE 32 y) (by omega)
    (by rw [CompactFields.width]; omega)⟩

def record (p : Products) (t : Process × Inner) : Output := ⟨t.1,p,t.2⟩

/-- Pure products followed by stores are the reference for the two
interleaved blocks. The equality below also identifies the reloads. -/
def deliver (a : Caller) (m : Process) (lr : UInt64) (p : Products) :=
  (handoffRegs a m (ReturnSave.inner a lr) p.x p.y).map (record p)

theorem delivered (room : Space a s cache) (acc : Access a m)
    (live : Resident a s cache b m d) (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ sp a-64 ∨ sp a+576 ≤ (a.reg 1).toNat)
    (lr : UInt64) {p : Products} (valid : p.Valid) :
    ∃ q, deliver a m lr p = some q ∧ q.products = p ∧ Delivered a s cache b m lr q := by
  have hx := GroupWords.bound valid.xFits
  have hy := GroupWords.bound valid.yFits
  obtain ⟨u,done,xy,perm,_,keep⟩ :=
    DeployReturn.handoff_eq acc deep (ReturnSave.inner a lr) hx hy
  refine ⟨⟨u,p,ReturnSave.inner a lr⟩,?_,rfl,handoffLive room acc live hx hy done,
    perm,keep _ sep,rfl,xy⟩
  rw [deliver,DeployReturn.handoffRegs_eq a m _ valid.xFits valid.yFits,done]
  rfl

#print axioms handoffLive
#print axioms delivered
end Fastpq.Security.DeployGroup
