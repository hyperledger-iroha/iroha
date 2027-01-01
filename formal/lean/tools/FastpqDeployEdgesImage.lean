import FastpqDeployEdgesClosed

/-! Transfer the census to the executable mapping of the accepted image,
including processes whose non-image bytes have changed. -/
namespace Fastpq.Security.DeployEdges
open IteratorMapping (Process)
open WideStack (Stack)
open PlatformProcess (bytes)
open ScalarMachine (Caller)
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000

variable {a : Caller} {disk b d : Stack} {height s cache : Nat} {m : Process}

private theorem mapped (live : DeployService.Resident a s cache b m d) (pc : Nat)
    (is ws : List Nat)
    (h : is.mapM (fun i => DeployFile.fetch (bytes m) s (pc+4*i)) = some ws) :
    is.mapM (fun i => IteratorMapping.fetch m (pc+4*i)) = some ws := by
  induction is generalizing ws with
  | nil => exact h
  | cons i is ih =>
    rw [List.mapM_cons] at h ⊢
    obtain ⟨w,rd,rest⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨tail,ok,done⟩ := Option.bind_eq_some_iff.mp rest
    rw [DeployService.fetched live rd,ih tail ok]
    exact done

theorem loaded (r : Region) (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (live : DeployService.Resident a s cache b m d) :
    ContextLink.words m (s+r.start) r.count = some r.words ∧ Closed s r := by
  refine ⟨?_,closed r img.layout.page img.layout.fits⟩
  have now : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn live.same⟩
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  obtain ⟨v,u⟩ := Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1
  have code : DeployVerify.contents disk r.start r.words = true := by
    cases r
    · exact (Bool.and_eq_true_iff.mp v).2
    · exact u
  have actual := DeployVerify.readCode now (by rw [size]; cases r <;> decide)
    (by cases r <;> decide) (widths r) code
  rw [size] at actual
  exact mapped live (s+r.start) (List.range r.count) r.words actual

#print axioms loaded
end Fastpq.Security.DeployEdges
