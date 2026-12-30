import FastpqDeployBindRoute
import FastpqDeployBindSlots
import FastpqDeployVerifyLoad

/-! Read code and pointers from the same memory after any prefix of the
file-order fixup plan. The resolver can depend on the full memory at the
instant of its call. No assumption identifies an address with a library
implementation. The full prefix is exactly the earlier loader. -/
namespace Fastpq.Security.DeployBind
open DeployMach (image endVM fileSize)
open DeployMachFix (Resolver Plan plan pinned trace relocate unchanged scanned)
open DeployFile (place Text)
open DecoderRefinement (writeLE)
open WideStack (Stack get)
open ImportProvider (ascii)
set_option maxRecDepth 30000
set_option maxHeartbeats 1350000
variable {disk m : Stack} {s : Nat} {p : Plan}

def prefixAt (p : Plan) (s : Nat) (raw : Stack) (f : Resolver) (n : Nat) :=
  trace s (before p s raw f) f (p.later.take n)

def binderAt (p : Plan) (s : Nat) (raw : Stack) (f : Resolver) :=
  f (s+0x117e88b88) (trace s (trace s raw (relocate s) p.rebases) f (p.binds.take 119))

def valueAt (p : Plan) (s : Nat) (raw : Stack) (f : Resolver) (n i helper : Nat) :=
  if i < n then (f (s+slot i) (prefixAt p s raw f i)).toNat else s+helper

structure State (disk m : Stack) (s : Nat) (v : UInt64) (zpc cpc : Nat) : Prop where
  text : Text disk s m
  zSlot : via m s (s+DeployHash.zero) = some (s+0x117e8c288)
  cSlot : via m s (s+DeployHash.copy) = some (s+0x117e8c4f0)
  zTarget : tail m s (s+DeployHash.zero) = some zpc
  cTarget : tail m s (s+DeployHash.copy) = some cpc
  zHelper : resolveAt m s (s+0x11209e860) = some
    ⟨0x83e,s+0x117ed2e70,v.toNat,⟨0x117e8c288,2,ascii "_bzero"⟩⟩
  cHelper : resolveAt m s (s+0x11209ebfc) = some
    ⟨0xddc,s+0x117ed2e70,v.toNat,⟨0x117e8c4f0,2,ascii "_memcpy"⟩⟩

theorem stateOf (ok : check fileSize disk = true) (page : s%16384 = 0)
    (fits : s+endVM ≤ 2^64) (text : Text disk s m) {z c : Nat} {v : UInt64}
    (zraw : get m (s+0x117e8c288) 8 = writeLE 8 z) (zfit : z < 2^64)
    (craw : get m (s+0x117e8c4f0) 8 = writeLE 8 c) (cfit : c < 2^64)
    (braw : get m (s+0x117e88b88) 8 = writeLE 8 v.toNat) :
    State disk m s v z c := by
  have code := fetched ok text page fits
  have paths := routes code page
  have shared := cold code page braw
  exact ⟨text,paths.1,paths.2,destination paths.1 zraw zfit,
    destination paths.2 craw cfit,shared.1,shared.2⟩

theorem preserved (scan : plan = some p) (text : Text disk s m) (f : Resolver)
    {xs : List Nat} (allowed : ∀ x ∈ xs, x ∈ p.later) :
    Text disk s (trace s (before p s m f) f xs) := by
  have l : ∀ x ∈ xs, x ∈ p.targets :=
    fun x hx => List.mem_append_right _ (List.mem_append_right _ (allowed x hx))
  have b : ∀ x ∈ p.binds, x ∈ p.targets :=
    fun _ hx => List.mem_append_right _ (List.mem_append_left _ hx)
  have r : ∀ x ∈ p.rebases, x ∈ p.targets := fun _ hx => List.mem_append_left _ hx
  intro i lo hi
  rw [unchanged scan _ _ _ l i hi,before,unchanged scan _ _ _ b i hi,
    unchanged scan _ _ _ r i hi]
  exact text i lo hi

private theorem branch (scan : plan = some p) (f : Resolver) (n i helper : Nat) (idx : i < 278)
    (bound : s+helper < 2^64)
    (start : get (before p s m f) (s+slot i) 8 = writeLE 8 (s+helper)) :
    get (prefixAt p s m f n) (s+slot i) 8 = writeLE 8 (valueAt p s m f n i helper) ∧
    valueAt p s m f n i helper < 2^64 := by
  unfold valueAt prefixAt
  rw [delayedValue scan _ _ _ _ _ idx,start]
  split
  · exact ⟨rfl,UInt64.toNat_lt _⟩
  · exact ⟨rfl,bound⟩

theorem stages (scan : plan = some p) (ok : check fileSize disk = true)
    (page : s%16384 = 0) (fits : s+endVM ≤ 2^64) (initial : Stack) (f : Resolver) (n : Nat) :
    let raw := place disk s image initial
    State disk (prefixAt p s raw f n) s (binderAt p s raw f)
      (valueAt p s raw f n 81 0x11209e860) (valueAt p s raw f n 158 0x11209ebfc) := by
  obtain ⟨a,b⟩ := data ok initial s
  obtain ⟨z,c⟩ := helpers scan s _ f fits a b
  have cap : s+0x118d08000 ≤ 2^64 := fits
  have l : ∀ x ∈ p.later.take n, x ∈ p.later := fun _ h => List.mem_of_mem_take h
  have text := preserved scan (DeployFile.segmentMap disk s initial) f l
  have zero := branch (m:=place disk s image initial) (s:=s) scan f n 81 0x11209e860
    (by decide) (by omega) z
  have copy := branch (m:=place disk s image initial) (s:=s) scan f n 158 0x11209ebfc
    (by decide) (by omega) c
  exact stateOf ok page fits text zero.1 zero.2 copy.1 copy.2
    ((binderKept scan _ _ f l).trans (binderValue scan _ _ _))

theorem accepted (ok : check fileSize disk = true) :
    DeployHash.check fileSize disk = true ∧ DeployConsumer.check fileSize disk = true ∧
    DeployFile.check fileSize disk = true := by
  have h := (Bool.and_eq_true_iff.mp ok).1
  have c := h
  simp only [DeployHash.check,DeployVerify.check,Bool.and_eq_true] at c
  obtain ⟨⟨⟨⟨⟨⟨base,_⟩,_⟩,_⟩,_⟩,_⟩,_⟩ := c
  exact ⟨h,base,(Bool.and_eq_true_iff.mp base).1⟩

theorem loaded (scan : plan = some p) (ok : check fileSize disk = true)
    (s : Nat) (initial : Stack) (f : Resolver) :
    DeployVerify.load fileSize disk s initial f =
      some (prefixAt p s (place disk s image initial) f p.later.length) := by
  have base := (accepted ok).2.2
  have eq : plan.get (by rw [scanned];rfl) = p := Option.get_of_eq_some _ scan
  rw [DeployVerify.load_eq,DeployFile.load,DeployStrictExit.selected base,DeployFile.launch,
    (DeployFile.opened (DeployFile.observed base).2.1).1, Option.map_some,DeployMachFix.fixed,eq,
    prefixAt,List.take_length]
  rfl

#print axioms stateOf
#print axioms preserved
#print axioms stages
#print axioms accepted
#print axioms loaded
end Fastpq.Security.DeployBind
