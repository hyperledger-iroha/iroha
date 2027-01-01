import FastpqAuthorityInitial

/-! Place only the signature and its descriptor at transaction offset
456 in a fresh address range. The full stack, other transaction fields,
key bytes and resolved comparison slot retain the loaded memory.
Resolution of the comparison slot is an explicit premise on that load. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployService (Space Locations)
open DeployNative (Frame OffImages OffLibrary)
open DeployFlow.Normal.Place (caller)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DecoderRefinement (writeLE)
open ImportLoader (platform dyld)
set_option maxHeartbeats 1100000
set_option maxRecDepth 18000

variable {disk m : Stack} {s cache p : Nat} {sig : Bytes}

def arrange (p s : Nat) (m : Stack) (sig : Bytes) : CPU :=
  let t := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  ⟨p+5648,s+0x105bc3b3c,caller p,put t (p+544) sig⟩

theorem arrange_out (size : sig.length = 64) (i : Nat)
    (apart : i < p+472 ∨ (p+488 ≤ i ∧ i < p+544) ∨ p+608 ≤ i) :
    (arrange p s m sig).mem i = m i := by
  simp (disch := simp only [size,List.length_append,CompactFields.width];omega)
    only [arrange,WideStack.outside]

private theorem frame (gap : Space p s cache) :
    Frame (p+5152-64-528) s cache
      (set (set (caller p) 1 (p+544).toUInt64) 2 (p+5512).toUInt64) := by
  have room := gap.room
  have align := gap.align
  have region (x n : Nat) (lo : p ≤ x) (hi : x+n ≤ p+5792) : OffImages s cache x n := by
    have exe := gap.exe
    have lib := gap.lib
    have le : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    unfold OffImages OffLibrary
    omega
  let r := set (set (caller p) 1 (p+544).toUInt64) 2 (p+5512).toUInt64
  have first : (r 1).toNat = p+544 := GuardPowerBytes.repr (by omega)
  have second : (r 2).toNat = p+5512 := GuardPowerBytes.repr (by omega)
  change Frame _ s cache r
  exact ⟨by omega,by omega,by omega,region _ _ (by omega) (by omega),by omega,
    by omega,by omega,region _ _ (by omega) (by omega),region _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

theorem freshBelow (ok : DeployFlow.Normal.HashReturn.check disk = true)
    (loc : Locations s cache) (initial : Stack) (fallback : Resolver)
    (load : DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m)
    (slot : get m (s+0x117e8c4e8) 8 = writeLE 8 (DispatchMemcmpLink.entry cache))
    (size : sig.length = 64) :
    ∃ f a sigp tx, Initial disk s cache f a sigp tx sig ∧
      (∀ i, f-512 ≤ i → i < f+1056 → a.mem i = m i) := by
  obtain ⟨p,gap⟩ := DeployService.space s cache
  have check := DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base ok).2))
  obtain ⟨raw,go,prepared⟩ := DeployService.loaded check loc initial fallback
  have same : raw = m := Option.some.inj (go.symm.trans load)
  subst raw
  let a := arrange p s m sig
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have room := gap.room
  have al := gap.align
  have code (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      a.mem i = m i := arrange_out size i (by omega)
  have next := DeployBind.moved check loc.page loc.fit prepared code
  have lay : DeployConsumer.Layout (p+5152-64-528-1216) s := by
    refine ⟨⟨loc.page,loc.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have tx : (p+16).toUInt64.toNat = p+16 := GuardPowerBytes.repr (by omega)
  have sg : (p+544).toUInt64.toNat = p+544 := GuardPowerBytes.repr (by omega)
  refine ⟨p+4592,a,(p+544).toUInt64,(p+16).toUInt64,
    ⟨⟨(DeployBind.accepted check).2.1,lay,next.1.text⟩,next,rfl,rfl,frame gap,by omega,
      by omega,rfl,by omega,by omega,by omega,?_,?_,?_⟩,?_⟩
  · rw [tx,sg]
    change get (put _ (p+544) sig) (p+472) 16 = _
    rw [AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
    exact AffineFrame.read _ _ _ _ (by rw [List.length_append,CompactFields.width,CompactFields.width])
  · rw [sg]
    exact AffineFrame.read _ _ _ _ size
  · exact (PayloadNative.read fun i lo hi => code i (by omega) (by omega)).trans slot
  · intro i lo _
    exact arrange_out size i (by omega)

theorem fresh (ok : DeployFlow.Normal.HashReturn.check disk = true)
    (loc : Locations s cache) (initial : Stack) (fallback : Resolver)
    (load : DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m)
    (slot : get m (s+0x117e8c4e8) 8 = writeLE 8 (DispatchMemcmpLink.entry cache))
    (size : sig.length = 64) :
    ∃ f a sigp tx, Initial disk s cache f a sigp tx sig ∧
      (∀ i, f ≤ i → i < f+1056 → a.mem i = m i) := by
  obtain ⟨f,a,sp,tx,x,keep⟩ := freshBelow ok loc initial fallback load slot size
  exact ⟨f,a,sp,tx,x,fun i lo hi => keep i (by omega) hi⟩

#print axioms arrange_out
#print axioms freshBelow
#print axioms fresh
end Fastpq.Security.AuthorityNative
