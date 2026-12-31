import FastpqDeployPreserveSteps
import FastpqDeployPreserveEpilogue
import FastpqDeployReturnHead

/-! Run the deployed single-block padding path with the saved bank
supplied at entry. Publish the grouped frame stores before the two
imports, commit the cursor and tagged result before reloading the pairs,
and use the actual reloaded LR and callee-saved values. The incoming
caller's context copy is supplied in the existing Call projection. -/
namespace Fastpq.Security.DeployPreserve.Pad
open ContextPad (Saved CPU)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployCaller (Call entry posted)
open DeployService (Source Resident)
open DeployBind (Dispatch Schedule imports)
open DeployPadReturn (Space Access link commit committed patch_away patch_allow)
open PlatformProcess (bytes allow)
open PlatformExec (Job)
open SignatureInput
set_option maxRecDepth 30000
set_option maxHeartbeats 660000

def run (s : Nat) (a : Caller) (m : Process) (t : Call) (xs : List (Dispatch × Job))
    (v : GuardSave.Bank) : Option Returned := do
  guard (allow m false (sp a+496) 8 && allow m true (sp a+464) 1)
  let r ← start m (sp a) t v
  let saved ← save m (sp a) r.stack
  let mark ← r.buf[96]?
  let (mid,cpu) ← jobs s a (posted a saved t mark) r xs
  let (u,obj) ← emit s a mid cpu
  guard (sp a-464+u.saved.x19 = sp a+512)
  let out ← commit mid (sp a) u.used obj
  pop s (sp a) out u

structure Outcome (a : Caller) (s cache : Nat) (b : Stack) (m : Process) (d : Stack)
    (sig k msg : Bytes) (v : GuardSave.Bank) (out : Returned) (final : Stack) : Prop where
  live : Resident a s cache b out.mem final
  acc : Access a out.mem
  base : out.base = sp a
  pc : out.pc = link s
  regs : out.saved = incoming v (sp a+512) (link s)
  tag : bytes out.mem (sp a+512) = 0
  body : get (bytes out.mem) (sp a+513) 128 = Sha.pad (sig.take 32 ++ k ++ msg)
  seed : ScalarWords.load 8 (get (bytes out.mem) (sp a+304) 64) = ChallengeProgram.ivWords
  keep : DeployUpdate.Frame a s cache b m d (sig.take 32 ++ k ++ msg) →
    DeploySig.Key a b out.mem ∧ get (bytes out.mem) (sp a) 32 = sig.drop 32 ∧
      get (bytes out.mem) (a.reg 1).toNat 32 = sig.take 32
  pairs : get (bytes out.mem) (sp a-80) 80 = encode (incoming v (sp a+512) (link s))

variable {a : Caller} {s cache height : Nat} {disk b d stack : Stack}
    {sig k msg block : Bytes} {m w mid out : Process}

private theorem kept (len : block.length = 128) (ok : commit mid (sp a) 0 (0::block) = some out) :
    allow out = allow mid ∧ ∀ p n, p+n ≤ sp a+496 ∨ sp a+641 ≤ p →
      get (bytes out) p n = get (bytes mid) p n := by
  unfold commit at ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  rw [← Option.some.inj ok]
  have width : (0::block).length = 129 := by rw [List.length_cons,len]
  have cursor := CompactFields.width 8 0
  refine ⟨(patch_allow _ _ _).trans (patch_allow _ _ _),?_⟩
  intro p n sep
  rw [patch_away _ _ _ _ _ (by omega),patch_away _ _ _ _ _ (by omega)]

private theorem readLength (read : PlatformMapped.readBlock a m = some block) :
    block.length = 128 := by
  unfold PlatformMapped.readBlock at read
  split at read
  · rw [← Option.some.inj read]
    simp only [ImportMemory.read,List.length_map,List.length_range]
  · contradiction

private theorem chain {α β : Type} {x : Option α} {f : α → Option β} {out : Option β}
    {v : α} (ok : x = some v) (rest : f v = out) : (x >>= f) = out := by rw [ok]; exact rest

private theorem checked {c : Prop} [Decidable c] (h : c) : (guard c : Option Unit) = some () := by
  simp only [guard,h,↓reduceIte,Option.pure_def]

