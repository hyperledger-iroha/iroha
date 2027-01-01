import FastpqDeployPreserveSlots

/-! Run the short clear and copy through their actual relocated BL sites
and platform bodies. Fetch the three intervening argument instructions
from the process returned by the clear. The five saved pairs lie outside
the live regions of both jobs. -/
namespace Fastpq.Security.DeployPreserve.Pad
open ContextPad (Saved CPU)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open PlatformProcess (bytes allow)
open PlatformCoherence (changeData)
open PlatformExec (Job)
open PlatformSlices (Live)
open IteratorMapping (Process)
open DeployBind (Dispatch Schedule imports)
open DeployCaller (Call dispatch posted postedAt localPublish localStore)
open DeployService (Resident Source)
open DeployPadReturn (Space Access link setup padWords_eq)
open DeployHash (padEntry)
set_option maxRecDepth 28000
set_option maxHeartbeats 600000

def clear (r : Saved) (buf : Bytes) : CPU :=
  { clobber := fun _ => {}
    pc := 23, sp := 0
    saved := {r with x19 := 976, x20 := 832, x21 := 16, x22 := 496, x23 := 16, x24 := 928, x29 := 448}
    stack := slots r
    x0 := 929, x1 := 15, x2 := 16, x8 := 128
    buf := ContextPad.put buf 96 1 [128], used := 96 }

def copy (s : Nat) (r : Saved) (buf : Bytes) : CPU :=
  let t := clear r buf
  {t with pc := 27, x0 := 944, x1 := 496, x2 := 16,
          saved := {t.saved with x30 := s+padEntry+4*24}}

def jobs (s : Nat) (a : Caller) (m : Process) (r : CPU) :
    List (Dispatch × Job) → Option (Process × CPU)
  | [(q,j),(u,f)] => do
    let mid ← dispatch s m q {j with dst := sp a-464+r.x0, len := r.x1}
    let t ← setup s mid r
    let out ← dispatch s mid u {f with dst := sp a-464+t.x0,src := sp a-464+t.x1,len := t.x2}
    return (out,t)
  | _ => none

variable {a : Caller} {s cache height : Nat} {disk b d stack : Stack}
    {m t : Process} {sig k msg : Bytes} {reg : Nat → ImportBinder.Bank}

theorem moved (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m d) (r : Saved) (buf : Bytes) :
    setup s m (clear r buf) = some (copy s r buf) := by
  have e := padWords_eq img ok h 24 3 (by rw [DeployHash.lengths.1]; decide)
  unfold setup
  simp only [show (clear r buf).pc = 23 by rfl,Nat.reduceAdd,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some,e]
  rfl

private theorem unchanged (m : Process) {f : Stack → Stack} (locality : PlatformLocal.Local a f)
    (p : Nat) (away : ¬ Live a p) : changeData m f p = m p := by
  rw [changeData,PlatformProcess.replace_at,locality.outside _ _ away,
    ← PlatformProcess.replace_at,PlatformProcess.replace_bytes]

private theorem one (src : Source disk b a s cache) (h : Resident a s cache b m d)
    (sched : Schedule stack (sig.take 32) k msg s) (regions : PlatformBorrow.Regions a)
    {q : Dispatch} {j : Job} (pair : (q,j) ∈ imports.zip (PlatformTrace.jobs a reg)) :
    ∃ t, dispatch s m q j = some t ∧ Resident a s cache b t (PlatformExec.effect d j) ∧
      allow t = allow m ∧ ∀ p, ¬ Live a p → t p = m p := by
  have member := (List.of_mem_zip pair).2
  have safe := PlatformTrace.safe reg regions j member
  have access := PlatformLocal.accessible a reg j member
  have effect := PlatformLocal.effect access
  have wr := PlatformAccess.grant h.stored true (p:=j.dst) (n:=j.len)
    (Nat.le_of_lt safe.2.1) access.dst
  have rd := fun hc => PlatformAccess.grant h.stored false (p:=j.src) (n:=j.len)
    (safe.2.2 hc).2.1 (access.src hc)
  refine ⟨_,?_,DeployService.updated src.clear h effect,PlatformProcess.allow_replace _ _,
    unchanged m effect⟩
  rw [dispatch,DeployService.calledAt src h sched pair]
  exact DeployService.called h.host (q.link s) j safe wr rd

