import FastpqCallerInput
import FastpqPlatformMapped

/-! Consume the padded block at SP+368 in the process returned by the
library. The selector decodes the literal and compressor addresses in
that image. The transferred frame supplies the coordinates and signature,
and the scalar and return branches use the same code mapping. -/
namespace Fastpq.Security.CallerDecision
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp dst)
open NoritoProof (Bytes)
open DecoderRefinement (little)
open SignatureInput (decodePoint verifyEd)
open SourceAdmission (Hash)
open SignatureExit (outer)
open PlatformSlices (normalized)
open PlatformProcess (bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000
noncomputable section

/-- The block is read from the final map. No challenge, signature or
message parameter enters this computation. -/
def compute (final : Process) (slide : Nat) (a : Caller) : Option (Bytes × SignatureInput.Sha.State) := do
  let code ← ContextLink.words final (slide+ChallengeLink.entry) 66
  let dst ← ChallengeProgram.decode slide code
  let seed ← ChallengeLink.readIV final dst.seed
  let iv ← ChallengeProgram.state (ScalarWords.load 8 (seed.map Nat.toUInt8))
  let block ← PlatformMapped.readBlock a final
  let core ← ContextLink.words final dst.compress 117
  let constants ← ContextLink.readTable final (CompressMachine.address slide core)
  (CompressMachine.execute core iv block (constants.map Nat.toUInt64)).map (Prod.mk block)

/-- The compressor stores the four pairs at SP+304, leaving the block
at SP+368 intact. The reduction loads from the updated mapping. -/
def save (final : Process) (a : Caller) (state : SignatureInput.Sha.State) : Process :=
  PlatformProcess.replace final (ChallengeStack.store (bytes final) (dst a) state)

def reduce (after : Process) (slide : Nat) (a : Caller) (data : Stack) :=
  if PlatformProcess.allow after false (dst a) 64 then
    let sig := WideStack.get data (a.reg 1).toNat 64
    let again := ChallengeStack.reload (bytes after) (dst a)
    AffineMachine.execute after slide a (bytes after) sig again (SignatureExit.coordinates a data)
  else none

def frame (final : Process) (slide : Nat) (a : Caller) (data : Stack) :
    Option AffineMachine.Args :=
  (compute final slide a).bind fun result =>
    if PlatformProcess.allow final true (dst a) 64 then
      reduce (save final a result.2) slide a data
    else none

def check (final : Process) (data : Stack) : Bool :=
  let sig := ReturnFrame.readBack normalized data (bytes final) 0
  (SignatureExit.run final 16384 normalized data (bytes final) 0 sig
    (fun _ => (frame final 16384 normalized data).bind (SignatureExit.group final 16384))).any
      BorrowedCall.success

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

variable {m final : Process} {slide cache : Nat} {a : Caller} {sig key : Bytes}

theorem compressed {block : Bytes} (image : ContextLink.Mapped final slide)
    (v : ScalarLink.Valid slide) (read : PlatformMapped.readBlock a final = some block) :
    compute final slide a =
      (CompressMachine.execute CompressCode.text SignatureInput.Sha.iv block
        SignatureInput.Sha.constants).map (Prod.mk block) := by
  have src := ContextLink.challenge image
  have calls := ContextLink.loaded image v
  have iv : ChallengeProgram.state (ScalarWords.load 8 (ChallengeLink.ivBytes.map Nat.toUInt8)) =
      some SignatureInput.Sha.iv := by rw [ChallengeLink.iv_eq]; rfl
  unfold compute
  refine chain (ChallengeLink.code src v) ?_
  refine chain (ChallengeProgram.decoded v) ?_
  refine chain (ChallengeLink.data src) ?_
  refine chain iv ?_
  refine chain read ?_
  refine chain calls.compressor ?_
  have constants := calls.table
  rw [← CompressMachine.pointer v] at constants
  refine chain constants ?_
  exact congrArg (fun ks => (CompressMachine.execute CompressCode.text SignatureInput.Sha.iv
    block ks).map (Prod.mk block)) CompressCode.values

theorem consumed {data msg rest regs} (v : ScalarLink.Valid slide)
    (b : ChallengeInputs.Borrow a data sig key msg)
    (receipt : PlatformMapped.Receipt a m rest slide cache data regs sig key msg final) :
    compute final slide a = ChallengeInputs.entered final slide a data := by
  have image := ImportLink.context receipt.code.1.1.1.1
  have len : sig.length = 64 := by rw [← b.signature]; simp [WideStack.get]
  have k : key.length = 32 := by rw [← b.encoded]; simp [WideStack.get]
  have w : msg.length = 32 := by rw [← b.message]; simp [WideStack.get]
  rw [compressed image v receipt.padded,ChallengeInputs.entered,ChallengeInputs.loaded b]
  exact (ChallengeMachine.called image v (ChallengeStack.view a data sig) (sig.take 32)
    key msg (by simp [len]) k w).symm

private theorem stored {data} (code : GuardDalekLink.Mapped final slide)
    (live : PlatformAccess.Stored a final data) (state : SignatureInput.Sha.State) :
    let after := save final a state
    PlatformProcess.allow final true (dst a) 64 = true ∧
    PlatformProcess.allow after false (dst a) 64 = true ∧
    GuardDalekLink.Mapped after slide ∧
    ChallengeStack.reload (bytes after) (dst a) = state := by
  have inside (p : Nat) (h : dst a ≤ p ∧ p < dst a+64) : PlatformSlices.Live a p :=
    Or.inl (by unfold dst at h; omega)
  have grant (write : Bool) : PlatformProcess.allow final write (dst a) 64 = true :=
    PlatformAccess.grant live write (by have := a.high; unfold dst sp; omega)
      (fun _ _ => inside _ (by omega))
  have away (p : Nat) (h : ¬ (dst a ≤ p ∧ p < dst a+64)) : save final a state p = final p := by
    have eq : ChallengeStack.store (bytes final) (dst a) state p = bytes final p := by
      unfold ChallengeStack.store ChallengeStack.pair
      repeat rw [WideStack.outside _ _ _ _ (by rw [CompactFields.width]; omega)]
    rw [save,PlatformProcess.replace_at,eq,← PlatformProcess.replace_at,PlatformProcess.replace_bytes]
  have written : bytes (save final a state) = ChallengeStack.store (bytes final) (dst a) state := by
    funext p
    by_cases hit : dst a ≤ p ∧ p < dst a+64
    · rw [bytes,save,PlatformProcess.replace_at,live p (inside p hit)]
      rfl
    · rw [bytes,away p hit]
      unfold ChallengeStack.store ChallengeStack.pair
      repeat rw [WideStack.outside _ _ _ _ (by rw [CompactFields.width]; omega)]
      rfl
  refine ⟨grant true,by rw [save,PlatformProcess.allow_replace]; exact grant false,
    GuardDalekLink.preserved code ?_,by rw [written,ChallengeStack.roundtrip]⟩
  intro p c h ro
  apply away
  intro hit
  rw [live p (inside p hit)] at h
  cases h
  simp [IteratorMapping.writable] at ro

private theorem reduced {after : Process} {state data p}
    (code : GuardDalekLink.Mapped after slide) (v : ScalarLink.Valid slide)
    (read : PlatformProcess.allow after false (dst a) 64 = true)
    (load : ChallengeStack.reload (bytes after) (dst a) = state)
    (signature : WideStack.get data (a.reg 1).toNat 64 = sig)
    (xy : SignatureExit.coordinates a data = p) (point : decodePoint key = some p) :
    reduce after slide a data =
      some (little (WideStack.lanes state) % SignatureInput.order, SignatureInput.opposite p,
        little (sig.drop 32)) := by
  have n : sig.length = 64 := by rw [← signature]; simp [WideStack.get]
  have image := ChallengeLink.affine (ContextLink.challenge (ImportLink.context code.1.1.1.1))
  simp only [reduce,read,↓reduceIte,signature,load,xy]
  exact AffineMachine.arguments image v _ _ _ n _ point

theorem arguments {msg : Hash} {p s t c rest regs} (v : ScalarLink.Valid slide)
    (point : decodePoint key = some p)
    (h : BorrowedKey.Receipt c s t p sig key msg.toList a)
    (receipt : PlatformMapped.Receipt a m rest slide cache (BorrowedKey.transferred c s t)
      regs sig key msg.toList final) :
    frame final slide a (BorrowedKey.transferred c s t) =
      some (SignatureInput.challenge key msg (sig.take 32), SignatureInput.opposite p,
        little (sig.drop 32)) := by
  obtain ⟨x,y,eq⟩ := AffineArgs.decoded point
  have xy : SignatureExit.coordinates a (BorrowedKey.transferred c s t) = p := by
    rw [SignatureExit.coordinates]
    rw [h.x,h.y,AffineArgs.read _ x,AffineArgs.read _ y,← eq]
  obtain ⟨block,state,_,entered,result⟩ := receipt.consumed
  have used := (consumed v h.borrow receipt).trans entered
  obtain ⟨wr,rd,code,reloaded⟩ := stored receipt.code receipt.stored state
  simp only [frame,used,Option.bind_some,wr,↓reduceIte]
  have eqn := reduced code v rd reloaded h.borrow.signature xy point
  rw [result.digest] at eqn
  exact eqn

theorem decision {rest regs} {msg : Hash} {p s t} (point : decodePoint key = some p)
    (inputs : BorrowedKey.Inputs outer s t p sig key msg.toList)
    (receipt : PlatformMapped.Receipt normalized m rest 16384 0
      (BorrowedKey.transferred outer s t) regs sig key msg.toList final)
    (placed : bytes m = BorrowedKey.transferred outer s t) :
    check final (bytes m) = verifyEd key msg sig := by
  have h : BorrowedKey.Receipt outer s t p sig key msg.toList normalized :=
    BorrowedKey.handed inputs (fun _ => 0)
  have len : sig.length = 64 := by rw [← inputs.signature]; simp [WideStack.get]
  have v := CallerInput.valid.exec
  simp only [check,placed,h.finalRead]
  exact SignatureExit.agreement receipt.code.1.1 v normalized _ _ _ h.depth point len _
    (arguments v point h receipt)

end
end Fastpq.Security.CallerDecision
