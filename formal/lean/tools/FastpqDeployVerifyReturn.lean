import FastpqDeployVerifyInputs
import FastpqDeployEquation

/-! Carry the daemon's SP, registers and bytes through both verifier
exits. The scalar branch determines which save areas were used. -/
namespace Fastpq.Security.DeployVerify
open DeployConsumer
open GuardSave (CPU Bank)
open WideStack (Stack get)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open SignatureInput (Point decodePoint verifyEd)
open ScalarMachine (Caller)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000
variable {disk m : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point}

open IteratorMapping (Process)
open ReturnFrame (working nested)

private def effects (c : Caller) (s t : Stack) (lr : UInt64) :=
  if DecoderRefinement.little ((get s (c.reg 1).toNat 64).drop 32) < SignatureInput.order then
    nested c s t lr
  else working c s t

def memory (c : Caller) (s t : Stack) (lr : UInt64) : Stack :=
  fun i => effects c s t lr i

theorem outside (c : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ c.sp)
    (i : Nat) (away : i < c.sp-2560 ∨ c.sp ≤ i) : memory c s t lr i = s i := by
  have keep : get (working c s t) i 1 = get s i 1 := by
    rw [working,ReturnSave.clear _ _ _ _ _ _ (by unfold WideStack.sp;omega),
      ReturnSave.outerApart _ _ _ _ _ (by omega)]
  have eq : get (effects c s t lr) i 1 = get s i 1 := by
    unfold effects
    split
    · rw [nested,ReturnSave.clear _ _ _ _ _ _ (by unfold WideStack.sp;omega),
        ReturnSave.pushedApart _ _ _ _ _ (by unfold WideStack.sp;omega),keep]
    · exact keep
  exact (List.cons.inj (show [effects c s t lr i] = [s i] from eq)).1

def registers (x : ReturnFrame.Exit) (other : Bank) : Bank := fun i =>
  if i = 0 then x.w0.toUInt64 else
  if i = 19 then x.regs.x20_19.2 else
  if i = 20 then x.regs.x20_19.1 else
  if i = 21 then x.regs.x22_21.2 else
  if i = 22 then x.regs.x22_21.1 else
  if i = 23 then x.regs.x24_23.2 else
  if i = 24 then x.regs.x24_23.1 else
  if i = 25 then x.regs.x26_25.2 else
  if i = 26 then x.regs.x26_25.1 else
  if i = 29 then x.regs.fp_lr.1 else
  if i = 30 then x.regs.fp_lr.2 else
  other i

def project (proc : Process) (slide : Nat) (b : CPU) (t : Stack) (lr : UInt64) (regs : Bank) :
    Option CPU :=
  if al : b.sp % 16 = 0 then
    if deep : 2560 ≤ b.sp then
      if fit : b.sp < 2^64 then
        let c := caller b al deep fit
        (ReturnMachine.execute proc slide c b.mem t lr (ReturnFrame.readBack c b.mem t lr)
          (fun _ => SignatureExit.compute proc slide c b.mem)).map fun x =>
          ⟨x.sp,x.pc.toNat,registers x regs,memory c b.mem t lr⟩
      else none
    else none
  else none

structure Returned (disk : Stack) (sp slide : Nat) (r : Bank) (k sig : Bytes) (msg : Hash)
    (b u : CPU) : Prop where
  normal : Normal b u
  code : u.reg 0 = 5 ∨ u.reg 0 = 0xffffffff
  verdict : (u.reg 0).toNat % 256 = 255 ↔ verifyEd k msg sig = true
  intact : ∀ i, i < b.sp-2560 ∨ b.sp ≤ i → u.mem i = b.mem i
  image : Image disk u.mem sp slide
  args : Args k sig msg.toList u.mem sp slide r

private theorem codeOf {w : Nat} (h : w = 5 ∨ w = 0xffffffff) :
    (w.toUInt64 = 5 ∨ w.toUInt64 = 0xffffffff) ∧ w.toUInt64.toNat = w := by
  rcases h with rfl|rfl <;> decide

