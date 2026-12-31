import FastpqDeployUpdateFrame

/-! The register pairs occupy a physical save area just below the caller
frame. This area lies outside the live context and all three borrowed
slices, so the abstract data used by the copy effects stays unchanged.
Read the saved values back from the actual process after the imports. -/
namespace Fastpq.Security.DeploySpill
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open NoritoProof (Bytes)
open ImportBinder (Bank)
open DeployService (Source Resident)
open DeployPadReturn (Space patch patch_live patch_allow patch_away patch_read)
open DeployUpdate (Frame)
open DeployBind (Dispatch Schedule imports)
open DeployCaller (dispatch)
open PlatformExec (Job)
open PlatformProcess (bytes)
open PlatformSlices (Live)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1000000

variable {a : Caller} {s cache : Nat} {disk b d stack : Stack} {m t : Process}
    {raw v sig r k msg : Bytes} {reg : Nat → Bank} {xs : List (Dispatch × Job)}

private theorem outside (borrow : ChallengeInputs.Borrow a b sig k msg)
    {p : Nat} (lo : sp a-64 ≤ p) (hi : p < sp a) : ¬ Live a p := by
  have room : 1344 ≤ a.sp := borrow.room
  have first := borrow.signatureRegion
  have second := borrow.keyRegion
  have third := borrow.messageRegion
  unfold ChallengeInputs.below at first second third
  intro hit
  unfold Live PlatformSlices.Public PlatformBorrow.sigPtr PlatformBorrow.keyPtr
    PlatformBorrow.msgPtr at hit
  unfold sp at lo hi hit
  omega

theorem spilled (space : Space a s cache) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Frame a s cache b m d raw) (width : v.length = 64) :
    Frame a s cache b (patch m (sp a-64) v) d raw := by
  have live := patch_live space h.live (sp a-64) v (by omega) (by omega)
  refine ⟨⟨live.host,live.image,?_⟩,h.acc.same (patch_allow _ _ _),h.key.patch _ _ (by omega)
    (by have := space.low;omega),h.scalar,h.sources,h.context⟩
  intro p hit
  have low := space.low
  have sep : p < sp a-64 ∨ sp a-64+v.length ≤ p := by
    apply Classical.byContradiction
    intro overlap
    exact outside borrow (by omega) (by omega) hit
  rw [live.stored p hit,WideStack.outside _ _ _ _ sep]

private theorem batchOutside (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : PlatformBorrow.Regions a)
    (mem : ∀ x ∈ xs, x ∈ imports.zip (PlatformTrace.jobs a reg))
    (calls : DeployCaller.batch s m xs = some t) (p : Nat) (away : ¬ Live a p) : t p = m p := by
  induction xs generalizing m d with
  | nil =>
    rw [DeployCaller.batch] at calls
    rw [Option.some.inj calls]
  | cons x xs ih =>
    obtain ⟨q,j⟩ := x
    have pair := mem _ (List.mem_cons_self ..)
    have member := (List.of_mem_zip pair).2
    have safe := PlatformTrace.safe reg room j member
    have access := PlatformLocal.effect (PlatformLocal.accessible a reg j member)
    simp only [DeployCaller.batch,dispatch,DeployService.calledAt src h sched pair,
      Option.bind_eq_bind,Option.bind_some,
      DeployService.faults h.host (q.link s) j safe] at calls
    split at calls
    · contradiction
    rw [Option.bind_some] at calls
    have next := DeployService.updated src.clear h access
    rw [ih next (fun _ hx => mem _ (List.mem_cons_of_mem _ hx)) calls,
      PlatformCoherence.changeData,PlatformProcess.replace_at,access.outside _ _ away,
      ← PlatformProcess.replace_at,PlatformProcess.replace_bytes]

theorem batchKey (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack r k msg s) (room : PlatformBorrow.Regions a)
    (mem : ∀ x ∈ xs, x ∈ imports.zip (PlatformTrace.jobs a reg))
    (calls : DeployCaller.batch s m xs = some t) (key : DeploySig.Key a b m) :
    DeploySig.Key a b t := by
  refine key.kept (DeployPadReturn.batch_allow calls) ?_
  apply List.map_congr_left
  intro i hi
  have same := batchOutside src h sched room mem calls _ (key.outside i (List.mem_range.mp hi))
  simp only [bytes,same]

theorem readback (src : Source disk b a s cache) (space : Space a s cache)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Frame a s cache b m d raw)
    (sched : Schedule stack r k msg s) (width : v.length = 64)
    (mem : ∀ x ∈ xs, x ∈ imports.zip (PlatformTrace.jobs a reg))
    (calls : DeployCaller.batch s (patch m (sp a-64) v) xs = some t) (used : Nat) :
    get (bytes (patch t (sp a+288) (writeLE 8 used))) (sp a-64) 64 = v := by
  have low := space.low
  have wr := h.acc true (sp a-64) v.length (by omega) (by omega)
  have saved := patch_read wr
  rw [width] at saved
  rw [patch_away _ _ _ _ _ (.inl (by omega))]
  refine Eq.trans ?_ saved
  have live := (spilled space borrow h width).live
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have same := batchOutside src live sched (PlatformBorrow.regions borrow) mem calls
    (sp a-64+i) (outside borrow (by omega) (by omega))
  simp only [bytes,same]

#print axioms spilled
#print axioms batchKey
#print axioms readback
end Fastpq.Security.DeploySpill
