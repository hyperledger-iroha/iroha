import FastpqLocalOwner
import FastpqLocalDrops

/-! Execute the four allocation releases and both Arc drops. The
second Arc call sees the decremented count in the same byte memory. -/
namespace Fastpq.Security.LocalExit
open LocalRecords (Blocks Fits Holds)
open LocalOwner (Live grants start freed last)
open ReportDrop (Owners word unmap release series boundCalls checked_free)
open ReturnBytes (Memory)
open BodyArguments (boundSP entrySP)
open LocalDrops (positive preserved)
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

def erased (m : Memory) (x : Blocks) :=
  unmap (unmap (unmap (unmap m x.pairs (301*64)) x.selectors (512*8))
    x.queries (77*4)) x.alphas (923*32)

def shared (m : Memory) (x : Blocks) := release m (boundSP+0x360) x.arc 2
def localExit (m : Memory) (x : Blocks) := shared (erased m x) x
def destroyed (m : Memory) (x : Blocks) (n : Nat) :=
  PrefixRelease.applyRelease (localExit m x) x.arc (.finalStrong x.encoded n 1)

variable {x : Blocks} {n : Nat} {h : Owners} {qs : List DecodedHeap.Request} {m : Memory}

theorem body (fit : Fits x n) (live : Live h x n qs) (hdr : Holds x n m) :
    series boundSP boundCalls (start h x) m = some (last h x,localExit m x) ∧
    Holds x n (erased m x) := by
  have a := (checked_free _ _ _ _ _ _ _ (LocalDrops.pairs fit hdr)).mpr live.first
  have u := preserved hdr fit.pairs.1 live.pairSep
  have b := (checked_free _ _ _ _ _ _ _ (LocalDrops.selectors fit u)).mpr live.second
  have v := preserved u fit.selectors.1 live.selectorSep
  have c := (checked_free _ _ _ _ _ _ _ (LocalDrops.queries fit v)).mpr live.third
  have w := preserved v fit.queries.1 live.querySep
  have d := (checked_free _ _ _ _ _ _ _ (LocalDrops.alphas fit w)).mpr live.fourth
  have z := preserved w fit.alphas.1 live.alphaSep
  have e : ReportDrop.checked (freed h x) 0x7a67c (boundSP+0x360) (erased m x) =
      some (last h x,localExit m x) := by
    rw [ReportDrop.checked,LocalDrops.transcript fit (show Holds x n (erased m x) from z),
      Option.bind_some,ReportDrop.execute]
    simp only [live.counter,and_self,↓reduceIte]
    rfl
  refine ⟨?_,z⟩
  unfold freed erased at e
  simp only [boundCalls,series,bind,a,b,c,d,e,Option.bind_some]

theorem same (x : Blocks) (m : Memory) (p : Nat)
    (outside : p+8 ≤ x.arc ∨ x.arc+8 ≤ p) (above : boundSP+0x360+80 ≤ p) :
    word (shared m x) p = word m p := by
  unfold word
  congr 1
  apply ReturnCleanup.load_eq
  intro i hi
  have width (a : Nat) : (DecoderRefinement.writeLE 8 a).length = 8 := rfl
  simp only [shared,release,ReportMemory.overlay,width,List.length_replicate,
    show ¬(x.arc ≤ p+i ∧ p+i < x.arc+8) by omega,
    show ¬(boundSP+0x360+48 ≤ p+i ∧ p+i < boundSP+0x360+48+32) by omega,↓reduceIte]

structure Reads (x : Blocks) (n : Nat) (b : Memory) : Prop where
  slot : word b PrefixRelease.slot = some x.arc
  strong : word b x.arc = some 1
  weak : word b (x.arc+8) = some 1
  pointer : word b (x.arc+16) = some x.encoded
  size : word b (x.arc+24) = some n

theorem reads (fit : Fits x n) (hdr : Holds x n m) : Reads x n (shared m x) := by
  have lo := fit.arc.1
  have endLocal : boundSP+0x360+80 ≤ entrySP := by decide
  have endSlot : PrefixRelease.slot+8 ≤ entrySP := by decide
  refine ⟨?_,PrefixRelease.two_to_one _ _ _ (LocalDrops.separated fit),?_,?_,?_⟩
  · rw [same _ _ _ (.inl (by omega)) (by decide)]
    exact hdr.1 0x29b0 _ rfl
  · rw [same _ _ _ (.inr (by omega)) (by omega)]
    exact hdr.2 8 _ rfl
  · rw [same _ _ _ (.inr (by omega)) (by omega)]
    exact hdr.2 16 _ rfl
  · rw [same _ _ _ (.inr (by omega)) (by omega)]
    exact hdr.2 24 _ rfl

theorem derived (fit : Fits x n) (live : Live h x n qs) (hdr : Holds x n m) :
    SingleHeap.derive h m = some (grants h x n) := by
  obtain ⟨done,kept⟩ := body fit live hdr
  have get : Reads x n (localExit m x) := reads fit kept
  have ptr : word m ReturnCleanup.arcSlot = some x.arc := hdr.1 0x388 _ rfl
  have used : (last h x).live x.arc = none := (ReportDrop.consumed _ _).1
  unfold start at done
  simp only [SingleHeap.derive,ptr,live.original,↓reduceIte,bind,Option.bind_some,done,
    used,get.slot,get.pointer,get.size,live.payload,and_self,or_true]
  rfl

theorem binding (fit : Fits x n) (live : Live h x n qs) (hdr : Holds x n m) :
    PrefixRelease.run (grants h x n).binding PrefixRelease.slot (localExit m x) =
      some (destroyed m x n) := by
  have get : Reads x n (localExit m x) := reads fit (body fit live hdr).2
  have diff : x.encoded ≠ x.arc := by
    have sep := live.boxSep
    have len := fit.size.1
    unfold ReturnBytes.Apart at sep
    omega
  have arc : (grants h x n).binding.live x.arc = some (.allocation 448 8) := by
    simp only [grants,SingleHeap.restrictAt,↓reduceIte]
    rfl
  have payload : (grants h x n).binding.live x.encoded = some (.allocation n 1) := by
    simp only [grants,SingleHeap.restrictAt,diff,↓reduceIte,live.payload]
  have count : word (localExit m x) (x.arc+16+8) = some n := get.size
  simp only [PrefixRelease.run,PrefixRelease.classify,PrefixRelease.layout.1,
    PrefixRelease.layout.2.2.2.1,PrefixRelease.layout.2.2.2.2.1,
    PrefixRelease.layout.2.2.2.2.2.1,get.slot,get.strong,get.weak,get.pointer,count,
    guard,bind,Option.bind_some,positive fit.arc,fit.arc.2.1,fit.arc.2.2,arc,
    positive fit.encoded,fit.size.2,fit.encoded.2.2,payload,live.boxSep,and_self,
    or_true,show 0 < 1 by decide,show 1 < 2^64 by decide,ne_eq,not_true_eq_false,↓reduceIte]
  rfl

theorem gone (live : Live h x n qs) (m : Memory) :
    (∀ i, i < 448 → destroyed m x n (x.arc+i) = none) ∧
    (∀ i, i < n → destroyed m x n (x.encoded+i) = none) :=
  ⟨fun i inside => PrefixRelease.last _ _ _ _ i inside,
   fun i inside => PrefixRelease.payload_unmapped _ _ _ _ _ i live.boxSep inside⟩

end Fastpq.Security.LocalExit