private theorem chain {α β : Type} {x : Option α} {f : α → Option β} {out : Option β}
    {v : α} (ok : x = some v) (rest : f v = out) : (x >>= f) = out := by rw [ok]; exact rest

private theorem issue {q u : Dispatch} {j f : Job} {m mid out : Process} {r t : CPU}
    (first : dispatch s m q {j with dst := sp a-464+r.x0, len := r.x1} = some mid)
    (sec : setup s mid r = some t)
    (last : dispatch s mid u {f with dst := sp a-464+t.x0,src := sp a-464+t.x1,len := t.x2} = some out) :
    jobs s a m r [(q,j),(u,f)] = some (out,t) := by
  rw [jobs]
  refine chain first ?_
  refine chain sec ?_
  exact chain last rfl

private theorem steps (a : Caller) (s : Nat) (r : Saved) (buf : Bytes) (low : 464 ≤ sp a)
    {q u : Dispatch} {j f : Job} {m mid out : Process}
    (dst : j.dst = sp a+465) (len : j.len = 15)
    (dest : f.dst = sp a+480) (fromAddr : f.src = sp a+32) (n : f.len = 16)
    (first : dispatch s m q j = some mid) (sec : setup s mid (clear r buf) = some (copy s r buf))
    (last : dispatch s mid u f = some out) :
    jobs s a m (clear r buf) [(q,j),(u,f)] = some (out,copy s r buf) := by
  have addr : sp a-464+(clear r buf).x0 = j.dst := by rw [dst];change sp a-464+929 = _;omega
  have addr' : sp a-464+(copy s r buf).x0 = f.dst := by rw [dest];change sp a-464+944 = _;omega
  have src : sp a-464+(copy s r buf).x1 = f.src := by rw [fromAddr];change sp a-464+496 = _;omega
  have k1 : (clear r buf).x1 = j.len := len.symm
  have k2 : (copy s r buf).x2 = f.len := n.symm
  refine issue ?_ sec ?_
  · rw [addr,k1]
    exact first
  · rw [addr',src,k2]
    exact last

theorem dispatched (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m d)
    (low : 464 ≤ sp a) (sched : Schedule stack (sig.take 32) k msg s)
    (reg : Nat → ImportBinder.Bank) (t : Call) (r : Saved) (buf : Bytes) :
    ∃ out, jobs s a (posted a m t 128) (clear r buf)
        ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some (out,copy s r buf) ∧
      Resident a s cache b out (DeployCaller.after a t d) ∧ allow out = allow m ∧
      (∀ p, ¬ Live a p → out p = m p) ∧
      DeployCaller.batch s (posted a m t 128) ((imports.zip (PlatformTrace.jobs a reg)).drop 5) =
        some out := by
  let xs := imports.zip (PlatformTrace.jobs a reg)
  have length : xs.length = 7 := rfl
  have regions := PlatformBorrow.regions borrow
  obtain ⟨mid,first,h1,perm,keep⟩ := one (reg:=reg) src (postedAt src.clear h t) sched regions
    (show ((xs[5]'(by omega)).1,(xs[5]'(by omega)).2) ∈ xs from List.getElem_mem _)
  have setup := moved img src.ok h1 r buf
  obtain ⟨out,last,h2,rights,unchanged2⟩ := one (reg:=reg) src h1 sched regions
    (show ((xs[6]'(by omega)).1,(xs[6]'(by omega)).2) ∈ xs from List.getElem_mem _)
  refine ⟨out,steps a s r buf low rfl rfl rfl rfl rfl first setup last,h2,?_,?_,?_⟩
  · rw [rights,perm]
    simp only [posted,changeData,PlatformProcess.allow_replace]
  · intro p away
    rw [unchanged2 p away,keep p away,posted,unchanged _ (localStore a 464 [128] (by decide)) p away,
      unchanged _ (localPublish a t) p away]
  · change DeployCaller.batch s _ [xs[5]'(by omega),xs[6]'(by omega)] = _
    rw [DeployCaller.batch,first,Option.bind_some,DeployCaller.batch,last,Option.bind_some,
      DeployCaller.batch]

#print axioms moved
#print axioms dispatched
end Fastpq.Security.DeployPreserve.Pad
