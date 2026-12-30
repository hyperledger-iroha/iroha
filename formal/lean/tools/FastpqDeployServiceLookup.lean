import FastpqDeployBindDemand
import FastpqImportLoader

/-! Resolve the daemon's two lazy requests and its eager binder against
the retained shared-cache images. The daemon header supplies the
dependency path for each parsed ordinal. The model takes the cache
selection as input and makes no claim about host binding policy. -/
namespace Fastpq.Security.DeployService
open DeployBind (Request libraryAt lazyAt eagerAt records)
open DeployMachFix (Resolver lazyBytes eagerBytes)
open ImportProvider (ascii Entry)
open WideStack (Stack)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

private def request (s a : Nat) : Option Request :=
  if a = s+0x117e8c288 then lazyAt 0x83e lazyBytes
  else if a = s+0x117e8c4f0 then lazyAt 0xddc lazyBytes
  else if a = s+0x117e88b88 then (eagerAt 0x117e88b88 eagerBytes).map DeployBind.Write.request
  else none

/-- Only a request for this slot and this provider can produce an answer. -/
private def applyRequest (s cache a : Nat) (row : Option Request) : Option UInt64 := do
  let r ← row
  guard (a = s+r.slot)
  let path ← libraryAt r.library DeployMach.header
  guard (path == ascii ImportProviderData.system.path)
  ImportLoader.lookup cache r.name

def lookup (s cache a : Nat) := applyRequest s cache a (request s a)

private theorem found (s cache x : Nat) (name : ImportProvider.Bytes) :
    applyRequest s cache (s+x) (some ⟨x,2,name⟩) = ImportLoader.lookup cache name := by
  have same : (ascii "/usr/lib/libSystem.B.dylib" == ascii ImportProviderData.system.path) =
      true := rfl
  simp only [applyRequest,Option.bind_eq_bind,Option.bind_some,records.library,same,guard,
    Option.pure_def,↓reduceIte]

theorem answers (s cache : Nat) :
    lookup s cache (s+0x117e8c288) = ImportLoader.lookup cache ImportProvider.zero ∧
    lookup s cache (s+0x117e8c4f0) = ImportLoader.lookup cache ImportProvider.copy ∧
    lookup s cache (s+0x117e88b88) = ImportLoader.lookup cache ImportProvider.binder := by
  have cz : s+0x117e8c4f0 ≠ s+0x117e8c288 := by omega
  have bz : s+0x117e88b88 ≠ s+0x117e8c288 := by omega
  have bc : s+0x117e88b88 ≠ s+0x117e8c4f0 := by omega
  simp only [lookup,request,cz,bz,bc,↓reduceIte,records.bzero,records.memcpy,records.binder,
    Option.map_some]
  exact ⟨found _ _ _ _,found _ _ _ _,found _ _ _ _⟩

/-- Each answer lies in the corresponding captured executable section. -/
theorem located {s cache : Nat} (page : cache%4096 = 0)
    (fits : cache+0x1855e7000+0x9554 ≤ 2^64) :
    Entry (lookup s cache (s+0x117e8c288)) ImportProviderData.platform
      (ImportLoader.platform cache) 0x3a30 ∧
    Entry (lookup s cache (s+0x117e8c4f0)) ImportProviderData.platform
      (ImportLoader.platform cache) 0x3d60 ∧
    Entry (lookup s cache (s+0x117e88b88)) ImportProviderData.dyld
      (ImportLoader.dyld cache) 0x3a10 := by
  obtain ⟨z,c,b⟩ := answers s cache
  rw [z,c,b]
  exact (ImportProvider.shared cache page fits).2.2

def resolver (s cache : Nat) (fallback : Resolver) : Resolver := fun a m =>
  match lookup s cache a with
  | some v => v
  | none => fallback a m

theorem other {s cache a : Nat} (fallback : Resolver) (m : Stack)
    (z : a ≠ s+0x117e8c288) (c : a ≠ s+0x117e8c4f0) (b : a ≠ s+0x117e88b88) :
    resolver s cache fallback a m = fallback a m := by
  simp only [resolver,lookup,request,z,c,b,↓reduceIte]
  rfl

private theorem value {s cache a v : Nat} (fallback : Resolver) (m : Stack)
    (h : (lookup s cache a).map UInt64.toNat = some v) :
    (resolver s cache fallback a m).toNat = v := by
  unfold resolver
  cases eq : lookup s cache a with
  | none => rw [eq] at h; contradiction
  | some x => rw [eq,Option.map_some] at h; exact Option.some.inj h

theorem resolved {s cache : Nat} (page : cache%4096 = 0)
    (fits : cache+0x1855e7000+0x9554 ≤ 2^64) (fallback : Resolver) (m : Stack) :
    (resolver s cache fallback (s+0x117e8c288) m).toNat = ImportLoader.entry cache .zero ∧
    (resolver s cache fallback (s+0x117e8c4f0) m).toNat = ImportLoader.entry cache .copy ∧
    (resolver s cache fallback (s+0x117e88b88) m).toNat = ImportLoader.dyld cache+0x3a10 := by
  obtain ⟨z,c,b⟩ := located (s := s) page fits
  exact ⟨value fallback m z.1,value fallback m c.1,value fallback m b.1⟩

#print axioms answers
#print axioms located
#print axioms other
#print axioms resolved
end Fastpq.Security.DeployService
