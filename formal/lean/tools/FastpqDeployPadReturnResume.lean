import FastpqDeploySigPad
import FastpqDeployPadReturnStore
import FastpqDeployPadReturnTail
import FastpqDeployPadReturnInvoke

/-! Materialize the saved pairs and the completed object in process
memory. Continue at the restored link with the recovered SP and X21.
The process that supplies the tag also supplies the instructions, the
chaining words, the compression input and the constant table. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open NoritoProof (Bytes)
open PlatformProcess (bytes)
open DeployService (Resident)
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

def drive {α : Type} (s : Nat) (a : Caller) (m : Process) (r : ContextPad.CPU)
    (next : Process → Nat → Nat → Nat → Option α) := do
  let block ← PlatformMapped.readBlock a m
  let (t,stack) ← spill m (sp a) r.stack
  let data ← tail s t r stack block
  let base := sp a-464
  guard (base+data.dst = base+data.sp+512)
  let out ← commit t (base+data.sp) data.used data.object
  next out (base+data.sp) data.pc data.x21

def resume (s : Nat) (a : Caller) (m : Process) (r : ContextPad.CPU) :=
  drive s a m r (invoke s)

variable {a : Caller} {s cache height : Nat} {m : Process} {disk b d : Stack} {block : Bytes}

private theorem chain {α β : Type} {x : Option α} {f : α → Option β} {out : Option β}
    {v : α} (ok : x = some v) (rest : f v = out) : (x >>= f) = out := by rw [ok]; exact rest

private theorem ensure {p : Prop} [Decidable p] (h : p) : (guard p : Option Unit) = some () := by
  simp only [guard,h,↓reduceIte,Option.pure_def]

private theorem path {α : Type} (next : Process → Nat → Nat → Nat → Option α)
    {t out : Process} {r : ContextPad.CPU} {savedPairs : Nat → Option (Nat × Nat)}
    (low : 464 ≤ sp a)
    (read : PlatformMapped.readBlock a m = some block)
    (saved : spill m (sp a) r.stack = some (t,savedPairs))
    (done : tail s t r savedPairs block =
      some ⟨464,link s,sp a+512,976,0,0::block⟩)
    (stored : commit t (sp a) 0 (0::block) = some out) :
    drive s a m r next = next out (sp a) (link s) (sp a+512) := by
  have addr : sp a-464+976 = sp a-464+464+512 := by omega
  have store : commit t (sp a-464+464) 0 (0::block) = some out := by
    rw [Nat.sub_add_cancel low,stored]
  unfold drive
  refine chain read ?_
  refine chain saved ?_
  refine chain done ?_
  refine chain (ensure addr) ?_
  refine chain store ?_
  exact congrArg (fun p => next out p (link s) (sp a+512)) (Nat.sub_add_cancel low)

theorem delivered (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (room : Space a s cache) (acc : Access a m) (r : ContextPad.CPU)
    (cpu : ∃ buf, r = atCopy (sp a) s buf)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (read : PlatformMapped.readBlock a m = some block) :
    ∃ out final, Resident a s cache b out final ∧ Access a out ∧
      bytes out (sp a+512) = 0 ∧ get (bytes out) (sp a+513) 128 = block ∧
      ScalarWords.load 8 (get (bytes out) (sp a+304) 64) = ChallengeProgram.ivWords ∧
      (DeploySig.Key a b m → DeploySig.Key a b out ∧
        get (bytes out) (sp a) 32 = get (bytes m) (sp a) 32 ∧
          ∀ ptr, ptr+32 ≤ sp a-80 ∨ sp a+641 ≤ ptr →
            get (bytes out) ptr 32 = get (bytes m) ptr 32) ∧
      ∀ {α : Type} (next : Process → Nat → Nat → Nat → Option α),
        drive s a m r next = next out (sp a) (link s) (sp a+512) := by
  obtain ⟨buf,rfl⟩ := cpu
  have len : block.length = 128 := by
    have e := read
    unfold PlatformMapped.readBlock at e
    split at e
    · rw [← Option.some.inj e]
      simp only [ImportMemory.read,List.length_map,List.length_range]
    · contradiction
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have lim : link s < 2^64 := by unfold link DeployReloc.entry; omega
  obtain ⟨t,_,saved,live,perm,same⟩ := spilled room acc h (link s) lim
  have done := returned img ok live buf block len
  have kept : ScalarWords.load 8 (get (bytes t) (sp a+304) 64) = ChallengeProgram.ivWords := by
    rw [same _ _ (by omega),init]
  obtain ⟨out,_,stored,final,accessOut,tag,body,seed⟩ := committed room perm live len kept
  exact ⟨out,_,final,accessOut,tag,body,seed,fun k => DeploySig.padKeep k len saved stored,fun next =>
    path next (r:=atCopy (sp a) s buf) room.low read saved done stored⟩

theorem resumed (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (room : Space a s cache) (acc : Access a m) (r : ContextPad.CPU)
    (cpu : ∃ buf, r = atCopy (sp a) s buf)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (read : PlatformMapped.readBlock a m = some block) :
    resume s a m r = DeployPost.entered s a m := by
  obtain ⟨out,_,final,accessOut,tag,body,seed,_,go⟩ := delivered img ok h room acc r cpu init read
  exact (go (invoke s)).trans
    ((invoked img ok final room.room accessOut tag body seed).trans (post_eq img ok h read).symm)

#print axioms delivered
#print axioms resumed
end Fastpq.Security.DeployPadReturn