private theorem trace {v : GuardSave.Bank} {t : Call} {r cpu u : CPU}
    {xs : List (Dispatch × Job)} {z : Returned}
    (check : (allow m false (sp a+496) 8 && allow m true (sp a+464) 1) = true)
    (init : start m (sp a) t v = some r)
    (push : save m (sp a) r.stack = some w)
    (mark : r.buf[96]? = some 128)
    (batch : jobs s a (posted a w t 128) r xs = some (mid,cpu))
    (body : emit s a mid cpu = some (u,0::block))
    (dst : sp a-464+u.saved.x19 = sp a+512) (used : u.used = 0)
    (stored : commit mid (sp a) 0 (0::block) = some out)
    (ret : pop s (sp a) out u = some z) : run s a m t xs v = some z := by
  unfold run
  refine chain (checked check) ?_
  refine chain init ?_
  refine chain push ?_
  refine chain mark ?_
  refine chain batch ?_
  refine chain body ?_
  refine chain (checked dst) ?_
  rw [← used] at stored
  exact chain stored ret

theorem ran (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m d)
    (room : Space a s cache) (acc : Access a m) (sched : Schedule stack (sig.take 32) k msg s)
    (reg : Nat → ImportBinder.Bank) (localStack : Stack) (v : GuardSave.Bank) :
    let t := entry (sp a) s localStack (sig.take 32) k msg
    ∃ out final, run s a m t ((imports.zip (PlatformTrace.jobs a reg)).drop 5) v = some out ∧
      Outcome a s cache b m d sig k msg v out final := by
  intro t
  have low := room.low
  have high := room.room
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have lim : link s < 2^64 := by unfold link DeployReloc.entry; omega
  have check : (allow m false (sp a+496) 8 && allow m true (sp a+464) 1) = true :=
    Bool.and_eq_true_iff.mpr ⟨acc _ _ _ (by omega) (by omega),acc _ _ _ (by omega) (by omega)⟩
  have hr : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have hk : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have hm : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  obtain ⟨raw,used,trailer⟩ := DeployCaller.stored (sp a) s localStack hr hk hm
  let regs := incoming v (sp a+512) (link s)
  let buf := get t.mem 368 128
  have init : start m (sp a) t v = some (clear regs buf) :=
    started img src.ok h (sp a) t v low rfl rfl rfl rfl rfl used
  have mark : (clear regs buf).buf[96]? = some 128 := rfl
  obtain ⟨w,push,live,accW,readW,key⟩ := saved room borrow h acc regs
  obtain ⟨mid,batch,liveMid,perm,same,calls⟩ :=
    dispatched src img borrow live low sched reg t regs buf
  have accMid := accW.same perm
  have seed := DeployPadReturn.seed localStack hr hk hm liveMid
  have read := DeployCaller.returnedBlock (raw:=sig.take 32 ++ k ++ msg) (d:=d) t
    (by omega) liveMid (by simp [hr,hk,hm]) raw trailer
  have len := readLength read
  obtain ⟨u,body,pc,stack,running,dst,zero⟩ := emitted img src.ok liveMid regs buf len read
  obtain ⟨out,final,stored,alive,rights,tag,object,iv⟩ := committed room accMid liveMid len seed
  obtain ⟨permit,unchanged⟩ := kept len stored
  have pairs : get (bytes out) (sp a-80) 80 = encode regs := by
    rw [unchanged _ _ (.inl (by omega))]
    refine Eq.trans ?_ readW
    apply List.map_congr_left
    intro i hi
    have hi' := List.mem_range.mp hi
    have untouched := same (sp a-80+i) (separate borrow (by omega) (by omega))
    simp only [bytes,untouched]
  have load := loaded low rights v (by omega : sp a+512 < 2^64) lim pairs
  have ret := popped img src.ok alive low u pc stack running load
  refine ⟨_,final,trace check init push mark batch body (by rw [dst];omega) zero stored ret,
    alive,rights,rfl,rfl,rfl,tag,object,iv,?_,pairs⟩
  intro frame
  have savedFrame : DeployUpdate.Frame a s cache b w d (sig.take 32 ++ k ++ msg) :=
    ⟨live,accW,key frame.key,frame.scalar,frame.sources,frame.context⟩
  obtain ⟨coords,scalar⟩ := DeploySig.finished src borrow sched reg savedFrame t liveMid calls
  have head := DeployReturn.signatureHead borrow savedFrame liveMid
  have apart := coords.apart
  have sep := borrow.signatureRegion
  unfold ChallengeInputs.below at sep
  refine ⟨coords.kept permit (unchanged _ _ (by omega)),(unchanged _ _ (.inl (by omega))).trans scalar,
    (unchanged _ _ ?_).trans head⟩
  have depth : 1344 ≤ a.sp := borrow.room
  unfold sp
  omega

#print axioms ran
end Fastpq.Security.DeployPreserve.Pad
