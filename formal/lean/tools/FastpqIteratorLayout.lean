import FastpqIteratorMemory
import FastpqIteratorWire

/-! An explicit address assignment for any admitted bundle with
representable limits and at most 2^32 bytes per proof. Each vector
has exact capacity. The stride separates starting addresses and does
not count as reserved memory. This is a witness for the memory model,
independent of any allocator's choice of addresses. -/

namespace Fastpq.Security.IteratorLayout
open Native.Abi (Relation)
open NoritoProof (Bytes)
open Codegen (Segment)
open ReturnBytes (Memory)
open IteratorMemory (Layout Write LayoutOK array buf record writes apart install)
open IteratorWire (Bundle Limits preflight)
set_option maxRecDepth 8192
set_option maxHeartbeats 1500000

structure Fits (l : Segment) : Prop where
  proof : l.proof ≤ 2^32
  allocation : l.allocation < 2^64
  fit : ∀ k ∈ BundleVerify.limits l, k < 2^64

def payload (i : Nat) := 0x15000 + 2^32*i

def arena (fs : List Bytes) : Layout :=
  ⟨0x13000,0x14000,fs.length,payload,fun i => (fs[i]?.getD []).length⟩

variable {fs : List Bytes} {l : Segment}

private def fixed (fs : List Bytes) (l : Segment) : List Write :=
  [⟨0x11030,DecoderRefinement.bytesOf (BundleVerify.limits l)⟩,
   ⟨0x12000,DecoderRefinement.writeLE 8 l.allocation⟩,
   record 0x13000 (array (arena fs) fs)]

private def pair (fs : List Bytes) (t : Bytes × Nat) : List Write :=
  [record (0x14000+24*t.2) (buf (arena fs) t.2 t.1),⟨payload t.2,t.1⟩]

private theorem low (fs : List Bytes) (l : Segment) :
    (fixed fs l).Pairwise apart ∧
    ∀ a ∈ fixed fs l, a.addr + a.data.length ≤ 0x14000 := by
  have table : (DecoderRefinement.bytesOf (BundleVerify.limits l)).length = 72 := rfl
  have word : (DecoderRefinement.writeLE 8 l.allocation).length = 8 := rfl
  simp [fixed,List.pairwise_cons,apart,ReturnBytes.Apart,record,HeapWrite.width,table,word]

private theorem high (a : Write) (t : Bytes × Nat) (member : a ∈ pair fs t) :
    0x14000 ≤ a.addr := by
  simp only [pair,List.mem_cons,List.not_mem_nil,or_false] at member
  rcases member with rfl | rfl <;> simp only [record,payload] <;> omega

/-- Different frame indices give disjoint descriptors and disjoint
payloads. Every descriptor ends before the first payload. -/
private theorem separate (i j : Nat) (lt : i < j) (endIndex : j < 128)
    (a b : Bytes) (width : a.length ≤ 2^32)
    (u : Write) (hu : u ∈ pair fs (a,i)) (v : Write) (hv : v ∈ pair fs (b,j)) :
    apart u v := by
  simp only [pair,List.mem_cons,List.not_mem_nil,or_false] at hu hv
  rcases hu with rfl | rfl <;> rcases hv with rfl | rfl <;>
    simp only [apart,ReturnBytes.Apart,record,HeapWrite.width,payload] <;> omega

