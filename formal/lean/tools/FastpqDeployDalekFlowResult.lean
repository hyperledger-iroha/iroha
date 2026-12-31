import FastpqDeployDalekFlowEntry
import FastpqDeployDalekFlowBlocks
import FastpqDeployDalekFlowPaths
import FastpqDeployDalekAbiVectors
import FastpqDeployDalekTotal

/-! Only the tag is observed on a failed decompression. On success the
two executions also agree on every byte that the caller will copy. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

variable {a b : T} {s t u v : State} {x y z i : Nat}

open DeployDalekAbi (Key Point)
open DeployDalekMachine (bytes)
open DeployDalekCalls (tag payload compareXY conclude decompressed)
open DeployDalekSimulation (taken)
open NoritoProof (Bytes)

theorem branch (h : Key s) : tag (DeployDalekCalls.finish (DeployDalekCalls.start s)) =
    if taken (DeployDalekCalls.start s) then 1 else 0 := by
  obtain ⟨a,ha,exits⟩ := DeployDalekSimulation.found (Bool.and_eq_true_iff.mp DeployDalekAbi.universal).1
  obtain ⟨σ,_,m⟩ := DeployDalekAbi.started h ha
  let ok := taken (DeployDalekCalls.start s)
  have mem : ok ∈ [false,true] := by cases ok <;> simp
  obtain ⟨b,hb,out⟩ := DeployDalekSimulation.found (List.all_eq_true.mp exits ok mem)
  obtain ⟨τ,_,mt⟩ := m.finish hb
  have eq := beq_iff_eq.mp (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp out).1).2
  apply (mt.tag (if ok then 1 else 0) (by split <;> decide) _).2
  exact eq.trans (by cases ok <;> rfl)

private theorem found {r : Option T} {f : T → Bool} (h : (r.map f).getD false = true) :
    ∃ b, r = some b ∧ f b = true := by
  cases r with
  | none => cases h
  | some b => exact ⟨b,rfl,h⟩

def exit (s : State) := DeployDalekCalls.finish (DeployDalekCalls.start s)

structure Match (s t : State) : Prop where
  same : tag s = tag t
  point : tag s ≠ 0 → payload s = payload t

theorem Rel.equalKey (m : Rel key s t) (h : Key s) : Match (DeployDalekFlow.exit s) (DeployDalekFlow.exit t) := by
  obtain ⟨a,ha,flags⟩ := found (Bool.and_eq_true_iff.mp DeployDalekFlow.checked).1
  obtain ⟨sel,exits⟩ := Bool.and_eq_true_iff.mp flags
  let ok := taken (DeployDalekCalls.start s)
  have mem : ok ∈ [false,true] := by cases ok <;> simp
  obtain ⟨b,hb,out⟩ := found (List.all_eq_true.mp exits ok mem)
  have done := (m.start _ ha).finish sel _ hb
  obtain ⟨data,p⟩ := Bool.and_eq_true_iff.mp out
  refine ⟨congrArg Prod.fst (done.sameLoad _ _ data),?_⟩
  intro nz
  have pos : ok = true := by
    apply Decidable.byContradiction
    intro neg
    exact nz ((branch h).trans (by simp only [show taken (DeployDalekCalls.start s) = false from Bool.eq_false_iff.mpr neg,Bool.false_eq_true,↓reduceIte]))
  exact done.sameSlice _ _ (by simpa only [pos,Bool.not_true,Bool.false_or] using p)

theorem Rel.equalPoint (m : Rel point s t) :
    (compareXY s).x 19 = (compareXY t).x 19 ∧ (compareXY s).x 0 = (compareXY t).x 0 ∧
    (DeployDalekCalls.conclude (compareXY s)).x 0 = (DeployDalekCalls.conclude (compareXY t)).x 0 := by
  obtain ⟨a,ha,flags⟩ := found (Bool.and_eq_true_iff.mp DeployDalekFlow.checked).2
  obtain ⟨inputs,out⟩ := Bool.and_eq_true_iff.mp flags
  obtain ⟨x,y⟩ := Bool.and_eq_true_iff.mp inputs
  obtain ⟨b,hb,res⟩ := found out
  have u := m.compare _ ha
  exact ⟨u.clean 19 (by decide) y,u.clean 0 (by decide) x,(u.conclude _ hb).clean 0 (by decide) res⟩


theorem keyResult (h : Key s) (q : s.q.size = 32) (k : Bytes) (w : k.length = 32)
    (input : bytes s.mem (top+336) 32 = k) : Match (DeployDalekFlow.exit s) (decompressed k) := by
  obtain ⟨l,r⟩ := canonicalKey k w
  exact (keys h l q r (sameKey h l (input.trans (keyBytes k w).symm))).equalKey h

theorem pointResult (h : Point s) (q : s.q.size = 32) (p : Bytes) (w : p.length = 160)
    (input : bytes s.mem top 160 = p) :
    ((DeployDalekCalls.conclude (compareXY s)).x 0).toUInt32 = DeployDalekProjection.order p := by
  obtain ⟨l,r⟩ := canonicalPoint p w
  have m := points h l q r (samePoint h l (input.trans (pointBytes p w).symm))
  exact (congrArg Nat.toUInt32 m.equalPoint.2.2).trans
    (DeployDalekProjection.inspection p (DeployDalekAbi.small l).result)

#print axioms branch
#print axioms Rel.equalKey
#print axioms Rel.equalPoint
#print axioms keyResult
#print axioms pointResult
end Fastpq.Security.DeployDalekFlow
