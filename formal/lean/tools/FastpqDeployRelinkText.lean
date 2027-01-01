import FastpqDeployServiceMap
import FastpqDeployConsumerImage

/-! Relate every byte in the resident executable segment to the input
file, including offsets outside the selected routine. The short platform
interpreter cannot store to this segment, even with an unaligned store
crossing a boundary. The argument covers any permitted instruction prefix
and any successful invocation of that interpreter. -/
namespace Fastpq.Security.DeployRelink
open DeployMach (image)
open WideStack (Stack)
open IteratorMapping (Process)
open PlatformProcess (allow commit run bytes)
open PlatformCPU (State)
set_option maxHeartbeats 520000
set_option maxRecDepth 18000

def FileText (disk : Stack) (s : Nat) (m : Process) : Prop :=
  ∀ j, j < image.text.size →
    m (s + image.text.vm + j) = some ⟨disk (image.text.off+j),5,none⟩

variable {disk mem : Stack} {s cache : Nat} {m t : Process}

theorem fileText {a : ScalarMachine.Caller} {d : Stack}
    (loaded : DeployFile.Text disk s mem) (res : DeployService.Resident a s cache mem m d) :
    FileText disk s m := by
  intro j hj
  let p := s + image.text.vm + j
  have low : s + image.text.vm ≤ p := Nat.le_add_right _ _
  have hi : p < s + (image.text.vm + image.text.size) := by unfold p; omega
  have bound : p < s + image.dataConst.vm := by
    have eq : image.text.vm + image.text.size = image.dataConst.vm := rfl
    rwa [← eq]
  have inside : DeployService.Inside s p :=
    ⟨low,Nat.lt_trans bound (Nat.add_lt_add_left (by decide) s)⟩
  rw [res.image p inside,loaded p low hi]
  simp only [DeployService.perm,bound,↓reduceIte]
  simp only [p,Nat.add_sub_cancel_left]
  rfl

/-- One overlapping byte suffices to reject the entire bus write. -/
theorem denied (h : FileText disk s m) {addr n j : Nat} (small : j < image.text.size)
    (lo : addr ≤ s + image.text.vm + j) (hi : s + image.text.vm + j < addr + n) :
    allow m true addr n = false := by
  apply Bool.eq_false_iff.mpr
  intro ok
  obtain ⟨c,hit,yes⟩ := (PlatformProcess.allow_iff.mp ok).2
    (s + image.text.vm + j - addr) (by omega)
  rw [Nat.add_sub_of_le lo,h j small] at hit
  cases hit
  simp [PlatformProcess.permit,IteratorMapping.writable] at yes

theorem kept (h : FileText disk s m) {cpu : State} {w : Nat}
    (ok : PlatformBus.allowed (allow m) cpu w = true) (values : ImportMemory.Memory) :
    FileText disk s (commit m cpu w values) := by
  intro j small
  unfold commit
  split
  · rename_i addr n store
    rw [PlatformBus.allowed,store] at ok
    split
    · rename_i hit
      exact Bool.noConfusion (ok.symm.trans (denied h small hit.1 hit.2))
    · exact h j small
  · exact h j small

theorem afterRun (h : FileText disk s m) {cpu : State} {base fuel pc sp x0 : Nat}
    (ran : run m base cpu fuel = some (pc,sp,x0,t)) : FileText disk s t := by
  induction fuel generalizing m cpu with
  | zero => simp [run] at ran
  | succ fuel ih =>
    rw [run] at ran
    obtain ⟨w,_,step⟩ := Option.bind_eq_some_iff.mp ran
    by_cases done : w = 0xd65f03c0
    · simp only [done,↓reduceIte,Option.pure_def] at step
      cases step
      exact h
    simp only [done,↓reduceIte,Option.bind_eq_bind] at step
    split at step
    · rename_i ok
      try simp only [Option.pure_def,Option.bind_some] at step
      obtain ⟨r,_,next⟩ := Option.bind_eq_some_iff.mp step
      exact ih (kept h ok r.mem) next
    · contradiction

structure Protected (disk : Stack) (s : Nat) (m : Process) : Prop where
  backed : FileText disk s m
  noWrite : ∀ addr n j, j < image.text.size → addr ≤ s + image.text.vm + j →
    s + image.text.vm + j < addr + n → allow m true addr n = false
  returned : ∀ base cpu fuel pc sp x0 t, run m base cpu fuel = some (pc,sp,x0,t) →
    FileText disk s t

theorem protectedText {a : ScalarMachine.Caller} {d : Stack}
    (loaded : DeployFile.Text disk s mem) (res : DeployService.Resident a s cache mem m d) :
    Protected disk s m := by
  have h := fileText loaded res
  exact ⟨h,fun _ _ _ => denied h,fun _ _ _ _ _ _ _ => afterRun h⟩

#print axioms fileText
#print axioms denied
#print axioms kept
#print axioms afterRun
#print axioms protectedText
end Fastpq.Security.DeployRelink
