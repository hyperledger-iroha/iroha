import FastpqDeployPadReturnFrame
import FastpqDeployPadReturnSeed
/-! Propagate the process from the five update calls through the caller
and the two padding calls to a fresh read of the complete block. The
padding CPU supplies the clear arguments and the byte that precedes
the zeroes. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ImportBinder (Bank)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open DeployService (Source Resident)
open DeployBind (Dispatch Schedule imports)
open PlatformExec (Job)
open PlatformCoherence (changeData)
open PlatformProcess (allow bytes allow_replace)
open DeployPadReturn (setup setup_eq captured atClear atCopy Access batch_allow)
set_option maxRecDepth 34000
set_option maxHeartbeats 180000
noncomputable section

variable {s cache height : Nat} {a : Caller} {disk b d stack : Stack} {sig k msg : Bytes}
    {m : Process}

/-- Both argument lists use the addresses and widths computed by the padding
routine. Its register addresses are relative to the 464-byte callee frame. -/
def remaining (a : Caller) (r t : ContextPad.CPU) :
    List (Dispatch × Job) → Option (List (Dispatch × Job))
  | [(q,j),(u,f)] => some [(q,{j with dst := sp a-464+r.x0, len := r.x1}),
      (u,{f with dst := sp a-464+t.x0, src := sp a-464+t.x1, len := t.x2})]
  | _ => none

structure Pending where
  mem : Process
  cpu : ContextPad.CPU

def complete (s : Nat) (a : Caller) (m : Process) (t : Call)
    (xs : List (Dispatch × Job)) : Option Pending := do
  guard (allow m false (sp a+496) 8 && allow m true (sp a+464) 1)
  let cpu ← padPrefix m (sp a) t
  let mark ← cpu.buf[96]?
  let second ← setup s m cpu
  let rest ← remaining a cpu second xs
  let out ← batch s (posted a m t mark) rest
  return ⟨out,second⟩

private theorem nextTwo (a : Caller) (r t : ContextPad.CPU) (q u : Dispatch) (j f : Job)
    (addr : sp a-464+r.x0 = j.dst) (n : r.x1 = j.len)
    (dst : sp a-464+t.x0 = f.dst) (src : sp a-464+t.x1 = f.src) (len : t.x2 = f.len) :
    remaining a r t [(q,j),(u,f)] = some [(q,j),(u,f)] := by
  simp only [remaining,addr,n,dst,src,len]

private theorem ready (a : Caller) (reg : Nat → Bank) (r t : ContextPad.CPU)
    (addr : sp a-464+r.x0 = sp a+465) (n : r.x1 = 15)
    (dst : sp a-464+t.x0 = sp a+480) (src : sp a-464+t.x1 = sp a+32) (len : t.x2 = 16) :
    remaining a r t ((imports.zip (PlatformTrace.jobs a reg)).drop 5) =
      some ((imports.zip (PlatformTrace.jobs a reg)).drop 5) := by
  have pos : ((imports.zip (PlatformTrace.jobs a reg)).drop 5) =
      [(imports[5],(PlatformTrace.jobs a reg)[5]'(by simp [PlatformTrace.jobs])),
       (imports[6],(PlatformTrace.jobs a reg)[6]'(by simp [PlatformTrace.jobs]))] := by rfl
  rw [pos]
  exact nextTwo _ _ _ _ _ _ _ addr n dst src len

private theorem done {t : Call} {r v : ContextPad.CPU} {xs : List (Dispatch × Job)} {out : Process}
    (check : (allow m false (sp a+496) 8 && allow m true (sp a+464) 1) = true)
    (e : padPrefix m (sp a) t = some r) (mark : r.buf[96]? = some 128)
    (moved : setup s m r = some v) (rest : remaining a r v xs = some xs)
    (tail : batch s (posted a m t 128) xs = some out) :
    complete s a m t xs = some ⟨out,v⟩ := by
  simp only [complete,check,guard,Option.pure_def,Option.bind_eq_bind,↓reduceIte,
    Option.bind_some,e,mark,moved,rest,tail]

private theorem exactEffect (a : Caller) (t : Call) (d : Stack) :
    after a t d =
      ImportMemory.copy (ImportMemory.zero (PlatformSequence.tag (publish a t d) (sp a+464))
        (sp a+465) 15) (sp a+480) (sp a+32) 16 := by
  unfold after PlatformSequence.finish
  simp only [Nat.add_assoc,Nat.reduceAdd]

private theorem grant (h : Resident a s cache b m d) (limit : sp a+512 < 2^64) :
    (allow m false (sp a+496) 8 && allow m true (sp a+464) 1) = true := by
  apply Bool.and_eq_true_iff.mpr
  exact ⟨PlatformAccess.grant h.stored false (p:=sp a+496) (n:=8) (by omega) (fun i hi => .inl (by omega)),
    PlatformAccess.grant h.stored true (p:=sp a+464) (n:=1) (by omega) (fun i hi => .inl (by omega))⟩

theorem completed (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m d)
    (acc : Access a m) (sched : Schedule stack (sig.take 32) k msg s) (reg : Nat → Bank) (localStack : Stack) :
    let t := entry (sp a) s localStack (sig.take 32) k msg
    ∃ out : Pending, complete s a m t ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some out ∧
      Resident a s cache b out.mem (after a t d) ∧ Access a out.mem ∧
      (∃ buf, out.cpu = atCopy (sp a) s buf) ∧
      ScalarWords.load 8 (get (bytes out.mem) (sp a+304) 64) = ChallengeProgram.ivWords ∧
      PlatformMapped.readBlock a out.mem = some (SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg)) ∧
      batch s (posted a m t 128) ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some out.mem := by
  intro t
  have room := PlatformBorrow.regions borrow
  have low : 1344 ≤ a.sp := borrow.room
  have limit := room.frame
  have check := grant h limit
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  obtain ⟨buf,used,last⟩ := stored (sp a) s localStack len key size
  obtain ⟨r,e,_,_,_,dst,n,_,_,mark,_⟩ := padReached img src.ok h (sp a) t
    (by unfold sp;omega) rfl rfl rfl rfl rfl used
  have small : 464 ≤ sp a := by unfold sp; omega
  have eq := captured img src.ok h (sp a) t small rfl rfl rfl rfl rfl rfl rfl used
  have state := Option.some.inj (e.symm.trans eq)
  have moved := setup_eq img src.ok h (sp a) (get t.mem 368 128)
  rw [← state] at moved
  have rest := ready a reg r (atCopy (sp a) s (get t.mem 368 128)) dst n
    (by change sp a-464+944 = _; omega) (by change sp a-464+496 = _;omega) rfl
  obtain ⟨out,tail,final⟩ := finalCalls src (postedAt src.clear h t) sched room reg
  rw [← exactEffect] at final
  have stable := batch_allow tail
  simp only [posted,changeData,allow_replace] at stable
  exact ⟨_,done check e mark moved rest tail,final,acc.same stable,⟨_,rfl⟩,
    DeployPadReturn.seed localStack len key size final,returnedBlock (raw:=sig.take 32 ++ k ++ msg) (d:=d) t limit final (by simp [len,key,size]) buf last,tail⟩
#print axioms completed
end
end Fastpq.Security.DeployCaller
