import FastpqDeployBindEntry
import FastpqPlatformMapped

/-! Place the callee's mapped image, caller bytes and captured platform
instructions in one process. A conflict between the chosen mappings
is explicit. All other addresses retain the caller's arbitrary map. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process Cell)
open ImportMemory (Memory)
open ScalarMachine (Caller)
open DeployMach (image endVM)
open PlatformSlices (Live)
open PlatformCoherence (changeData)
open PlatformLocal (Local)
open PlatformProcess (bytes)
open ImportLoader (platform)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000
noncomputable section

def Inside (s p : Nat) := s+image.text.vm ≤ p ∧ p < s+endVM

instance (s p : Nat) : Decidable (Inside s p) := by unfold Inside; infer_instance

def perm (s p : Nat) :=
  if p < s+image.dataConst.vm then image.text.initProt
  else if p < s+image.data.vm then image.dataConst.initProt
  else if p < s+image.linkEdit.vm then image.data.initProt
  else image.linkEdit.initProt

def base (s : Nat) (b : Memory) (prior : Process) : Process := fun p =>
  if Inside s p then some ⟨b p,perm s p,none⟩ else prior p

def place (s cache : Nat) (a : Caller) (b : Memory) (prior : Process) : Process :=
  PlatformLink.install (fun p =>
    if (WideStack.sp a ≤ p ∧ p < WideStack.sp a+512) ∨ PlatformSlices.Public a p then
      some ⟨b p,3,none⟩ else base s b prior p) cache

structure Locations (s cache : Nat) : Prop where
  page : s%16384 = 0
  fit : s+endVM ≤ 2^64
  pages : cache%4096 = 0
  room : cache+0x1855e7000+0x9554 ≤ 2^64
  gap : s+endVM ≤ ImportLoader.dyld cache ∨ platform cache+0x9554 ≤ s+image.text.vm

structure Clear (a : Caller) (s cache : Nat) : Prop where
  exe : ∀ p, Live a p → ¬ Inside s p
  lib : ∀ p, Live a p → p < platform cache ∨ platform cache+0x9554 ≤ p

structure Resident (a : Caller) (s cache : Nat) (b : Memory) (m : Process) (data : Memory) : Prop where
  host : PlatformLink.Mapped m cache
  image : ∀ p, Inside s p → m p = some ⟨b p,perm s p,none⟩
  stored : PlatformAccess.Stored a m data

variable {s cache : Nat} {a : Caller} {b d : Memory} {m : Process}

/-- An aligned cache placement exists for every admissible slide. -/
theorem locations (page : s%16384 = 0) (fit : s+endVM ≤ 2^64) :
    ∃ cache, Locations s cache := by
  by_cases low : s ≤ 0x200000000
  · refine ⟨0x400000000,page,fit,by decide,by decide,.inl ?_⟩
    change s+0x118d08000 ≤ 0x400000000+0x18045f000
    omega
  · refine ⟨0,page,fit,by decide,by decide,.inr ?_⟩
    change 0+0x1855e7000+0x9554 ≤ s+0x100000000
    omega

theorem placed (whereAt : Locations s cache) (clear : Clear a s cache) (b : Memory)
    (prior : Process) : Resident a s cache b (place s cache a b prior) b := by
  have cap : s+0x118d08000 ≤ 2^64 := whereAt.fit
  have valid : ImportLoader.Valid s cache := by
    refine ⟨⟨whereAt.page,?_⟩,?_,whereAt.pages,whereAt.room⟩
    · unfold ScalarLink.base ScalarLink.span; omega
    · unfold ContextStubs.dataBase; omega
  refine ⟨PlatformLink.mapped _ valid,?_,?_⟩
  · intro p inside
    have out : ¬ Live a p := fun hit => clear.exe p hit inside
    have lo : ImportLoader.dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    have gap := whereAt.gap
    have noLib : p < platform cache ∨ platform cache+0x9554 ≤ p := by
      unfold Inside at inside;omega
    unfold Live at out
    rw [place,PlatformLink.outside _ _ _ noLib]
    simp only [out,↓reduceIte,base,inside]
  · intro p live
    rw [place,PlatformLink.outside _ _ _ (clear.lib p live)]
    unfold Live at live
    exact DeployStrictExit.selected live

theorem Resident.same (h : Resident a s cache b m d) :
    ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → bytes m i = b i :=
  fun i lo hi => PlatformProcess.bytes_at (h.image i ⟨lo,hi⟩)

theorem updated (clear : Clear a s cache) (h : Resident a s cache b m d)
    {f : Memory → Memory} (locality : Local a f) :
    Resident a s cache b (changeData m f) (f d) := by
  have outside : ∀ p, ¬ Live a p → changeData m f p = m p := by
    intro p away
    rw [changeData,PlatformProcess.replace_at,locality.outside _ _ away,
      ← PlatformProcess.replace_at,PlatformProcess.replace_bytes]
  refine ⟨PlatformLink.retained h.host ?_,?_,?_⟩
  · intro p c low high _ _
    exact outside p (fun hit => by have := clear.lib p hit; omega)
  · intro p hp
    rw [outside p (fun hit => clear.exe p hit hp),h.image p hp]
  · have eq : ∀ p, Live a p → bytes m p = d p :=
      fun p hp => PlatformProcess.bytes_at (h.stored p hp)
    intro p hp
    rw [changeData,PlatformProcess.replace_at,h.stored p hp,locality.agree _ _ eq p hp]
    rfl

#print axioms locations
#print axioms placed
#print axioms Resident.same
#print axioms updated
end
end Fastpq.Security.DeployService