theorem disjoint (l : Segment) (count : fs.length ≤ 128)
    (small : ∀ b ∈ fs, b.length ≤ 2^32) : (writes (arena fs) fs l).Pairwise apart := by
  change (fixed fs l ++ fs.zipIdx.flatMap (pair fs)).Pairwise apart
  refine List.pairwise_append.mpr ⟨(low fs l).1,List.pairwise_flatMap.mpr ⟨?_,?_⟩,?_⟩
  · rintro ⟨bs,i⟩ mem
    have hi : i < fs.length := (List.getElem?_eq_some_iff.mp
      (List.mk_mem_zipIdx_iff_getElem?.mp mem)).choose
    simp [pair,List.pairwise_cons,apart,ReturnBytes.Apart,record,HeapWrite.width,payload]
    <;> omega
  · apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt
    have hi' : i < fs.length := by simpa using hi
    have hj' : j < fs.length := by simpa using hj
    rw [List.getElem_zipIdx hi,List.getElem_zipIdx hj,Nat.zero_add,Nat.zero_add]
    exact separate i j lt (by omega) _ _ (small _ (List.getElem_mem hi'))
  · intro a ha b hb
    obtain ⟨t,_,part⟩ := List.mem_flatMap.mp hb
    exact Or.inl (Nat.le_trans ((low fs l).2 a ha) (high b t part))

theorem valid (count : fs.length ≤ 128) (small : ∀ b ∈ fs, b.length ≤ 2^32)
    (fits : Fits l) : LayoutOK (arena fs) fs l := by
  refine ⟨by simp [arena],?_,by simp [arena],?_,disjoint l count small,fits.allocation,fits.fit⟩
  · constructor <;> simp only [array,arena] <;> omega
  · intro i b get
    obtain ⟨inside,eq⟩ := List.getElem?_eq_some_iff.mp get
    have width := small b (eq ▸ List.getElem_mem inside)
    simp only [arena,payload,get,Option.getD_some]
    omega

variable {r : Relation} {caps : Limits} {count : Nat} {bytes : Bytes} {w : Bundle}

theorem admitted (pre : preflight r caps l count bytes = some w) (fits : Fits l) :
    LayoutOK (arena w.frames) w.frames l := by
  obtain ⟨_,_,_,_,_,cap,_,_,size,_,_,width,_⟩ :=
    (IteratorWire.admitted r caps l count bytes w).mp pre
  exact valid (size ▸ cap) (fun b mem => Nat.le_trans (width b mem).2 fits.proof) fits

theorem recovered (m : Memory) (pre : preflight r caps l count bytes = some w) (fits : Fits l) :
    let a := arena w.frames
    IteratorFrames.Stored (install m a w.frames l) a.outer (array a w.frames) w.frames l :=
  IteratorMemory.recovered m _ _ _ (admitted pre fits)

theorem exists_layout (pre : preflight r caps l count bytes = some w) (fits : Fits l) :
    ∃ a, LayoutOK a w.frames l ∧ ∀ m,
      IteratorFrames.Stored (install m a w.frames l) a.outer (array a w.frames) w.frames l :=
  ⟨arena w.frames,admitted pre fits,fun m => recovered m pre fits⟩

/-- Recover the exact payload pointer, length and capacity, including
the bytes stored at that address. -/
theorem frame_at (m : Memory) (pre : preflight r caps l count bytes = some w)
    (fits : Fits l) {i : Nat} {b : Bytes} (get : w.frames[i]? = some b) :
    let mem := install m (arena w.frames) w.frames l
    DecodedHeap.header mem (0x14000+24*i) = some ⟨payload i,b.length,b.length⟩ ∧
      ReturnBytes.Has mem (payload i) b := by
  let a := arena w.frames
  have ok := admitted pre fits
  have exactBuf : buf a i b = ⟨payload i,b.length,b.length⟩ := by
    simp only [a,buf,arena,get,Option.getD_some]
  have member (u : Write) (hu : u ∈ pair w.frames (b,i)) : u ∈ writes a w.frames l :=
    .tail _ (.tail _ (.tail _ (List.mem_flatMap.mpr
      ⟨(b,i),List.mk_mem_zipIdx_iff_getElem?.mpr get,hu⟩)))
  have placed := IteratorMemory.placed m _ ok.disjoint
  have header := placed _ (member _ (.head _))
  rw [exactBuf] at header
  obtain ⟨_,length,width,endPtr⟩ := ok.inner _ _ get
  change payload i + a.reserved i < 2^64 at endPtr
  refine ⟨(HeapWrite.header_iff _ ⟨0x14000+24*i,1,1,⟨payload i,b.length,b.length⟩⟩).mpr
    ⟨?_,header⟩,placed _ (member _ (.tail _ (.head _)))⟩
  change b.length < 2^64 ∧ payload i < 2^64 ∧ b.length < 2^64
  unfold a at endPtr
  omega

theorem supplied (m : Memory) (pre : preflight r caps l count bytes = some w)
    (fits : Fits l) {i : Nat} {b : Bytes} (get : w.frames[i]? = some b) :
    let a := arena w.frames
    let mem := install m a w.frames l
    ∃ x, IteratorFrames.registers mem a.outer i = some x ∧ x.ordinal.toNat = i ∧
      x.frame.toNat = 0x14000+24*i ∧ BundleVerify.Supplied x mem b l :=
  IteratorFrames.supplied_at (recovered m pre fits) get

end Fastpq.Security.IteratorLayout
