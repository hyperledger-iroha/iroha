import FastpqAuthoritySlotCold

/-! Specialize only the comparison slot in the fallback used by the
existing service resolver. Its answer follows the live pointer at the
instant of the write. No loader policy or host execution is inferred. -/
namespace Fastpq.Security.AuthorityNative.Slot
open WideStack (Stack get)
open DeployMach (image fileSize)
open DeployMachFix (Resolver pinned scanned)
open DeployService (Locations resolver)
open DeployConsumer (Image)
open DecoderRefinement (little writeLE)
open DispatchMemcmpLink (entry lookup)
open ImportProvider (ascii)
set_option maxRecDepth 30000
set_option maxHeartbeats 1400000

def answer (disk : Stack) (s cache : Nat) (m : Stack) : Option Nat := do
  let ptr := little (get m (s+0x117e8c4e8) 8)
  let t ← DeployBind.resolveAt m s ptr
  guard (t.request.slot == 0x117e8c4e8)
  let lib ← DeployBind.libraryAt t.request.library (DeployFile.prefixBytes disk)
  guard (lib == ascii "/usr/lib/libSystem.B.dylib")
  (lookup cache t.request.name).map UInt64.toNat

def fallback (disk : Stack) (s cache : Nat) (other : Resolver) : Resolver := fun addr m =>
  if addr = s+0x117e8c4e8 then
    match answer disk s cache m with
    | some dest => dest.toUInt64
    | none => other addr m
  else other addr m

variable {disk m : Stack} {s cache : Nat}

theorem unchanged (disk : Stack) (s cache : Nat) (other : Resolver) (addr : Nat) (m : Stack)
    (miss : addr ≠ s+0x117e8c4e8) :
    fallback disk s cache other addr m = other addr m := by simp [fallback,miss]

private theorem accepted (ok : Binding.check disk = true) :
    DeployBind.check fileSize disk = true :=
  DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base (Binding.base ok)).2))

private theorem atWrite (ok : Binding.check disk = true) (loc : Locations s cache)
    (initial : Stack) (r : Resolver) : ∃ h, Image disk (prior disk s initial r) h s := by
  obtain ⟨p,align,room,gap⟩ := DeployConsumer.roomAt s
  have away : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap
  have layout : DeployConsumer.Layout (p+4096) s := by
    refine ⟨⟨loc.page,loc.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have kept := DeployBind.preserved scanned (DeployFile.segmentMap disk s initial) r
    (xs:=pinned.later.take 157) fun _ h => List.mem_of_mem_take h
  exact ⟨p+4096,(DeployBind.accepted (accepted ok)).2.1,layout,kept⟩

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β}
    {out : Option β} (e : x = some y) (rest : f y = out) : x.bind f = out := by
  rw [e]
  exact rest

theorem resolved (ok : Binding.check disk = true) (loc : Locations s cache)
    (initial : Stack) (r : Resolver) :
    answer disk s cache (prior disk s initial r) = some (entry cache) := by
  obtain ⟨_,img⟩ := atWrite ok loc initial r
  have fit : s+0x118d08000 ≤ 2^64 := loc.fit
  unfold answer
  rw [cold ok loc.fit,CompactFields.little_write _ _ (by omega),(Binding.inputs img).1]
  refine chain (Binding.cold (Binding.fetched ok img) loc.page) ?_
  refine chain (show guard ((0x117e8c4e8 : Nat) == 0x117e8c4e8) =
    (some () : Option Unit) by rfl) ?_
  refine chain DeployBind.records.library ?_
  refine chain (show guard (ascii "/usr/lib/libSystem.B.dylib" ==
    ascii "/usr/lib/libSystem.B.dylib") = (some () : Option Unit) by rfl) ?_
  exact (DispatchMemcmpLink.address (slide:=cache) ⟨loc.pages,loc.room⟩).1

private theorem result (loc : Locations s cache) (other : Resolver)
    (ans : answer disk s cache m = some (entry cache)) :
    (resolver s cache (fallback disk s cache other) (s+0x117e8c4e8) m).toNat =
      entry cache := by
  obtain ⟨_,_,_,hi,limit⟩ := DispatchMemcmpLink.address (slide:=cache) ⟨loc.pages,loc.room⟩
  rw [DeployService.other _ _ (by omega) (by omega) (by omega)]
  rw [fallback,DeployStrictExit.selected (Eq.refl (s+0x117e8c4e8)),ans]
  exact GuardPowerBytes.repr (by omega)

private theorem full (disk initial : Stack) (s : Nat) (r : Resolver) :
    get (DeployBind.prefixAt pinned s (DeployFile.place disk s image initial) r
      pinned.later.length) (s+0x117e8c4e8) 8 =
      writeLE 8 (r (s+0x117e8c4e8) (prior disk s initial r)).toNat := by
  rw [DeployBind.prefixAt,List.take_length]
  exact written s _ r

theorem placed (ok : Binding.check disk = true) (loc : Locations s cache)
    (initial : Stack) (other : Resolver) :
    ∃ m, DeployVerify.load fileSize disk s initial (resolver s cache
        (fallback disk s cache other)) = some m ∧
      get m (s+0x117e8c4e8) 8 = writeLE 8 (entry cache) := by
  let r := resolver s cache (fallback disk s cache other)
  exact ⟨_,DeployBind.loaded scanned (accepted ok) s initial r,
    (full disk initial s r).trans (congrArg (writeLE 8) (result loc other (resolved ok loc initial r)))⟩

theorem read (ok : Binding.check disk = true) (loc : Locations s cache)
    {initial : Stack} {other : Resolver}
    (loaded : DeployVerify.load fileSize disk s initial (resolver s cache
      (fallback disk s cache other)) = some m) :
    get m (s+0x117e8c4e8) 8 = writeLE 8 (entry cache) := by
  obtain ⟨u,h,slot⟩ := placed ok loc initial other
  rw [Option.some.inj (loaded.symm.trans h)]
  exact slot

#print axioms unchanged
#print axioms resolved
#print axioms placed
#print axioms read
end Fastpq.Security.AuthorityNative.Slot
