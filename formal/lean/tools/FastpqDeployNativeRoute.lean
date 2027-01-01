import FastpqDeployNativeSpace

/-! Execute the projected verifier on the reached argument values, stack
and caller link. The modeled return restores the saved pairs. The
unsaved X27 takes its value from the volatile register bank. -/
namespace Fastpq.Security.DeployNative
open DeployConsumer (Image)
open DeployService (Source Locations)
open DeployVerify (Work caller)
open DeployMach (fileSize)
open WideStack (Stack get)
open GuardSave (CPU)
open IteratorMapping (Process)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point decodePoint verifyEd)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1200000
set_option maxRecDepth 30000
noncomputable section

structure Returned (k sig : Bytes) (msg : Hash) (t : CPU) (u : Work) (out : CPU) : Prop where
  link : out.pc = (t.reg 30).toNat
  stack : out.sp = t.sp
  code : out.reg 0 = 5 ∨ out.reg 0 = 0xffffffff
  verdict : (out.reg 0).toNat % 256 = 255 ↔ verifyEd k msg sig = true
  intact : ∀ i, i < t.sp-2560 ∨ t.sp ≤ i → out.mem i = t.mem i
  x27 : out.reg 27 = u.volatile 27
  saved : ∀ i, 19 ≤ i → i ≤ 26 ∨ i = 29 ∨ i = 30 → out.reg i = t.reg i

variable {disk : Stack} {s cache : Nat} {k sig : Bytes} {msg : Hash} {q : Point} {t : CPU}

private theorem returned (al : t.sp % 16 = 0) (deep : 2560 ≤ t.sp) (fit : t.sp < 2^64)
    (u : Work) {w : Nat} (code : w = 5 ∨ w = 0xffffffff)
    (verdict : w % 256 = 255 ↔ verifyEd k msg sig = true)
    (final : Stack) (keep : ∀ i, i < t.sp-2560 ∨ t.sp ≤ i → final i = t.mem i) :
    let a := caller t al deep fit
    let x := ReturnFrame.returnTo a w
    Returned k sig msg t u ⟨x.sp,x.pc.toNat,DeployVerify.registers x u.volatile,
      final⟩ := by
  have conv : (w.toUInt64 = 5 ∨ w.toUInt64 = 0xffffffff) ∧ w.toUInt64.toNat = w := by
    rcases code with rfl|rfl <;> decide
  refine ⟨rfl,rfl,conv.1,?_,keep,
    rfl,?_⟩
  · change w.toUInt64.toNat % 256 = 255 ↔ _
    rw [conv.2]
    exact verdict
  · intro i lo hi
    have saved : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨ i = 25 ∨
        i = 26 ∨ i = 29 ∨ i = 30 := by omega
    rcases saved with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> rfl

/-- Use the same incoming state at the mapped and equation boundaries.
The supplied image has the workspace height corresponding to this SP. -/
theorem projected (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (img : Image disk t.mem (t.sp-1216) s)
    (ready : DeployBind.Ready disk t.mem s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (frame : Frame t.sp s cache t.reg)
    (key : get t.mem (t.reg 0).toNat 96 = DeployConsumer.encoding q ++ k)
    (signature : get t.mem (t.reg 1).toNat 64 = sig)
    (message : get t.mem (t.reg 2).toNat 32 = msg.toList)
    (length : (t.reg 3).toNat = 32) (point : decodePoint k = some q)
    (base : (t.reg 0).toNat = t.sp+16) (nonid : sig.take 32 ≠ writeLE 32 1)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ out, DeployCaller.project s t u cache reg prior = some out ∧ Returned k sig msg t u out := by
  obtain ⟨al,deep,fit,clear,room,extra,borrow,coords,safe⟩ :=
    space frame key signature message length point base
  let a := caller t al deep fit
  have src : Source disk t.mem a s cache := ⟨ok,l,clear,ready⟩
  have agree := DeployCaller.projected al deep fit src img borrow room extra safe reg prior u
  have valid : ScalarLink.Valid s := by
    have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
    refine ⟨l.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  have width : sig.length = 64 := by rw [← signature]; simp [WideStack.get]
  obtain ⟨w,run,code,verdict⟩ := DeployEquation.agreement (GroupLink.mapped u.other u.prior valid)
    valid a t.mem u.temp u.link borrow coords point width nonid deep safe
  refine ⟨_,?_,returned al deep fit u code verdict (DeployVerify.memory a t.mem u.temp u.link)
    (DeployVerify.outside a t.mem u.temp u.link deep)⟩
  dsimp only at agree
  rw [agree]
  simp only [DeployVerify.project,al,deep,fit,↓reduceDIte]
  unfold a at run
  rw [run,Option.map_some]

#print axioms projected
end
end Fastpq.Security.DeployNative
