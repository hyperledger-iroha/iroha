import FastpqDeployServiceMap
import FastpqDeployServiceLookup

/-! Specialize both pointer-store orders to the captured provider.
The normal loader uses all records in file order. First use instead
follows the distinct slots in the observed challenge call sequence.
Only the two import destinations and the binder are prescribed. -/
namespace Fastpq.Security.DeployService
open DeployMach (fileSize image)
open DeployMachFix (Resolver pinned scanned trace)
open DeployBind (Ready prefixAt before Ordered binderAt)
open ImportLoader (binder entry)
open WideStack (Stack get)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

variable {s cache : Nat} {disk : Stack}

structure Stages (disk : Stack) (s cache : Nat) (initial : Stack) (fallback : Resolver) : Prop where
  elsewhere : ∀ a m, a ≠ s+0x117e8c288 → a ≠ s+0x117e8c4f0 → a ≠ s+0x117e88b88 →
    resolver s cache fallback a m = fallback a m
  file : ∀ n, let raw := DeployFile.place disk s image initial
    Ready disk (prefixAt pinned s raw (resolver s cache fallback) n) s (binder cache)
      (if 81 < n then entry cache .zero else s+0x11209e860)
      (if 158 < n then entry cache .copy else s+0x11209ebfc)
  first : ∀ n, let raw := DeployFile.place disk s image initial
    let f := resolver s cache fallback
    Ready disk (trace s (before pinned s raw f) f (Ordered n)) s (binder cache)
      (if n ≤ 5 then s+0x11209e860 else entry cache .zero)
      (if n = 0 then s+0x11209ebfc else entry cache .copy)

private theorem cast {x : UInt64} {t : Nat} (h : x.toNat = t) : x = t.toUInt64 := by
  rw [← h,Nat.toUInt64,UInt64.ofNat_toNat]

private theorem bound {f : Resolver} (h : ∀ m, f (s+0x117e88b88) m = binder cache)
    (raw : Stack) : binderAt pinned s raw f = binder cache :=
  h (trace s (trace s raw (DeployMachFix.relocate s) pinned.rebases) f (pinned.binds.take 119))

private theorem kept (s : Nat) (raw : Stack) (f : Resolver) {xs : List Nat}
    (b : binderAt pinned s raw f = binder cache) (allowed : ∀ x ∈ xs, x ∈ pinned.later) :
    get (trace s (before pinned s raw f) f xs) (s+0x117e88b88) 8 = writeLE 8 (binder cache).toNat := by
  rw [← b]
  exact (DeployBind.binderKept scanned s _ f allowed).trans (DeployBind.binderValue scanned s raw f)

theorem stages (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) : Stages disk s cache initial fallback := by
  let raw := DeployFile.place disk s image initial
  let f := resolver s cache fallback
  have b (m : Stack) : binderAt pinned s m f = binder cache :=
    bound (f := f) (s := s) (cache := cache)
      (fun t => cast (resolved (s := s) l.pages l.room fallback t).2.2) m
  have z (m : Stack) : (f (s+0x117e8c288) m).toNat = entry cache .zero :=
    (resolved (s := s) l.pages l.room fallback m).1
  have c (m : Stack) : (f (s+0x117e8c4f0) m).toNat = entry cache .copy :=
    (resolved (s := s) l.pages l.room fallback m).2.1
  refine ⟨fun _ m => other fallback m,?_,?_⟩
  · intro n
    have allowed : ∀ x ∈ pinned.later.take n, x ∈ pinned.later :=
      fun _ h => List.mem_of_mem_take h
    refine ⟨?_,kept s raw f (b raw) allowed⟩
    have h := DeployBind.stages scanned ok l.page l.fit initial f n
    simp only [DeployBind.valueAt,show DeployBind.slot 81 = 0x117e8c288 from rfl,
      show DeployBind.slot 158 = 0x117e8c4f0 from rfl,z,c,b] at h
    exact h
  · intro n
    rw [DeployBind.order]
    have allowed : ∀ x ∈ DeployBind.onDemand n, x ∈ pinned.later := by
      have a := List.mem_of_getElem? DeployBind.records.slots.1
      have d := List.mem_of_getElem? DeployBind.records.slots.2.1
      unfold DeployBind.onDemand
      split
      · simp
      · split <;> simp [a,d]
    refine ⟨?_,kept s raw f (b raw) allowed⟩
    have h := DeployBind.demand scanned ok l.page l.fit initial f n
    simp only [DeployBind.zeroPC,DeployBind.copyPC,z,c,b] at h
    exact h

theorem loaded (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) :
    ∃ t, DeployVerify.load fileSize disk s initial (resolver s cache fallback) = some t ∧
      Ready disk t s (binder cache) (entry cache .zero) (entry cache .copy) := by
  refine ⟨_,DeployBind.loaded scanned ok s initial (resolver s cache fallback),?_⟩
  exact (stages ok l initial fallback).file 278

#print axioms stages
#print axioms loaded
end Fastpq.Security.DeployService
