import FastpqDeployNormalPlaceRows

/-! At the post-finalizer cut the output object and all copy destinations
still contain their loaded bytes. X20 and X19 are in the inner save area,
and X23 holds the length from the tagged-key descriptor. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Locations)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open Digest (load)
set_option maxHeartbeats 1100000
set_option maxRecDepth 28000
variable {p s cache : Nat} {disk m t : Stack} {k sig : Bytes} {h : Hash}

namespace Place
structure Slots (s : Nat) (m t : Stack) (sp : Nat) (dst tx : UInt64) : Prop where
  first : get t (sp+96) 23 = get m (sp+96) 23
  second : get t (sp+128) 23 = get m (sp+128) 23
  third : get t (sp+360) 32 = get m (sp+360) 32
  fits : dst.toNat+32 < 2^64
  above : sp+496 ≤ dst.toNat
  away : dst.toNat+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ dst.toNat
  untouched : get t dst.toNat 32 = get m dst.toNat 32
  pairs : ∃ r : Bank, r 0 = dst ∧ r 1 = tx ∧
    get t (sp+416) 80 = get (Place.pairs m sp r) (sp+416) 80

theorem Available.slots (r : Available disk s cache p m t k sig h) :
    Slots s m t (p+5152) (p+5680).toUInt64 (p+16).toUInt64 := by
  have room := r.space.room
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := r.space.exe
  have dst : (p+5680).toUInt64.toNat = p+5680 := GuardPowerBytes.repr (by omega)
  exact ⟨r.untouched _ _ (by omega) (by omega),r.untouched _ _ (by omega) (by omega),
    r.untouched _ _ (by omega) (by omega),by omega,by omega,by omega,
    by rw [dst]; exact r.dst,caller p,rfl,rfl,r.saved⟩

theorem Slots.kept {n : Stack} {dst tx : UInt64} (r : Slots s m t p dst tx)
    (same : ∀ i, i < p+160 ∨ p+193 ≤ i → n i = t i) : Slots s m n p dst tx := by
  have read (q k : Nat) (apart : q+k ≤ p+160 ∨ p+193 ≤ q) : get n q k = get t q k := by
    apply List.map_congr_left
    intro i hi
    exact same _ (by have := List.mem_range.mp hi; omega)
  have := r.above
  obtain ⟨u,d,x,raw⟩ := r.pairs
  exact ⟨(read _ _ (by omega)).trans r.first,(read _ _ (by omega)).trans r.second,
    (read _ _ (by omega)).trans r.third,r.fits,r.above,r.away,
    (read _ _ (by omega)).trans r.untouched,u,d,x,(read _ _ (by omega)).trans raw⟩
end Place

namespace HashReturn
structure Layout (s : Nat) (m : Stack) (a : CPU) (kp tx : UInt64) : Prop where
  x20 : load a.mem (a.sp+528) = kp
  x23 : a.reg 23 = 33
  object : get a.mem (a.sp+720) 33 = get m (a.sp+720) 33
  slots : Place.Slots s m a.mem (a.sp+560) (load a.mem (a.sp+536)) tx

def arrange (p s : Nat) (t : Stack) : CPU :=
  let r : Bank := fun i =>
    if i = 19 then (p+5312).toUInt64 else if i = 20 then (p+4592).toUInt64 else
    if i = 21 then 255 else if i = 23 then 33 else if i = 24 then (p+5512).toUInt64 else
    if i = 29 then (p+5136).toUInt64 else if i = 30 then (s+Digest.entry).toUInt64 else 0
  ⟨p+4592,s+Digest.entry,r,t⟩

theorem fromRows (r : Place.Available disk s cache p m t k sig h) :
    let a := arrange p s t
    Input disk s cache a (p+496).toUInt64 (p+544).toUInt64 (p+16).toUInt64 k sig h ∧
    Layout s m a (p+496).toUInt64 (p+16).toUInt64 := by
  let a := arrange p s t
  have room := r.space.room
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := r.space.exe
  have height : a.sp = p+4592 := rfl
  have kp : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  have sigp : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  have tx : (p+16).toUInt64.toNat = p+16 := GuardPowerBytes.repr (by omega)
  have f := r.fields
  change Input disk s cache a _ _ _ _ _ _ ∧ Layout s m a _ _
  refine ⟨⟨r.image,r.ready,rfl,DeployAdmission.reframe r.frame rfl rfl,
    by omega,by omega,GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega),
    rfl,GuardPowerBytes.repr (by omega),f.raw,f.copy,f.tx,f.fp,f.lr,by omega,by omega,
    by omega,by omega,by omega,?_,?_,?_,?_⟩,
    f.key,rfl,r.untouched (p+5312) 33 (by omega) (by omega),?_⟩
  · rw [tx,sigp]; exact f.sigDesc
  · rw [kp]; exact f.keyDesc
  · rw [kp]; exact f.tagged
  · rw [sigp]; exact f.signature
  · change Place.Slots s m t (p+5152) (load t (p+5128)) _
    rw [f.dst]; exact r.slots

theorem placed (ok : check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) :
    ∃ (m : Stack) (a : CPU) (kp sigp tx : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Input disk s cache a kp sigp tx k sig h ∧ Layout s m a kp tx := by
  obtain ⟨p,m,t,go,r⟩ := Place.available (base ok).2 l initial fallback kw sw h
  exact ⟨m,arrange p s t,(p+496).toUInt64,(p+544).toUInt64,(p+16).toUInt64,go,fromRows r⟩

end HashReturn
#print axioms Place.Available.slots
#print axioms Place.Slots.kept
#print axioms HashReturn.fromRows
#print axioms HashReturn.placed
end Fastpq.Security.DeployFlow.Normal
