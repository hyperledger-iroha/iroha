import FastpqPlatformCoherence

/-! A single mutable address space from the first stub to the last RET.
The context move precedes dispatch to bzero. The caller projection
checks the read span and both write spans before that move. The loop
threads only the process, with no independent register-memory copy. -/
namespace Fastpq.Security.PlatformUnified
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
open ImportMemory (Memory)
open ImportDispatch (Bound view mark after Separate)
open ImportLoader (Valid)
open ImportFrames (Space frame)
open ImportCalls (Site symbol)
open PlatformSlices (Ready)
open PlatformProcess (bytes replace allow)
open PlatformCoherence (Resident changeData)
open PlatformExec (Job bank Safe applyJob)
open PlatformLocal (Accessible)
open WideStack (sp)
set_option maxRecDepth 16384
set_option maxHeartbeats 460000
noncomputable section

def prepare (m : Process) (base : Nat) (site : Site) : Option Process :=
  match site with
  | .clear =>
    if allow m false (base+96) 208 && allow m true (base+304) 208 &&
        allow m true (base+32) 16 then
      some (changeData m (fun s => PlatformExec.prepare base s site))
    else none
  | _ => some m

def step (slide cache base : Nat) (m : Process) (j : Job) : Option Process := do
  let u ← prepare m base j.site
  let (t,pc) ← ImportDispatch.step slide cache j.sp (bank j) j.site u
  PlatformAccess.invoke t slide pc j

def run (slide cache base : Nat) : Process → List Job → Option Process
  | m, [] => some m
  | m, j::js => (step slide cache base m j).bind fun t => run slide cache base t js

variable {a : Caller} {m : Process} {s : Memory} {slide cache : Nat}

private theorem move (h : PlatformAccess.Stored a m s) (fit : sp a+512 < 2^64)
    (site : Site) : prepare m (sp a) site =
      some (changeData m (fun v => PlatformExec.prepare (sp a) v site)) := by
  cases site
  all_goals try exact congrArg some (PlatformProcess.replace_bytes m).symm
  have rd := PlatformAccess.grant h false (p := sp a+96) (n := 208)
    (by omega) (fun i hi => .inl (by omega))
  have dst := PlatformAccess.grant h true (p := sp a+304) (n := 208)
    (by omega) (fun i hi => .inl (by omega))
  have len := PlatformAccess.grant h true (p := sp a+32) (n := 16)
    (by omega) (fun i hi => .inl (by omega))
  simp only [prepare,rd,dst,len,Bool.and_self,↓reduceIte]

theorem advanced (h : Resident a slide cache m s) (ok : Ready a slide)
    (v : Valid slide cache) (sep : Separate slide cache) (space : Space a slide)
    (fit : sp a+512 < 2^64) (rest : Completion) (b : Bound) (j : Job)
    (same : j.sp = frame a j.site) (safe : Safe j) (access : Accessible a j) :
    ∃ u, Resident a slide cache u (applyJob (sp a) s j) ∧
      step slide cache (sp a) (view m slide cache rest b) j =
        some (view u slide cache rest (mark b (symbol j.site))) := by
  let f := fun x => PlatformExec.prepare (sp a) x j.site
  let g := fun x => PlatformExec.effect x j
  let t := changeData m f
  let d := after t slide (frame a j.site) b j.site
  let k := mark b (symbol j.site)
  have localF := PlatformLocal.prepared a j.site
  have localG := PlatformLocal.effect access
  have moved : Resident a slide cache t (f s) := PlatformCoherence.updated h localF
  have sent : Resident a slide cache d (f s) :=
    PlatformCoherence.dispatched moved ok space b j.site
  have ready := PlatformCoherence.visible ok sent.data cache rest k
  have wr := PlatformAccess.grant ready true (p := j.dst) (n := j.len)
    (Nat.le_of_lt safe.2.1) access.dst
  have rd := fun hc => PlatformAccess.grant ready false (p := j.src) (n := j.len)
    (safe.2.2 hc).2.1 (access.src hc)
  have ret := PlatformAccess.called (PlatformKeep.view sent.host sep rest k) slide j safe wr rd
  refine ⟨changeData d g,PlatformCoherence.updated sent localG,?_⟩
  rw [step,move (PlatformCoherence.visible ok h.data cache rest b) fit,
    PlatformCoherence.commute ok h.data localF,Option.bind_eq_bind,Option.bind_some,same,Option.bind_eq_bind,
    ImportDispatch.executed moved.code v sep (moved.stacks j.site),Option.bind_some]
  exact ret.trans (congrArg some (PlatformCoherence.commute ok sent.data localG cache rest k))

theorem followed (h : Resident a slide cache m s) (ok : Ready a slide)
    (v : Valid slide cache) (sep : Separate slide cache) (space : Space a slide)
    (fit : sp a+512 < 2^64) (rest : Completion) (b : Bound) (js : List Job)
    (jobs : ∀ j ∈ js, j.sp = frame a j.site ∧ Safe j ∧ Accessible a j) :
    ∃ u, Resident a slide cache u (js.foldl (applyJob (sp a)) s) ∧
      run slide cache (sp a) (view m slide cache rest b) js =
        some (view u slide cache rest (ImportHistory.seen b (js.map PlatformExec.call))) := by
  induction js generalizing m s b with
  | nil => exact ⟨m,h,rfl⟩
  | cons j js ih =>
    obtain ⟨same,safe,access⟩ := jobs j (.head _)
    obtain ⟨d,good,one⟩ := advanced h ok v sep space fit rest b j same safe access
    obtain ⟨u,last,done⟩ := ih good (mark b (symbol j.site)) (fun i hi => jobs i (.tail _ hi))
    refine ⟨u,last,?_⟩
    rw [run,one,Option.bind_some]
    exact done

end
end Fastpq.Security.PlatformUnified