private theorem projected (b : CPU) (al : b.sp % 16 = 0) (depth : 2560 ≤ b.sp)
    (fit : b.sp < 2^64) (proc : Process) (slide : Nat) (t : Stack) (lr : UInt64)
    (regs : Bank) (w : Nat)
    (exec : let c := caller b al depth fit
            ReturnMachine.execute proc slide c b.mem t lr (ReturnFrame.readBack c b.mem t lr)
              (fun _ => SignatureExit.compute proc slide c b.mem) = some (ReturnFrame.returnTo c w)) :
    let c := caller b al depth fit
    let x := ReturnFrame.returnTo c w
    project proc slide b t lr regs =
      some ⟨x.sp,x.pc.toNat,registers x regs,memory c b.mem t lr⟩ := by
  simp only [project,al,depth,fit,↓reduceDIte]
  dsimp only at exec
  rw [exec, Option.map_some]

private theorem post {u : CPU} {w : Nat} (h : Image disk b.mem sp slide)
    (args : Args k sig msg.toList b.mem sp slide r)
    (stk : b.sp = sp+1216) (range : w = 5 ∨ w = 0xffffffff)
    (eq : w % 256 = 255 ↔ verifyEd k msg sig = true)
    (pc : u.pc = (b.reg 30).toNat) (spEq : u.sp = b.sp)
    (out : u.reg 19 = b.reg 19) (saved : u.reg 26 = b.reg 26)
    (value : u.reg 0 = w.toUInt64)
    (same : ∀ i, i < b.sp-2560 ∨ b.sp ≤ i → u.mem i = b.mem i) :
    Returned disk sp slide r k sig msg b u := by
  have keep : Outside sp b.mem u.mem := fun i gap => same i (by omega)
  obtain ⟨code,word⟩ := codeOf range
  refine ⟨⟨pc,spEq,out,saved,fun i lo _ => same i (by omega)⟩,?_,?_,same,
    h.kept keep,args.kept (fun i gap _ => keep i gap)⟩
  · rw [value]; exact code
  · rw [value,word]; exact eq

private theorem savedRegs (c : Caller) (w : Nat) (regs : Bank) :
    let r := registers (ReturnFrame.returnTo c w) regs
    r 19 = c.reg 19 ∧ r 26 = c.reg 26 ∧ r 0 = w.toUInt64 := by
  exact ⟨rfl,rfl,rfl⟩

private theorem finishState (b : CPU) (al : b.sp % 16 = 0) (depth : 2560 ≤ b.sp)
    (fit : b.sp < 2^64) (regs : Bank) (w : Nat) (final : Stack)
    (h : Image disk b.mem sp slide) (args : Args k sig msg.toList b.mem sp slide r)
    (stk : b.sp = sp+1216) (range : w = 5 ∨ w = 0xffffffff)
    (eq : w % 256 = 255 ↔ verifyEd k msg sig = true)
    (keep : ∀ i, i < b.sp-2560 ∨ b.sp ≤ i → final i = b.mem i) :
    let c := caller b al depth fit
    let x := ReturnFrame.returnTo c w
    Returned disk sp slide r k sig msg b ⟨x.sp,x.pc.toNat,registers x regs,final⟩ := by
  obtain ⟨out,saved,value⟩ := savedRegs (caller b al depth fit) w regs
  exact post h args stk range eq rfl rfl out saved value keep

theorem returned {proc : Process} (mapped : GroupLink.Mapped proc slide)
    (valid : ScalarLink.Valid slide) (h : Image disk b.mem sp slide)
    (args : Args k sig msg.toList b.mem sp slide r)
    (entry : AtVerifier k sig msg.toList sp slide r q b) (ok : decodePoint k = some q)
    (ptr : b.reg 1 = r 1 ∧ b.reg 2 = r 2) (nonid : sig.take 32 ≠ writeLE 32 1)
    (t : Stack) (lr : UInt64) (regs : Bank) :
    ∃ u, project proc slide b t lr regs = some u ∧ Returned disk sp slide r k sig msg b u := by
  obtain ⟨al,depth,fit,input,coords,safe⟩ := borrowed h args entry ok ptr
  let c := caller b al depth fit
  obtain ⟨w,run,range,eq⟩ := DeployEquation.agreement mapped valid c b.mem t lr input coords ok
    args.sigWidth nonid depth safe
  refine ⟨_,projected b al depth fit proc slide t lr regs w run,?_⟩
  exact finishState b al depth fit regs w (memory c b.mem t lr) h args entry.stack range eq
    (outside c b.mem t lr depth)

#print axioms outside
#print axioms returned
end Fastpq.Security.DeployVerify
