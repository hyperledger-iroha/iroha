import FastpqDeployNormalHashInput

/-! Shared placement for two distinct cuts. The unmarked bytes belong
at F+208. The copy input with a given digest instead uses P+161.
The saved register pairs follow the 496-byte caller prologue. These
bytes witness the frame layout, without a reachability premise. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployService (Space Locations)
open DeployNative (Frame OffImages OffLibrary)
open DeployConsumer (Image)
open DeployAdmission (Ready)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open DecoderRefinement (writeLE)
open ImportLoader (platform dyld)
open Digest (load)
set_option maxHeartbeats 1600000
set_option maxRecDepth 27000

namespace Place
variable {p s cache : Nat} {disk : Stack} {k sig : Bytes}

def pairs (m : Stack) (sp : Nat) (r : Bank) :=
  let m := ReturnSave.store m (sp+416) (r 26,r 25)
  let m := ReturnSave.store m (sp+432) (r 24,r 23)
  let m := ReturnSave.store m (sp+448) (r 22,r 21)
  let m := ReturnSave.store m (sp+464) (r 20,r 19)
  ReturnSave.store m (sp+480) (r 29,r 30)

def caller (p : Nat) : Bank :=
  fun i => if i = 0 then (p+5680).toUInt64 else if i = 1 then (p+16).toUInt64 else (i*16).toUInt64

def memory (p s : Nat) (m : Stack) (k sig : Bytes) (h : Hash) : Stack :=
  let m := pairs m (p+5152) (caller p)
  let m := put m (p+472) (writeLE 8 (p+544) ++ writeLE 8 64)
  let m := put m (p+496) (0::k)
  let m := put m (p+544) sig
  let m := put m (p+4800) h.toList
  let m := put m (p+5104) (writeLE 8 (p+5280))
  let m := put m (p+5112) (writeLE 8 (p+16))
  let m := put m (p+5120) (writeLE 8 (p+496))
  let m := put m (p+5128) (writeLE 8 (p+5680))
  let m := put m (p+5136) (writeLE 8 (p+5632))
  let m := put m (p+5144) (writeLE 8 (s+Copy.entry))
  put m (p+5232) (writeLE 8 (p+496) ++ writeLE 8 33)

structure Fields (p s : Nat) (m : Stack) (k sig : Bytes) (h : Hash) : Prop where
  raw : get m (p+4800) 32 = h.toList
  copy : load m (p+5104) = (p+5280).toUInt64
  tx : load m (p+5112) = (p+16).toUInt64
  key : load m (p+5120) = (p+496).toUInt64
  dst : load m (p+5128) = (p+5680).toUInt64
  fp : load m (p+5136) = (p+5632).toUInt64
  lr : load m (p+5144) = (s+Copy.entry).toUInt64
  sigDesc : get m (p+472) 16 = writeLE 8 (p+544) ++ writeLE 8 64
  keyDesc : get m (p+5232) 16 = writeLE 8 (p+496) ++ writeLE 8 33
  tagged : get m (p+496) 33 = 0::k
  signature : get m (p+544) 64 = sig

private theorem fields (p s : Nat) (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) : Fields p s (memory p s m k sig h) k sig h := by
  have hw : h.toList.length = 32 := by simp
  have pair (t : Stack) (x y z : Nat) :
      get (put t x (writeLE 8 y ++ writeLE 8 z)) x 16 = writeLE 8 y ++ writeLE 8 z :=
    AffineFrame.read _ _ _ _ rfl
  have tagged (t : Stack) (x : Nat) : get (put t x (0::k)) x 33 = 0::k :=
    AffineFrame.read _ _ _ _ (by rw [List.length_cons,kw])
  have rd (t : Stack) (x y : Nat) : get (put t x (writeLE 8 y)) x 8 = writeLE 8 y :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  have repr (n : Nat) : (DecoderRefinement.little (writeLE 8 n)).toUInt64 = n.toUInt64 := by
    rw [DeployDalekMemory.littleWord]
    apply UInt64.toNat_inj.mp
    simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod]
  constructor <;>
    simp (disch := first | omega |
      (simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,hw]; omega))
      only [memory,load,AffineFrame.apart,pair,tagged,rd,AffineFrame.read,repr]

