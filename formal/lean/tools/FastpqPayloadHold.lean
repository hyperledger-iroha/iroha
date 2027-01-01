import FastpqPayloadStart
import FastpqPayloadInit

/-! Capture the observations which survive across the open calls.
The executable, three external ranges, and the writer's save area and
its caller are tracked separately. Deeper scratch is unrestricted. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
open DeployFlow.Normal
set_option maxHeartbeats 980000
set_option maxRecDepth 20000

def External (kp sigp tx : UInt64) (i : Nat) : Prop :=
  (tx.toNat+456 ≤ i ∧ i < tx.toNat+456+16) ∨
  (kp.toNat ≤ i ∧ i < kp.toNat+33) ∨
  (sigp.toNat ≤ i ∧ i < sigp.toNat+64)

structure Preserved (s f : Nat) (kp sigp tx : UInt64) (m t : Stack) : Prop where
  code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i
  external : ∀ i, External kp sigp tx i → t i = m i
  caller : ∀ i, f+512 ≤ i → i < f+1056 → t i = m i

variable {disk m t u : Stack} {s cache f : Nat} {a b : CPU}
  {kp sigp tx : UInt64} {k sig : Bytes}

theorem Start.clear (x : Start disk s cache f a kp sigp tx k sig)
    {i : Nat} (atByte : External kp sigp tx i) : i < f-512 ∨ f+1056 ≤ i := by
  have d := x.descApart
  have k := x.keyApart
  have r := x.sigApart
  have := x.space.1
  unfold External at atByte
  omega

theorem Start.keep (x : Start disk s cache f a kp sigp tx k sig)
    (unchanged : ∀ i, i < f-512 ∨ f+512 ≤ i → t i = m i) :
    Preserved s f kp sigp tx m t := by
  exact ⟨fun i lo hi => unchanged i (by have := x.away;omega),
    fun i h => unchanged i (by have := x.clear h;omega),fun i h _ => unchanged i (.inr h)⟩

theorem Preserved.trans (left : Preserved s f kp sigp tx m t)
    (right : Preserved s f kp sigp tx t u) : Preserved s f kp sigp tx m u :=
  ⟨fun i lo hi => (right.code i lo hi).trans (left.code i lo hi),
    fun i h => (right.external i h).trans (left.external i h),
    fun i lo hi => (right.caller i lo hi).trans (left.caller i lo hi)⟩

theorem read {p n : Nat} (same : ∀ i, p ≤ i → i < p+n → t i = m i) :
    get t p n = get m p n := by
  apply List.map_congr_left
  intro i h
  have := List.mem_range.mp h
  exact same _ (by omega) (by omega)

theorem image {h : Nat} (img : DeployConsumer.Image disk m h s)
    (same : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i) :
    DeployConsumer.Image disk t h s :=
  ⟨img.accepted,img.layout,img.text.afterReturn same⟩

theorem ready {h : Nat} (ok : HashReturn.check disk = true)
    (img : DeployConsumer.Image disk m h s) (r : DeployAdmission.Ready disk m s cache)
    (same : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i) :
    DeployAdmission.Ready disk t s cache :=
  DeployBind.moved (DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (HashReturn.base ok).2))) img.layout.page img.layout.fits r same

structure Rows (f s : Nat) (m : Stack) (kp tx : UInt64) : Prop where
  x22 : load m (f+512) = (f+688).toUInt64
  transaction : load m (f+520) = tx
  fp : load m (f+544) = (f+1040).toUInt64
  lr : load m (f+552) = (s+0x105bc3dd0).toUInt64
  key : get m (f+640) 16 = writeLE 8 kp.toNat ++ writeLE 8 33

theorem Rows.transfer (r : Rows f s m kp tx) (p : Preserved s f kp sigp tx m t) :
    Rows f s t kp tx := by
  have word (off : Nat) (lo : 512 ≤ off) (hi : off ≤ 552) :
      load t (f+off) = load m (f+off) := by
    unfold load
    rw [read (m:=m) (t:=t) (p:=f+off) (n:=8) (fun i l h => p.caller i (by omega) (by omega))]
  exact ⟨(word 512 (by decide) (by decide)).trans r.x22,
    (word 520 (by decide) (by decide)).trans r.transaction,
    (word 544 (by decide) (by decide)).trans r.fp,
    (word 552 (by decide) (by decide)).trans r.lr,
    (read fun i l h => p.caller i (by omega) (by omega)).trans r.key⟩

structure Retained (disk : Stack) (s cache f : Nat) (m : Stack)
    (kp sigp tx : UInt64) (k sig : Bytes) : Prop where
  executable : DeployConsumer.Image disk m (f+560-64-528-1216) s
  bindings : DeployAdmission.Ready disk m s cache
  saved : Rows f s m kp tx
  sigDesc : get m (tx.toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  tagged : get m kp.toNat 33 = 0 :: k
  signature : get m sigp.toNat 64 = sig

theorem Retained.transfer (ok : HashReturn.check disk = true)
    (r : Retained disk s cache f m kp sigp tx k sig) (p : Preserved s f kp sigp tx m t) :
    Retained disk s cache f t kp sigp tx k sig :=
  ⟨image r.executable p.code,ready ok r.executable r.bindings p.code,r.saved.transfer p,
    (read fun i l h => p.external i (.inl ⟨l,h⟩)).trans r.sigDesc,
    (read fun i l h => p.external i (.inr (.inl ⟨l,h⟩))).trans r.tagged,
    (read fun i l h => p.external i (.inr (.inr ⟨l,h⟩))).trans r.signature⟩

theorem Retained.input {h : SourceAdmission.Hash} (x : Start disk s cache f a kp sigp tx k sig)
    (r : Retained disk s cache f b.mem kp sigp tx k sig) (sp : b.sp = f)
    (pc : b.pc = s+0x105169c70) (scratch : b.reg 19 = (f+720).toUInt64)
    (base : b.reg 20 = f.toUInt64) (tag : b.reg 21 = 255)
    (dst : b.reg 24 = (f+920).toUInt64) (digest : get b.mem (f+208) 32 = h.toList) :
    HashReturn.Input disk s cache b kp sigp tx k sig h := by
  subst f
  have fit := x.fits
  refine ⟨r.executable,r.bindings,pc,DeployAdmission.reframe x.frame rfl rfl,fit,x.separate,
    ?_,?_,?_,?_,digest,r.saved.x22,r.saved.transaction,r.saved.fp,r.saved.lr,x.sigFits,x.keyFits,
    by have := x.descApart;omega,x.keyApart,by have := x.sigApart;omega,
    r.sigDesc,r.saved.key,r.tagged,r.signature⟩
  · rw [scratch,GuardPowerBytes.repr (by omega)]
  · rw [base,GuardPowerBytes.repr (by omega)]
  · rw [tag];rfl
  · rw [dst,GuardPowerBytes.repr (by omega)]

#print axioms Start.clear
#print axioms Start.keep
#print axioms Preserved.trans
#print axioms read
#print axioms image
#print axioms ready
#print axioms Rows.transfer
#print axioms Retained.transfer
#print axioms Retained.input
end Fastpq.Security.PayloadNative
