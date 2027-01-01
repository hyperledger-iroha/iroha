import FastpqDeployAdmissionRun

/-! Scope of the existing projected return. This concerns the model's
choice of register bank, independent of any instruction execution. -/
namespace Fastpq.Security.DeployPreserve
open DeployVerify (Work)
open GuardSave (CPU Bank)
set_option maxHeartbeats 1000000
set_option maxRecDepth 30000
noncomputable section

private theorem chosen {p : Prop} [Decidable p] (h : p) {α : Sort _}
    {yes : p → α} {no : ¬p → α} : dite p yes no = yes h := by
  simp [h]

def replace27 (u : Work) (v : UInt64) :=
  {u with volatile := GuardSave.set u.volatile 27 v}

theorem select27 {s t u cache reg prior} {out : CPU}
    (run : DeployCaller.project s t u cache reg prior = some out) (v : UInt64) :
    ∃ b, DeployCaller.project s t (replace27 u v) cache reg prior = some b ∧
      b.pc = out.pc ∧ b.sp = out.sp ∧ b.mem = out.mem ∧ b.reg 0 = out.reg 0 ∧ b.reg 27 = v := by
  unfold DeployCaller.project at run ⊢
  split at run <;> rename_i al
  · rw [chosen al]
    split at run <;> rename_i depth
    · rw [chosen depth]
      split at run <;> rename_i fit
      · rw [chosen fit]
        obtain ⟨x,got,eq⟩ := Option.map_eq_some_iff.mp run
        have same : DeployCaller.calculate s cache (DeployVerify.caller t al depth fit) t.mem reg prior
            (replace27 u v) = some x := got
        dsimp only
        rw [same,Option.map_some,← eq]
        exact ⟨_,rfl,rfl,rfl,rfl,rfl,rfl⟩
      · contradiction
    · contradiction
  · contradiction

theorem unconstrained {s t u cache reg prior} {out : CPU}
    (run : DeployCaller.project s t u cache reg prior = some out) :
    ∃ w b, DeployCaller.project s t w cache reg prior = some b ∧
      b.reg 0 = out.reg 0 ∧ b.mem = out.mem ∧ b.reg 27 ≠ t.reg 27 := by
  by_cases h : t.reg 27 = 0
  · obtain ⟨b,go,_,_,mem,code,ptr⟩ := select27 run 1
    exact ⟨_,b,go,code,mem,by rw [ptr,h]; decide⟩
  · obtain ⟨b,go,_,_,mem,code,ptr⟩ := select27 run 0
    exact ⟨_,b,go,code,mem,by rw [ptr]; exact Ne.symm h⟩

#print axioms select27
#print axioms unconstrained
end
end Fastpq.Security.DeployPreserve
