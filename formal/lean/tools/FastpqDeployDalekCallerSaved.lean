import FastpqDeployDalekCallerCanonical
import FastpqDeployDalekCallerStage
import FastpqDeployDalekCallerPoint

/-! Track the saved general registers through the decompressor, the
copy, the canonical check and the small-order routine. The normalized
frame pointer is translated separately at the address boundary. -/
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
variable {a b : CPU}

def Saved (a : CPU) (s : State) := ∀ i, 19 ≤ i → i < 29 → (s.x i).toUInt64 = a.reg i

theorem Saved.next (h : Saved a s) (eq : DeployDalekCalls.preserved s t = true) : Saved a t := by
  intro i lo hi
  rw [retained eq i (by omega) (by omega),h i lo hi]

theorem original (a : CPU) (v : Volatile) : Saved a (beginCall a v.vectors v.c v.z) := by
  intro i lo hi
  have read : (beginCall a v.vectors v.c v.z).raw i = (stagedBank a.reg i).toNat :=
    frameRead i (by omega)
  simp only [State.x,show i ≠ 31 by omega,↓reduceIte,read]
  simp [stagedBank,show i ≠ 0 by omega,show i ≠ 8 by omega,show i ≠ 29 by omega,
    show i ≠ 30 by omega,show i ≠ 31 by omega]

theorem Saved.copied (h : Saved a t) (done : DeployDalekAbi.Decompressed s (start s) t)
    (q : t.q.size = 32) (nz : tag t ≠ 0) : Saved a (DeployDalekCaller.copied t) := by
  have e := done.ended
  have tagEq := DeployDalekCopy.tagLoaded _ e.sp done.complete.option
  have sp' : (tagged t).sp = top := by
    rw [tagEq];exact (other _ 8 31 _ (by decide)).trans e.sp
  have call := DeployDalekCopy.called (tagged t) (by rw [tagEq];exact e.ok)
    (by rw [tagEq,sized,e.width]) (by rw [tagEq];exact q) sp'
    (by rw [tagEq];exact e.capacity)
    (by rw [tagEq];exact (done.complete.status.resolve_left nz).2)
  intro i lo hi
  have same : (DeployDalekCaller.copied t).x i = t.x i := by
    simp only [State.x,show i ≠ 31 by omega,↓reduceIte]
    rw [DeployDalekCaller.copied,call.same i (by omega) (by omega) (by omega),tagEq,
      other _ _ _ _ (by omega)]
  rw [same,h i lo hi]

theorem installedRegs (h : Saved a u)
    (call : DeployCanonical.run slide (context slide a u) = some b) :
    ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i := by
  unfold DeployCanonical.run at call
  split at call
  · have eq := Option.some.inj call
    rw [← eq]
    intro i lo hi
    simp only [DeployCanonical.process,DeployCanonical.kept _ _ _ i lo]
    by_cases fp : i = 29
    · subst i;rfl
    simp only [context,show i ≠ 30 by omega,fp,↓reduceIte,h i lo (by omega)]
  · cases call

theorem reentered (v : Volatile) (r : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i) :
    Saved a (resume b v) := by
  intro i lo hi
  have read : (resume b v).raw i = (b.reg i).toNat :=
    (other _ 31 i top (by omega)).trans (frameRead i (by omega))
  simp only [State.x,show i ≠ 31 by omega,↓reduceIte,read,r i lo (by omega)]
  simp

theorem Saved.inspected (h : Saved a s) (e : DeployDalekAbi.Entry s) (t : Tested p s) :
    Saved a (inspect (pointEntry s)) := by
  refine Saved.next (s := pointEntry s) ?_ t.inspected.preserved
  have args := DeployDalekCopy.point _ e.sp e.width
  intro i lo hi
  have eq : (pointEntry s).x i = s.x i := by
    simp only [State.x,show i ≠ 31 by omega,↓reduceIte,args.same i (by omega) (by omega)]
  rw [eq,h i lo hi]

#print axioms original
#print axioms Saved.copied
#print axioms installedRegs
#print axioms reentered
#print axioms Saved.inspected
end Fastpq.Security.DeployDalekCaller