private theorem high (m : Stack) (kw : k.length = 32) (sw : sig.length = 64) (h : Hash)
    (i : Nat) (hi : i < p ∨ p+5248 ≤ i) :
    memory p s m k sig h i = pairs m (p+5152) (caller p) i := by
  have hw : h.toList.length = 32 := by simp
  simp (disch := simp only [List.length_append,CompactFields.width,List.length_cons,kw,sw,hw]; omega)
    only [memory,WideStack.outside]

private theorem unchanged (m : Stack) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) (i : Nat) (hi : i < p ∨ (p+5248 ≤ i ∧ i < p+5568) ∨ p+5648 ≤ i) :
    memory p s m k sig h i = m i := by
  rw [high m kw sw h i (by omega)]
  simp (disch := simp only [CompactFields.width]; omega)
    only [pairs,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

private theorem frame (gap : Space p s cache) :
    Frame (p+5152-64-528) s cache
      (set (set (caller p) 1 (p+544).toUInt64) 2 (p+5512).toUInt64) := by
  have room := gap.room
  have align := gap.align
  have whole (x n : Nat) (lo : p ≤ x) (hi : x+n ≤ p+5792) : OffImages s cache x n := by
    have exe := gap.exe
    have lib := gap.lib
    have le : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    unfold OffImages OffLibrary
    omega
  let r := set (set (caller p) 1 (p+544).toUInt64) 2 (p+5512).toUInt64
  have sigAt : (r 1).toNat = p+544 := GuardPowerBytes.repr (by omega)
  have msgAt : (r 2).toNat = p+5512 := GuardPowerBytes.repr (by omega)
  change Frame _ s cache r
  refine ⟨by omega,by omega,by omega,whole _ _ (by omega) (by omega),by omega,
    by omega,by omega,whole _ _ (by omega) (by omega),whole _ _ (by omega) (by omega),
    by omega,by omega,by omega⟩

structure Available (disk : Stack) (s cache p : Nat) (m t : Stack)
    (k sig : Bytes) (h : Hash) : Prop where
  space : Space p s cache
  image : Image disk t (p+5152-64-528-1216) s
  ready : Ready disk t s cache
  fields : Fields p s t k sig h
  frame : Frame (p+5152-64-528) s cache
    (set (set (caller p) 1 (p+544).toUInt64) 2 (p+5512).toUInt64)
  untouched : ∀ i n, p+5248 ≤ i → i+n ≤ p+5568 → get t i n = get m i n
  saved : get t (p+5568) 80 = get (pairs m (p+5152) (caller p)) (p+5568) 80
  dst : get t (p+5680) 32 = get m (p+5680) 32

theorem available (ok : Copy.check disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (kw : k.length = 32) (sw : sig.length = 64)
    (h : Hash) :
    ∃ p m t, DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) =
      some m ∧ Available disk s cache p m t k sig h := by
  obtain ⟨p,gap⟩ := DeployService.space s cache
  have good := DeployAdmission.base (Normal.base (Copy.base ok))
  obtain ⟨m,loaded,ready⟩ := DeployService.loaded good l initial fallback
  let t := memory p s m k sig h
  have kept : ∀ i, i < p ∨ (p+5248 ≤ i ∧ i < p+5568) ∨ p+5648 ≤ i → t i = m i :=
    unchanged m kw sw h
  have exe : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap.exe
  have next : Ready disk t s cache :=
    DeployBind.moved good l.page l.fit ready (fun i lo hi => kept i (by omega))
  have room := gap.room
  have al := gap.align
  have lay : DeployConsumer.Layout (p+5152-64-528-1216) s := by
    refine ⟨⟨l.page,l.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  refine ⟨p,m,t,loaded,gap,⟨(DeployBind.accepted good).2.1,lay,next.1.text⟩,
    next,fields p s m kw sw h,frame gap,?_,?_,?_⟩
  · intro i n lo hi
    apply List.map_congr_left
    intro j hj
    exact kept _ (by have := List.mem_range.mp hj; omega)
  · apply List.map_congr_left
    intro i _
    exact high m kw sw h _ (by omega)
  · apply List.map_congr_left
    intro i _
    exact kept _ (by omega)
end Place

#print axioms Place.available
end Fastpq.Security.DeployFlow.Normal
