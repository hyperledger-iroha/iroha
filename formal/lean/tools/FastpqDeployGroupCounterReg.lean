import FastpqDeployGroupHelperPoint

/-! X19 across the final mapped addition. A successful load may choose
either source pair, but neither destination may be X19. Stores and CMN
do not update a general register. The other instructions each have one
explicit destination. This proof needs no field or memory assumptions. -/
namespace Fastpq.Security.DeployGroup.Helper
open GroupOps (Op State read)
open GroupSites (Kind Call code)
open GroupScan (Field zero)
open GroupPointBase (Extended)
open IteratorMapping (Process)
set_option maxRecDepth 16000
set_option maxHeartbeats 550000

def keeps19 : Op → Bool
  | .load d e _ _ => 19 != d && 19 != e
  | .store .. | .cmn .. => true
  | .mov d _ | .movk d _ _ | .addsI d _ _ | .adds d _ _ | .adcs d _ _
  | .adc d _ _ | .subs d _ _ | .sbcs d _ _ | .sbc d _ _ | .mul d _ _
  | .umulh d _ _ | .madd d _ _ _ | .cset d | .hs d _ _ | .lo d _ _
  | .mask d _ | .top d _ => 19 != d

theorem op_x19 {op : Op} (safe : keeps19 op = true) (x y : Field) (regs : State) :
    (GroupOps.step x y regs op).r 19 = regs.r 19 := by
  cases op <;> simp [keeps19] at safe <;>
    simp_all [GroupOps.step,GroupOps.stepWith,GroupOps.flags,GroupOps.put]

theorem code_x19 (k : Kind) : (code k).all keeps19 = true := by
  cases k <;> decide +kernel

private theorem fold_x19 {α : Type} {ops : List α}
    {f : Process × State → α → Option (Process × State)} {s z : Process × State}
    (ok : ops.foldlM f s = some z)
    (safe : ∀ op ∈ ops, ∀ t u, f t op = some u → u.2.r 19 = t.2.r 19) :
    z.2.r 19 = s.2.r 19 := by
  induction ops generalizing s with
  | nil =>
    rw [List.foldlM_nil] at ok
    rw [← Option.some.inj ok]
  | cons op ops ih =>
    rw [List.foldlM_cons] at ok
    obtain ⟨v,head,tail⟩ := Option.bind_eq_some_iff.mp ok
    exact (ih tail (fun i hi => safe i (List.mem_cons_of_mem op hi))).trans
      (safe op (by simp) s v head)

variable {m : Process} {regs : State} {h : Nat} {z : Process × State}

/-- A successful mapped instruction agrees on registers with a typed
step for some operands. For LDP the selected half suffices. No reads of
unused operands or permissions outside the actual trace are needed. -/
theorem block_x19 {k : Kind} {left right dst : Nat}
    (ok : helperBlock k m left right dst regs = some z) : z.2.r 19 = regs.r 19 := by
  unfold helperBlock at ok
  refine fold_x19 ok ?_
  intro op member t u done
  have safe := List.all_eq_true.mp (code_x19 k) op member
  suffices ∃ x y, u.2 = GroupOps.step x y t.2 op by
    obtain ⟨x,y,eq⟩ := this
    rw [eq,op_x19 safe]
  cases op <;> try exact ⟨zero,zero,congrArg Prod.snd (Option.some.inj done).symm⟩
  case load d e r hi =>
    let p := if r then right else left
    change (do
      let v ← inputPair t.1 (if hi then p+16 else p)
      return (t.1,GroupOps.put (GroupOps.put t.2 d v.1) e v.2)) = some u at done
    obtain ⟨v,_,eq⟩ := Option.bind_eq_some_iff.mp done
    refine ⟨(v,v),(v,v),?_⟩
    rw [← Option.some.inj eq]
    cases r <;> cases hi <;> rfl
  case store d e hi =>
    change (do
      let out ← DeployWide.pair t.1 (if hi then dst+16 else dst)
        (read t.2 d).toUInt64 (read t.2 e).toUInt64
      return (out,GroupOps.step zero zero t.2 (.store d e hi))) = some u at done
    obtain ⟨out,_,eq⟩ := Option.bind_eq_some_iff.mp done
    exact ⟨zero,zero,congrArg Prod.snd (Option.some.inj eq).symm⟩

theorem step_x19 {s : Process × State} {c : Call} (ok : step h s c = some z) :
    z.2.r 19 = s.2.r 19 :=
  block_x19 ok

theorem run_x19 {s : Process × State} {cs : List Call} (ok : cs.foldlM (step h) s = some z) :
    z.2.r 19 = s.2.r 19 :=
  fold_x19 ok fun _ _ _ _ done => step_x19 done

theorem point_x19 {p q : Extended} (ok : point h m regs p q = some z) :
    z.2.r 19 = regs.r 19 := by
  unfold point at ok
  obtain ⟨start,_,done⟩ := Option.bind_eq_some_iff.mp ok
  exact run_x19 done

#print axioms op_x19
#print axioms code_x19
#print axioms block_x19
#print axioms step_x19
#print axioms run_x19
#print axioms point_x19
end Fastpq.Security.DeployGroup.Helper
